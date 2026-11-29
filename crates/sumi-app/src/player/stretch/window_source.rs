//! Resident PCM input for the non-realtime stretch worker.

use std::sync::Arc;

use super::stream::{Source, SourceRead};
use crate::player::streaming::callback_window::render_window_frames;
use crate::player::streaming::pcm_window::{reader::PcmWindowReader, PcmWindow};
use crate::player::streaming::rt_view::{
    StreamingDecodeState, StreamingRtView, WindowIdentitySnapshot,
};

/// Captures one window and seek identity. It never opens a decoder, advances
/// the audible/reclaim cursor, or holds a slot while the kernel is running.
pub(crate) struct WindowSource {
    rt: Arc<StreamingRtView>,
    window: Arc<PcmWindow>,
    identity: WindowIdentitySnapshot,
    seek_serial: u64,
}

impl WindowSource {
    /// Control/worker side only. A concurrent window or seek change is retried
    /// by the owner, rather than attaching a job to a mixed source snapshot.
    pub(crate) fn capture(rt: Arc<StreamingRtView>) -> Option<Self> {
        let identity = rt.identity();
        let seek_serial = rt.seek_request().map_or(0, |request| request.serial);
        let window = rt.window_snapshot()?;
        let source = Self {
            rt,
            window,
            identity,
            seek_serial,
        };
        source.is_current().then_some(source)
    }

    fn is_current(&self) -> bool {
        self.identity.active
            && self.rt.identity() == self.identity
            && self.rt.is_latest_seek_serial(self.seek_serial)
            && self.window.epoch() == self.identity.epoch
    }
    fn read_with_before_commit(
        &self,
        source_frame: u64,
        output: &mut [f64],
        before_commit: impl FnOnce(),
    ) -> SourceRead {
        let channels = self.window.geometry().channels();
        if !output.len().is_multiple_of(channels) || !self.is_current() {
            return SourceRead::default();
        }
        let producer = self.rt.producer();
        if source_frame < producer.retained_start_frame
            || !matches!(
                producer.decode_state,
                StreamingDecodeState::Ready | StreamingDecodeState::EndOfStream
            )
        {
            return SourceRead::default();
        }
        let frames = (output.len() / channels).min(
            producer
                .produced_end_frame
                .saturating_sub(source_frame)
                .min(usize::MAX as u64) as usize,
        );
        // The temporary reader only clones an Arc. Each slot is released by
        // the existing bounded-copy primitive before any DSP work is called.
        let mut reader = PcmWindowReader::from_window(Arc::clone(&self.window));
        let copied = render_window_frames(
            &mut reader,
            self.identity.epoch,
            source_frame,
            &mut output[..frames * channels],
        )
        .rendered_frames;
        before_commit();
        if !self.is_current() {
            output[..copied * channels].fill(0.0);
            return SourceRead::default();
        }
        SourceRead {
            frames: copied,
            eof: producer.decode_state == StreamingDecodeState::EndOfStream
                && source_frame.saturating_add(copied as u64) >= producer.produced_end_frame,
        }
    }
}

