//! Allocation-free PCM-window rendering primitive for realtime callbacks.

use std::sync::Arc;

#[cfg(test)]
use super::memory::DecodedMemoryOwner;
use super::pcm_window::{reader::PcmWindowReader, PcmWindow};
use super::rt_view::{StreamingRtView, WindowIdentitySnapshot};

#[derive(Default)]
pub(crate) struct CallbackWindowCache {
    generation: u64,
    epoch: u64,
    reader: Option<PcmWindowReader>,
}

impl CallbackWindowCache {
    pub(crate) fn refresh(
        &mut self,
        rt: &StreamingRtView,
        mut reserve: impl FnMut() -> Option<crate::player::state::RetirementCredit>,
        mut retire: impl FnMut(crate::player::state::RetirementCredit, Arc<PcmWindow>),
    ) -> Option<WindowIdentitySnapshot> {
        let identity = rt.identity();
        // Rebind the reader on generation change OR when a swap reset it
        // (gapless promotes a preload session with the same generation; the
        // cache must drop the old track's window and adopt the promoted one).
        if identity.generation != self.generation
            || identity.epoch != self.epoch
            || (identity.active && self.reader.is_none())
        {
            let credit = if self.reader.is_some() {
                Some(reserve()?)
            } else {
                None
            };
            if let Some(reader) = self.reader.take() {
                if let Some(credit) = credit {
                    retire(credit, reader.into_window());
                } else {
                    self.reader = Some(reader);
                    return None;
                }
            }
            self.reader = if identity.active {
                rt.load_window_after_generation_change()
                    .map(PcmWindowReader::from_window)
            } else {
                None
            };
            self.generation = identity.generation;
        }
        self.epoch = identity.epoch;
        Some(identity)
    }

    pub(crate) fn retire_reader(
        &mut self,
        mut reserve: impl FnMut() -> Option<crate::player::state::RetirementCredit>,
        mut retire: impl FnMut(crate::player::state::RetirementCredit, Arc<PcmWindow>),
    ) -> bool {
        if self.reader.is_none() {
            return true;
        }
        let Some(credit) = reserve() else {
            return false;
        };
        if let Some(reader) = self.reader.take() {
            retire(credit, reader.into_window());
        }
        true
    }

    pub(crate) fn has_reader(&self) -> bool {
        self.reader.is_some()
    }

    pub(crate) fn reader_mut(&mut self) -> Option<&mut PcmWindowReader> {
        self.reader.as_mut()
    }

    #[cfg(test)]
    fn generation(&self) -> u64 {
        self.generation
    }
}

#[derive(Debug)]
pub(crate) struct WindowRenderProgress {
    pub(crate) rendered_frames: usize,
}

