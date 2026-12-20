use crate::preferences::PlayerLayout;
use crate::theme::tokens;
use crate::{
    assets::{Icon, icon},
    lyric_content::active_line,
    service_adapter::{
        Client, Command,
        state::{Playback, Snapshot},
    },
    theme::*,
};
mod ab_loop;
mod actions;
mod bar;
mod comments;
mod copy_lyrics;
mod dialogs;
mod equalizer;
mod fluid;
mod fm;
mod full;
mod heading;
mod images;
mod immersive;
mod lyric_glyph_effects;
mod lyric_motion;
mod lyric_text;
mod lyrics;
#[cfg(windows)]
mod motion_cover;
mod offset;
mod output_info;
pub(crate) mod seek;
mod sleep_timer;
mod spectrum;
mod speed;
mod timed_text;
mod toolbox;
use crate::track_menu;
mod transport;
pub(crate) use transport::repeat_label_key;
mod volume;
use crate::controls::{ease, spring_cover, tint};
use crate::menu::MenuItem;
use gpui_kit::base::motion::{
    self, Easing, MotionStatus, Presence, PresencePhase, PresenceSample, Transition,
};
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
    Apple(full::AppleColumn),
}

fn delete_target(
    media_id: Option<String>,
    path: Option<String>,
    title: String,
) -> Option<(String, String)> {
    let media_id = media_id.filter(|id| !id.is_empty())?;
    let path = path?;
    if path.trim().is_empty() || sumi_application::library_catalog::looks_like_http_url(&path) {
        return None;
    }
    Some((media_id, title))
}

fn full_player_presence_transition(snap: bool, shared: bool) -> Transition {
    Transition::new(if snap || shared {
        Duration::ZERO
    } else {
        Duration::from_millis(500)
    })
    .easing(Easing::CubicBezier {
        x1: 0.7,
        y1: 0.,
        x2: 0.3,
        y2: 1.,
    })
}

fn bar_presence_transition(snap: bool, has_track: bool) -> Transition {
    Transition::new(if snap {
        Duration::ZERO
    } else {
        Duration::from_millis(300)
    })
    .easing(if has_track {
        Easing::CubicBezier {
            x1: 0.,
            y1: 0.,
            x2: 0.2,
            y2: 1.,
        }
    } else {
        Easing::CubicBezier {
            x1: 0.4,
            y1: 0.,
            x2: 1.,
            y2: 1.,
        }
    })
}

fn anchored_cover(
    anchor: crate::shared_cover::Anchor,
    image: Arc<RenderImage>,
    radius: f32,
) -> Div {
    div().size_full().child(
        canvas(
            move |_, _, _| image.clone(),
            move |bounds, image, window, _| {
                let visible_bounds = bounds.intersect(&window.content_mask().bounds);
                let visible =
                    visible_bounds.size.width > px(0.) && visible_bounds.size.height > px(0.);
                if anchor.record_visible(
                    window.transform_bounds(bounds),
                    radius * window.paint_transform().scale_factor(),
                    Some(image.clone()),
                    visible,
                ) {
                    return;
                }
                let image_bounds = ObjectFit::Cover.get_bounds(bounds, image.size(0));
                if let Err(error) = window.paint_image(
                    bounds,
                    image_bounds,
                    Corners::all(px(radius)),
                    image,
                    0,
                    false,
                ) {
                    log::error!("Cannot paint player cover: {error}");
                }
            },
        )
        .size_full(),
    )
}

pub struct PlayerView {
    client: Arc<Client>,
    snapshot: Arc<Snapshot>,
    full: bool,
    queue: bool,
    queue_view: Entity<crate::queue::QueueView>,
    _queue_close: Subscription,
    volume: Entity<volume::VolumeControl>,
    bar_slider: Entity<crate::value_slider::ValueSlider>,
    time_bar: Entity<timed_text::TimedText>,
    time_full: Entity<timed_text::TimedText>,
    _ab_open: Vec<Subscription>,
    subtitle: Entity<timed_text::TimedText>,
    lyric_view: Entity<lyrics::LyricView>,
    full_visuals: Entity<full::FullVisuals>,
    full_metadata: full::MetadataRequest,
    #[cfg(windows)]
    motion_cover: Entity<motion_cover::MotionCover>,
    spectrum: Entity<spectrum::Spectrum>,
    fluid_background: Entity<fluid::Fluid>,
    compact: bool,
    _bounds: Subscription,
    _theme: Subscription,
    bar_transport: Entity<transport::Transport>,
    full_transport: Entity<transport::Transport>,
    heading: Entity<heading::Heading>,
    full_slider: Entity<crate::value_slider::ValueSlider>,
    _seek: Entity<seek::SeekState>,
    images: Entity<images::Pipeline>,
    _images: Subscription,
    ink: u32,
    pure: bool,
    immersive: Entity<immersive::Mode>,
    _immersive: Subscription,
    focus: FocusHandle,
    _updates: Task<()>,
    full_visible: bool,
    shell_covered: bool,
    snap_presence: bool,
    bar_cover: crate::shared_cover::Anchor,
    full_cover: crate::shared_cover::Anchor,
    shared_cover_motion: Option<crate::shared_cover::Motion>,
    shared_player_from: Option<f32>,
    layout_motion: Option<full::LayoutMotion>,
    layout_presentation: Option<full::LayoutPresentation>,
    player_layout: PlayerLayout,
    layout_picker: full::LayoutPicker,
    viewport_size: Size<Pixels>,
    viewport_scale: f32,
    visible: bool,
    _visibility: Vec<Subscription>,
    _preferences: Subscription,
    full_hovered: bool,
    offset: Entity<offset::OffsetControl>,
    copy_lyrics: Entity<copy_lyrics::CopyLyrics>,
    dialogs: Entity<dialogs::PlayerDialogs>,
    toolbox: toolbox::Toolbox,
    settings: Entity<crate::settings::SettingsView>,
    _offset: Subscription,
    _fm_dialog: Subscription,
    _downloads: Subscription,
}
impl EventEmitter<crate::navigation::Navigate> for PlayerView {}