impl Source for WindowSource {
    fn read(&self, source_frame: u64, output: &mut [f64]) -> SourceRead {
        self.read_with_before_commit(source_frame, output, || {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::streaming::memory::DecodedMemoryOwner;
    use crate::player::streaming::pcm_window::{
        geometry::PcmWindowGeometry, writer::PcmWindowWriter,
    };
    use crate::player::streaming::rt_view::{ProducerSnapshot, WindowSeekKind};

    struct Fixture {
        rt: Arc<StreamingRtView>,
        window: Arc<PcmWindow>,
        writer: PcmWindowWriter,
    }

    impl Fixture {
        fn new(slots: usize) -> Self {
            let geometry = PcmWindowGeometry::for_slot_count(2, slots).unwrap();
            let parts =
                PcmWindow::create(geometry, 3, 100, DecodedMemoryOwner::ActiveWindow).unwrap();
            let rt = Arc::new(StreamingRtView::new());
            rt.install_window(Some(Arc::clone(&parts.window)));
            rt.publish_identity(WindowIdentitySnapshot {
                generation: 7,
                epoch: 3,
                active: true,
            });
            rt.publish_render_cursor(101);
            let fixture = Self {
                rt,
                window: parts.window,
                writer: parts.writer,
            };
            fixture.publish_end(100, StreamingDecodeState::Ready);
            fixture
        }

        fn publish_end(&self, end: u64, decode_state: StreamingDecodeState) {
            self.rt.publish_producer(ProducerSnapshot {
                retained_start_frame: 100,
                produced_end_frame: end,
                decode_state,
            });
        }

        fn write(&mut self, sequence: u64, frames: usize) {
            let base = 100 + sequence * self.window.geometry().slot_frames() as u64;
            let samples: Vec<_> = (0..frames)
                .flat_map(|i| {
                    let value = (base + i as u64) as f64;
                    [value, -value]
                })
                .collect();
            let mut slot = self.writer.try_claim_owned(3, sequence, 0).unwrap();
            slot.append_interleaved(&samples).unwrap();
            slot.publish().unwrap();
        }

        fn source(&self) -> WindowSource {
            WindowSource::capture(Arc::clone(&self.rt)).unwrap()
        }
    }

    #[test]
    fn producer_shortfall_resumes_and_only_published_eof_ends_the_source() {
        let mut fixture = Fixture::new(1);
        fixture.write(0, 8);
        fixture.publish_end(103, StreamingDecodeState::Ready);
        let source = fixture.source();
        let mut output = [9.0; 12];
        let read = source.read(101, &mut output);
        assert_eq!((read.frames, read.eof), (2, false));
        assert_eq!(&output[..4], &[101.0, -101.0, 102.0, -102.0]);
        assert_eq!(&output[4..], &[9.0; 8]);
        let stalled = source.read(103, &mut output);
        assert_eq!((stalled.frames, stalled.eof), (0, false));
        fixture.publish_end(108, StreamingDecodeState::EndOfStream);
        let resumed = source.read(103, &mut output);
        assert_eq!((resumed.frames, resumed.eof), (5, true));
        assert_eq!(&output[..4], &[103.0, -103.0, 104.0, -104.0]);
        let ended = source.read(108, &mut output);
        assert_eq!((ended.frames, ended.eof), (0, true));
        assert_eq!(
            fixture.rt.render_cursor(),
            101,
            "worker read-ahead is not audible progress"
        );
    }

    #[test]
    fn cross_slot_contention_returns_a_prefix_and_releases_every_claim() {
        let mut fixture = Fixture::new(2);
        let slot_frames = fixture.window.geometry().slot_frames();
        fixture.write(0, slot_frames);
        fixture.write(1, 4);
        let boundary = 100 + slot_frames as u64;
        fixture.publish_end(boundary + 4, StreamingDecodeState::EndOfStream);
        let source = fixture.source();
        let mut other = PcmWindowReader::from_window(Arc::clone(&fixture.window));
        let held = other.try_claim_frame(3, boundary).unwrap();
        let mut output = [9.0; 12];
        let read = source.read(boundary - 2, &mut output);
        assert_eq!((read.frames, read.eof), (2, false));
        assert_eq!(&output[4..], &[9.0; 8]);
        held.release();
        other.try_claim_frame(3, boundary - 2).unwrap().release();
        let read = source.read(boundary, &mut output);
        assert_eq!((read.frames, read.eof), (4, true));
        assert_eq!(output[0], boundary as f64);
        other.try_claim_frame(3, boundary).unwrap().release();
    }

    #[test]
    fn seek_generation_and_window_reset_invalidate_captured_pcm() {
        let mut fixture = Fixture::new(1);
        fixture.write(0, 8);
        fixture.publish_end(108, StreamingDecodeState::EndOfStream);
        let first = fixture.source();
        fixture.rt.request_seek(104, 7, 3, WindowSeekKind::Forward);
        assert_eq!(first.read(104, &mut [9.0; 4]).frames, 0);
        let after_seek = fixture.source();
        fixture.rt.publish_identity(WindowIdentitySnapshot {
            generation: 8,
            epoch: 3,
            active: true,
        });
        assert_eq!(after_seek.read(104, &mut [9.0; 4]).frames, 0);
        let after_load = fixture.source();
        fixture.writer.try_reset_epoch(4, 200).unwrap();
        for source in [first, after_seek, after_load] {
            let mut output = [9.0; 4];
            let read = source.read(104, &mut output);
            assert_eq!((read.frames, read.eof), (0, false));
            assert_eq!(output, [9.0; 4]);
        }
        assert!(WindowSource::capture(Arc::clone(&fixture.rt)).is_none());
    }

    #[test]
    fn reset_after_copy_discards_pcm_before_exposing_it_to_the_kernel() {
        let mut fixture = Fixture::new(1);
        fixture.write(0, 8);
        fixture.publish_end(108, StreamingDecodeState::EndOfStream);
        let source = fixture.source();
        let mut output = [9.0; 4];
        let read = source.read_with_before_commit(100, &mut output, || {
            // Also proves that no read slot remains claimed after the copy.
            fixture.writer.try_reset_epoch(4, 200).unwrap();
        });
        assert_eq!((read.frames, read.eof), (0, false));
        assert_eq!(output, [0.0; 4]);
    }

    #[test]
    fn failed_inactive_and_reclaimed_input_do_not_masquerade_as_eof() {
        let mut fixture = Fixture::new(1);
        fixture.write(0, 8);
        fixture.publish_end(108, StreamingDecodeState::Ready);
        let source = fixture.source();
        for decode_state in [
            StreamingDecodeState::Failed,
            StreamingDecodeState::Loading,
            StreamingDecodeState::Inactive,
        ] {
            fixture.publish_end(108, decode_state);
            let read = source.read(108, &mut [9.0; 4]);
            assert_eq!((read.frames, read.eof), (0, false));
        }
        fixture.rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 104,
            produced_end_frame: 108,
            decode_state: StreamingDecodeState::EndOfStream,
        });
        let read = source.read(102, &mut [9.0; 4]);
        assert_eq!((read.frames, read.eof), (0, false));
        let mut incomplete = [9.0; 3];
        assert_eq!(source.read(104, &mut incomplete).frames, 0);
        assert_eq!(incomplete, [9.0; 3]);
        fixture.rt.publish_identity(WindowIdentitySnapshot {
            active: false,
            ..fixture.rt.identity()
        });
        assert!(WindowSource::capture(Arc::clone(&fixture.rt)).is_none());
        let read = source.read(108, &mut [9.0; 4]);
        assert_eq!((read.frames, read.eof), (0, false));
    }
}
