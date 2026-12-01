use super::geometry::PcmWindowGeometry;
use super::protocol::encode_stamp;
use super::*;

fn geometry(channels: usize, slots: usize) -> PcmWindowGeometry {
    PcmWindowGeometry::for_slot_count(channels, slots).expect("valid test geometry")
}

fn samples(frames: usize, channels: usize, base: f64) -> Vec<f64> {
    (0..frames * channels)
        .map(|sample| base + sample as f64)
        .collect()
}

#[test]
fn slot_geometry_targets_cache_sized_payloads() {
    let cases = [
        (1, 4096, 32 * 1024),
        (2, 4096, 64 * 1024),
        (6, 1024, 48 * 1024),
        (8, 1024, 64 * 1024),
    ];
    for (channels, expected_frames, expected_bytes) in cases {
        let geometry = PcmWindowGeometry::for_capacity_bytes(channels, 256 * 1024 * 1024)
            .expect("valid geometry");
        assert_eq!(geometry.slot_frames(), expected_frames);
        assert_eq!(geometry.slot_payload_bytes(), expected_bytes);
        assert!(geometry.slot_count().is_power_of_two());
    }
}

#[test]
fn explicit_slot_count_is_exact() {
    let geometry = PcmWindowGeometry::for_slot_count(2, 7).expect("valid geometry");
    assert_eq!(geometry.slot_count(), 7);
    assert_eq!(geometry.capacity_frames(), 7 * geometry.slot_frames());
    assert!(!geometry.slot_count().is_power_of_two());
}

#[test]
fn payload_is_aligned_without_eager_initialization() {
    let parts = PcmWindow::create(geometry(2, 4), 7, 100, DecodedMemoryOwner::ActiveWindow)
        .expect("window allocation");
    assert_eq!(parts.window.storage.address() % PCM_ALIGNMENT, 0);
    assert_eq!(std::mem::align_of::<PcmSlotMeta>(), PCM_ALIGNMENT);
    assert_eq!(size_of::<PcmSlotMeta>() % PCM_ALIGNMENT, 0);
}

#[test]
fn non_power_of_two_ring_reuses_slots_across_multiple_wraps() {
    let epoch = 3;
    let slot_count = 3;
    let mut parts = PcmWindow::create(
        geometry(1, slot_count),
        epoch,
        0,
        DecodedMemoryOwner::ActiveWindow,
    )
    .expect("window allocation");

    for sequence in 0..(slot_count * 4) as u64 {
        let reclaim_before = sequence.saturating_sub(slot_count as u64).saturating_add(1);
        let mut write = parts
            .writer
            .try_claim(epoch, sequence, reclaim_before)
            .expect("claim wrapped slot for write");
        write
            .append_interleaved(&[sequence as f64])
            .expect("write wrapped slot");
        write.publish().expect("publish wrapped slot");

        let read = parts
            .reader
            .try_claim_sequence(epoch, sequence)
            .expect("claim wrapped slot for read");
        assert_eq!(read.samples(), &[sequence as f64]);
        read.release();
    }
}

#[test]
fn publishes_and_reads_first_and_partial_final_slots() {
    let mut parts = PcmWindow::create(geometry(2, 4), 3, 1_000, DecodedMemoryOwner::ActiveWindow)
        .expect("window allocation");
    let slot_frames = parts.window.geometry.slot_frames();

    let first_samples = samples(slot_frames, 2, 10.0);
    let mut first = parts.writer.try_claim(3, 0, 0).expect("claim first slot");
    first
        .append_interleaved(&first_samples)
        .expect("write first slot");
    assert_eq!(
        first.publish().expect("publish first").valid_frames,
        slot_frames
    );

    let final_frames = 37;
    let final_samples = samples(final_frames, 2, 20_000.0);
    let mut final_slot = parts.writer.try_claim(3, 1, 0).expect("claim final slot");
    final_slot
        .append_interleaved(&final_samples)
        .expect("write final slot");
    assert_eq!(
        final_slot.publish().expect("publish final").valid_frames,
        final_frames
    );

    let first_read = parts
        .reader
        .try_claim_frame(3, 1_000 + 11)
        .expect("claim first frame");
    assert_eq!(first_read.requested_frame_offset(), 11);
    assert_eq!(
        first_read.samples_from_requested_frame()[..2],
        first_samples[22..24]
    );
    first_read.release();

    let final_start = 1_000 + slot_frames as u64;
    let final_read = parts
        .reader
        .try_claim_frame(3, final_start + 36)
        .expect("claim final frame");
    assert_eq!(final_read.valid_frames(), final_frames);
    assert_eq!(
        final_read.samples_from_requested_frame(),
        &final_samples[72..]
    );
}

#[test]
fn owned_writer_can_span_calls_without_borrowing_writer_handle() {
    let mut parts = PcmWindow::create(geometry(2, 4), 6, 100, DecodedMemoryOwner::ActiveWindow)
        .expect("window allocation");
    let slot_samples = parts.writer.geometry().slot_samples();
    let first_half = vec![1.0; slot_samples / 2];
    let second_half = vec![2.0; slot_samples / 2];

    let mut owned = parts.writer.try_claim_owned(6, 0, 0).expect("owned claim");
    assert!(matches!(
        parts.writer.try_claim(6, 4, 0),
        Err(PcmWindowAccessError::SlotBusy {
            state: SlotState::Writing,
            ..
        })
    ));
    owned
        .append_interleaved(&first_half)
        .expect("append first decoder span");
    owned
        .append_interleaved(&second_half)
        .expect("append second decoder span");
    let published = owned.publish().expect("publish owned slot");
    assert_eq!(
        published.valid_frames,
        parts.writer.geometry().slot_frames()
    );

    let slot = parts.reader.try_claim_sequence(6, 0).expect("reader claim");
    assert_eq!(&slot.samples()[..first_half.len()], &first_half);
    assert_eq!(&slot.samples()[first_half.len()..], &second_half);
}

