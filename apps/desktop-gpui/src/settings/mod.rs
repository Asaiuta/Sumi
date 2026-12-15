//! The settings dialog owns editing/focus; preferences own persisted presentation.
use crate::{
    assets::{Icon, icon},
    controls::tint,
    preferences::{self, Preferences},
    theme::*,
};
use gpui_kit::{
    base::{
        actions::Cancel,
        motion::{Easing, Presence},
        slider::{SliderEvent, SliderState},
    },
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};
use std::{cell::Cell, time::Instant};
mod about;
mod ai;
mod appearance;
mod audio;
mod cache;
mod color;
mod descriptors;
mod download;
use descriptors::{Setting, SettingVisibility, Status, VisibilityState, describe_settings};
mod external_lyrics;
mod font_field;
mod fonts;
mod general;
mod hotkeys;
mod lastfm;
mod local_lyrics;
mod lyric_exclusion;
mod lyric_resolution;
mod lyrics;
mod media_servers;
mod media_sources;
mod navigation;
mod network;
mod online;
mod unavailable;
mod vcp;
pub(crate) use online::playback_quality_menu;
mod playback;
mod search;
mod services;
mod slider;

struct SettingRow {
    setting: Setting,
    content: RowContent,
    dimmed: bool,
    control_width: f32,
}

enum RowContent {
    Standard {
        detail: AnyElement,
        control: AnyElement,
    },
    Block(Box<Div>),
}

impl SettingRow {
    fn standard(setting: Setting, detail: impl IntoElement, control: impl IntoElement) -> Self {
        Self {
            setting,
            content: RowContent::Standard {
                detail: detail.into_any_element(),
                control: control.into_any_element(),
            },
            dimmed: false,
            control_width: 200.,
        }
    }

    fn block(setting: Setting, content: Div) -> Self {
        Self {
            setting,
            content: RowContent::Block(Box::new(content)),
            dimmed: false,
            control_width: 200.,
        }
    }
    fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }

    fn control_width(mut self, width: f32) -> Self {
        self.control_width = width;
        self
    }
}

struct Section {
    title: &'static str,
    status: Status,
    rows: Vec<SettingRow>,
}

impl Section {
    fn with_status(mut self, status: Status) -> Self {
        self.status = status;
        self
    }

    fn heading_status(&self) -> Status {
        if self.status != Status::Available {
            return self.status;
        }
        self.rows
            .first()
            .map(|row| row.setting.status)
            .filter(|status| {
                status.is_read_only() && self.rows.iter().all(|row| row.setting.status == *status)
            })
            .unwrap_or(Status::Available)
    }
}