#[cfg(test)]
mod delete_target_tests {
    use super::delete_target;

    #[test]
    fn delete_target_requires_local_path_and_library_media_id() {
        assert_eq!(
            delete_target(
                Some("media-1".into()),
                Some("C:/Music/one.flac".into()),
                "One".into(),
            ),
            Some(("media-1".into(), "One".into()))
        );
        assert_eq!(
            delete_target(Some("media-1".into()), None, "One".into()),
            None
        );
        assert_eq!(
            delete_target(None, Some("C:/Music/one.flac".into()), "One".into()),
            None
        );
        assert_eq!(
            delete_target(
                Some("media-1".into()),
                Some("https://example.test/one".into()),
                "One".into(),
            ),
            None
        );
        assert_eq!(
            delete_target(
                Some("media-1".into()),
                Some("C:/Music/one.flac".into()),
                "Different current playback title".into(),
            ),
            Some(("media-1".into(), "Different current playback title".into()))
        );
    }
}

impl PlayerView {
    fn begin_shared_cover_motion(
        &mut self,
        source: &crate::shared_cover::Anchor,
        target: &crate::shared_cover::Anchor,
        duration: Duration,
        easing: Easing,
    ) -> bool {
        let motion = if let Some(mut active) = self.shared_cover_motion.take() {
            if active.current_snapshot().is_none() {
                self.shared_cover_motion = Some(active);
                return false;
            }
            active.retarget(target.clone(), duration, easing);
            active
        } else {
            let Some(snapshot) = source.snapshot() else {
                return false;
            };
            crate::shared_cover::Motion::new(snapshot, target.clone(), duration, easing)
        };

        source.set_hidden(true);
        target.set_hidden(true);
        target.arm();
        self.shared_cover_motion = Some(motion);
        true
    }

    fn clear_shared_cover_motion(&mut self) {
        self.shared_cover_motion = None;
        self.shared_player_from = None;
        self.bar_cover.set_hidden(false);
        self.full_cover.set_hidden(false);
    }

    fn transition_to_full_player(&mut self, expanded: bool, cx: &mut Context<Self>) {
        let preferences = cx.global::<crate::preferences::Preferences>();
        if !preferences.seamless_transition
            || preferences.reduce_motion
            || cx.reduce_motion()
            || !matches!(
                preferences.player_layout,
                PlayerLayout::Classic | PlayerLayout::Apple
            )
        {
            self.clear_shared_cover_motion();
            return;
        }

        // Reversals start from the displayed opacity and cover geometry.
        let from = if let Some(from) = self.shared_player_from {
            self.shared_cover_motion
                .as_ref()
                .and_then(|motion| motion.sample())
                .map_or(f32::from(self.full), |sample| {
                    from + (f32::from(self.full) - from) * sample.progress
                })
        } else if self.full != self.shell_covered || (!self.full && self.full_visible) {
            return;
        } else {
            f32::from(self.full)
        };

        let (source, target, duration, easing) = if expanded {
            (
                self.bar_cover.clone(),
                self.full_cover.clone(),
                Duration::from_millis(360),
                Easing::CubicBezier {
                    x1: 0.25,
                    y1: 1.,
                    x2: 0.35,
                    y2: 1.,
                },
            )
        } else {
            (
                self.full_cover.clone(),
                self.bar_cover.clone(),
                Duration::from_millis(340),
                Easing::CubicBezier {
                    x1: 0.2,
                    y1: 0.9,
                    x2: 0.3,
                    y2: 1.,
                },
            )
        };
        if self.begin_shared_cover_motion(&source, &target, duration, easing) {
            self.shared_player_from = Some(from);
        } else {
            self.clear_shared_cover_motion();
        }
    }

