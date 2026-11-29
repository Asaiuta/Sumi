//! Search projects the same setting rows that are rendered in the content pane.
//! Direct scroll children let GPUI measure wrapped rows for centered navigation.
use super::*;
use gpui_kit::base::motion::{self, Transition};
use std::time::Duration;

pub(super) struct SearchRow {
    pub(super) category: Category,
    id: &'static str,
    label: &'static str,
    description: SharedString,
    normalized: String,
    parent: Option<&'static str>,
    visibility: SettingVisibility,
}

impl SearchRow {
    fn from_row(category: Category, row: &SettingRow) -> Self {
        let description = row.description.clone();
        let normalized = format!("{} {description}", crate::i18n::text(row.label)).to_lowercase();
        Self {
            category,
            id: row.id,
            label: row.label,
            description,
            normalized,
            parent: row.parent,
            visibility: row.visibility,
        }
    }

    pub(super) fn from_categories(categories: &[(Category, Vec<Section>)]) -> Vec<Self> {
        categories
            .iter()
            .flat_map(|(category, sections)| Self::for_category(*category, sections))
            .collect()
    }

    pub(super) fn for_category(category: Category, sections: &[Section]) -> Vec<Self> {
        sections
            .iter()
            .flat_map(|section| &section.rows)
            .map(|row| Self::from_row(category, row))
            .collect()
    }

    pub(super) fn replace_category(rows: &mut Vec<Self>, category: Category, sections: &[Section]) {
        rows.retain(|row| row.category != category);
        rows.extend(Self::for_category(category, sections));
    }

    pub(super) fn update_category(rows: &mut Vec<Self>, category: Category, sections: &[Section]) {
        let existing = rows.iter().filter(|row| row.category == category);
        let current = sections.iter().flat_map(|section| &section.rows);
        if existing.zip(current).all(|(indexed, row)| {
            indexed.id == row.id
                && indexed.label == row.label
                && indexed.description == row.description
                && indexed.parent == row.parent
                && indexed.visibility == row.visibility
        }) && rows.iter().filter(|row| row.category == category).count()
            == sections
                .iter()
                .map(|section| section.rows.len())
                .sum::<usize>()
        {
            return;
        }
        Self::replace_category(rows, category, sections);
    }

    fn target_id(&self, visibility_state: VisibilityState) -> &'static str {
        if self.visibility.is_visible(visibility_state) {
            self.id
        } else {
            self.parent.unwrap_or(self.id)
        }
    }
}