fn setting_card(scale: f32, cx: &App) -> Div {
    let colors = crate::theme::colors(cx);
    div()
        .rounded(px(12. * scale))
        .border_1()
        .border_color(tint(colors.border, 0.15))
        .bg(rgb(colors.panel))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Category {
    General,
    Appearance,
    Player,
    Lyrics,
    ExternalLyrics,
    Hotkeys,
    Services,
    AiIntegration,
    MediaSources,
    Downloads,
    LocalCache,
    About,
}

impl Category {
    const ALL: [Self; 12] = [
        Self::General,
        Self::Appearance,
        Self::Player,
        Self::Lyrics,
        Self::ExternalLyrics,
        Self::Hotkeys,
        Self::Services,
        Self::AiIntegration,
        Self::MediaSources,
        Self::Downloads,
        Self::LocalCache,
        Self::About,
    ];

    fn is_available(self) -> bool {
        cfg!(windows) || self != Self::AiIntegration
    }

    pub(crate) fn index(self) -> usize {
        Self::ALL
            .into_iter()
            .filter(|category| category.is_available())
            .position(|category| category == self)
            .expect("settings category is available")
    }

    fn icon(self) -> Icon {
        match self {
            Self::General => Icon::SettingsGeneral,
            Self::Appearance => Icon::SettingsAppearance,
            Self::Player => Icon::SettingsPlayer,
            Self::Lyrics => Icon::SettingsLyric,
            Self::ExternalLyrics => Icon::SettingsExternalLyric,
            Self::Hotkeys => Icon::SettingsHotkeys,
            Self::Services => Icon::SettingsServices,
            Self::AiIntegration => Icon::SettingsAiIntegration,
            Self::MediaSources => Icon::SettingsMediaSource,
            Self::Downloads => Icon::Download,
            Self::LocalCache => Icon::SettingsLocalCache,
            Self::About => Icon::SettingsAbout,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::General => crate::tr!("settings.general_978"),
            Self::Appearance => crate::tr!("settings.appearance"),
            Self::Player => crate::tr!("settings.player"),
            Self::Lyrics => crate::tr!("assets.lyrics"),
            Self::ExternalLyrics => crate::tr!("settings.external_lyrics"),
            Self::Hotkeys => crate::tr!("settings.hotkey_settings"),
            Self::Services => crate::tr!("settings.services"),
            Self::AiIntegration => crate::tr!("settings.ai_integration"),
            Self::MediaSources => crate::tr!("settings.media_sources"),
            Self::Downloads => crate::tr!("settings.downloads"),
            Self::LocalCache => crate::tr!("settings.local_cache"),
            Self::About => crate::tr!("settings.about"),
        }
    }
}

fn categories() -> impl Iterator<Item = (Category, &'static str)> {
    Category::ALL
        .into_iter()
        .filter(|category| category.is_available())
        .map(|category| (category, category.label()))
}

pub struct SettingsView {
    ai: Entity<ai::Ai>,
    scale: f32,
    entered: Instant,
    motion_index: Cell<usize>,
    open: bool,
    search_scroll: ScrollHandle,
    locate: Option<search::Locate>,
    focus: FocusHandle,
    restore_focus: crate::modal::FocusRestore,
    input: Entity<InputState>,
    custom_color: Entity<color::ColorField>,
    wallpaper: Entity<crate::wallpaper::Wallpaper>,
    fonts: Entity<fonts::FontDialog>,
    lyric_repository: Entity<local_lyrics::RepositoryDialog>,
    lyric_rules: Entity<lyric_exclusion::Editor>,
    lyric_resolution: Entity<lyric_resolution::Dialog>,
    hotkeys: Entity<hotkeys::Hotkeys>,
    data_settings: Entity<general::DataSettings>,
    sources: Entity<crate::media_sources::Sources>,
    source_editor: Entity<crate::media_sources::editor::SourceEditor>,
    sidebar_scroll: ScrollHandle,
    content_scroll: ScrollHandle,
    ratio: slider::PreferenceSlider,
    wallpaper_blur: slider::PreferenceSlider,
    wallpaper_dim: slider::PreferenceSlider,
    wallpaper_scale: slider::PreferenceSlider,
    fluid_sliders: appearance::FluidSliders,
    cache_size: Entity<SliderState>,
    usage: Entity<cache::Usage>,
    covers: std::sync::Arc<crate::cover_cache::CoverCache>,
    player: Option<WeakEntity<crate::player::PlayerView>>,
    spectrum_width: slider::PreferenceSlider,
    cache_dragging: bool,
    category: Category,
    search_index: search::SearchIndex,
    lyric_ranges: lyrics::Ranges,
    external_fields: external_lyrics::Fields,
    audio: Entity<audio::AudioSettings>,
    devices: Entity<audio::DeviceList>,
    online: Entity<online::OnlineSettings>,
    network: Entity<network::Network>,
    lastfm: Entity<lastfm::LastFm>,
    media_servers: Entity<media_servers::MediaServers>,
    download: Entity<download::Download>,
    download_picker: Option<Task<()>>,
    pub(crate) update_dialog: Entity<crate::software_update::UpdateDialog>,
    exclusive_confirm: bool,
    audio_confirm_focus: FocusHandle,
    audio_restore_focus: crate::modal::FocusRestore,
    _subscriptions: Vec<Subscription>,
    _errors: Task<()>,
    _preferences: Subscription,
}
impl SettingsView {
    fn unit(&self, value: f32) -> Pixels {
        px(value * self.scale)
    }
    fn animate(&self, item: Div, cx: &App) -> Div {
        let index = if self.locate.is_some() {
            0
        } else {
            self.motion_index.get()
        };
        self.motion_index.set(index + 1);
        let elapsed = self.entered.elapsed().as_secs_f32();
        let reduced = cx.reduce_motion();
        let progress = if reduced {
            Easing::Ease.sample((elapsed / 0.15).clamp(0., 1.))
        } else {
            Easing::CubicBezier {
                x1: 0.25,
                y1: 0.46,
                x2: 0.45,
                y2: 0.94,
            }
            .sample(((elapsed - index.min(15) as f32 * 0.03) / 0.25).clamp(0., 1.))
        };
        div()
            .w_full()
            .opacity(progress)
            .relative()
            .top(self.unit(if reduced { 0. } else { 8. * (1. - progress) }))
            .child(item)
    }
    pub fn new(
        client: std::sync::Arc<crate::service_adapter::Client>,
        sources: Entity<crate::media_sources::Sources>,
        update_dialog: Entity<crate::software_update::UpdateDialog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let audio = cx.new(|_| audio::AudioSettings::new(client.clone()));
        let devices = cx.new(|_| audio::DeviceList::new(client.clone()));
        let ai = cx.new(|cx| ai::Ai::new(client.mcp.clone(), client.vcp.clone(), window, cx));
        let source_editor = cx
            .new(|cx| crate::media_sources::editor::SourceEditor::new(sources.clone(), window, cx));
        let usage = cx.new(|cx| cache::Usage::new(client.services.clone(), cx));
        let download = cx.new(|_| download::Download::new(client.clone()));
        let online = cx.new(|_| online::OnlineSettings::new(client.clone()));
        let network = cx.new(|cx| network::Network::new(client.services.clone(), window, cx));
        let lastfm = cx.new(|cx| lastfm::LastFm::new(client.services.clone(), cx));
        let media_servers =
            cx.new(|cx| media_servers::MediaServers::new(client.services.clone(), window, cx));
        let input =
            cx.new(|cx| crate::text_input::localized_state("settings.search_settings", window, cx));
        let custom_color = cx.new(|cx| color::ColorField::new(color::Target::Theme, window, cx));
        let wallpaper = cx.global::<crate::wallpaper::Handle>().0.clone();
        let fonts = cx.new(|cx| fonts::FontDialog::new(window, cx));
        let lyric_repository = cx.new(|cx| local_lyrics::RepositoryDialog::new(client.clone(), cx));
        let lyric_rules = cx.new(|cx| lyric_exclusion::Editor::new(window, cx));
        let lyric_resolution = cx.new(|cx| lyric_resolution::Dialog::new(window, cx));
        let hotkeys = cx.new(|cx| hotkeys::Hotkeys::new(window, cx));
        let data_settings = cx.new(|cx| general::DataSettings::new(client.services.clone(), cx));
        let ratio = slider::PreferenceSlider::field(
            cx,
            [0.3, 0.6, 0.05],
            |p| p.cover_ratio,
            |p, value| p.cover_ratio = value,
        );
        let wallpaper_blur = slider::PreferenceSlider::field(
            cx,
            [0., 80., 1.],
            |p| p.image_background.blur,
            |p, value| p.image_background.blur = value,
        );
        let wallpaper_dim = slider::PreferenceSlider::field(
            cx,
            [0.3, 0.9, 0.05],
            |p| p.image_background.dim,
            |p, value| p.image_background.dim = value,
        );
        let wallpaper_scale = slider::PreferenceSlider::field(
            cx,
            [1., 2., 0.05],
            |p| p.image_background.scale,
            |p, value| p.image_background.scale = value,
        );
        let fluid_sliders = appearance::FluidSliders::new(cx);
        let cache_size = cx.new(|_| {
            SliderState::new()
                .min(1.)
                .max(50.)
                .step(1.)
                .default_value(4.)
        });
        let spectrum_width = slider::PreferenceSlider::new(
            cx,
            [1., 12., 1.],
            |p| p.spectrum_bar_width,
            f32::from,
            |p, edit| {
                let value = match edit {
                    slider::PreferenceSliderEdit::Preview(value)
                    | slider::PreferenceSliderEdit::Commit(value) => value as u8,
                    slider::PreferenceSliderEdit::Cancel(value) => value,
                };
                p.spectrum_bar_width = value;
            },
        );
        let subscriptions = vec![
            cx.subscribe(&cache_size, |this, _, event, cx| {
                match event {
                    SliderEvent::Change(_) => this.cache_dragging = true,
                    SliderEvent::Cancel => this.cache_dragging = false,
                    SliderEvent::Release(value) => {
                        this.cache_dragging = false;
                        this.online.update(cx, |model, cx| {
                            model.change(
                                online::Change::CacheBudget(
                                    value.end() as u64 * 1024 * 1024 * 1024,
                                ),
                                cx,
                            )
                        });
                    }
                }
                cx.notify();
            }),
            cx.observe(&usage, |_, _, cx| cx.notify()),
            cx.observe(&lyric_rules, |_, _, cx| cx.notify()),
            cx.observe(&data_settings, |_, _, cx| cx.notify()),
            cx.observe(&sources, |_, _, cx| cx.notify()),
            cx.observe(&audio, |_, _, cx| cx.notify()),
            cx.observe(&devices, |_, _, cx| cx.notify()),
            cx.observe(&download, |_, _, cx| cx.notify()),
            cx.observe(&online, |_, _, cx| cx.notify()),
            cx.observe(&wallpaper, |this, _, cx| {
                if this.open && this.category == Category::Appearance {
                    cx.notify();
                }
            }),
            cx.observe(&ai, |_, _, cx| cx.notify()),
            cx.observe(&lastfm, |this, _, cx| {
                if this.open && this.category == Category::Services {
                    cx.notify();
                }
            }),
            cx.observe(&media_servers, |this, _, cx| {
                if this.open && this.category == Category::MediaSources {
                    cx.notify();
                }
            }),
            cx.observe(&update_dialog, |this, _, cx| {
                if this.open && this.category == Category::About {
                    cx.notify();
                }
            }),
            cx.observe(&lyric_repository, |_, _, cx| cx.notify()),
            cx.subscribe(&input, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search_scroll.set_offset(point(px(0.), px(0.)));
                }
                cx.notify();
            }),
        ];
        let errors = cx.global::<preferences::Store>().0.errors.clone();
        let errors = cx.spawn(async move |this, cx| {
            while let Ok(message) = errors.recv().await {
                if this
                    .update(cx, |_, cx| crate::feedback::show(message, true, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            scale: 1.,
            ai,
            entered: Instant::now(),
            motion_index: Cell::new(0),
            open: false,
            search_scroll: ScrollHandle::new(),
            locate: None,
            focus: cx.focus_handle(),
            restore_focus: crate::modal::FocusRestore::default(),
            input,
            custom_color,
            wallpaper,
            fonts,
            lyric_repository,
            lyric_rules,
            lyric_resolution,
            hotkeys,
            data_settings,
            sources,
            source_editor,
            sidebar_scroll: ScrollHandle::new(),
            content_scroll: ScrollHandle::new(),
            ratio,
            wallpaper_blur,
            wallpaper_dim,
            wallpaper_scale,
            fluid_sliders,
            cache_size,
            usage,
            covers: client.covers.clone(),
            player: None,
            spectrum_width,
            cache_dragging: false,
            category: Category::General,
            search_index: search::SearchIndex::default(),
            lyric_ranges: lyrics::Ranges::new(cx),
            external_fields: external_lyrics::Fields::new(window, cx),
            audio,
            devices,
            online,
            network,
            lastfm,
            media_servers,
            download,
            download_picker: None,
            update_dialog,
            exclusive_confirm: false,
            audio_confirm_focus: cx.focus_handle(),
            audio_restore_focus: crate::modal::FocusRestore::default(),
            _subscriptions: subscriptions,
            _errors: errors,
            // The dialog reads current preferences when opened. While closed,
            // notifying here would invalidate the Desktop and its visible siblings.
            _preferences: cx.observe_global::<Preferences>(|this, cx| {
                if this.open {
                    cx.notify();
                }
            }),
        }
    }
    pub(crate) fn attach_player(
        &mut self,
        player: WeakEntity<crate::player::PlayerView>,
        cx: &mut Context<Self>,
    ) {
        self.player = Some(player);
        cx.notify();
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai.update(cx, |model, cx| model.refresh(cx));
        self.sources.update(cx, |model, cx| model.refresh(cx));
        self.audio.update(cx, |model, cx| model.refresh(cx));
        self.devices.update(cx, |model, cx| model.refresh(cx));
        self.online.update(cx, |model, cx| model.refresh(cx));
        self.network
            .update(cx, |model, cx| model.refresh(window, cx));
        self.lastfm.update(cx, |model, cx| model.refresh(cx));
        self.media_servers.update(cx, |model, cx| model.refresh(cx));
        self.download.update(cx, |model, cx| model.refresh(cx));
        self.restore_focus.capture(window, cx);
        self.open = true;
        if self.category == Category::LocalCache {
            self.usage.update(cx, |usage, cx| usage.refresh(cx));
        }
        self.locate = None;
        self.entered = Instant::now();
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }
    pub fn open_category(
        &mut self,
        category: Category,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.category = category;
        self.sidebar_scroll.scroll_to_item(category.index());
        self.content_scroll.set_offset(point(px(0.), px(0.)));
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.open(window, cx);
    }

    fn select_category(&mut self, category: Category, cx: &mut Context<Self>) {
        if self.category != category && category == Category::LocalCache {
            self.usage.update(cx, |usage, cx| usage.refresh(cx));
        }
        self.category = category;
        self.entered = Instant::now();
        self.content_scroll.set_offset(point(px(0.), px(0.)));
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.custom_color.update(cx, |field, cx| field.dismiss(cx));
        self.external_fields.dismiss_color_pickers(cx);
        self.ai.update(cx, |model, cx| model.suspend(window, cx));
        self.lyric_rules
            .update(cx, |editor, cx| editor.close(window, cx));
        self.download.update(cx, |model, _| model.suspend());
        self.download_picker = None;
        self.open = false;
        self.usage.update(cx, |usage, cx| usage.dismiss(window, cx));
        self.hotkeys
            .update(cx, |editor, cx| editor.configure(self.scale, false, cx));
        self.restore_focus
            .restore_if_owned_by(&self.input.focus_handle(cx), window, cx);
        cx.notify();
    }
    fn row<F, C>(
        &self,
        setting: Setting,
        control: F,
        cx: &mut App,
        window: &mut Window,
    ) -> SettingRow
    where
        F: FnOnce(&mut Window, &mut App) -> C,
        C: IntoElement,
    {
        self.row_with_detail(setting, crate::typography::label, control, cx, window)
    }
    fn row_with_detail<D, Detail, F, Control>(
        &self,
        setting: Setting,
        detail: D,
        control: F,
        cx: &mut App,
        window: &mut Window,
    ) -> SettingRow
    where
        D: FnOnce(SharedString) -> Detail,
        Detail: IntoElement,
        F: FnOnce(&mut Window, &mut App) -> Control,
        Control: IntoElement,
    {
        let detail = detail(setting.description(self, cx));
        let control = control(window, cx);
        SettingRow::standard(setting, detail, control)
    }
    fn block<F>(&self, setting: Setting, content: F) -> SettingRow
    where
        F: FnOnce() -> Div,
    {
        SettingRow::block(setting, content())
    }
    fn render_row(&self, row: SettingRow, heading_status: Status, cx: &App) -> Div {
        let SettingRow {
            setting,
            content,
            dimmed,
            control_width,
        } = row;
        let (detail, control) = match content {
            RowContent::Standard { detail, control } => (detail, control),
            RowContent::Block(content) => return (*content).when(dimmed, |row| row.opacity(0.5)),
        };
        setting_card(self.scale, cx)
            .w_full()
            .flex()
            .items_center()
            .gap(self.unit(16.))
            .px(self.unit(16.))
            .py(self.unit(14.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(self.unit(2.))
                    .child(
                        div()
                            .text_size(self.unit(16.))
                            .line_height(self.unit(24.))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(self.unit(8.))
                            .child(crate::typography::label(crate::i18n::text(setting.key)))
                            .when(setting.status != heading_status, |row| {
                                row.children(setting.status.badge(self.scale, cx))
                            }),
                    )
                    .when(!setting.status.is_read_only(), |row| {
                        row.child(
                            div()
                                .text_size(self.unit(14.))
                                .line_height(self.unit(20.))
                                .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                                .child(detail),
                        )
                    }),
            )
            .child(
                div()
                    .when(!setting.status.is_read_only(), |el| {
                        el.w(self.unit(control_width))
                    })
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(control),
            )
            .when(dimmed, |row| row.opacity(0.5))
    }

    fn toggle(
        &self,
        id: &'static str,
        setting: Setting,
        read: fn(&Preferences) -> bool,
        edit: fn(&mut Preferences, bool),
        window: &mut Window,
        cx: &mut App,
    ) -> SettingRow {
        self.row(
            setting,
            |window, cx| {
                crate::controls::toggle_scaled(
                    id,
                    crate::i18n::text(setting.key),
                    read(cx.global::<Preferences>()),
                    self.scale,
                    window,
                    cx,
                )
                .on_change(move |value, _, _, cx| preferences::change(cx, |p| edit(p, value)))
            },
            cx,
            window,
        )
    }
    fn section(
        &self,
        title: &'static str,
        rows: impl IntoIterator<Item = SettingRow>,
        _cx: &App,
    ) -> Section {
        Section {
            title,
            status: Status::Available,
            rows: rows.into_iter().collect(),
        }
    }

    fn category_sections(
        &mut self,
        category: Category,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        match category {
            Category::General => self.general(window, cx),
            Category::Appearance => self.appearance(window, cx),
            Category::Player => self.playback(window, cx),
            Category::Lyrics => self.lyrics(window, cx),
            Category::ExternalLyrics => self.external_lyrics(window, cx),
            Category::Hotkeys => self.hotkeys(cx),
            Category::Services => self.services(window, cx),
            Category::AiIntegration => self.ai(window, cx),
            Category::MediaSources => self.media_source_settings(window, cx),
            Category::Downloads => self.download_settings(window, cx),
            Category::LocalCache => self.cache(window, cx),
            Category::About => self.about(window, cx),
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::SETTINGS);
        let p = crate::modal::Presentation::sample("settings-dialog", self.open, window, cx);
        self.hotkeys.update(cx, |editor, cx| {
            editor.configure(p.scale, self.open && self.category == Category::Hotkeys, cx)
        });
        if !p.visible {
            return div().absolute().into_any_element();
        }
        self.scale = p.scale;
        self.motion_index.set(0);
        let hotkey_confirmation = self
            .hotkeys
            .update(cx, |editor, cx| editor.confirmation(cx));
        let hotkeys_topmost = !self.hotkeys.read(cx).is_confirming();
        let nav = self.navigation(window, cx);
        let width = f32::from(window.viewport_size().width).min(1064.) - 40.;
        let height = f32::from(window.viewport_size().height) * 0.75;
        let locale = cx.global::<Preferences>().locale;
        let search_active = self.search_active(window, cx);
        if search_active {
            let descriptions = descriptors::all()
                .filter(|setting| setting.is_available(self, cx))
                .map(|setting| (setting, setting.description(self, cx)))
                .collect();
            self.search_index.refresh(descriptions, locale);
        }
        let sections = self.category_sections(self.category, window, cx);
        let search = self.search(&self.search_index.rows, search_active, height, window, cx);
        let content = self.content(sections, window, cx);
        let duration = if cx.reduce_motion() {
            0.15
        } else {
            0.25 + self.motion_index.get().saturating_sub(1).min(15) as f32 * 0.03
        };
        if self.open && self.entered.elapsed().as_secs_f32() < duration {
            window.request_animation_frame();
        }
        let sidebar = div()
            .w(p.unit(280.))
            .h_full()
            .flex_shrink_0()
            .p(p.unit(20.))
            .bg(rgb(crate::theme::colors(cx).panel))
            .rounded_tl(p.unit(11.))
            .rounded_bl(p.unit(11.))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(p.unit(4.))
                    .text_size(p.unit(24.))
                    .line_height(p.unit(32.))
                    .font_weight(FontWeight::BOLD)
                    .child(crate::typography::label(crate::tr!("assets.settings"))),
            )
            .child(
                div()
                    .px(p.unit(4.))
                    .mt(p.unit(4.))
                    .mb(p.unit(20.))
                    .text_color(tint(crate::theme::colors(cx).muted, 0.8))
                    .child(crate::typography::label(crate::tr!(
                        "settings.tailor_your_experience"
                    ))),
            )
            .child(
                div()
                    .mb(p.unit(16.))
                    .track_focus(&self.input.focus_handle(cx))
                    .on_action(|_: &gpui_kit::base::actions::Confirm, _, cx| cx.stop_propagation())
                    .child(crate::text_input::field(
                        "settings-search-input",
                        crate::text_input::TextInput::new(&self.input)
                            .clearable(true)
                            .prefix(
                                icon(Icon::Search, 14. * p.scale, crate::theme::colors(cx).muted)
                                    .opacity(0.5),
                            ),
                        false,
                        crate::text_input::FieldSurface {
                            scale: p.scale,
                            background: crate::theme::colors(cx).panel,
                        },
                        window,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mr(p.unit(-20.))
                    .relative()
                    .child(nav.when(search_active, |el| el.invisible()))
                    .when(!search_active, |el| {
                        el.child(crate::controls::scrollbar(
                            "settings-sidebar-scrollbar",
                            &self.sidebar_scroll,
                            crate::theme::colors(cx).ink,
                        ))
                    })
                    .children(search),
            )
            .child(
                div()
                    .mt(p.unit(16.))
                    .px(p.unit(4.))
                    .text_size(p.unit(12.))
                    .text_color(tint(crate::theme::colors(cx).muted, 0.6))
                    .h(p.unit(24.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(p.unit(8.))
                    .child("Sumi")
                    .child(
                        div()
                            .px(p.unit(4.))
                            .rounded(p.unit(4.))
                            .text_size(p.unit(10.))
                            .bg(tint(crate::theme::colors(cx).accent, 0.15))
                            .text_color(rgb(crate::theme::colors(cx).accent))
                            .child(format!("v{}", about::APP_VERSION)),
                    ),
            );
        let popup = p
            .surface(width, window, cx)
            .h(p.unit(height))
            .flex_row()
            .child(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .child(
                        div()
                            .id("settings-content")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.content_scroll)
                            .bg(rgb(crate::theme::colors(cx).page))
                            .rounded_tr(p.unit(11.))
                            .rounded_br(p.unit(11.))
                            .py(p.unit(24.))
                            .px(p.unit(32.))
                            .pr(p.unit(38.))
                            .flex()
                            .flex_col()
                            .children(content),
                    )
                    .child(crate::controls::scrollbar(
                        "settings-content-scrollbar",
                        &self.content_scroll,
                        crate::theme::colors(cx).ink,
                    )),
            )
            .child(
                div().absolute().top(p.unit(12.)).right(p.unit(12.)).child(
                    circle(
                        "close-settings",
                        "account.close",
                        Icon::Close,
                        32.,
                        crate::theme::colors(cx).ink,
                    )
                    .glyph(16.)
                    .scaled(p.scale)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Cancel), cx)),
                ),
            );
        let view = cx.entity().downgrade();
        div()
            .absolute()
            .child(
                p.dialog(cx)
                    .layer(
                        0,
                        hotkeys_topmost
                            && !self.usage.read(cx).confirming()
                            && !self.ai.read(cx).is_open()
                            && !self.lyric_rules.read(cx).is_open()
                            && !self.lyric_repository.read(cx).is_open()
                            && !self.lyric_resolution.read(cx).is_open()
                            && !self.lastfm.read(cx).is_confirming(),
                    )
                    .focus_handle(self.focus.clone())
                    .request_close(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.close(window, cx));
                    })
                    .popup(popup),
            )
            .child(hotkey_confirmation)
            .child(self.fonts.clone())
            .child(self.lyric_repository.clone())
            .child(self.lyric_rules.clone())
            .child(self.lyric_resolution.clone())
            .child(self.audio_confirmation(cx))
            .child(self.usage.clone())
            .child(self.data_settings.clone())
            .child(self.ai.clone())
            .child(self.lastfm.clone())
            .child(self.source_editor.clone())
            .into_any_element()
    }
}

#[cfg(test)]
mod category_mapping_tests {
    use super::{Category, Section, Setting, SettingRow, Status, categories};

    #[test]
    fn visible_category_indices_round_trip_and_reject_the_end() {
        let visible: Vec<_> = categories().map(|(category, _)| category).collect();
        for (index, category) in visible.iter().copied().enumerate() {
            assert_eq!(
                categories().nth(index).map(|(category, _)| category),
                Some(category)
            );
            assert_eq!(category.index(), index);
        }
        assert_eq!(categories().nth(visible.len()), None);
    }

    #[test]
    fn heading_status_covers_uniform_read_only_rows_and_explicit_beta_groups() {
        let group = |statuses: &[Status]| Section {
            title: "Section",
            status: Status::Available,
            rows: statuses
                .iter()
                .map(|&status| {
                    SettingRow::block(
                        Setting::text(Category::Player, "Option", "").with_status(status),
                        gpui_kit::div(),
                    )
                })
                .collect(),
        };
        use Status::{Available, Beta, InDevelopment, Unavailable};
        assert!(group(&[Unavailable, Unavailable]).heading_status() == Unavailable);
        assert!(group(&[InDevelopment, InDevelopment]).heading_status() == InDevelopment);
        assert!(group(&[Available, Unavailable]).heading_status() == Available);
        assert!(
            group(&[Beta, Unavailable])
                .with_status(Beta)
                .heading_status()
                == Beta
        );
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;
