use crate::theme::tokens;
use crate::{
    assets::icon,
    client::{Client, Command, Lyrics},
    model::{Playback, active_line},
    theme::*,
};
mod ab_loop;
mod actions;
mod bar;
mod comments;
mod copy_lyrics;
mod equalizer;
mod fm;
mod full;
mod heading;
mod images;
mod lyric_motion;
mod lyric_text;
mod lyrics;
mod offset;
mod output_info;
mod sleep_timer;
mod spectrum;
mod timed_text;
pub(crate) mod track_menu;
mod transport;
mod volume;
use crate::controls::{ease, spring_cover, tint};
use crate::menu::{DropdownMenu, MenuItem};
use gpui_kit::base::motion::{self, Easing, Presence, Transition};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
enum TransportLayout {
    Bar,
    Compact,
    Full,
}

pub struct PlayerView {
    client: Arc<Client>,
    playback: Playback,
    lyrics: Lyrics,
    full: bool,
    queue: bool,
    queue_view: Entity<crate::queue::QueueView>,
    _queue_close: Subscription,
    bar_volume: Entity<volume::VolumeControl>,
    full_volume: Entity<volume::VolumeControl>,
    bar_slider: Entity<crate::value_slider::ValueSlider>,
    time_bar: Entity<timed_text::TimedText>,
    time_full: Entity<timed_text::TimedText>,
    _ab_open: Vec<Subscription>,
    subtitle: Entity<timed_text::TimedText>,
    lyric_view: Entity<lyrics::LyricView>,
    full_visuals: Entity<full::FullVisuals>,
    spectrum: Entity<spectrum::Spectrum>,
    compact: bool,
    _bounds: Subscription,
    _theme: Subscription,
    bar_transport: Entity<transport::Transport>,
    full_transport: Entity<transport::Transport>,
    heading: Entity<heading::Heading>,
    full_slider: Entity<crate::value_slider::ValueSlider>,
    artwork: images::ArtworkImage,
    artwork_revision: u64,
    scene: Option<crate::background::ArtworkScene>,
    previous_scene: Option<crate::background::ArtworkScene>,
    scene_changed: Instant,
    ink: u32,
    queue_len: usize,
    quality: &'static str,
    likes_revision: (u64, u64),
    pure: bool,
    bar_hovered: bool,
    immersive: bool,
    focus: FocusHandle,
    background_key: crate::background::SceneKey,
    background_task: Option<Task<()>>,
    _updates: Task<()>,
    immersive_timer: Option<Task<()>>,
    fade_timer: Option<Task<()>>,
    full_visible: bool,
    shell_covered: bool,
    visible: bool,
    quality_key: (Option<String>, String),
    _visibility: Vec<Subscription>,
    _preferences: Subscription,
    full_hovered: bool,
    offset: Entity<offset::OffsetControl>,
    copy_lyrics: Entity<copy_lyrics::CopyLyrics>,
    playlist_picker: Entity<crate::playlist_picker::PlaylistPicker>,
    comments: Entity<comments::CommentsDialog>,
    delete_target: Option<(String, String)>,
    delete_work: Option<Task<()>>,
    output_info: Entity<output_info::OutputDialog>,
    equalizer: Entity<equalizer::EqualizerDialog>,
    ab_loop: Entity<ab_loop::AbLoopDialog>,
    sleep_timer: Entity<sleep_timer::SleepTimerDialog>,
    fm: Entity<fm::FmDialog>,
    settings: Entity<crate::settings::SettingsView>,
    _offset: Subscription,
    _downloads: Subscription,
}
impl EventEmitter<crate::navigation::Navigate> for PlayerView {}

impl PlayerView {
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_surfaces(&self) -> (bool, bool) {
        (self.full && self.full_visible, self.queue)
    }

