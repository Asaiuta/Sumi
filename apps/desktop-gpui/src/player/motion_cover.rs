//! The visible full-player cover requests one silent frame at a time. A paused
//! session retains its last frame and sends no further requests to the decoder.
use gpui_kit::*;
use std::{sync::Arc, thread::JoinHandle, time::Instant};
use sumi_application::application::{
    AppServices,
    assets::motion::{MotionCoverSource, MotionTrack},
    jobs::Cancellation,
};
mod availability;
mod decoder;

/// 动感封面依赖的 Media Foundation 是否可用，第一次探测后缓存。
///
/// 不可用时整条路径都不触发，delay-load 的 stub 因此不会被调用。
pub fn available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| availability::all_loadable(&availability::REQUIRED))
}

struct Worker {
    requests: async_channel::Sender<tokio::sync::oneshot::Sender<anyhow::Result<decoder::Frame>>>,
    thread: JoinHandle<()>,
}
impl Worker {
    fn start(bytes: Arc<[u8]>) -> std::io::Result<Self> {
        type Reply = tokio::sync::oneshot::Sender<anyhow::Result<decoder::Frame>>;
        let (requests, receiver) = async_channel::bounded::<Reply>(1);
        let thread = std::thread::Builder::new()
            .name("motion-cover-decoder".into())
            .spawn(move || {
                let Ok(first) = receiver.recv_blocking() else {
                    return;
                };
                let _foundation = match decoder::Foundation::start() {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = first.send(Err(e));
                        return;
                    }
                };
                let decoder = match decoder::Decoder::open(&bytes) {
                    Ok(d) => d,
                    Err(e) => {
                        let _ = first.send(Err(e));
                        return;
                    }
                };
                // Drop the source clip once Media Foundation owns its stream so
                // looping does not hold two copies of up to 20 MiB in memory.
                drop(bytes);
                let mut request = first;
                loop {
                    if !request.is_closed() {
                        let next = decoder.next().and_then(|frame| match frame {
                            Some(frame) => Ok(frame),
                            None => {
                                decoder.rewind()?;
                                decoder
                                    .next()?
                                    .ok_or_else(|| anyhow::anyhow!("Empty motion cover"))
                            }
                        });
                        let failed = next.is_err();
                        let _ = request.send(next);
                        if failed {
                            break;
                        }
                    }
                    match receiver.recv_blocking() {
                        Ok(next) => request = next,
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self { requests, thread })
    }
}

#[derive(Default)]
pub(super) struct MotionCover {
    selection: Option<(MotionCoverSource, MotionTrack)>,
    cancel: Option<Cancellation>,
    resolver: Option<Task<()>>,
    worker: Option<Worker>,
    playback: Option<Task<()>>,
    playing: bool,
    image: Option<Arc<RenderImage>>,
}
impl MotionCover {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.clear(cx)).detach();
        Self::default()
    }

    pub fn configure(
        &mut self,
        selection: Option<(MotionCoverSource, MotionTrack)>,
        playing: bool,
        services: &AppServices,
        cx: &mut Context<Self>,
    ) {
        if self.selection != selection {
            self.clear(cx);
            self.selection = selection;
            if let Some((source, track)) = &self.selection {
                let cancel = Cancellation::default();
                match services
                    .assets()
                    .motion_cover(*source, track.clone(), cancel.clone())
                {
                    Ok(ticket) => {
                        self.cancel = Some(cancel);
                        self.resolver =
                            Some(cx.spawn(async move |this, cx| match ticket.result().await {
                                Ok(Some(bytes)) => {
                                    let _ =
                                        this.update(cx, |this, cx| match Worker::start(bytes) {
                                            Ok(worker) => {
                                                this.worker = Some(worker);
                                                this.animate(cx);
                                            }
                                            Err(e) => log::warn!("Cannot start motion cover: {e}"),
                                        });
                                }
                                Err(e) => log::debug!("Motion cover resolution: {e}"),
                                Ok(None) => {}
                            }));
                    }
                    Err(e) => log::debug!("Motion cover unavailable: {e}"),
                }
            }
        }
        self.playing = playing;
        if playing {
            self.animate(cx);
        } else {
            self.playback = None;
        }
    }

    fn animate(&mut self, cx: &mut Context<Self>) {
        if !self.playing || self.playback.is_some() {
            return;
        }
        let Some(worker) = &self.worker else { return };
        let requests = worker.requests.clone();
        self.playback = Some(cx.spawn(async move |this, cx| {
            loop {
                let start = Instant::now();
                let (reply, frame) = tokio::sync::oneshot::channel();
                if requests.send(reply).await.is_err() {
                    break;
                }
                let frame = match frame.await {
                    Ok(Ok(frame)) => frame,
                    Ok(Err(e)) => {
                        log::warn!("Motion cover decode: {e}");
                        break;
                    }
                    Err(_) => break,
                };
                let duration = frame.duration;
                if this
                    .update(cx, |this, cx| {
                        crate::render_probe::record(crate::render_probe::MOTION_PRESENT);
                        this.replace(Some(frame.pixels), cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor()
                    .timer(duration.saturating_sub(start.elapsed()))
                    .await;
            }
            let _ = this.update(cx, |this, cx| {
                this.replace(None, cx);
                cx.notify();
            });
        }));
    }

    fn replace(&mut self, image: Option<Arc<RenderImage>>, cx: &mut App) {
        if let Some(old) = std::mem::replace(&mut self.image, image) {
            cx.defer(move |cx| cx.drop_image(old, None));
        }
    }
    fn clear(&mut self, cx: &mut App) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.resolver = None;
        self.playback = None;
        if let Some(worker) = self.worker.take() {
            worker.requests.close();
            cx.background_executor()
                .spawn(async move {
                    let _ = worker.thread.join();
                })
                .detach();
        }
        self.replace(None, cx);
    }
}
impl Render for MotionCover {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(
            self.image
                .as_ref()
                .map(|image| img(image.clone()).size_full().object_fit(ObjectFit::Cover)),
        )
    }
}