    fn full_player_presence(
        &mut self,
        snap: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (PresenceSample, bool) {
        let cover = self
            .shared_cover_motion
            .as_ref()
            .and_then(|motion| motion.sample());
        let shared = self.shared_player_from;
        let mut presence = Presence::new("full-player-presence", self.full)
            .transition(full_player_presence_transition(snap, shared.is_some()))
            .sample(window, cx);
        if let (Some(from), Some(cover)) = (shared, cover)
            && cover.phase != crate::shared_cover::MotionPhase::Complete
        {
            // Both the page opacity and artwork use the destination's first-paint clock.
            presence = PresenceSample {
                phase: if self.full {
                    PresencePhase::Entering
                } else {
                    PresencePhase::Exiting
                },
                progress: from + (f32::from(self.full) - from) * cover.progress,
                status: if cover.phase == crate::shared_cover::MotionPhase::WaitingForTarget {
                    MotionStatus::Delayed
                } else {
                    MotionStatus::Running
                },
            };
            window.request_animation_frame();
        } else if self.shared_cover_motion.is_some()
            && cover.is_none_or(|cover| cover.phase == crate::shared_cover::MotionPhase::Complete)
        {
            self.clear_shared_cover_motion();
        }
        if presence.status == MotionStatus::Finished {
            if self.shell_covered != self.full {
                self.shell_covered = self.full;
                window.request_animation_frame();
            }
            if !self.full && self.full_visible {
                self.full_visible = false;
                self.sync_background(cx);
            }
        }
        (presence, shared.is_some())
    }

    fn transition_player_layout(
        &mut self,
        next: PlayerLayout,
        preferences: &crate::preferences::Preferences,
        cx: &mut Context<Self>,
    ) {
        self.layout_motion = if self.full
            && self.shared_player_from.is_none()
            && self.visible
            && preferences.seamless_transition
            && !preferences.reduce_motion
            && !cx.reduce_motion()
        {
            self.layout_presentation.map(full::LayoutMotion::new)
        } else {
            self.clear_shared_cover_motion();
            None
        };
        self.player_layout = next;
    }

    fn player_cover(&self, edge: f32, radius: f32, cx: &App) -> Div {
        let image = self.images.read(cx).pixels().cloned();
        match image {
            Some(image) => anchored_cover(self.bar_cover.clone(), image, radius).size(px(edge)),
            None => {
                self.bar_cover.invalidate();
                self.artwork(edge, radius, cx)
            }
        }
    }

    fn add_to_playlist(
        &mut self,
        ids: Vec<crate::selection::TrackRef>,
        user: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialogs.update(cx, |dialogs, cx| {
            dialogs.add_to_playlist(ids, user, window, cx)
        });
    }

    pub fn dismiss_toolbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toolbox.dismiss(window, cx);
    }
    fn open_ab_loop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toolbox.open(toolbox::Tool::AbLoop, window, cx);
    }
    fn open_comments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_toolbox(window, cx);
        self.dialogs.update(cx, |dialogs, cx| {
            dialogs.open_comments(
                &self.snapshot.playback.title,
                &self.snapshot.playback.artist,
                self.snapshot.playback.track_id,
                window,
                cx,
            );
        });
    }
    pub(crate) fn open_track_comments(
        &mut self,
        title: &str,
        artist: &str,
        track_id: Option<sumi_application::TrackId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_toolbox(window, cx);
        self.dialogs.update(cx, |dialogs, cx| {
            dialogs.open_comments(title, artist, track_id, window, cx)
        });
    }
    fn confirm_delete_file(
        &mut self,
        media_id: Option<String>,
        path: Option<String>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialogs.update(cx, |dialogs, cx| {
            dialogs.confirm_delete_file(media_id, path, title, window, cx)
        });
    }
    pub fn new(
        client: Arc<Client>,
        settings: Entity<crate::settings::SettingsView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let offset = cx.new(|cx| offset::OffsetControl::new(window, cx));
        let copy_lyrics = cx.new(copy_lyrics::CopyLyrics::new);
        let focus = cx.focus_handle();
        let dialogs = cx.new(|cx| dialogs::PlayerDialogs::new(client.clone(), focus.clone(), cx));
        let toolbox = toolbox::Toolbox::new(client.clone(), window, cx);
        let offset_subscription = cx.observe(&offset, |_, _, cx| cx.notify());
        let seek = cx.new(|cx| seek::SeekState::new(client.clone(), cx));
        let bar_slider = cx.new(|cx| {
            crate::value_slider::ValueSlider::new(
                client.clone(),
                crate::value_slider::SliderKind::Seek { tooltip: true },
                Some(seek.clone()),
                cx,
            )
        });
        let full_slider = cx.new(|cx| {
            crate::value_slider::ValueSlider::new(
                client.clone(),
                crate::value_slider::SliderKind::Seek { tooltip: false },
                Some(seek.clone()),
                cx,
            )
        });
        let time_bar = cx.new(|cx| {
            timed_text::TimedText::new(client.clone(), timed_text::Kind::BarTime, window, cx)
        });
        let time_full = cx.new(|cx| {
            timed_text::TimedText::new(client.clone(), timed_text::Kind::FullTime, window, cx)
        });
        let mut ab_open: Vec<_> = [&time_bar, &time_full]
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
        ab_open.extend([&time_bar, &time_full].into_iter().map(|time| {
            cx.subscribe_in(
                time,
                window,
                |this, _, _: &timed_text::OpenSpeed, window, cx| {
                    this.toolbox.open(toolbox::Tool::Speed, window, cx);
                },
            )
        }));
        let subtitle = cx.new(|cx| {
            timed_text::TimedText::new(client.clone(), timed_text::Kind::Subtitle, window, cx)
        });
        let lyric_view = cx.new(|cx| lyrics::LyricView::new(client.clone(), window, cx));
        let volume = cx.new(|cx| volume::VolumeControl::new(client.clone(), cx));
        let queue_view = cx.new(|cx| crate::queue::QueueView::new(client.clone(), cx));
        let queue_close = cx.subscribe_in(
            &queue_view,
            window,
            |this, _, _: &crate::queue::Closed, window, cx| {
                this.set_queue(false, window, cx);
            },
        );
        let images = cx.new(images::Pipeline::new);
        let image_updates = cx.observe(&images, |this, _, cx| {
            this.sync_controls(cx);
            this.sync_fluid_background(cx);
            if this.visible {
                cx.notify();
            }
        });
        let visibility = crate::visibility::observe(window, cx, |this, visible, cx| {
            this.visible = visible;
            if !visible {
                this.clear_shared_cover_motion();
                this.bar_cover.invalidate();
                this.full_cover.invalidate();
                this.layout_motion = None;
                this.layout_presentation = None;
                this.full_visible = false;
                this.shell_covered = this.full;
                this.snap_presence = true;
                this.layout_picker.reset();
                this.full_visuals.update(cx, |view, cx| view.clear(cx));
                this.full_hovered = false;
            } else if this.full {
                this.full_visible = true;
            }
            this.sync_background(cx);
            this.reset_immersive(cx);
            this.sync_controls(cx);
            if visible {
                cx.notify();
            }
        });
        let updates = client.updates.subscribe(
            crate::updates::PLAYBACK
                | crate::updates::CATALOG
                | crate::updates::ARTWORK
                | crate::updates::LYRICS,
        );
        let updates_task = crate::updates::observe(updates, cx, Self::read_updates);
        let bar_transport =
            cx.new(|cx| transport::Transport::new(client.clone(), TransportLayout::Bar, cx));
        let full_transport =
            cx.new(|cx| transport::Transport::new(client.clone(), TransportLayout::Full, cx));
        let player = cx.entity().downgrade();
        let heading = cx.new(|cx| heading::Heading::new(client.clone(), player, cx));
        let immersive = cx.new(|_| immersive::Mode::default());
        let player_layout = cx.global::<crate::preferences::Preferences>().player_layout;
        let immersive_subscription = cx.observe(&immersive, |this, _, cx| {
            this.sync_spectrum(cx);
            cx.notify();
        });
        let mut view = Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |_, _, cx| cx.notify()),
            client: client.clone(),
            snapshot: client.state.snapshot(),
            full: false,
            queue: false,
            queue_view,
            _queue_close: queue_close,
            volume,
            bar_slider,
            time_bar,
            time_full,
            _ab_open: ab_open,
            subtitle,
            lyric_view,
            #[cfg(windows)]
            motion_cover: cx.new(motion_cover::MotionCover::new),
            full_visuals: cx.new(|_| full::FullVisuals::default()),
            full_metadata: Default::default(),
            spectrum: cx.new(|cx| spectrum::Spectrum::new(&client, window, cx)),
            fluid_background: cx.new(fluid::Fluid::new),
            compact: compact_layout(window.viewport_size().width.into()),
            _bounds: cx.observe_window_bounds(window, |this, window, cx| {
                this.viewport_size = window.viewport_size();
                this.viewport_scale = window.scale_factor();
                let compact = compact_layout(window.viewport_size().width.into());
                this.compact = compact;
                this.sync_controls(cx);
                cx.notify();
                this.sync_background(cx);
            }),
            _theme: cx.observe_global::<crate::theme::Colors>(|this, cx| this.sync_controls(cx)),
            bar_transport,
            full_transport,
            heading,
            full_slider,
            _seek: seek,
            images,
            _images: image_updates,
            ink: tokens::player::FALLBACK_INK,
            pure: false,
            immersive,
            _immersive: immersive_subscription,
            focus,
            _updates: updates_task,
            full_visible: false,
            shell_covered: false,
            snap_presence: false,
            bar_cover: crate::shared_cover::Anchor::default(),
            full_cover: crate::shared_cover::Anchor::default(),
            shared_cover_motion: None,
            shared_player_from: None,
            layout_motion: None,
            layout_presentation: None,
            player_layout,
            layout_picker: full::LayoutPicker::new(cx),
            viewport_size: window.viewport_size(),
            viewport_scale: window.scale_factor(),
            visible: crate::visibility::is_visible(window, cx),
            _visibility: visibility,
            full_hovered: false,
            offset,
            copy_lyrics,
            dialogs,
            _fm_dialog: cx.observe(&toolbox.fm, |_, _, cx| cx.notify()),
            toolbox,
            settings,
            _offset: offset_subscription,
            _preferences: crate::preferences::observe(
                crate::preferences::Scope::Player,
                cx,
                |this, cx| {
                    let preferences = cx.global::<crate::preferences::Preferences>().clone();
                    if this.player_layout != preferences.player_layout {
                        this.transition_player_layout(preferences.player_layout, &preferences, cx);
                    } else if !preferences.seamless_transition
                        || preferences.reduce_motion
                        || cx.reduce_motion()
                    {
                        this.clear_shared_cover_motion();
                        this.layout_motion = None;
                    }
                    this.sync_background(cx);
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
        let next = self.client.state.snapshot();
        let playback_changed = !Arc::ptr_eq(&next.playback, &self.snapshot.playback);
        let track_changed = self.snapshot.playback.track_id != next.playback.track_id
            || self.snapshot.playback.media_id != next.playback.media_id
            || self.snapshot.playback.file_path != next.playback.file_path;
        if track_changed {
            self.clear_shared_cover_motion();
            self.bar_cover.invalidate();
            self.full_cover.invalidate();
            self.full_visuals.update(cx, |view, cx| view.clear(cx));
            self.layout_motion = None;
        }
        let library_changed = !Arc::ptr_eq(&next.catalog.library, &self.snapshot.catalog.library);
        let mut changed = (playback_changed
            && !same_presentation(&self.snapshot.playback, &next.playback))
            || self.snapshot.lyrics.revision != next.lyrics.revision
            || (library_changed
                && full::local_track(&next).map(|track| track.updated_at_epoch_secs)
                    != full::local_track(&self.snapshot).map(|track| track.updated_at_epoch_secs));
        self.snapshot = next;
        if track_changed || (playback_changed && self.full) {
            self.sync_full_metadata(cx);
        }
        let art = &self.snapshot.artwork;
        if art.revision != self.images.read(cx).revision() {
            let keep_background = self.full || self.snapshot.playback.file_path.is_some();
            self.images.update(cx, |images, cx| {
                images.replace_artwork(art, keep_background, cx);
            });
            changed = true;
        }
        if changed {
            #[cfg(windows)]
            self.sync_motion_cover(cx);
        }
        if playback_changed {
            self.sync_spectrum(cx);
            self.sync_fluid_background(cx);
        }
        if changed && self.visible {
            cx.notify();
        }
    }
    fn reset_immersive(&mut self, cx: &mut Context<Self>) {
        let enabled = self.full
            && self.visible
            && cx
                .global::<crate::preferences::Preferences>()
                .auto_immersive;
        self.immersive
            .update(cx, |mode, cx| mode.set_enabled(enabled, cx));
    }
    pub(crate) fn show_player(&mut self, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.snapshot.playback.file_path.is_some() {
            self.mode(full, window, cx);
            self.focus.focus(window, cx);
        }
    }
    pub(crate) fn toggle_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_queue(!self.queue, window, cx);
    }
    fn mode(&mut self, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.full == full {
            return;
        }
        self.transition_to_full_player(full, cx);
        self.full = full;
        if self.visible {
            self.snap_presence = false;
        }
        self.sync_full_metadata(cx);
        self.shell_covered = false;
        if full {
            self.full_visible = self.visible;
            self.viewport_size = window.viewport_size();
        }
        if !full {
            self.layout_presentation = None;
            self.layout_motion = None;
            self.layout_picker.dismiss(window, cx);
            self.full_hovered = false;
            self.lyric_view.update(cx, |view, _| view.deactivate());
            self.full_visuals.update(cx, |view, cx| view.clear(cx));
        }
        self.sync_background(cx);
        self.reset_immersive(cx);
        self.sync_controls(cx);
        cx.notify();
    }
    pub fn covers_shell(&self) -> bool {
        self.shell_covered
    }
    fn has_track(&self) -> bool {
        self.snapshot.playback.file_path.is_some()
    }
    pub(crate) fn shell_slot_height(&self) -> Pixels {
        if self.has_track() { px(80.) } else { px(0.) }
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
    #[cfg(windows)]
    fn sync_motion_cover(&self, cx: &mut Context<Self>) {
        use sumi_application::application::assets::motion::{MotionCoverSource, MotionTrack};
        let p = cx.global::<crate::preferences::Preferences>();
        let playback = &self.snapshot.playback;
        let eligible = self.visible
            && self.full
            && !p.reduce_motion
            && motion_cover::available()
            && playback.file_path.is_some()
            && matches!(p.player_layout, PlayerLayout::Classic | PlayerLayout::Apple)
            && p.motion_cover_source != MotionCoverSource::Off;
        let selection = eligible.then(|| {
            (
                p.motion_cover_source,
                MotionTrack {
                    id: playback.track_id,
                    title: playback.title.clone(),
                    artist: playback.artist.clone(),
                    album: playback.album.clone(),
                    duration_secs: playback.duration.round() as u32,
                },
            )
        });
        self.motion_cover.update(cx, |motion, cx| {
            motion.configure(selection, playback.playing, &self.client.services, cx)
        });
    }
    fn sync_background(&mut self, cx: &mut Context<Self>) {
        self.sync_fluid_background(cx);
        #[cfg(windows)]
        self.sync_motion_cover(cx);
        let (fullscreen_cover, uses_background) = {
            let preferences = cx.global::<crate::preferences::Preferences>();
            let fullscreen_cover = preferences.player_layout == PlayerLayout::FullCover
                || self
                    .layout_motion
                    .as_ref()
                    .is_some_and(full::LayoutMotion::needs_full_cover);
            (
                fullscreen_cover,
                preferences.player_background == crate::preferences::PlayerBackground::Blur
                    || fullscreen_cover,
            )
        };
        let full_visible = self.full_visible && self.visible;
        let viewport_size = self.viewport_size;
        self.images.update(cx, |images, cx| {
            images.set_full_player_visible(
                full_visible,
                fullscreen_cover,
                viewport_size.width.into(),
                viewport_size.height.into(),
                self.viewport_scale,
                cx,
            );
            if full_visible && uses_background {
                images.request_background(
                    viewport_size.width.into(),
                    viewport_size.height.into(),
                    fullscreen_cover,
                    self.viewport_scale,
                    cx,
                );
            } else if uses_background {
                images.suspend_background(cx);
            } else {
                images.clear_background(cx);
            }
        });
    }

    pub(crate) fn clear_background_cache(&mut self, cx: &mut Context<Self>) {
        self.images
            .update(cx, |images, cx| images.clear_background(cx));
        self.sync_background(cx);
        self.fluid_background.update(cx, |background, cx| {
            background.invalidate_rendered_image(&self.spectrum, cx)
        });
        cx.notify();
    }

    fn sync_fluid_background(&self, cx: &mut Context<Self>) {
        let prefs = cx.global::<crate::preferences::Preferences>();
        let options = prefs.fluid_background;
        let scene = (self.full_visible
            && self.visible
            && prefs.player_background == crate::preferences::PlayerBackground::Fluid)
            .then(|| fluid::Scene {
                viewport: self.viewport_size,
                artwork: self.images.read(cx).pixels().cloned(),
                options,
            });
        let running = scene.is_some()
            && self.full
            && !cx.reduce_motion()
            && (self.snapshot.playback.playing || !options.freeze_on_pause);
        self.fluid_background.update(cx, |background, cx| {
            background.configure(scene, running, &self.spectrum, cx)
        });
    }
    fn artwork(&self, edge: f32, radius: f32, cx: &App) -> Div {
        match self.images.read(cx).pixels() {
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
    /// Update cached children before drawing; notify during paint cannot invalidate
    /// the current cache or guarantee another frame.
    fn sync_controls(&mut self, cx: &mut Context<Self>) {
        let follow = cx
            .global::<crate::preferences::Preferences>()
            .follow_cover_color;
        self.ink =
            crate::palette::foreground(follow.then_some(self.images.read(cx).color()).flatten());
        self.sync_spectrum(cx);
        let colors = crate::theme::colors(cx);
        let compact = self.compact;
        self.bar_transport.update(cx, |view, cx| {
            view.configure(
                if compact {
                    TransportLayout::Compact
                } else {
                    TransportLayout::Bar
                },
                colors.accent,
                cx,
            )
        });
        let apple =
            cx.global::<crate::preferences::Preferences>().player_layout == PlayerLayout::Apple;
        self.full_transport.update(cx, |view, cx| {
            view.configure(
                if apple {
                    TransportLayout::Apple(full::AppleColumn::new(
                        self.viewport_size.width.into(),
                        self.viewport_size.height.into(),
                    ))
                } else {
                    TransportLayout::Full
                },
                self.ink,
                cx,
            )
        });
        self.heading.update(cx, |view, cx| {
            view.configure(
                self.visible && !self.full,
                compact,
                colors.accent,
                colors.muted,
                cx,
            )
        });
        self.bar_slider
            .update(cx, |slider, cx| slider.set_active(!self.full, cx));
        self.full_slider
            .update(cx, |slider, cx| slider.set_active(self.full, cx));
        self.volume.update(cx, |control, cx| {
            control.configure(
                if self.full { self.ink } else { colors.accent },
                if !self.full {
                    volume::Presentation::Bar
                } else if apple {
                    volume::Presentation::Inline
                } else {
                    volume::Presentation::Full
                },
                self.visible,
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
    pub(super) fn sync_spectrum(&mut self, cx: &mut Context<Self>) {
        self.spectrum.update(cx, |view, cx| {
            view.configure(
                self.full,
                self.snapshot.playback.playing,
                self.immersive.read(cx).active(),
                self.ink,
                cx,
            );
        });
    }
    fn transport(&self, layout: TransportLayout, _: &App) -> AnyElement {
        let (view, width, height) = match layout {
            TransportLayout::Bar => (&self.bar_transport, 244., 44.),
            TransportLayout::Compact => (&self.bar_transport, 176., 40.),
            TransportLayout::Full => (&self.full_transport, 232., 40.),
            TransportLayout::Apple(column) => {
                (&self.full_transport, column.width, column.button_size())
            }
        };
        let style = StyleRefinement::default()
            .w(px(width))
            .h(px(height))
            .flex_shrink_0();
        if matches!(layout, TransportLayout::Full | TransportLayout::Apple(_)) {
            view.clone().independently_cached(style).into_any_element()
        } else {
            view.clone().cached(style).into_any_element()
        }
    }
    fn utility(&self, full: bool, cx: &mut Context<Self>) -> Div {
        let ink = if full {
            self.ink
        } else {
            crate::theme::colors(cx).muted
        };
        let prefix = if full { "full" } else { "bar" };
        let button = |id, label, icon, selected: bool| {
            circle((ElementId::from(prefix), id), label, icon, 40., ink)
                .glyph(20.)
                .content_opacity(if full && !selected { 0.5 } else { 1. })
                .fill(if selected { 0.08 } else { 0. })
                .hover_fill(if full && selected { 0.14 } else { 0.1 })
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .when(self.snapshot.playback.fm.is_some(), |el| {
                el.child(
                    button(
                        "fm-options",
                        "assets.fm_mode_scene",
                        Icon::Radio,
                        full && self.toolbox.fm.read(cx).is_open(),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        let options = this.snapshot.playback.fm.clone().unwrap_or_default();
                        this.toolbox.open(toolbox::Tool::Fm(options), window, cx);
                    })),
                )
            })
            .child(self.volume.clone())
            .child(
                button(
                    "desktop-lyrics",
                    "assets.desktop_lyric",
                    Icon::Captions,
                    cx.global::<crate::preferences::Preferences>()
                        .desktop_lyric
                        .enabled,
                )
                .on_click(|_, _, cx| crate::external_lyrics::toggle_desktop(cx)),
            )
            .child(self.queue_button(
                button("queue", "account.play_queue", Icon::ListMusic, self.queue),
                cx,
            ))
            .child(
                button(
                    "more-controls",
                    "assets.more_controls",
                    Icon::MoreVertical,
                    false,
                )
                .dropdown_menu({
                    let owner = cx.entity().downgrade();
                    move |menu, _, _| {
                        Self::utility_menu(menu.when(full, |menu| menu.cover(ink)), &owner)
                    }
                })
                .anchor(Anchor::BottomRight),
            )
    }
    fn queue_button(
        &self,
        button: crate::controls::ActionButton,
        cx: &mut Context<Self>,
    ) -> crate::controls::ActionButton {
        button.on_click(cx.listener(|this, _, window, cx| this.set_queue(!this.queue, window, cx)))
    }

    fn utility_menu(mut menu: crate::menu::Menu, owner: &WeakEntity<Self>) -> crate::menu::Menu {
        for (label, icon, tool) in [
            (
                crate::tr!("assets.output_information"),
                Icon::AudioWaveform,
                toolbox::Tool::Output,
            ),
            (
                crate::tr!("assets.equalizer"),
                Icon::SlidersHorizontal,
                toolbox::Tool::Equalizer,
            ),
            (
                crate::tr!("speed.title"),
                Icon::SlidersHorizontal,
                toolbox::Tool::Speed,
            ),
            (
                crate::tr!("player.a_b_loop"),
                Icon::Repeat2,
                toolbox::Tool::AbLoop,
            ),
            (
                crate::tr!("player.sleep_timer"),
                Icon::Clock,
                toolbox::Tool::SleepTimer,
            ),
        ] {
            let owner = owner.clone();
            menu = menu.item(
                MenuItem::new(label)
                    .icon(icon)
                    .on_click(move |_, window, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.toolbox.open(tool.clone(), window, cx);
                        });
                    }),
            );
        }
        menu
    }
}

impl Render for PlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::PLAYER);
        if !crate::visibility::is_visible(window, cx) {
            self.snap_presence = true;
            return div().id("player");
        }
        if self
            .layout_motion
            .as_ref()
            .is_some_and(full::LayoutMotion::finished)
        {
            self.layout_motion = None;
            self.sync_background(cx);
        }
        let size = window.viewport_size();
        let snap = std::mem::take(&mut self.snap_presence);
        let (presence, shared) = self.full_player_presence(snap, window, cx);
        crate::render_probe::record_full_player_motion(presence, shared);
        let full_visible = presence.should_render();
        let has_track = self.has_track();
        // UnoCSS utility curves, verified against the installed reference.
        let bar_presence = Presence::new("player-bar-presence", has_track)
            .transition(bar_presence_transition(snap, has_track))
            .sample(window, cx);
        // Keep the shell's 80px layout slot while the opaque full player covers
        // the bar. During entry/exit the exposed controls must still be painted.
        // Shell reservation follows track availability, like the reference's
        // bottom margin. The bar itself stays mounted until its slide finishes.
        let mut view = div()
            .h(self.shell_slot_height())
            .w_full()
            .relative()
            .flex_shrink_0();
        if bar_presence.should_render() && !(self.full && presence.progress == 1.) {
            view = view.child(
                self.bar(size.width.into(), window, cx)
                    .absolute()
                    .left_0()
                    .bottom(px(80. * (bar_presence.progress - 1.))),
            );
        }
        if full_visible {
            let full = self.full_player(size.width.into(), size.height.into(), window, cx);
            view = view.child(
                div()
                    .id("full-player-overlay")
                    .absolute()
                    .left_0()
                    .bottom(px(if shared {
                        0.
                    } else {
                        f32::from(size.height) * (presence.progress - 1.)
                    }))
                    .opacity(if shared { presence.progress } else { 1. })
                    .w(size.width)
                    .h(size.height)
                    .occlude()
                    .child(full),
            );
        }
        view.when_some(self.shared_cover_motion.clone(), |view, motion| {
            view.child(
                div()
                    .absolute()
                    .left_0()
                    .bottom_0()
                    .w(size.width)
                    .h(size.height)
                    .child(crate::shared_cover::overlay(motion)),
            )
        })
        .id("player")
        .track_focus(&self.focus)
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if this.full && event.keystroke.key == "escape" {
                this.mode(false, window, cx);
                cx.stop_propagation();
            }
        }))
        .child(
            self.queue_view
                .clone()
                .independently_cached(StyleRefinement::default().absolute().size_full()),
        )
        .child(self.copy_lyrics.clone())
        .children(self.toolbox.elements())
        .child(self.dialogs.clone())
    }
}

