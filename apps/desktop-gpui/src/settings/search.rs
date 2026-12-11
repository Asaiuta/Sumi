//! Search indexes setting descriptors independently of category control construction.
//! Direct scroll children let GPUI measure wrapped rows for centered navigation.
use super::*;
use crate::i18n::Locale;
use gpui_kit::base::motion::{self, Transition};
use std::time::Duration;

pub(super) struct SearchRow {
    setting: Setting,
    description: SharedString,
    normalized: String,
    group: Option<&'static str>,
}

impl SearchRow {
    fn from_description(setting: Setting, description: SharedString, locale: Locale) -> Self {
        let group = setting
            .group
            .map(|group| crate::i18n::text_in(group, locale));
        let normalized = format!(
            "{} {} {description} {}",
            group.unwrap_or_default(),
            crate::i18n::text_in(setting.key, locale),
            setting.status.label(locale).unwrap_or_default()
        )
        .to_lowercase();
        Self {
            setting,
            description,
            normalized,
            group,
        }
    }

    fn target_id(&self, visibility_state: VisibilityState) -> &'static str {
        if self.setting.visibility.is_visible(visibility_state) {
            self.setting.anchor
        } else {
            self.setting.parent.unwrap_or(self.setting.key)
        }
    }
}

#[derive(Default)]
pub(super) struct SearchIndex {
    locale: Option<Locale>,
    pub(super) rows: Vec<SearchRow>,
}

impl SearchIndex {
    pub(super) fn refresh(&mut self, descriptions: Vec<(Setting, SharedString)>, locale: Locale) {
        if self.locale == Some(locale)
            && self.rows.len() == descriptions.len()
            && self
                .rows
                .iter()
                .zip(&descriptions)
                .all(|(row, (setting, description))| {
                    row.setting.category == setting.category
                        && row.setting.key == setting.key
                        && row.description == *description
                })
        {
            return;
        }
        self.rows = descriptions
            .into_iter()
            .map(|(setting, description)| SearchRow::from_description(setting, description, locale))
            .collect();
        self.locale = Some(locale);
    }
}

pub(super) struct Locate {
    id: &'static str,
    entered: Instant,
    scroll: Option<(Instant, f32, f32)>,
    finished: bool,
}

impl Locate {
    pub(super) fn new(id: &'static str) -> Self {
        Self {
            id,
            entered: Instant::now(),
            scroll: None,
            finished: false,
        }
    }
}

impl SettingsView {
    pub(super) fn search_active(&self, window: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
            && !self.input.read(cx).value().trim().is_empty()
    }

