//! The settings dialog owns editing/focus; preferences own persisted presentation.
use crate::{
    assets::icon,
    controls::tint,
    preferences::{self, Preferences},
    theme::*,
};
use gpui_kit::{
    base::{
        Dialog,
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
mod download;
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
mod playback;
pub(crate) mod remote;
mod search;
#[cfg(windows)]
mod services;
mod slider;

struct SettingRow {
    id: &'static str,
    label: &'static str,
    description: SharedString,
    content: Div,
    parent: Option<&'static str>,
    visible: bool,
}
impl SettingRow {
    fn block(label: &'static str, content: Div) -> Self {
        Self {
            id: label,
            label: crate::i18n::text(label),
            description: crate::i18n::text(label).into(),
            content,
            parent: None,
            visible: true,
        }
    }

    fn child_of(mut self, parent: &'static str, visible: bool) -> Self {
        self.parent = Some(parent);
        self.visible = visible;
        self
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
    rows: Vec<SettingRow>,
}

fn categories() -> [(&'static str, &'static str); 14] {
    [
        ("general", crate::tr!("settings.general_978")),
        ("appearance", crate::tr!("settings.appearance")),
        ("player", crate::tr!("settings.player")),
        ("lyric", crate::tr!("assets.lyrics")),
        ("externalLyric", crate::tr!("settings.external_lyrics")),
        ("hotkeys", crate::tr!("settings.hotkey_settings")),
        ("services", crate::tr!("settings.services")),
        ("aiIntegration", crate::tr!("settings.ai_integration")),
        ("mediaSource", crate::tr!("settings.media_sources")),
        ("download", crate::tr!("settings.downloads")),
        ("localCache", crate::tr!("settings.local_cache")),
        ("plugins", crate::tr!("settings.plugin_manager")),
        ("other", crate::tr!("settings.other")),
        ("about", crate::tr!("settings.about")),
    ]
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) fn category_count() -> usize {
    categories().len()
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
    restore_focus: Option<FocusHandle>,
    input: Entity<InputState>,
    custom_color: Entity<color::ColorField>,
    fonts: Entity<fonts::FontDialog>,
    lyric_repository: Entity<local_lyrics::RepositoryDialog>,
    hotkeys: Entity<hotkeys::Hotkeys>,
    data_settings: Entity<general::DataSettings>,
    pub sources: Entity<crate::media_sources::Sources>,
    source_editor: Entity<crate::media_sources::editor::SourceEditor>,
    sidebar_scroll: ScrollHandle,
    content_scroll: ScrollHandle,
    ratio: Entity<SliderState>,
    cache_size: Entity<SliderState>,
    usage: cache::Usage,
    spectrum_width: Entity<SliderState>,
    cache_dragging: bool,
    category: usize,
    search_rows: Vec<search::SearchRow>,
    search_locale: Option<usize>,
    lyric_ranges: lyrics::Ranges,
    external_fields: external_lyrics::Fields,
    audio: Entity<audio::AudioSettings>,
    online: Entity<online::OnlineSettings>,
    download: Entity<download::Download>,
    download_picker: Option<Task<()>>,
    exclusive_confirm: bool,
    audio_confirm_focus: FocusHandle,
    audio_restore_focus: Option<FocusHandle>,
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
        client: std::sync::Arc<crate::client::Client>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let audio = cx.new(|_| audio::AudioSettings::new(client.clone()));
        let ai = cx.new(|cx| ai::Ai::new(client.mcp.clone(), window, cx));
        let sources = cx.new(|_| crate::media_sources::Sources::new(client.clone()));
        let source_editor = cx
            .new(|cx| crate::media_sources::editor::SourceEditor::new(sources.clone(), window, cx));
        let usage = cache::Usage::new(client.services.clone(), cx.focus_handle());
        let download = cx.new(|_| download::Download::new(client.clone()));
        let online = cx.new(|_| online::OnlineSettings::new(client.clone()));
        let input =
            cx.new(|cx| crate::text_input::localized_state("settings.search_settings", window, cx));
        let custom_color = cx.new(|cx| color::ColorField::new(color::Target::Theme, window, cx));
        let fonts = cx.new(|cx| fonts::FontDialog::new(window, cx));
        let lyric_repository = cx.new(|cx| local_lyrics::RepositoryDialog::new(client.clone(), cx));
        let hotkeys = cx.new(|cx| hotkeys::Hotkeys::new(window, cx));
        let data_settings = cx.new(|cx| general::DataSettings::new(client.services.clone(), cx));
        let ratio = cx.new(|cx| {
            SliderState::new()
                .min(0.3)
                .max(0.6)
                .step(0.05)
                .default_value(cx.global::<Preferences>().cover_ratio)
        });
        let cache_size = cx.new(|_| {
            SliderState::new()
                .min(1.)
                .max(50.)
                .step(1.)
                .default_value(4.)
        });
        let spectrum_width = cx.new(|cx| {
            SliderState::new()
                .min(1.)
                .max(12.)
                .step(1.)
                .default_value(cx.global::<Preferences>().spectrum_bar_width as f32)
        });
        let mut original_spectrum_width = None;
        let mut original_ratio = None;
        let subscriptions = vec![
            cx.subscribe(&spectrum_width, move |_, _, event, cx| {
                match event {
                    SliderEvent::Change(value) => {
                        original_spectrum_width
                            .get_or_insert(cx.global::<Preferences>().spectrum_bar_width);
                        preferences::preview(cx, |p| p.spectrum_bar_width = value.end() as u8);
                    }
                    SliderEvent::Release(value) => {
                        original_spectrum_width = None;
                        preferences::change(cx, |p| p.spectrum_bar_width = value.end() as u8);
                    }
                    SliderEvent::Cancel => {
                        if let Some(value) = original_spectrum_width.take() {
                            preferences::preview(cx, |p| p.spectrum_bar_width = value);
                        }
                    }
                }
                cx.notify();
            }),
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
            cx.subscribe(&ratio, move |_, _, event, cx| {
                match event {
                    SliderEvent::Change(value) => {
                        original_ratio.get_or_insert(cx.global::<Preferences>().cover_ratio);
                        preferences::preview(cx, |p| p.cover_ratio = value.end());
                    }
                    SliderEvent::Release(value) => {
                        original_ratio = None;
                        preferences::change(cx, |p| p.cover_ratio = value.end())
                    }
                    SliderEvent::Cancel => {
                        if let Some(value) = original_ratio.take() {
                            preferences::preview(cx, |p| p.cover_ratio = value);
                        }
                    }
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
            restore_focus: None,
            input,
            custom_color,
            fonts,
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
            category: 1,
            search_rows: Vec::new(),
            search_locale: None,
            lyric_ranges: lyrics::Ranges::new(cx),
            external_fields: external_lyrics::Fields::new(window, cx),
            audio,
            online,
            download,
            download_picker: None,
            exclusive_confirm: false,
            audio_confirm_focus: cx.focus_handle(),
            audio_restore_focus: None,
            _subscriptions: subscriptions,
            _errors: errors,
            _preferences: cx.observe_global::<Preferences>(|_, cx| cx.notify()),
        }
    }
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_category(&self) -> Option<usize> {
        self.open.then_some(self.category)
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai.update(cx, |model, cx| model.refresh(cx));
        self.sources.update(cx, |model, cx| model.refresh(cx));
        self.audio.update(cx, |model, cx| model.refresh(cx));
        self.online.update(cx, |model, cx| model.refresh(cx));
        self.download.update(cx, |model, cx| model.refresh(cx));
        self.restore_focus = window.focused(cx);
        self.open = true;
        if self.category == cache::CATEGORY {
            self.refresh_cache_usage(cx);
        }
        self.locate = None;
        self.entered = Instant::now();
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }
    pub fn open_category(&mut self, category: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.category = category;
        self.sidebar_scroll.scroll_to_item(category);
        self.content_scroll.set_offset(point(px(0.), px(0.)));
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.open(window, cx);
    }
    fn select_category(&mut self, category: usize, cx: &mut Context<Self>) {
        if self.category != category && category == cache::CATEGORY {
            self.refresh_cache_usage(cx);
        }
        self.category = category;
        self.entered = Instant::now();
        self.content_scroll.set_offset(point(px(0.), px(0.)));
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai.update(cx, |model, cx| model.suspend(window, cx));
        self.download.update(cx, |model, _| model.suspend());
        self.download_picker = None;
        self.open = false;
        self.usage.confirm = None;
        self.hotkeys
            .update(cx, |editor, cx| editor.configure(self.scale, false, cx));
        if let Some(focus) = self.restore_focus.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }
    fn row(
        &self,
        label: &'static str,
        description: impl Into<SharedString>,
        control: impl IntoElement,
        cx: &App,
    ) -> SettingRow {
        let description = description.into();
        let detail = crate::typography::label(description.clone());
        self.row_with_detail(label, description, detail, control, cx)
    }
    fn row_with_detail(
        &self,
        label: &'static str,
        description: SharedString,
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
                            .child(crate::typography::label(crate::i18n::text(label))),
                    )
                    .child(
                        div()
                            .text_size(self.unit(14.))
                            .line_height(self.unit(20.))
                            .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                            .child(detail),
                    ),
            )
            .child(
                div()
                    .w(self.unit(200.))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(control),
            );
        SettingRow {
            id: label,
            label: crate::i18n::text(label),
            description,
            content: row,
            parent: None,
            visible: true,
        }
    }
    fn toggle(
        &self,
        id: &'static str,
        text: (&'static str, &'static str),
        read: fn(&Preferences) -> bool,
        edit: fn(&mut Preferences, bool),
        window: &mut Window,
        cx: &mut App,
    ) -> SettingRow {
        let (label, description) = text;
        self.row(
            label,
            description,
            crate::controls::toggle_scaled(
                id,
                crate::i18n::text(label),
                read(cx.global::<Preferences>()),
                self.scale,
                window,
                cx,
            )
            .on_change(move |value, _, _, cx| preferences::change(cx, |p| edit(p, value))),
            cx,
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
            rows: rows.into_iter().collect(),
        }
    }

    fn category_sections(
        &mut self,
        category: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        match category {
            0 => self.general(window, cx),
            1 => self.appearance(window, cx),
            2 => self.playback(window, cx),
            3 => self.lyrics(window, cx),
            4 => self.external_lyrics(window, cx),
            5 => self.hotkeys(cx),
            #[cfg(windows)]
            6 => self.services(window, cx),
            7 => self.ai(window, cx),
            8 => self.media_source_settings(window, cx),
            9 => self.download_settings(window, cx),
            cache::CATEGORY => self.cache(window, cx),
            13 => self.about(cx),
            _ => Vec::new(),
        }
    }

    fn all_category_sections(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(usize, Vec<Section>)> {
        #[cfg(windows)]
        let categories = [0, 1, 2, 3, 4, 5, 6, 8, 7, 9, cache::CATEGORY, 13];
        #[cfg(not(windows))]
        let categories = [0, 1, 2, 3, 4, 5, 8, 7, 9, cache::CATEGORY, 13];

        categories
            .into_iter()
            .map(|category| (category, self.category_sections(category, window, cx)))
            .collect()
    }
}
impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::SETTINGS);
        let p = crate::modal::Presentation::sample("settings-dialog", self.open, window, cx);
        self.hotkeys.update(cx, |editor, cx| {
            editor.configure(p.scale, self.open && self.category == 5, cx)
        });
        if !p.visible {
            return div().absolute().into_any_element();
        }
        self.scale = p.scale;
        self.motion_index.set(0);
        self.lyric_ranges.sync(window, cx);
        self.external_fields.sync(p.scale, window, cx);
        let ratio = cx.global::<Preferences>().cover_ratio;
        if self.ratio.read(cx).value().end() != ratio {
            self.ratio
                .update(cx, |state, cx| state.set_value(ratio, window, cx));
        }
        let hotkey_confirmation = self
            .hotkeys
            .update(cx, |editor, cx| editor.confirmation(cx));
        let hotkeys_topmost = !self.hotkeys.read(cx).is_confirming();
        self.custom_color
            .update(cx, |field, cx| field.configure(p.scale, window, cx));
        let nav = self.navigation(window, cx);
        let width = f32::from(window.viewport_size().width).min(1064.) - 40.;
        let height = f32::from(window.viewport_size().height) * 0.75;
        let locale = cx.global::<Preferences>().locale.index();
        let search_active = self.search_active(window, cx);
        let refreshed_search_rows = search_active && self.search_locale != Some(locale);
        let sections = if refreshed_search_rows {
            let categories = self.all_category_sections(window, cx);
            self.search_rows = search::SearchRow::from_categories(&categories);
            self.search_locale = Some(locale);
            categories
                .into_iter()
                .find(|(id, _)| *id == self.category)
                .map(|(_, sections)| sections)
                .unwrap_or_default()
        } else {
            self.category_sections(self.category, window, cx)
        };
        if self.search_locale == Some(locale) && !refreshed_search_rows {
            search::SearchRow::replace_category(&mut self.search_rows, self.category, &sections);
        }
        let search = self.search(&self.search_rows, height, window, cx);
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
                                icon(
                                    "assets.search",
                                    14. * p.scale,
                                    crate::theme::colors(cx).muted,
                                )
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
                    .child(nav.when(self.search_active(window, cx), |el| el.invisible()))
                    .when(!self.search_active(window, cx), |el| {
                        el.child(crate::controls::scrollbar(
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
        let popup = div()
            .font(app_font(cx))
            .text_size(p.unit(14.))
            .line_height(p.unit(20.))
            .text_color(rgb(crate::theme::colors(cx).ink))
            .w(p.unit(width))
            .h(p.unit(height))
            .rounded(p.unit(12.))
            .border_1()
            .border_color(tint(crate::theme::colors(cx).border, 0.3))
            .bg(rgb(crate::theme::colors(cx).surface))
            .shadow_xl()
            .overflow_hidden()
            .relative()
            .flex()
            .occlude()
            .opacity(p.opacity)
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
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
                        &self.content_scroll,
                        crate::theme::colors(cx).ink,
                    )),
            )
            .child(
                div().absolute().top(p.unit(12.)).right(p.unit(12.)).child(
                    circle(
                        "close-settings",
                        "account.close",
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
                Dialog::new(cx)
                    .layer(
                        0,
                        hotkeys_topmost
                            && self.usage.confirm.is_none()
                            && !self.ai.read(cx).is_open()
                            && !self.lyric_repository.read(cx).is_open(),
                    )
                    .focus_handle(self.focus.clone())
                    .request_close(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.close(window, cx));
                    })
                    .backdrop(p.backdrop())
                    .popup(popup),
            )
            .child(hotkey_confirmation)
            .child(self.fonts.clone())
            .child(self.lyric_repository.clone())
            .child(self.audio_confirmation(cx))
            .child(self.cache_confirmation(cx))
            .child(self.data_settings.clone())
            .child(self.ai.clone())
            .child(self.source_editor.clone())
            .into_any_element()
    }
}