// Clock corrections and seek identity belong to the timed leaves; stable chrome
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
        && a.track_display == b.track_display
        && a.stream_quality == b.stream_quality
        && a.volume == b.volume
        && a.repeat == b.repeat
        && a.shuffle == b.shuffle
        && a.heartbeat == b.heartbeat
        && a.fm == b.fm
        && a.has_cover_art == b.has_cover_art
        && a.ab_loop.enabled == b.ab_loop.enabled
}

#[cfg(test)]
mod clock_tests {
    use super::same_presentation;
    use crate::selection::TrackRef;
    use crate::service_adapter::state::Playback;
    #[test]
    fn position_corrections_do_not_rebuild_stable_player_fields() {
        let first = Playback::default();
        let mut next = first.clone();
        next.position = 12.;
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

        playback.track_id = Some(sumi_application::TrackId::Ncm(42));
        assert!(matches!(
            super::full::playlist_target(&playback),
            Some(TrackRef::Online(sumi_application::TrackId::Ncm(42)))
        ));

        playback.track_id = Some(sumi_application::TrackId::Qq([b'a'; 14]));
        assert!(super::full::playlist_target(&playback).is_none());
        playback.track_id = Some(sumi_application::TrackId::Kugou([0; 16]));
        assert!(super::full::playlist_target(&playback).is_none());

        playback.track_id = None;
        playback.file_path = Some("https://example.invalid/audio".into());
        assert!(super::full::playlist_target(&playback).is_none());
    }