    pub fn dismiss_toolbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fm.update(cx, |dialog, cx| dialog.dismiss(window, cx));
        self.output_info
            .update(cx, |output, cx| output.dismiss(window, cx));
        self.equalizer
            .update(cx, |equalizer, cx| equalizer.dismiss(window, cx));
        self.ab_loop
            .update(cx, |ab_loop, cx| ab_loop.dismiss(window, cx));
        self.sleep_timer
            .update(cx, |timer, cx| timer.dismiss(window, cx));
    }
    fn open_ab_loop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_toolbox(window, cx);
        self.ab_loop.update(cx, |view, cx| view.open(window, cx));
    }
    fn open_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_toolbox(window, cx);
        self.comments.update(cx, |dialog, cx| {
            dialog.open(&self.playback, window, cx);
        });
    }
    fn confirm_delete_file(&mut self, cx: &mut Context<Self>) {
        if self.delete_work.is_none()
            && let (Some(media_id), Some(path)) = (
                self.playback.media_id.clone(),
                self.playback.file_path.as_ref(),
            )
            && !path.starts_with("http://")
            && !path.starts_with("https://")
        {
            self.delete_target = Some((media_id, self.playback.title.clone()));
            cx.notify();
        }
    }
    fn delete_confirmation(&self, cx: &mut Context<Self>) -> crate::confirmation::Confirmation {
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "player-delete-file",
            self.delete_target.is_some(),
            crate::tr!("assets.delete_file"),
            crate::tf!(
                "liked.delete_from_disk_this_cannot_be_undone",
                a0 = self
                    .delete_target
                    .as_ref()
                    .map(|(_, title)| title.as_str())
                    .unwrap_or_default()
            ),
            self.focus.clone(),
            move |confirmed, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    let target = this.delete_target.take();
                    if confirmed
                        && this.delete_work.is_none()
                        && let Some((media_id, _)) = target
                    {
                        let app = this.client.services.clone();
                        let work = cx.background_executor().spawn(async move {
                            app.library()
                                .delete_file(media_id)?
                                .result()
                                .await
                                .map_err(anyhow::Error::from)
                        });
                        this.delete_work = Some(cx.spawn(async move |this, cx| {
                            let result = work.await;
                            let _ = this.update(cx, |this, cx| {
                                this.delete_work = None;
                                if let Err(error) = result {
                                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                                }
                                cx.notify();
                            });
                        }));
                    }
                    cx.notify();
                });
            },
        )
        .layer(3, true)
        .confirm_label(crate::tr!("downloads.delete"))
    }
    pub fn new(
        client: Arc<Client>,
        settings: Entity<crate::settings::SettingsView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let offset = cx.new(|cx| offset::OffsetControl::new(window, cx));
        let copy_lyrics = cx.new(copy_lyrics::CopyLyrics::new);
        let playlist_picker =
            cx.new(|cx| crate::playlist_picker::PlaylistPicker::new(client.clone(), window, cx));
        let comments = cx.new(|cx| comments::CommentsDialog::new(client.clone(), cx));
        let output_info = cx.new(|cx| output_info::OutputDialog::new(client.clone(), window, cx));
        let equalizer = cx.new(|cx| equalizer::EqualizerDialog::new(client.clone(), window, cx));
        let ab_loop = cx.new(|cx| ab_loop::AbLoopDialog::new(client.clone(), window, cx));
        let sleep_timer =
            cx.new(|cx| sleep_timer::SleepTimerDialog::new(client.clone(), window, cx));
        let offset_subscription = cx.observe(&offset, |_, _, cx| cx.notify());
        let bar_slider = cx.new(|cx| {
            crate::value_slider::ValueSlider::new(
                client.clone(),
                crate::value_slider::SliderKind::Seek,
                cx,
            )
        });
        let full_slider = cx.new(|cx| {
            crate::value_slider::ValueSlider::new(
                client.clone(),
                crate::value_slider::SliderKind::Seek,
                cx,
            )
        });
        let time_bar = cx.new(|cx| {
            timed_text::TimedText::new(client.clone(), timed_text::Kind::BarTime, window, cx)
        });
        let time_full = cx.new(|cx| {
            timed_text::TimedText::new(client.clone(), timed_text::Kind::FullTime, window, cx)
        });
        let ab_open = [&time_bar, &time_full]
            .into_iter()
            .map(|time| {
                cx.subscribe_in(
                    time,
                    window,
                    |this, _, _: &timed_text::OpenAbLoop, window, cx| {
                        this.open_ab_loop(window, cx);
                    },
                )
            })
            .collect();
        let subtitle = cx.new(|cx| {
            timed_text::TimedText::new(client.clone(), timed_text::Kind::Subtitle, window, cx)
        });
        let lyric_view = cx.new(|cx| lyrics::LyricView::new(client.clone(), window, cx));
        let bar_volume = cx.new(|cx| volume::VolumeControl::new(client.clone(), false, cx));
        let full_volume = cx.new(|cx| volume::VolumeControl::new(client.clone(), true, cx));
        let queue_view = cx.new(|cx| crate::queue::QueueView::new(client.clone(), cx));
        let fm = cx.new(|cx| fm::FmDialog::new(window, cx));
        let queue_close = cx.subscribe_in(
            &queue_view,
            window,
            |this, _, _: &crate::queue::Closed, window, cx| {
                this.set_queue(false, window, cx);
            },
        );
        cx.on_release(|this, cx| {
            this.artwork.clear(cx);
            this.clear_background(cx);
        })
        .detach();
        let visibility = crate::visibility::observe(window, cx, |this, visible, cx| {
            this.visible = visible;
            if !visible {
                this.full_visible = false;
                this.clear_background(cx);
                this.bar_hovered = false;
                this.full_hovered = false;
            }
            this.reset_immersive(cx);
            this.sync_controls(cx);
            if visible {
                cx.notify();
            }
        });
        let updates = client.updates.subscribe(
            crate::updates::PLAYBACK
                | crate::updates::QUEUE
                | crate::updates::CATALOG
                | crate::updates::LYRICS
                | crate::updates::ARTWORK
                | crate::updates::LIKES,
        );
        let updates_task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.read_updates(cx)).is_err() {
                    break;
                }
            }
        });
        let bar_transport = cx.new(|_| transport::Transport::new(TransportLayout::Bar));
        let full_transport = cx.new(|_| transport::Transport::new(TransportLayout::Full));
        let heading = cx.new(|_| heading::Heading::new(client.clone()));
        let mut view = Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |_, _, cx| cx.notify()),
            client: client.clone(),
            playback: Playback::default(),
            lyrics: Lyrics::default(),
            full: false,
            queue: false,
            queue_view,
            _queue_close: queue_close,
            bar_volume,
            full_volume,
            bar_slider,
            time_bar,
            time_full,
            _ab_open: ab_open,
            subtitle,
            lyric_view,
            full_visuals: cx.new(|_| full::FullVisuals::default()),
            spectrum: cx.new(|cx| spectrum::Spectrum::new(&client, window, cx)),
            compact: compact_layout(window.viewport_size().width.into()),
            _bounds: cx.observe_window_bounds(window, |this, window, cx| {
                let compact = compact_layout(window.viewport_size().width.into());
                if compact != this.compact {
                    this.compact = compact;
                    this.sync_controls(cx);
                    cx.notify();
                }
            }),
            _theme: cx.observe_global::<crate::theme::Colors>(|this, cx| this.sync_controls(cx)),
            bar_transport,
            full_transport,
            heading,
            full_slider,
            artwork: images::ArtworkImage::default(),
            artwork_revision: 0,
            scene: None,
            previous_scene: None,
            scene_changed: Instant::now(),
            ink: tokens::player::FALLBACK_INK,
            queue_len: 0,
            quality: "SQ",
            likes_revision: (0, 0),
            pure: false,
            bar_hovered: false,
            immersive: false,
            focus: cx.focus_handle(),
            background_key: crate::background::SceneKey::default(),
            background_task: None,
            _updates: updates_task,
            immersive_timer: None,
            fade_timer: None,
            full_visible: false,
            shell_covered: false,
            visible: crate::visibility::is_visible(window, cx),
            quality_key: (None, String::new()),
            _visibility: visibility,
            full_hovered: false,
            offset,
            copy_lyrics,
            playlist_picker,
            comments,
            delete_target: None,
            delete_work: None,
            output_info,
            equalizer,
            ab_loop,
            sleep_timer,
            fm,
            settings,
            _offset: offset_subscription,
            _preferences: crate::preferences::observe(
                crate::preferences::Scope::Player,
                cx,
                |this, cx| {
                    this.immersive = false;
                    this.reset_immersive(cx);
                    this.sync_controls(cx);
                    cx.notify();
                },
            ),
        };
        view.read_updates(cx);
        view.sync_controls(cx);
        view
    }
    fn read_updates(&mut self, cx: &mut Context<Self>) {
        let next = self
            .client
            .playback
            .lock()
            .ok()
            .filter(|p| p.revision != self.playback.revision)
            .map(|mut p| {
                let snapshot = p.clone();
                p.error = None;
                snapshot
            });
        let likes_revision = (
            self.client.likes.snapshot().revision,
            self.client.online_likes.snapshot().revision,
        );
        let mut changed = next
            .as_ref()
            .is_some_and(|next| !same_presentation(&self.playback, next))
            || likes_revision != self.likes_revision;
        self.likes_revision = likes_revision;
        if let Some(mut next) = next {
            if let Some(error) = next.error.take() {
                crate::feedback::show(error, true, cx);
            }
            self.playback = next;
        }
        if let Ok(catalog) = self.client.catalog.lock() {
            changed |= self.queue_len != catalog.queue.len();
            self.queue_len = catalog.queue.len();
            if self.quality_key.0 != self.playback.media_id
                || self.quality_key.1 != catalog.library.revision
            {
                self.quality_key = (
                    self.playback.media_id.clone(),
                    catalog.library.revision.clone(),
                );
                let quality = self
                    .playback
                    .media_id
                    .as_ref()
                    .and_then(|id| catalog.library.tracks.iter().find(|t| &t.media_id == id))
                    .and_then(|t| t.quality())
                    .unwrap_or("SQ");
                changed |= quality != self.quality;
                self.quality = quality;
            }
        }
        if let Ok(lyrics) = self.client.lyrics.lock()
            && lyrics.revision != self.lyrics.revision
        {
            self.lyrics = lyrics.clone();
            changed = true;
        }
        let art = self
            .client
            .artwork
            .lock()
            .ok()
            .filter(|a| a.revision != self.artwork_revision)
            .map(|a| (a.revision, a.bytes.clone()));
        if let Some((revision, bytes)) = art {
            self.artwork_revision = revision;
            self.artwork.clear(cx);
            crate::theme::update_cover(None, cx);
            if self.playback.file_path.is_none() {
                self.clear_background(cx);
            }
            self.artwork.pending = (!bytes.is_empty()).then_some(bytes);
            self.decode_artwork(cx);
            changed = true;
        }
        if changed {
            self.sync_controls(cx);
            if self.visible {
                cx.notify();
            }
        }
    }
    fn decode_artwork(&mut self, cx: &mut Context<Self>) {
        if self.artwork.decode.is_some() {
            return;
        }
        let Some(bytes) = self.artwork.pending.clone() else {
            return;
        };
        let revision = self.artwork_revision;
        let work = cx
            .background_executor()
            .spawn(async move { images::decode(&bytes) });
        self.artwork.decode = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.artwork.decode = None;
                if this.artwork_revision != revision {
                    this.decode_artwork(cx);
                    return;
                }
                this.artwork.pending = None;
                match result {
                    Ok(artwork) => {
                        this.artwork.color = artwork.color;
                        crate::theme::update_cover(artwork.color, cx);
                        this.artwork.pixels = Some(artwork.pixels);
                    }
                    Err(error) => log::error!("Cannot decode player artwork: {error}"),
                }
                this.sync_controls(cx);
                if this.visible {
                    cx.notify();
                }
            });
        }));
    }
    fn reset_immersive(&mut self, cx: &mut Context<Self>) {
        self.immersive_timer = None;
        if !self.full
            || !self.visible
            || self.bar_hovered
            || !cx
                .global::<crate::preferences::Preferences>()
                .auto_immersive
        {
            return;
        }
        self.immersive_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                this.immersive = true;
                this.immersive_timer = None;
                cx.notify();
            });
        }));
    }
    pub(crate) fn show_player(&mut self, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.playback.file_path.is_some() {
            self.mode(full, cx);
            self.focus.focus(window, cx);
        }
    }
    pub(crate) fn toggle_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_queue(!self.queue, window, cx);
    }
    fn mode(&mut self, full: bool, cx: &mut Context<Self>) {
        if self.full == full {
            return;
        }
        self.full = full;
        if !full {
            self.shell_covered = false;
        }
        if !full {
            self.lyric_view.update(cx, |view, _| view.deactivate());
        }
        self.immersive = false;
        self.bar_hovered = false;
        self.reset_immersive(cx);
        self.sync_controls(cx);
        cx.notify();
    }
    pub fn covers_shell(&self) -> bool {
        self.shell_covered
    }
    fn set_queue(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.queue = open;
        if open {
            self.queue_view.focus_handle(cx).focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        self.sync_controls(cx);
        cx.notify();
    }
    fn artwork(&self, edge: f32, radius: f32) -> Div {
        match &self.artwork.pixels {
            Some(image) => div()
                .size(px(edge))
                .rounded(px(radius))
                .overflow_hidden()
                .child(
                    img(image.clone())
                        .size_full()
                        .rounded(px(radius))
                        .object_fit(ObjectFit::Cover),
                ),
            None => cover(edge, radius),
        }
    }
    fn clear_background(&mut self, cx: &mut App) {
        self.fade_timer = None;
        for scene in [self.scene.take(), self.previous_scene.take()]
            .into_iter()
            .flatten()
        {
            scene.release(cx);
        }
        self.artwork.source = None;
        self.background_key = crate::background::SceneKey::default();
    }
    fn prepare_background(&mut self, width: f32, height: f32, cx: &mut Context<Self>) {
        // Only normalized pixels may reach the background SVG/palette decoders.
        if self.artwork.pending.is_some() {
            return;
        }
        let key = crate::background::SceneKey {
            width: width.round() as u32,
            height: height.round() as u32,
            revision: self.artwork_revision,
            fullscreen_cover: cx
                .global::<crate::preferences::Preferences>()
                .fullscreen_cover,
        };
        // Coalesce resize/track changes while the current rasterization runs.
        // A render triggered on completion picks up the latest viewport/artwork.
        if self.background_key == key || self.background_task.is_some() {
            return;
        }
        self.background_key = key;
        let source = self.artwork.source.clone();
        let pixels = self.artwork.pixels.clone();
        let renderer = cx.svg_renderer();
        let prepare = cx.background_executor().spawn(async move {
            let source = match source {
                Some(source) => Some(source),
                None => pixels.as_deref().map(images::encode_source).transpose()?,
            };
            crate::background::prepare_scene(source.clone(), key, renderer)
                .map(|scene| (scene, source))
        });
        self.background_task = Some(cx.spawn(async move |this, cx| {
            let image = prepare.await;
            let _ = this.update(cx, |this, cx| {
                this.background_task = None;
                if this.visible
                    && this.full_visible
                    && this.background_key == key
                    && this.artwork_revision == key.revision
                {
                    match image {
                        Ok((scene, source)) => {
                            this.artwork.source = source;
                            if let Some(retired) = this.previous_scene.take() {
                                retired.release(cx);
                            }
                            this.previous_scene = this.scene.take();
                            this.scene_changed = Instant::now();
                            this.scene = Some(scene);
                            this.fade_timer = Some(cx.spawn(async move |this, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(500))
                                    .await;
                                let _ = this.update(cx, |this, cx| {
                                    if let Some(retired) = this.previous_scene.take() {
                                        retired.release(cx);
                                    }
                                    this.fade_timer = None;
                                    if this.visible {
                                        cx.notify();
                                    }
                                });
                            }));
                        }
                        Err(error) => log::error!("Cannot render artwork background: {error}"),
                    }
                }
                if this.visible {
                    cx.notify();
                }
            });
        }));
    }
    /// Update cached children before drawing; notify during paint cannot invalidate
    /// the current cache or guarantee another frame.
    fn sync_controls(&mut self, cx: &mut Context<Self>) {
        let follow = cx
            .global::<crate::preferences::Preferences>()
            .follow_cover_color;
        self.ink = crate::palette::foreground(follow.then_some(self.artwork.color).flatten());
        let colors = crate::theme::colors(cx);
        let compact = self.compact;
        self.bar_transport.update(cx, |view, cx| {
            view.configure(
                &self.playback,
                if compact {
                    TransportLayout::Compact
                } else {
                    TransportLayout::Bar
                },
                colors.accent,
                cx,
            )
        });
        self.full_transport.update(cx, |view, cx| {
            view.configure(&self.playback, TransportLayout::Full, self.ink, cx)
        });
        self.heading.update(cx, |view, cx| {
            view.configure(
                &self.playback,
                compact,
                colors.accent,
                self.likes_revision,
                cx,
            )
        });
        self.bar_slider
            .update(cx, |slider, cx| slider.set_active(!self.full, cx));
        self.full_slider
            .update(cx, |slider, cx| slider.set_active(self.full, cx));
        self.bar_volume.update(cx, |control, cx| {
            control.configure(
                self.playback.volume,
                colors.accent,
                self.visible && !self.full,
                cx,
            )
        });
        self.full_volume.update(cx, |control, cx| {
            control.configure(
                self.playback.volume,
                self.ink,
                self.visible && self.full,
                cx,
            )
        });
        self.queue_view.update(cx, |queue, cx| {
            queue.configure(self.queue, self.full, self.ink, cx)
        });
        self.time_bar.update(cx, |time, cx| {
            time.configure(!self.full, compact, colors.muted, cx)
        });
        self.time_full.update(cx, |time, cx| {
            time.configure(self.full, compact, self.ink, cx)
        });
        self.subtitle.update(cx, |text, cx| {
            text.configure(!self.full, compact, colors.muted, cx)
        });
    }
    fn transport(&self, layout: TransportLayout, _: &App) -> AnyElement {
        let (view, width, height) = match layout {
            TransportLayout::Bar => (&self.bar_transport, 244., 44.),
            TransportLayout::Compact => (&self.bar_transport, 176., 40.),
            TransportLayout::Full => (&self.full_transport, 232., 40.),
        };
        view.clone()
            .cached(
                StyleRefinement::default()
                    .w(px(width))
                    .h(px(height))
                    .flex_shrink_0(),
            )
            .into_any_element()
    }
    fn utility(&self, full: bool, cx: &mut Context<Self>) -> Div {
        let ink = if full {
            self.ink
        } else {
            crate::theme::colors(cx).muted
        };
        let prefix = if full { "full" } else { "bar" };
        let button = |id, label| {
            circle((ElementId::from(prefix), id), label, 40., ink)
                .glyph(20.)
                .content_opacity(if full { 0.5 } else { 1. })
                .hover_fill(0.1)
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .when(self.playback.fm.is_some(), |el| {
                el.child(
                    button("fm-options", "assets.fm_mode_scene").on_click(cx.listener(
                        |this, _, window, cx| {
                            this.dismiss_toolbox(window, cx);
                            let options = this.playback.fm.clone().unwrap_or_default();
                            this.fm
                                .update(cx, |dialog, cx| dialog.open(options, window, cx));
                        },
                    )),
                )
            })
            .child(if full {
                self.full_volume.clone()
            } else {
                self.bar_volume.clone()
            })
            .child(
                button("desktop-lyrics", "assets.desktop_lyric")
                    .fill(
                        if cx
                            .global::<crate::preferences::Preferences>()
                            .desktop_lyric
                            .enabled
                        {
                            0.08
                        } else {
                            0.
                        },
                    )
                    .on_click(|_, _, cx| crate::desktop_lyrics::toggle(cx)),
            )
            .child(
                button("queue", "account.play_queue")
                    .fill(if self.queue { 0.08 } else { 0. })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_queue(!this.queue, window, cx);
                    })),
            )
            .child(
                button("more-controls", "assets.more_controls")
                    .dropdown_menu({
                        let owner = cx.entity().downgrade();
                        move |menu, _, _| {
                            let output = owner.clone();
                            let equalizer = owner.clone();
                            let ab_loop = owner.clone();
                            let sleep_timer = owner.clone();
                            menu.when(full, |menu| menu.cover(ink))
                                .item(
                                    MenuItem::new(crate::tr!("assets.output_information"))
                                        .icon(
                                            gpui_kit::component::Icon::empty()
                                                .path("icons/next/audio-waveform.svg"),
                                        )
                                        .on_click(move |_, window, cx| {
                                            let _ = output.update(cx, |this, cx| {
                                                this.dismiss_toolbox(window, cx);
                                                this.output_info
                                                    .update(cx, |view, cx| view.open(window, cx));
                                            });
                                        }),
                                )
                                .item(
                                    MenuItem::new(crate::tr!("assets.equalizer"))
                                        .icon(
                                            gpui_kit::component::Icon::empty()
                                                .path("icons/next/sliders-horizontal.svg"),
                                        )
                                        .on_click(move |_, window, cx| {
                                            let _ = equalizer.update(cx, |this, cx| {
                                                this.dismiss_toolbox(window, cx);
                                                this.equalizer
                                                    .update(cx, |view, cx| view.open(window, cx));
                                            });
                                        }),
                                )
                                .item(
                                    MenuItem::new(crate::tr!("player.a_b_loop"))
                                        .icon(
                                            gpui_kit::component::Icon::empty()
                                                .path("icons/next/repeat-2.svg"),
                                        )
                                        .on_click(move |_, window, cx| {
                                            let _ = ab_loop.update(cx, |this, cx| {
                                                this.open_ab_loop(window, cx);
                                            });
                                        }),
                                )
                                .item(
                                    MenuItem::new(crate::tr!("player.sleep_timer"))
                                        .icon(
                                            gpui_kit::component::Icon::empty()
                                                .path("icons/next/clock.svg"),
                                        )
                                        .on_click(move |_, window, cx| {
                                            let _ = sleep_timer.update(cx, |this, cx| {
                                                this.dismiss_toolbox(window, cx);
                                                this.sleep_timer
                                                    .update(cx, |view, cx| view.open(window, cx));
                                            });
                                        }),
                                )
                        }
                    })
                    .anchor(Anchor::BottomRight),
            )
    }
}