pub(super) struct Locate {
    id: &'static str,
    entered: Instant,
    scroll: Option<(Instant, f32, f32)>,
    finished: bool,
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
                row.category.index(),
                row.id
            )));
            let hover = window.use_keyed_state((id.clone(), "search-hover"), cx, |_, _| false);
            let fill = motion::transition(
                (id.clone(), "search-fill"),
                if *hover.read(cx) { 0.08 } else { 0. },
                crate::controls::standard(200),
                window,
                cx,
            );
            let category = row.category;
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
                            this.locate = Some(Locate {
                                id: target_id,
                                entered: Instant::now(),
                                scroll: None,
                                finished: false,
                            });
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
                            .child(crate::typography::label(category.label())),
                    )
                    .child(
                        div()
                            .text_size(self.unit(14.))
                            .line_height(self.unit(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(crate::typography::label(crate::i18n::text(row.label))),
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
                .when(section.beta, |el| {
                    el.child(
                        div()
                            .px(self.unit(6.))
                            .py(self.unit(1.))
                            .rounded(self.unit(4.))
                            .text_size(self.unit(12.))
                            .line_height(self.unit(18.))
                            .text_color(rgb(colors.accent))
                            .bg(tint(colors.accent, 0.1))
                            .child("Beta"),
                    )
                });
            content.push(self.animate(heading, cx).flex_shrink_0());
            for (row_index, row) in section
                .rows
                .into_iter()
                .filter(|row| row.visibility.is_visible(visibility_state))
                .enumerate()
            {
                let selected = self.locate.as_ref().filter(|target| target.id == row.id);
                if selected.is_some() {
                    target = Some(content.len());
                }
                let ring = selected
                    .map(|target| pulse(target.entered.elapsed().as_secs_f32()))
                    .unwrap_or(0.);
                let row = row.content.when(ring > 0., |row| {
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
    use super::{SearchRow, SettingVisibility, VisibilityState};
    use crate::settings::{Category, Section, SettingRow};
    use gpui_kit::{SharedString, div};

    fn section(row_id: &'static str) -> Section {
        Section {
            title: "settings.general_978",
            beta: false,
            rows: vec![SettingRow::block(row_id, div())],
        }
    }

    #[test]
    fn search_index_normalizes_the_label_and_description_once() {
        let section = Section {
            title: "settings.general_978",
            beta: false,
            rows: vec![SettingRow {
                id: "settings.interface_language",
                label: "settings.interface_language",
                description: SharedString::from("Display Language"),
                content: div(),
                parent: None,
                visibility: SettingVisibility::Always,
            }],
        };

        let rows = SearchRow::for_category(Category::Lyrics, &[section]);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].category, Category::Lyrics);
        assert!(rows[0].normalized.contains("display language"));
        assert!(
            rows[0]
                .normalized
                .contains(&crate::i18n::text("settings.interface_language").to_lowercase())
        );
    }

    #[test]
    fn refreshing_a_category_preserves_search_rows_from_other_categories() {
        let mut rows = SearchRow::from_categories(&[
            (
                Category::General,
                vec![section("settings.interface_language")],
            ),
            (Category::Appearance, vec![section("settings.appearance")]),
        ]);

        SearchRow::replace_category(
            &mut rows,
            Category::General,
            &[section("settings.remember_window_state")],
        );

        assert!(
            rows.iter()
                .any(|row| row.category == Category::Appearance && row.id == "settings.appearance")
        );
        assert!(rows.iter().any(|row| {
            row.category == Category::General && row.id == "settings.remember_window_state"
        }));
        assert!(!rows.iter().any(|row| {
            row.category == Category::General && row.id == "settings.interface_language"
        }));
    }

    #[test]
    fn search_target_tracks_live_parent_visibility() {
        let row = SearchRow {
            category: Category::Player,
            id: "settings.bar_width",
            label: "settings.bar_width",
            description: SharedString::from("Spectrum bar width"),
            normalized: "spectrum bar width".into(),
            parent: Some("settings.enable_spectrum"),
            visibility: SettingVisibility::SpectrumEnabled,
        };

        assert_eq!(
            row.target_id(VisibilityState {
                spectrum_enabled: false,
                custom_theme: false,
                progress_tooltip: false,
                desktop_lyric_mask: false,
            }),
            "settings.enable_spectrum",
            "a hidden child must navigate to its visible controlling setting"
        );
        assert_eq!(
            row.target_id(VisibilityState {
                spectrum_enabled: true,
                custom_theme: false,
                progress_tooltip: false,
                desktop_lyric_mask: false,
            }),
            "settings.bar_width",
            "an enabled child must remain the search destination"
        );
    }

    #[test]
    fn search_metadata_skips_setting_content_builders() {
        let built = std::cell::Cell::new(false);
        assert_eq!(
            super::super::render_setting_content(true, || {
                built.set(true);
                42
            }),
            None
        );
        assert!(!built.get());
        assert_eq!(super::super::render_setting_content(false, || 42), Some(42));
    }

    #[test]
    fn search_metadata_mode_restores_the_previous_value() {
        let enabled = std::rc::Rc::new(std::cell::Cell::new(false));
        {
            let _mode = super::super::SearchMetadataMode::set(&enabled, true);
            assert!(enabled.get());
        }
        assert!(!enabled.get());
    }
}