    #[gpui_kit::test]
    fn restoring_visibility_snaps_player_presence_without_replaying_entry_motion(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{
            Context, IntoElement, Render, Window,
            base::motion::{MotionStatus, Presence, PresencePhase, PresenceSample},
            div,
        };
        use std::time::Duration;

        struct Harness {
            visible: bool,
            full: bool,
            has_track: bool,
            snap_presence: bool,
            last_full: Option<PresenceSample>,
            last_bar: Option<PresenceSample>,
        }

        impl Render for Harness {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                if !self.visible {
                    return div();
                }
                let snap = std::mem::take(&mut self.snap_presence);
                let full = Presence::new("full-player-presence", self.full)
                    .transition(super::full_player_presence_transition(snap, false))
                    .sample(window, cx);
                let bar = Presence::new("player-bar-presence", self.has_track)
                    .transition(super::bar_presence_transition(snap, self.has_track))
                    .sample(window, cx);
                self.last_full = Some(full);
                self.last_bar = Some(bar);
                div()
            }
        }

        let (view, cx) = cx.add_window_view(|_, _| Harness {
            visible: true,
            full: true,
            has_track: true,
            snap_presence: false,
            last_full: None,
            last_bar: None,
        });
        let draw_frame = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
        };

        // Draw the initial frame, then advance past the transition so both presences settle at 1.0.
        draw_frame(cx);
        cx.executor().advance_clock(Duration::from_millis(600));
        draw_frame(cx);
        let settled = view.read_with(cx, |view, _| {
            (view.last_full.unwrap(), view.last_bar.unwrap())
        });
        assert_eq!(settled.0.phase, PresencePhase::Present);
        assert_eq!(settled.0.progress, 1.0);
        assert_eq!(settled.0.status, MotionStatus::Finished);
        assert_eq!(settled.1.phase, PresencePhase::Present);
        assert_eq!(settled.1.progress, 1.0);

        // Hide and draw an empty frame so GPUI drops keyed element states.
        view.update(cx, |view, _| {
            view.visible = false;
            view.snap_presence = true;
        });
        draw_frame(cx);

        // Restore visibility: the first rendered frame must settle immediately at 1.0.
        view.update(cx, |view, _| {
            view.visible = true;
        });
        draw_frame(cx);
        let restored = view.read_with(cx, |view, _| {
            (
                view.last_full.unwrap(),
                view.last_bar.unwrap(),
                view.snap_presence,
            )
        });
        assert_eq!(restored.0.phase, PresencePhase::Present);
        assert_eq!(restored.0.progress, 1.0);
        assert_eq!(restored.0.status, MotionStatus::Finished);
        assert_eq!(restored.1.phase, PresencePhase::Present);
        assert_eq!(restored.1.progress, 1.0);
        assert_eq!(restored.1.status, MotionStatus::Finished);
        assert!(!restored.2);

        // Subsequent user-triggered mode changes still animate normally.
        view.update(cx, |view, _| {
            view.full = false;
        });
        draw_frame(cx);
        let exiting = view.read_with(cx, |view, _| view.last_full.unwrap());
        assert_eq!(exiting.phase, PresencePhase::Exiting);
        assert_eq!(exiting.status, MotionStatus::Running);
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;