impl Render for PlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::PLAYER);
        if !crate::visibility::is_visible(window, cx) {
            return div().id("player");
        }
        let size = window.viewport_size();
        let presence = Presence::new("full-player-presence", self.full)
            .transition(
                Transition::new(Duration::from_millis(500)).easing(Easing::CubicBezier {
                    x1: 0.7,
                    y1: 0.,
                    x2: 0.3,
                    y2: 1.,
                }),
            )
            .sample(window, cx);
        self.full_visible = presence.should_render();
        if !self.full_visible {
            self.full_visuals.update(cx, |view, cx| view.clear(cx));
        }
        let covered = self.full && presence.progress == 1.;
        if self.shell_covered != covered {
            self.shell_covered = covered;
            // The parent has already rendered this frame; wake it after drawing.
            let view = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = view.update(cx, |_, cx| cx.notify());
            });
        }
        self.spectrum.update(cx, |view, cx| {
            view.configure(
                self.full,
                self.playback.playing,
                self.immersive,
                self.ink,
                cx,
            );
        });
        let preferences = cx.global::<crate::preferences::Preferences>();
        let needs_background = self.full_visible
            && (preferences.player_background == crate::preferences::PlayerBackground::Blur
                || preferences.fullscreen_cover);
        if !needs_background {
            self.clear_background(cx);
        }
        // Keep the shell's 80px layout slot while the opaque full player covers
        // the bar. During entry/exit the exposed controls must still be painted.
        let mut view = if self.playback.file_path.is_none() {
            div().h_0().w_full().relative()
        } else if self.full && presence.progress == 1. {
            div().h(px(80.)).w_full().relative().flex_shrink_0()
        } else {
            self.bar(size.width.into(), window, cx)
        };
        if presence.should_render() {
            if needs_background {
                self.prepare_background(size.width.into(), size.height.into(), cx);
            }
            let full = self.full_player(size.width.into(), size.height.into(), window, cx);
            view = view.child(
                div()
                    .id("full-player-overlay")
                    .absolute()
                    .left_0()
                    .bottom(px(f32::from(size.height) * (presence.progress - 1.)))
                    .w(size.width)
                    .h(size.height)
                    .occlude()
                    .child(full),
            );
        }
        view.id("player")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.full && event.keystroke.key == "escape" {
                    this.mode(false, cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.queue_view.clone())
            .child(self.copy_lyrics.clone())
            .child(self.output_info.clone())
            .child(self.equalizer.clone())
            .child(self.ab_loop.clone())
            .child(self.sleep_timer.clone())
            .child(self.fm.clone())
            .child(self.playlist_picker.clone())
            .child(self.comments.clone())
            .child(self.delete_confirmation(cx))
    }
}