#[test]
fn dropping_unpublished_owned_writer_vacates_slot() {
    let mut parts = PcmWindow::create(geometry(2, 2), 1, 0, DecodedMemoryOwner::ActiveWindow)
        .expect("window allocation");
    {
        let mut owned = parts.writer.try_claim_owned(1, 0, 0).expect("owned claim");
        owned
            .append_interleaved(&[1.0, 2.0])
            .expect("partial append");
    }

    assert!(parts.writer.try_claim_owned(1, 0, 0).is_ok());
}

#[test]
fn wrap_rejects_unreclaimable_sequence_and_stale_reader() {
    let mut parts = PcmWindow::create(geometry(2, 4), 1, 0, DecodedMemoryOwner::ActiveWindow)
        .expect("window allocation");
    let slot_frames = parts.window.geometry.slot_frames();
    let payload = samples(slot_frames, 2, 1.0);

    let mut slot = parts
        .writer
        .try_claim(1, 0, 0)
        .expect("claim sequence zero");
    slot.append_interleaved(&payload).expect("fill slot");
    slot.publish().expect("publish sequence zero");

    assert!(matches!(
        parts.writer.try_claim(1, 4, 0),
        Err(PcmWindowAccessError::SlotNotReclaimable { .. })
    ));

    let mut wrapped = parts.writer.try_claim(1, 4, 1).expect("reclaim old slot");
    wrapped
        .append_interleaved(&payload)
        .expect("fill wrapped slot");
    wrapped.publish().expect("publish wrapped slot");
    assert!(matches!(
        parts.reader.try_claim_sequence(1, 0),
        Err(PcmWindowAccessError::SequenceUnavailable { .. })
    ));
    assert_eq!(
        parts
            .reader
            .try_claim_sequence(1, 4)
            .expect("claim current sequence")
            .sequence(),
        4
    );
}

#[test]
fn reading_slot_blocks_writer_overwrite() {
    let mut parts = PcmWindow::create(geometry(2, 2), 1, 0, DecodedMemoryOwner::ActiveWindow)
        .expect("window allocation");
    let payload = samples(parts.window.geometry.slot_frames(), 2, 1.0);
    let mut slot = parts
        .writer
        .try_claim(1, 0, 0)
        .expect("claim sequence zero");
    slot.append_interleaved(&payload).expect("fill slot");
    slot.publish().expect("publish sequence zero");

    let reader = parts.reader.try_claim_sequence(1, 0).expect("reader claim");
    assert!(matches!(
        parts.writer.try_claim(1, 2, 1),
        Err(PcmWindowAccessError::SlotBusy {
            state: SlotState::Reading,
            ..
        })
    ));
    reader.release();
    assert!(parts.writer.try_claim(1, 2, 1).is_ok());
}

#[test]
fn reader_never_exposes_uninitialized_tail() {
    let mut parts = PcmWindow::create(geometry(2, 2), 1, 50, DecodedMemoryOwner::ActiveWindow)
        .expect("window allocation");
    let payload = samples(3, 2, 5.0);
    let mut slot = parts.writer.try_claim(1, 0, 0).expect("writer claim");
    slot.append_interleaved(&payload)
        .expect("write partial slot");
    slot.publish().expect("publish partial slot");

    let read = parts.reader.try_claim_sequence(1, 0).expect("reader claim");
    assert_eq!(read.samples(), payload);
    read.release();
    assert!(matches!(
        parts.reader.try_claim_frame(1, 53),
        Err(PcmWindowAccessError::FrameUnavailable {
            frame_offset: 3,
            valid_frames: 3
        })
    ));
}

#[test]
fn reset_refuses_reader_then_invalidates_old_epoch() {
    let mut parts = PcmWindow::create(geometry(2, 2), 4, 100, DecodedMemoryOwner::ActiveWindow)
        .expect("window allocation");
    let payload = samples(8, 2, 2.0);
    let mut slot = parts.writer.try_claim(4, 0, 0).expect("writer claim");
    slot.append_interleaved(&payload).expect("write slot");
    slot.publish().expect("publish slot");

    let read = parts.reader.try_claim_sequence(4, 0).expect("reader claim");
    assert!(matches!(
        parts.writer.try_reset_epoch(5, 1_000),
        Err(PcmWindowAccessError::SlotBusy {
            state: SlotState::Reading,
            ..
        })
    ));
    assert_eq!(parts.window.epoch(), 4);
    assert_eq!(parts.window.origin_frame(), 100);

    read.release();
    parts
        .writer
        .try_reset_epoch(5, 1_000)
        .expect("reset after release");
    assert_eq!(parts.window.epoch(), 5);
    assert_eq!(parts.window.origin_frame(), 1_000);
    assert!(matches!(
        parts.reader.try_claim_sequence(4, 0),
        Err(PcmWindowAccessError::EpochMismatch {
            expected: 4,
            actual: 5
        })
    ));
    assert!(matches!(
        parts.reader.try_claim_sequence(5, 0),
        Err(PcmWindowAccessError::SequenceUnavailable { .. })
    ));
}

#[test]
fn checked_arithmetic_rejects_overflow() {
    assert!(matches!(
        PcmWindowGeometry::for_slot_count(2, usize::MAX),
        Err(PcmWindowError::ArithmeticOverflow(_))
    ));
    assert!(matches!(
        encode_stamp(MAX_SEQUENCE + 1, READY_STATE),
        Err(PcmWindowAccessError::SequenceOverflow { .. })
    ));
}
