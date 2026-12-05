//! Fixed-height virtual rows and an explicit 44px footer share exact scroll geometry.
use gpui_kit::{
    base::{VirtualList, VirtualListScrollHandle, v_virtual_list},
    *,
};
use std::{cell::Cell, rc::Rc};

pub struct PagedList {
    pub handle: VirtualListScrollHandle,
    sizes: Rc<Vec<Size<Pixels>>>,
    layout: Option<(usize, Pixels, Pixels, Pixels)>,
    headings: Vec<usize>,
    observed_geometry: Rc<Cell<Option<(Pixels, Pixels)>>>,
}
impl Default for PagedList {
    fn default() -> Self {
        Self {
            handle: VirtualListScrollHandle::new(),
            sizes: Rc::new(Vec::new()),
            layout: None,
            headings: Vec::new(),
            observed_geometry: Rc::new(Cell::new(None)),
        }
    }
}
impl PagedList {
    pub fn scroll_surface(&self, id: &'static str, content: impl IntoElement, cx: &App) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .pr(px(crate::controls::SCROLLBAR_WIDTH))
            .child(content)
            .child(
                div().absolute().inset_0().child(
                    crate::controls::scrollbar(id, &self.handle, crate::theme::colors(cx).ink)
                        .viewport_from_layout(),
                ),
            )
    }

    /// A completed request can change pagination eligibility without moving a row.
    pub fn invalidate_observation(&self) {
        self.observed_geometry.set(None);
    }

    pub fn reset(&mut self) {
        self.invalidate_observation();
        self.handle.set_offset(point(px(0.), px(0.)));
        self.handle.scroll_to_item(0, ScrollStrategy::Top);
    }
    pub fn sync(&mut self, rows: usize, columns: usize, height: Pixels) {
        self.sync_padded(rows, columns, height, px(0.), px(0.));
    }
    pub fn sync_padded(
        &mut self,
        rows: usize,
        columns: usize,
        height: Pixels,
        top: Pixels,
        bottom: Pixels,
    ) {
        let layout = Some((columns, height, top, bottom));
        let spacers = usize::from(top > px(0.)) + usize::from(bottom > px(0.));
        if self.layout != layout
            || self.sizes.len() != rows + 1 + spacers
            || !self.headings.is_empty()
        {
            self.headings.clear();
            let mut sizes = Vec::with_capacity(rows + 1 + spacers);
            if top > px(0.) {
                sizes.push(size(px(0.), top));
            }
            sizes.extend(std::iter::repeat_n(size(px(0.), height), rows));
            sizes.push(size(px(0.), px(44.)));
            if bottom > px(0.) {
                sizes.push(size(px(0.), bottom));
            }
            self.sizes = Rc::new(sizes);
            self.invalidate_observation();
            if self.layout != layout {
                self.reset();
            }
            self.layout = layout;
        }
    }
    /// Attach a 40px section heading to its first song without adding an action row.
    pub fn sync_sections(&mut self, rows: usize, height: Pixels, headers: &[(usize, u32, usize)]) {
        if headers.is_empty() {
            self.sync(rows, 1, height);
            return;
        }
        let layout = Some((1, height, px(0.), px(0.)));
        if self.layout == layout
            && self.sizes.len() == rows + 1
            && self
                .headings
                .iter()
                .copied()
                .eq(headers.iter().map(|h| h.0))
        {
            return;
        }
        let mut sizes = vec![size(px(0.), height); rows];
        self.headings = headers.iter().map(|h| h.0).collect();
        for &row in &self.headings {
            sizes[row].height += px(40.);
        }
        sizes.push(size(px(0.), px(44.)));
        self.sizes = Rc::new(sizes);
        self.invalidate_observation();
        self.layout = layout;
    }
    pub fn render<T: Render>(
        &self,
        id: &'static str,
        cx: &Context<T>,
        row: impl Fn(&mut T, usize, &mut Window, &mut Context<T>) -> AnyElement + 'static,
    ) -> VirtualList {
        let (_, _, top, bottom) = self.layout.unwrap_or((1, px(0.), px(0.), px(0.)));
        let prefix = usize::from(top > px(0.));
        let end = self.sizes.len() - usize::from(bottom > px(0.));
        v_virtual_list(
            cx.entity(),
            id,
            self.sizes.clone(),
            move |this, range, window, cx| {
                range
                    .map(|i| {
                        if i < prefix || i >= end {
                            div()
                                .h(if i < prefix { top } else { bottom })
                                .into_any_element()
                        } else {
                            row(this, i - prefix, window, cx)
                        }
                    })
                    .collect::<Vec<_>>()
            },
        )
        .track_scroll(&self.handle)
        .with_sizing_behavior(ListSizingBehavior::Auto)
        .h_full()
    }
    /// Sample the actual handle each frame, including scrollbar and keyboard moves.
    /// The observer belongs to the rendered tree, never to the handle it reads.
    pub fn observe<T: 'static>(
        &self,
        cx: &Context<T>,
        changed: impl Fn(&mut T, Pixels, &mut Context<T>) + 'static,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let handle = self.handle.clone();
        let observed_geometry = self.observed_geometry.clone();
        canvas(
            move |_, _, cx| {
                let y = -handle.offset().y;
                let geometry = (y, handle.max_offset().y);
                if observed_geometry.replace(Some(geometry)) != Some(geometry) {
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |view, cx| changed(view, y, cx));
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

pub fn locate_button(
    id: &'static str,
    scroll: &VirtualListScrollHandle,
    row: usize,
    cx: &App,
) -> Div {
    let scroll = scroll.clone();
    let colors = crate::theme::colors(cx);
    div().absolute().right(px(24.)).bottom(px(20.)).child(
        crate::theme::circle(
            id,
            "assets.locate_current_track",
            crate::assets::Icon::Locate,
            40.,
            colors.accent,
        )
        .glyph(18.)
        .bg(rgb(colors.panel))
        .border_1()
        .border_color(crate::controls::tint(colors.accent, 0.3))
        .shadow_lg()
        .on_click(move |_, window, _| {
            scroll.scroll_to_item(row, ScrollStrategy::Center);
            window.refresh();
        }),
    )
}

pub fn footer(text: &'static str, cx: &App) -> Stateful<Div> {
    div()
        .id("list-footer")
        .w_full()
        .h(px(44.))
        .py(px(12.))
        .text_size(px(14.))
        .line_height(px(20.))
        .text_center()
        .text_color(crate::controls::tint(crate::theme::colors(cx).muted, 0.4))
        .child(text)
}
