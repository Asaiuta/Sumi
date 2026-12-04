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
mod local_lyrics;
mod lyrics;
mod media_sources;
mod navigation;
mod online;
mod unavailable;
pub(crate) use online::playback_quality_menu;
mod playback;
mod search;
#[cfg(windows)]
mod services;
mod slider;

struct SettingRow {
    setting: Setting,
    content: Div,
}

impl SettingRow {
    fn block(setting: Setting, content: Div) -> Self {
        Self { setting, content }
    }
    fn dimmed(mut self, dimmed: bool) -> Self {
        if dimmed {
            self.content = self.content.opacity(0.5);
        }
        self
    }
}

struct Section {
    title: &'static str,
    beta: bool,
    note: Option<&'static str>,
    rows: Vec<SettingRow>,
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
        cfg!(windows) || !matches!(self, Self::Services | Self::AiIntegration)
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
    fonts: Entity<fonts::FontDialog>,
    pub(crate) sidebar_config: Entity<crate::sidebar_config::Config>,
    lyric_repository: Entity<local_lyrics::RepositoryDialog>,
    hotkeys: Entity<hotkeys::Hotkeys>,
    data_settings: Entity<general::DataSettings>,
    sources: Entity<crate::media_sources::Sources>,
    source_editor: Entity<crate::media_sources::editor::SourceEditor>,
    sidebar_scroll: ScrollHandle,
    content_scroll: ScrollHandle,
    ratio: slider::PreferenceSlider,
    cache_size: Entity<SliderState>,
    usage: Entity<cache::Usage>,
    spectrum_width: slider::PreferenceSlider,
    cache_dragging: bool,
    category: Category,
    search_index: search::SearchIndex,
    lyric_ranges: lyrics::Ranges,
    external_fields: external_lyrics::Fields,
    audio: Entity<audio::AudioSettings>,
    online: Entity<online::OnlineSettings>,
    download: Entity<download::Download>,
    download_picker: Option<Task<()>>,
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let audio = cx.new(|_| audio::AudioSettings::new(client.clone()));
        let ai = cx.new(|cx| ai::Ai::new(client.mcp.clone(), window, cx));
        let source_editor = cx
            .new(|cx| crate::media_sources::editor::SourceEditor::new(sources.clone(), window, cx));
        let usage = cx.new(|cx| cache::Usage::new(client.services.clone(), cx));
        let download = cx.new(|_| download::Download::new(client.clone()));
        let online = cx.new(|_| online::OnlineSettings::new(client.clone()));
        let input =
            cx.new(|cx| crate::text_input::localized_state("settings.search_settings", window, cx));
        let custom_color = cx.new(|cx| color::ColorField::new(color::Target::Theme, window, cx));
        let fonts = cx.new(|cx| fonts::FontDialog::new(window, cx));
        let sidebar_config = cx.new(|cx| crate::sidebar_config::Config::new(client.clone(), cx));
        let lyric_repository = cx.new(|cx| local_lyrics::RepositoryDialog::new(client.clone(), cx));
        let hotkeys = cx.new(|cx| hotkeys::Hotkeys::new(window, cx));
        let data_settings = cx.new(|cx| general::DataSettings::new(client.services.clone(), cx));
        let ratio = slider::PreferenceSlider::field(
            cx,
            [0.3, 0.6, 0.05],
            |p| p.cover_ratio,
            |p, value| p.cover_ratio = value,
        );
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
            cx.observe(&sidebar_config, |_, _, cx| cx.notify()),
            cx.observe(&data_settings, |_, _, cx| cx.notify()),
            cx.observe(&sources, |_, _, cx| cx.notify()),
            cx.observe(&audio, |_, _, cx| cx.notify()),
            cx.observe(&download, |_, _, cx| cx.notify()),
            cx.observe(&online, |_, _, cx| cx.notify()),
            cx.observe(&ai, |_, _, cx| cx.notify()),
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
            fonts,
            sidebar_config,
            lyric_repository,
            hotkeys,
            data_settings,
            sources,
            source_editor,
            sidebar_scroll: ScrollHandle::new(),
            content_scroll: ScrollHandle::new(),
            ratio,
            cache_size,
            usage,
            spectrum_width,
            cache_dragging: false,
            category: Category::Appearance,
            search_index: search::SearchIndex::default(),
            lyric_ranges: lyrics::Ranges::new(cx),
            external_fields: external_lyrics::Fields::new(window, cx),
            audio,
            online,
            download,
            download_picker: None,
            exclusive_confirm: false,
            audio_confirm_focus: cx.focus_handle(),
            audio_restore_focus: crate::modal::FocusRestore::default(),
            _subscriptions: subscriptions,
            _errors: errors,
            _preferences: cx.observe_global::<Preferences>(|_, cx| cx.notify()),
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai.update(cx, |model, cx| model.refresh(cx));
        self.sources.update(cx, |model, cx| model.refresh(cx));
        self.audio.update(cx, |model, cx| model.refresh(cx));
        self.online.update(cx, |model, cx| model.refresh(cx));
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