// Clock corrections/seek identities belong to the timed leaves; stable chrome
// changes only when a presented field changes.
pub(crate) fn same_presentation(a: &Playback, b: &Playback) -> bool {
    a.playing == b.playing
        && a.duration == b.duration
        && a.title == b.title
        && a.artist == b.artist
        && a.album == b.album
        && a.file_path == b.file_path
        && a.media_id == b.media_id
        && a.track_id == b.track_id
        && a.volume == b.volume
        && a.repeat == b.repeat
        && a.shuffle == b.shuffle
        && a.heartbeat == b.heartbeat
        && a.fm == b.fm
        && a.has_cover_art == b.has_cover_art
        && a.ab_loop.enabled == b.ab_loop.enabled
        && a.connected == b.connected
}

#[cfg(test)]
mod clock_tests {
    use super::same_presentation;
    use crate::model::Playback;
    use crate::selection::TrackRef;
    #[test]
    fn position_corrections_do_not_rebuild_stable_player_fields() {
        let first = Playback::default();
        let mut next = first.clone();
        next.position = 12.;
        next.revision += 1;
        next.transport_revision += 1;
        next.seek_revision += 1;
        assert!(same_presentation(&first, &next));
        next.title = "new track".into();
        assert!(!same_presentation(&first, &next));
        next = first.clone();
        next.playing = true;
        assert!(!same_presentation(&first, &next));
        next = first.clone();
        next.ab_loop.a = Some(12.);
        assert!(same_presentation(&first, &next));
        next.ab_loop.enabled = true;
        assert!(!same_presentation(&first, &next));
    }

    #[test]
    fn add_to_playlist_is_available_for_local_and_ncm_tracks_only() {
        let mut playback = Playback {
            file_path: Some("C:/music/local.flac".into()),
            media_id: Some("local-id".into()),
            ..Playback::default()
        };
        assert!(matches!(
            super::full::playlist_target(&playback),
            Some(TrackRef::Local(id)) if id == "local-id"
        ));

        playback.track_id = Some(lyne_app::TrackId::Ncm(42));
        assert!(matches!(
            super::full::playlist_target(&playback),
            Some(TrackRef::Online(lyne_app::TrackId::Ncm(42)))
        ));

        playback.track_id = Some(lyne_app::TrackId::Qq([b'a'; 14]));
        assert!(super::full::playlist_target(&playback).is_none());
        playback.track_id = Some(lyne_app::TrackId::Kugou([0; 16]));
        assert!(super::full::playlist_target(&playback).is_none());

        playback.track_id = None;
        playback.file_path = Some("https://example.invalid/audio".into());
        assert!(super::full::playlist_target(&playback).is_none());
    }
}
