use crate::{controls::standard, theme::colors, typography};
use gpui_kit::{
    base::{Tab, Tabs, motion},
    *,
};
use std::rc::Rc;

type ChangeHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

const GAP: f32 = 12.;
const INDICATOR_WIDTH: f32 = 24.;
const INDICATOR_HEIGHT: f32 = 3.;
const BOTTOM_PADDING: f32 = 4.;

#[derive(Clone, Copy)]
struct Metrics {
    tab_height: f32,
    font_size: f32,
    horizontal_padding: f32,
    line_height: f32,
}

impl Metrics {
    const MEDIUM: Self = Self {
        tab_height: 32.,
        font_size: 14.,
        horizontal_padding: 12.,
        line_height: 20.,
    };

    const LARGE: Self = Self {
        tab_height: 40.,
        font_size: 16.,
        horizontal_padding: 14.,
        line_height: 24.,
    };
}

#[derive(IntoElement)]
pub struct BarTabs {
    id: ElementId,
    labels: Vec<SharedString>,
    selected: usize,
    large: bool,
    scale: f32,
    on_change: Option<ChangeHandler>,
}

impl BarTabs {
    pub fn new(
        id: impl Into<ElementId>,
        labels: impl IntoIterator<Item = impl Into<SharedString>>,
        selected: usize,
    ) -> Self {
        let labels = labels.into_iter().map(Into::into).collect::<Vec<_>>();
        assert!(!labels.is_empty(), "bar tabs require at least one label");
        assert!(
            selected < labels.len(),
            "selected tab index is out of range"
        );

        Self {
            id: id.into(),
            labels,
            selected,
            large: false,
            scale: 1.,
            on_change: None,
        }
    }

    pub fn scaled(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    pub fn on_change(mut self, on_change: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(on_change));
        self
    }
}

impl RenderOnce for BarTabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let metrics = if self.large {
            Metrics::LARGE
        } else {
            Metrics::MEDIUM
        };
        let palette = colors(cx);
        let widths = self
            .labels
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let weight = if index == self.selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                };
                measure_label(label, metrics, weight, window)
            })
            .collect::<Vec<_>>();
        let width = widths.iter().sum::<f32>() + GAP * (widths.len() - 1) as f32;
        let track_height = metrics.tab_height + BOTTOM_PADDING;
        let indicator_left = motion::transition(
            format!("{}-indicator", self.id),
            indicator_left(&widths, self.selected),
            standard(320),
            window,
            cx,
        );
        let labels = self.labels;
        let selected = self.selected;
        let on_change = self.on_change;
        let unit = |value| px(value * self.scale);
        let tabs = Tabs::new(self.id.clone())
            .w(unit(width))
            .h(unit(metrics.tab_height))
            .flex()
            .gap(unit(GAP))
            .children(labels.into_iter().enumerate().map(|(index, label)| {
                let active = index == selected;
                let mut tab = Tab::new(format!("{}-tab-{index}", self.id))
                    .selected(active)
                    .accessibility_label(label.clone())
                    .set_position(index + 1, widths.len())
                    .w(unit(widths[index]))
                    .h(unit(metrics.tab_height))
                    .relative()
                    .cursor_pointer()
                    .text_size(unit(metrics.font_size))
                    .line_height(unit(metrics.line_height))
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if active {
                        palette.accent
                    } else {
                        palette.muted
                    }))
                    .child(
                        div()
                            .h(unit(metrics.tab_height))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(typography::label(label)),
                    );

                if let Some(on_change) = on_change.clone() {
                    tab = tab.on_click(move |_, window, cx| {
                        on_change(index, window, cx);
                    });
                }

                tab
            }));
        div()
            .relative()
            .w(unit(width))
            .h(unit(track_height))
            .flex_shrink_0()
            .child(
                div()
                    .absolute()
                    .left(unit(indicator_left))
                    .bottom(unit(2.))
                    .w(unit(INDICATOR_WIDTH))
                    .h(unit(INDICATOR_HEIGHT))
                    .rounded_full()
                    .bg(rgb(palette.accent)),
            )
            .child(tabs)
    }
}

fn measure_label(
    label: &SharedString,
    metrics: Metrics,
    weight: FontWeight,
    window: &Window,
) -> f32 {
    let mut font = window.text_style().font();
    font.weight = weight;
    let runs = typography::runs(label, font, rgb(crate::theme::tokens::BLACK).into());
    f32::from(
        window
            .text_system()
            .shape_line(label.clone(), px(metrics.font_size), &runs, None)
            .width,
    ) + metrics.horizontal_padding * 2.
}

fn indicator_left(widths: &[f32], selected: usize) -> f32 {
    let preceding_width = widths[..selected].iter().sum::<f32>();
    let preceding_gaps = GAP * selected as f32;
    preceding_width + preceding_gaps + (widths[selected] - INDICATOR_WIDTH) / 2.
}

#[cfg(test)]
mod tests {
    use super::indicator_left;

    #[test]
    fn indicator_centers_after_variable_width_tabs() {
        assert_eq!(indicator_left(&[52., 88., 64.], 2), 184.);
    }

    #[test]
    fn indicator_centers_inside_a_single_tab() {
        assert_eq!(indicator_left(&[72.], 0), 24.);
    }
}