    pub(crate) fn open_sidebar_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_category(Category::Appearance, window, cx);
        self.locate = Some(search::Locate::new("sidebar.customize_sidebar"));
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
        self.render_row(setting, detail, control, cx)
    }
    fn block<F>(&self, setting: Setting, content: F) -> SettingRow
    where
        F: FnOnce() -> Div,
    {
        SettingRow::block(setting, content())
    }
    fn render_row(
        &self,
        setting: Setting,
        detail: impl IntoElement,
        control: impl IntoElement,
        cx: &App,
    ) -> SettingRow {
        let row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(self.unit(16.))
            .px(self.unit(16.))
            .py(self.unit(14.))
            .rounded(self.unit(12.))
            .border_1()
            .border_color(tint(crate::theme::colors(cx).border, 0.15))
            .bg(rgb(crate::theme::colors(cx).panel))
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
                            .children(setting.status.badge(self.scale, cx)),
                    )
                    .when(
                        !matches!(setting.status, Status::Unavailable { .. }),
                        |row| {
                            row.child(
                                div()
                                    .text_size(self.unit(14.))
                                    .line_height(self.unit(20.))
                                    .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                                    .child(detail),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .when(
                        !matches!(setting.status, Status::Unavailable { .. }),
                        |el| el.w(self.unit(200.)),
                    )
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(control),
            );
        SettingRow {
            setting,
            content: row,
        }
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
            beta: false,
            note: None,
            rows: rows.into_iter().collect(),
        }
    }

    fn category_sections(
        &mut self,
        category: Category,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let mut sections = match category {
            Category::General => self.general(window, cx),
            Category::Appearance => self.appearance(window, cx),
            Category::Player => self.playback(window, cx),
            Category::Lyrics => self.lyrics(window, cx),
            Category::ExternalLyrics => self.external_lyrics(window, cx),
            Category::Hotkeys => self.hotkeys(cx),
            #[cfg(windows)]
            Category::Services => self.services(window, cx),
            #[cfg(not(windows))]
            Category::Services => Vec::new(),
            Category::AiIntegration => self.ai(window, cx),
            Category::MediaSources => self.media_source_settings(window, cx),
            Category::Downloads => self.download_settings(window, cx),
            Category::LocalCache => self.cache(window, cx),
            Category::About => self.about(cx),
        };
        unavailable::append_sections(&mut sections, category, self, cx);
        sections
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
                            .child(concat!("v", env!("CARGO_PKG_VERSION"))),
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
                            && !self.sidebar_config.read(cx).is_open()
                            && !self.lyric_repository.read(cx).is_open(),
                    )
                    .focus_handle(self.focus.clone())
                    .request_close(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.close(window, cx));
                    })
                    .popup(popup),
            )
            .child(hotkey_confirmation)
            .child(self.fonts.clone())
            .child(self.sidebar_config.clone())
            .child(self.lyric_repository.clone())
            .child(self.audio_confirmation(cx))
            .child(self.usage.clone())
            .child(self.data_settings.clone())
            .child(self.ai.clone())
            .child(self.source_editor.clone())
            .into_any_element()
    }
}

#[cfg(test)]
mod category_mapping_tests {
    use super::categories;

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
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;