pub(crate) fn render_window_frames(
    reader: &mut PcmWindowReader,
    epoch: u64,
    start_frame: u64,
    output: &mut [f64],
) -> WindowRenderProgress {
    let channels = reader.geometry().channels();
    if !output.len().is_multiple_of(channels) {
        return WindowRenderProgress { rendered_frames: 0 };
    }

    let requested_frames = output.len() / channels;
    let mut rendered_frames = 0;
    let mut next_frame = start_frame;
    while rendered_frames < requested_frames {
        let slot = match reader.try_claim_frame(epoch, next_frame) {
            Ok(slot) => slot,
            Err(_) => return WindowRenderProgress { rendered_frames },
        };
        let remaining = &mut output[rendered_frames * channels..];
        let copied_frames = match slot.copy_frames(slot.requested_frame_offset(), remaining) {
            Ok(frames) => frames,
            Err(_) => return WindowRenderProgress { rendered_frames },
        };
        slot.release();
        rendered_frames += copied_frames;
        next_frame = next_frame.saturating_add(copied_frames as u64);
    }

    WindowRenderProgress { rendered_frames }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::player::state::{RetiredAudioResource, SharedState};
    use crate::player::streaming::pcm_window::{geometry::PcmWindowGeometry, PcmWindow};
    use crate::player::streaming::rt_view::WindowIdentitySnapshot;

    fn refresh_cache(
        cache: &mut CallbackWindowCache,
        rt: &StreamingRtView,
        shared: &SharedState,
        mut on_retire: impl FnMut(Arc<PcmWindow>),
    ) {
        cache
            .refresh(
                rt,
                || shared.try_reserve_audio_resource(),
                |credit, window| {
                    on_retire(Arc::clone(&window));
                    shared.retire_audio_resource(
                        credit,
                        RetiredAudioResource::Window { _window: window },
                    );
                },
            )
            .expect("retirement reservation available");
    }

    fn published_window(slot_count: usize) -> (PcmWindowReader, usize) {
        let geometry = PcmWindowGeometry::for_slot_count(2, slot_count).expect("geometry");
        let parts =
            PcmWindow::create(geometry, 5, 100, DecodedMemoryOwner::ActiveWindow).expect("window");
        let mut writer = parts.writer;
        for sequence in 0..slot_count as u64 {
            let mut slot = writer
                .try_claim_owned(5, sequence, sequence)
                .expect("claim write slot");
            let frame_base = sequence as usize * geometry.slot_frames();
            let mut samples = vec![0.0; geometry.slot_samples()];
            for (frame, pair) in samples.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                pair[0] = (frame_base + frame) as f64;
                pair[1] = -((frame_base + frame) as f64);
            }
            slot.append_interleaved(&samples).expect("append slot");
            slot.publish().expect("publish slot");
        }
        (parts.reader, geometry.slot_frames())
    }

    #[test]
    fn renders_exact_cross_slot_span_and_advances_absolute_cursor() {
        let (mut reader, slot_frames) = published_window(2);
        let start_offset = slot_frames - 2;
        let mut output = [0.0; 12];
        let progress = render_window_frames(&mut reader, 5, 100 + start_offset as u64, &mut output);

        assert_eq!(progress.rendered_frames, 6);

        for (index, pair) in output.as_chunks::<2>().0.iter().enumerate() {
            let frame = (start_offset + index) as f64;
            assert_eq!(*pair, [frame, -frame]);
        }
    }

    #[test]
    fn shortfall_keeps_unwritten_tail_and_does_not_advance_past_available_pcm() {
        let (mut reader, slot_frames) = published_window(1);
        let mut output = [7.0; 8];
        let progress =
            render_window_frames(&mut reader, 5, 100 + slot_frames as u64 - 2, &mut output);

        assert_eq!(progress.rendered_frames, 2);

        assert_eq!(
            &output[..4],
            &[
                (slot_frames - 2) as f64,
                -((slot_frames - 2) as f64),
                (slot_frames - 1) as f64,
                -((slot_frames - 1) as f64)
            ]
        );
        assert_eq!(&output[4..], &[7.0; 4]);
        let mut retry = [9.0; 4];
        let next = 100 + slot_frames as u64 - 2 + progress.rendered_frames as u64;
        assert_eq!(
            render_window_frames(&mut reader, 5, next, &mut retry).rendered_frames,
            0
        );
        assert_eq!(
            retry, [9.0; 4],
            "a missing slot must not render synthetic silence"
        );
    }

    #[test]
    fn incomplete_output_frame_preserves_pcm_and_output() {
        let (mut reader, _) = published_window(1);
        let mut invalid = [7.0; 3];
        assert_eq!(
            render_window_frames(&mut reader, 5, 100, &mut invalid).rendered_frames,
            0
        );
        assert_eq!(invalid, [7.0; 3]);
        let mut valid = [9.0; 4];
        assert_eq!(
            render_window_frames(&mut reader, 5, 100, &mut valid).rendered_frames,
            2
        );
        assert_eq!(valid, [0.0, 0.0, 1.0, -1.0]);
    }

    #[test]
    fn consecutive_callbacks_can_continue_within_the_same_slot() {
        let (mut reader, _) = published_window(1);
        let mut first = [0.0; 8];
        let first_progress = render_window_frames(&mut reader, 5, 100, &mut first);
        assert_eq!(first_progress.rendered_frames, 4);

        let mut second = [0.0; 8];
        let second_progress = render_window_frames(
            &mut reader,
            5,
            100 + first_progress.rendered_frames as u64,
            &mut second,
        );
        assert_eq!(second_progress.rendered_frames, 4);

        assert_eq!(second, [4.0, -4.0, 5.0, -5.0, 6.0, -6.0, 7.0, -7.0]);
    }

    #[test]
    fn non_power_of_two_ring_wraps_in_callback_without_allocating() {
        let geometry = PcmWindowGeometry::for_slot_count(2, 3).expect("geometry");
        let mut parts =
            PcmWindow::create(geometry, 5, 100, DecodedMemoryOwner::ActiveWindow).expect("window");
        for sequence in 0..=3 {
            let mut slot = parts
                .writer
                .try_claim_owned(5, sequence, sequence)
                .expect("claim wrapped slot");
            let frame_base = sequence as usize * geometry.slot_frames();
            let mut samples = vec![0.0; geometry.slot_samples()];
            for (frame, pair) in samples.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                pair[0] = (frame_base + frame) as f64;
                pair[1] = -((frame_base + frame) as f64);
            }
            slot.append_interleaved(&samples).expect("append slot");
            slot.publish().expect("publish slot");
        }

        let mut output = [0.0; 4];
        let mut rendered_frames = 0;
        assert_no_alloc::assert_no_alloc(|| {
            rendered_frames = render_window_frames(
                &mut parts.reader,
                5,
                100 + (geometry.slot_frames() * 3) as u64,
                &mut output,
            )
            .rendered_frames;
        });

        assert_eq!(rendered_frames, 2);
        let frame = (geometry.slot_frames() * 3) as f64;
        assert_eq!(output, [frame, -frame, frame + 1.0, -(frame + 1.0)]);
    }

    #[test]
    fn ab_resize_rebinds_same_generation_on_epoch_without_allocating() {
        let first = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(2, 1).unwrap(),
            1,
            0,
            DecodedMemoryOwner::ActiveWindow,
        )
        .unwrap();
        let second = PcmWindow::create(
            PcmWindowGeometry::for_slot_count(2, 4).unwrap(),
            2,
            100,
            DecodedMemoryOwner::ActiveWindow,
        )
        .unwrap();
        let rt = StreamingRtView::new();
        rt.install_window(Some(Arc::clone(&first.window)));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 7,
            epoch: 1,
            active: true,
        });
        let mut cache = CallbackWindowCache::default();
        let shared = SharedState::new();
        refresh_cache(&mut cache, &rt, &shared, |_| unreachable!());
        rt.install_window(Some(Arc::clone(&second.window)));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 7,
            epoch: 2,
            active: true,
        });
        let mut retired = None;
        assert_no_alloc::assert_no_alloc(|| {
            refresh_cache(&mut cache, &rt, &shared, |window| retired = Some(window))
        });
        assert!(Arc::ptr_eq(retired.as_ref().unwrap(), &first.window));
        assert_eq!(cache.generation(), 7);
        assert_eq!(
            cache.reader_mut().unwrap().geometry(),
            second.window.geometry()
        );
    }

    #[test]
    fn cache_clones_only_on_generation_change_and_retires_displaced_window() {
        let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("geometry");
        let first = PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow)
            .expect("first window");
        let second = PcmWindow::create(geometry, 2, 0, DecodedMemoryOwner::ActiveWindow)
            .expect("second window");
        let rt = StreamingRtView::new();
        rt.install_window(Some(Arc::clone(&first.window)));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 1,
            epoch: 1,
            active: true,
        });
        let retired = AtomicUsize::new(0);
        let mut cache = CallbackWindowCache::default();
        let shared = SharedState::new();

        refresh_cache(&mut cache, &rt, &shared, |_| {
            retired.fetch_add(1, Ordering::Relaxed);
        });
        let after_install = Arc::strong_count(&first.window);
        for _ in 0..32 {
            refresh_cache(&mut cache, &rt, &shared, |_| {
                retired.fetch_add(1, Ordering::Relaxed);
            });
        }
        assert_eq!(Arc::strong_count(&first.window), after_install);
        assert_eq!(retired.load(Ordering::Relaxed), 0);

        rt.install_window(Some(Arc::clone(&second.window)));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: 2,
            epoch: 2,
            active: true,
        });
        refresh_cache(&mut cache, &rt, &shared, |_| {
            retired.fetch_add(1, Ordering::Relaxed);
        });

        assert_eq!(cache.generation(), 2);
        assert!(cache.reader_mut().is_some());
        assert_eq!(retired.load(Ordering::Relaxed), 1);
    }
}