    pub(super) fn search(
        &self,
        rows: &[SearchRow],
        active: bool,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let presence = Presence::new("settings-search-results", active)
            .transition(
                Transition::new(Duration::from_millis(if active { 200 } else { 150 })).easing(
                    if active {
                        Easing::EaseOut
                    } else {
                        Easing::EaseIn
                    },
                ),
            )
            .sample(window, cx);
        if !presence.should_render() {
            return None;
        }
        let query = self.input.read(cx).value().trim().to_lowercase();
        let colors = crate::theme::colors(cx);
        let visibility_state = VisibilityState::from_preferences(cx.global::<Preferences>());
        let mut results = Vec::new();
        for row in rows {
            if !query.is_empty() && !row.normalized.contains(&query) {
                continue;
            }
            let id = ElementId::from(SharedString::from(format!(
                "{}-{}",
                row.setting.category.index(),
                row.setting.key
            )));
            let hover = window.use_keyed_state((id.clone(), "search-hover"), cx, |_, _| false);
            let fill = motion::transition(
                (id.clone(), "search-fill"),
                if *hover.read(cx) { 0.08 } else { 0. },
                crate::controls::standard(200),
                window,
                cx,
            );
            let category = row.setting.category;
            let target_id = row.target_id(visibility_state);
            results.push(
                div()
                    .id((id, "result"))
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .px(self.unit(12.))
                    .py(self.unit(8.))
                    .rounded(self.unit(8.))
                    .bg(tint(colors.ink, fill))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .on_hover(move |value, _, cx| {
                        hover.update(cx, |hover, cx| {
                            *hover = *value;
                            cx.notify();
                        })
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            if this.category != category {
                                this.select_category(category, cx);
                            }
                            this.locate = Some(Locate::new(target_id));
                            this.input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .text_size(self.unit(12.))
                            .line_height(self.unit(16.))
                            .text_color(tint(colors.muted, 0.4))
                            .child(crate::typography::label(match row.group {
                                Some(group) => format!("{} · {group}", category.label()),
                                None => category.label().to_string(),
                            })),
                    )
                    .child(
                        div()
                            .text_size(self.unit(14.))
                            .line_height(self.unit(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .flex()
                            .items_center()
                            .gap(self.unit(6.))
                            .child(crate::typography::label(crate::i18n::text(row.setting.key)))
                            .children(row.setting.status.badge(self.scale, cx)),
                    )
                    .child(
                        div()
                            .text_size(self.unit(12.))
                            .line_height(self.unit(16.))
                            .truncate()
                            .text_color(tint(colors.muted, 0.5))
                            .child(crate::typography::label(row.description.clone())),
                    )
                    .into_any_element(),
            );
        }
        if results.is_empty() {
            results.push(
                div()
                    .px(self.unit(12.))
                    .py(self.unit(16.))
                    .text_center()
                    .text_color(tint(colors.muted, 0.5))
                    .child(crate::typography::label(crate::tr!("library.no_data")))
                    .into_any_element(),
            );
        }
        Some(
            div()
                .absolute()
                .left_0()
                .right(self.unit(20.))
                .top(self.unit(-8. - 4. * (1. - presence.progress)))
                .opacity(presence.progress)
                .rounded(self.unit(8.))
                .border_1()
                .border_color(tint(colors.border, 0.8))
                .bg(rgb(colors.panel))
                .occlude()
                .child(
                    div()
                        .id("settings-results-scroll")
                        .max_h(self.unit((height - 220.).max(52.)))
                        .overflow_y_scroll()
                        .track_scroll(&self.search_scroll)
                        .p(self.unit(4.))
                        .flex()
                        .flex_col()
                        .children(results),
                )
                .child(crate::controls::scrollbar(
                    "settings-search-results-scrollbar",
                    &self.search_scroll,
                    colors.ink,
                )),
        )
    }

    pub(super) fn content(
        &mut self,
        sections: Vec<Section>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let mut content = Vec::new();
        let colors = crate::theme::colors(cx);
        let visibility_state = VisibilityState::from_preferences(cx.global::<Preferences>());
        let mut target = None;
        for (section_index, section) in sections.into_iter().enumerate() {
            let heading_status = section.heading_status();
            let heading = div()
                .px(self.unit(4.))
                .mb(self.unit(12.))
                .when(section_index > 0, |el| el.mt(self.unit(32.)))
                .flex()
                .items_center()
                .gap(self.unit(8.))
                .child(
                    div()
                        .w(self.unit(3.))
                        .h(self.unit(16.))
                        .rounded_full()
                        .bg(rgb(colors.accent)),
                )
                .child(
                    div()
                        .text_size(self.unit(18.))
                        .line_height(self.unit(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(crate::typography::label(crate::i18n::text(section.title))),
                )
                .children(heading_status.badge(self.scale, cx));
            content.push(self.animate(heading, cx).flex_shrink_0());
            for (row_index, row) in section
                .rows
                .into_iter()
                .filter(|row| {
                    row.setting.is_available(self, cx)
                        && row.setting.visibility.is_visible(visibility_state)
                })
                .enumerate()
            {
                let selected = self
                    .locate
                    .as_ref()
                    .filter(|target| target.id == row.setting.key);
                if selected.is_some() {
                    target = Some(content.len());
                }
                let ring = selected
                    .map(|target| pulse(target.entered.elapsed().as_secs_f32()))
                    .unwrap_or(0.);
                let row = self
                    .render_row(row, heading_status, cx)
                    .when(ring > 0., |row| {
                        row.shadow(vec![BoxShadow {
                            inset: false,
                            color: tint(colors.accent, ring),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: self.unit(3.),
                        }])
                    });
                content.push(
                    self.animate(row, cx)
                        .flex_shrink_0()
                        .when(row_index > 0, |el| el.mt(self.unit(10.))),
                );
            }
        }
        if let Some(locate) = &mut self.locate {
            let elapsed = locate.entered.elapsed().as_secs_f32();
            if !locate.finished
                && elapsed >= 0.1
                && locate.scroll.is_none()
                && let Some(bounds) =
                    target.and_then(|index| self.content_scroll.bounds_for_item(index))
            {
                let viewport = self.content_scroll.bounds();
                let destination = f32::from(viewport.center().y - bounds.center().y)
                    .clamp(-f32::from(self.content_scroll.max_offset().y), 0.);
                locate.scroll = Some((
                    Instant::now(),
                    f32::from(self.content_scroll.offset().y),
                    destination,
                ));
            }
            if !locate.finished
                && let Some((started, from, to)) = locate.scroll
            {
                let t = if cx.reduce_motion() {
                    1.
                } else {
                    (started.elapsed().as_secs_f32() / 0.4).min(1.)
                };
                self.content_scroll.set_offset(point(
                    px(0.),
                    px(from + (to - from) * Easing::EaseInOut.sample(t)),
                ));
                locate.finished = t == 1.;
            }
            if elapsed < 2.5 {
                window.request_animation_frame();
            } else {
                self.locate = None;
            }
        }
        content
    }
}

fn pulse(seconds: f32) -> f32 {
    let (from, to) = match (seconds / 0.5) as usize {
        0 => (0., 0.3),
        1 => (0.3, 0.15),
        2 => (0.15, 0.3),
        3 => (0.3, 0.),
        _ => return 0.,
    };
    from + (to - from) * Easing::EaseInOut.sample((seconds % 0.5) / 0.5)
}

#[cfg(test)]
mod tests {
    use super::{Locale, SearchIndex, SearchRow, SettingVisibility, VisibilityState};
    use crate::settings::{Category, Setting};
    use gpui_kit::SharedString;

    #[test]
    fn search_index_normalizes_the_label_and_description_once() {
        let setting = Setting::text(Category::Lyrics, "settings.interface_language", "");
        let row = SearchRow::from_description(
            setting,
            SharedString::from("Display Language"),
            Locale::English,
        );
        assert_eq!(row.setting.category, Category::Lyrics);
        assert!(row.normalized.contains("display language"));
        assert_eq!(row.setting.key, "settings.interface_language");
    }

    #[cfg(not(windows))]
    #[test]
    fn unavailable_search_includes_group_and_localized_status() {
        let setting = crate::settings::unavailable::settings()
            .find(|s| s.key == "settings.option_taskbar_lyric_font_size")
            .unwrap();
        let row = SearchRow::from_description(setting, "".into(), Locale::Chinese);
        assert!(row.normalized.contains("任务栏歌词 字号"));
        assert!(row.normalized.contains("暂不可用"));
        assert_eq!(row.group, Some("任务栏歌词"));
    }

    #[cfg(windows)]
    #[test]
    fn implemented_taskbar_settings_are_not_listed_as_unavailable() {
        let unavailable = crate::settings::unavailable::settings()
            .map(|setting| setting.key)
            .collect::<Vec<_>>();
        for key in [
            "settings.option_taskbar_lyric_enabled",
            "settings.option_taskbar_lyric_position",
            "settings.option_taskbar_lyric_auto_max_width",
            "settings.option_taskbar_lyric_auto_adjust_occupied_space",
            "settings.option_taskbar_lyric_max_width",
            "settings.option_taskbar_lyric_left_margin",
            "settings.option_taskbar_lyric_right_margin",
            "settings.option_taskbar_lyric_color_mode",
            "settings.option_taskbar_lyric_show_background",
            "settings.option_taskbar_lyric_font_size",
            "settings.option_taskbar_lyric_font_weight",
            "settings.option_taskbar_lyric_show_cover",
            "settings.option_taskbar_lyric_word_by_word",
            "settings.option_taskbar_lyric_double_line",
            "settings.option_taskbar_lyric_show_translation",
            "settings.option_taskbar_font",
        ] {
            assert!(
                !unavailable.contains(&key),
                "{key} should be available on Windows"
            );
        }
    }

    #[test]
    fn motion_search_locates_available_controls_in_both_languages() {
        use crate::settings::{Status, appearance::settings};

        let visibility =
            VisibilityState::from_preferences(&crate::preferences::Preferences::default());
        for (locale, labels) in [
            (Locale::Chinese, ["滑动", "缩放", "共享元素"]),
            (Locale::English, ["slide", "zoom", "shared element"]),
        ] {
            for (setting, label) in [
                settings::SLIDE_TRANSITION,
                settings::ZOOM_TRANSITION,
                settings::SEAMLESS_TRANSITION,
            ]
            .into_iter()
            .zip(labels)
            {
                let row = SearchRow::from_description(setting, "".into(), locale);
                assert!(row.normalized.contains(label));
                assert!(matches!(row.setting.status, Status::Available));
                assert!(row.group.is_none());
                assert_eq!(row.target_id(visibility), setting.anchor);
            }
        }
        assert_eq!(
            settings::SLIDE_TRANSITION.anchor,
            settings::PAGE_TRANSITION.key
        );
        assert_eq!(
            settings::ZOOM_TRANSITION.anchor,
            settings::PAGE_TRANSITION.key
        );
        assert_eq!(
            settings::SEAMLESS_TRANSITION.anchor,
            settings::SEAMLESS_TRANSITION.key
        );
    }

    #[test]
    fn lyric_renderer_effect_controls_are_available_and_not_listed_as_unavailable() {
        use crate::settings::{Status, lyrics::settings};

        let unavailable = crate::settings::unavailable::settings()
            .map(|setting| setting.key)
            .collect::<Vec<_>>();
        for setting in [
            settings::BALANCED_WRAP,
            settings::FLOAT_ANIMATION,
            settings::EMPHASIZE_EFFECT,
        ] {
            assert!(matches!(setting.status, Status::Available));
            assert!(!unavailable.contains(&setting.key));
        }
    }

    #[test]
    fn refresh_tracks_dynamic_descriptions_and_available_rows() {
        let first = crate::settings::download::settings::DOWNLOAD_FOLDER;
        let second = crate::settings::appearance::settings::THEME_MODE;
        let mut index = SearchIndex::default();
        index.refresh(
            vec![(first, "old/path".into()), (second, "theme".into())],
            Locale::English,
        );
        index.refresh(vec![(first, "new/path".into())], Locale::English);
        assert_eq!(index.rows.len(), 1);
        assert!(index.rows[0].normalized.contains("new/path"));
        assert!(!index.rows[0].normalized.contains("old/path"));
        let english = index.rows[0].normalized.clone();
        index.refresh(vec![(first, "new/path".into())], Locale::Chinese);
        assert_ne!(index.rows[0].normalized, english);
        assert!(
            index.rows[0]
                .normalized
                .contains(crate::i18n::text_in(first.key, Locale::Chinese))
        );
    }

    #[test]
    fn search_target_tracks_live_parent_visibility() {
        let row = SearchRow::from_description(
            crate::settings::playback::settings::BAR_WIDTH,
            "width".into(),
            Locale::English,
        );
        let mut state = VisibilityState {
            spectrum_enabled: false,
            ..VisibilityState::from_preferences(&crate::preferences::Preferences::default())
        };
        assert_eq!(row.target_id(state), "settings.enable_spectrum");
        state.spectrum_enabled = true;
        assert_eq!(row.target_id(state), "settings.bar_width");
        assert_eq!(row.setting.visibility, SettingVisibility::SpectrumEnabled);
    }

    #[test]
    fn descriptor_catalog_has_unique_destinations_and_resolvable_parents() {
        let rows: Vec<_> = crate::settings::descriptors::all().collect();
        let mut destinations = std::collections::HashSet::new();
        for row in &rows {
            assert!(
                destinations.insert((row.category, row.key)),
                "duplicate setting {}",
                row.key
            );
            if let Some(parent) = row.parent {
                assert!(
                    rows.iter()
                        .any(|candidate| candidate.category == row.category
                            && candidate.key == parent),
                    "missing parent {parent}"
                );
            }
        }
    }

    #[test]
    fn available_dynamic_island_shortcut_is_not_listed_as_unavailable() {
        assert!(
            crate::settings::unavailable::settings()
                .all(|setting| setting.key != "settings.option_toggle_island_key")
        );
    }
}
