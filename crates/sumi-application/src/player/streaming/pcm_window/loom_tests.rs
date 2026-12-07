use super::encode_identity;
use super::protocol::encode_stamp;
use super::{READING_STATE, READY_STATE, VACANT_STAMP, WRITING_STATE};
use loom::cell::UnsafeCell;
use loom::sync::Arc;
use loom::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use loom::thread;
use std::mem::MaybeUninit;

struct ModelSlot {
    stamp: AtomicU64,
    sample: UnsafeCell<MaybeUninit<u64>>,
}

#[test]
fn release_publish_happens_before_acquire_claim() {
    loom::model(|| {
        let slot = Arc::new(ModelSlot {
            stamp: AtomicU64::new(VACANT_STAMP),
            sample: UnsafeCell::new(MaybeUninit::uninit()),
        });
        let writer_slot = Arc::clone(&slot);
        let writer = thread::spawn(move || {
            writer_slot.sample.with_mut(|sample| {
                // SAFETY: this model has one writer and the stamp is not
                // published as Ready until after this initialization.
                unsafe { sample.write(MaybeUninit::new(0x5a5a)) };
            });
            writer_slot.stamp.store(
                encode_stamp(0, READY_STATE).expect("model sequence"),
                Ordering::Release,
            );
        });

        let reader_slot = Arc::clone(&slot);
        let reader = thread::spawn(move || {
            let ready = encode_stamp(0, READY_STATE).expect("model sequence");
            let reading = encode_stamp(0, READING_STATE).expect("model sequence");
            if reader_slot
                .stamp
                .compare_exchange(ready, reading, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let sample = reader_slot.sample.with(|sample| {
                    // SAFETY: the successful acquire claim synchronizes
                    // with the writer's Release publication.
                    unsafe { (*sample).assume_init() }
                });
                assert_eq!(sample, 0x5a5a);
                reader_slot.stamp.store(ready, Ordering::Release);
            }
        });

        writer.join().expect("model writer");
        reader.join().expect("model reader");
    });
}

#[test]
fn reclaim_cannot_win_while_reader_owns_slot() {
    loom::model(|| {
        let ready = encode_stamp(0, READY_STATE).expect("model sequence");
        let reading = encode_stamp(0, READING_STATE).expect("model sequence");
        let stamp = Arc::new(AtomicU64::new(ready));
        let reader_active = Arc::new(AtomicBool::new(false));

        let reader_stamp = Arc::clone(&stamp);
        let reader_flag = Arc::clone(&reader_active);
        let reader = thread::spawn(move || {
            if reader_stamp
                .compare_exchange(ready, reading, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                reader_flag.store(true, Ordering::Release);
                thread::yield_now();
                reader_flag.store(false, Ordering::Release);
                reader_stamp.store(ready, Ordering::Release);
            }
        });

        let reclaim_stamp = Arc::clone(&stamp);
        let reclaim_flag = Arc::clone(&reader_active);
        let reclaimer = thread::spawn(move || {
            if reclaim_stamp
                .compare_exchange(ready, VACANT_STAMP, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                assert!(!reclaim_flag.load(Ordering::Acquire));
            }
        });

        reader.join().expect("model reader");
        reclaimer.join().expect("model reclaimer");
        assert_ne!(stamp.load(Ordering::Acquire), reading);
    });
}

#[test]
fn stale_sequence_cannot_claim_after_wrap_publication() {
    loom::model(|| {
        let sequence_zero_ready = encode_stamp(0, READY_STATE).expect("model sequence");
        let sequence_zero_reading = encode_stamp(0, READING_STATE).expect("model sequence");
        let sequence_one_writing = encode_stamp(1, WRITING_STATE).expect("model sequence");
        let sequence_one_ready = encode_stamp(1, READY_STATE).expect("model sequence");
        let stamp = Arc::new(AtomicU64::new(sequence_zero_ready));
        let wrapped_published = Arc::new(AtomicBool::new(false));

        let publisher_stamp = Arc::clone(&stamp);
        let publisher_flag = Arc::clone(&wrapped_published);
        let publisher = thread::spawn(move || {
            if publisher_stamp
                .compare_exchange(
                    sequence_zero_ready,
                    sequence_one_writing,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                publisher_stamp.store(sequence_one_ready, Ordering::Release);
                publisher_flag.store(true, Ordering::Release);
            }
        });

        let stale_reader_stamp = Arc::clone(&stamp);
        let stale_reader_flag = Arc::clone(&wrapped_published);
        let stale_reader = thread::spawn(move || {
            if stale_reader_stamp
                .compare_exchange(
                    sequence_zero_ready,
                    sequence_zero_reading,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                assert!(!stale_reader_flag.load(Ordering::Acquire));
                stale_reader_stamp.store(sequence_zero_ready, Ordering::Release);
            }
        });

        publisher.join().expect("model publisher");
        stale_reader.join().expect("model stale reader");
        if wrapped_published.load(Ordering::Acquire) {
            assert_eq!(stamp.load(Ordering::Acquire), sequence_one_ready);
        }
    });
}

#[test]
fn reset_gate_prevents_new_claim_from_surviving_epoch_change() {
    loom::model(|| {
        let ready = encode_stamp(0, READY_STATE).expect("model sequence");
        let reading = encode_stamp(0, READING_STATE).expect("model sequence");
        let old_identity = encode_identity(1, false);
        let resetting_identity = encode_identity(1, true);
        let new_identity = encode_identity(2, false);
        let identity = Arc::new(AtomicU64::new(old_identity));
        let stamp = Arc::new(AtomicU64::new(ready));

        let reader_identity = Arc::clone(&identity);
        let reader_stamp = Arc::clone(&stamp);
        let reader = thread::spawn(move || {
            let observed_identity = reader_identity.load(Ordering::Acquire);
            if observed_identity != old_identity {
                return;
            }
            if reader_stamp
                .compare_exchange(ready, reading, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                if reader_identity.load(Ordering::Acquire) != observed_identity {
                    reader_stamp.store(ready, Ordering::Release);
                    return;
                }
                reader_stamp.store(ready, Ordering::Release);
            }
        });

        let reset_identity = Arc::clone(&identity);
        let reset_stamp = Arc::clone(&stamp);
        let resetter = thread::spawn(move || {
            if reset_identity
                .compare_exchange(
                    old_identity,
                    resetting_identity,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                if reset_stamp
                    .compare_exchange(ready, VACANT_STAMP, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    reset_identity.store(new_identity, Ordering::Release);
                } else {
                    reset_identity.store(old_identity, Ordering::Release);
                }
            }
        });

        reader.join().expect("model reader");
        resetter.join().expect("model resetter");
        assert_ne!(stamp.load(Ordering::Acquire), reading);
    });
}
