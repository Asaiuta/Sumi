//! Folder navigation owns tree expansion, selection, keyboard focus and scroll.
use super::*;
use crate::assets::Icon;

pub(super) struct Selected;
pub(super) struct FolderBrowser {
    catalog: Arc<crate::local_catalog::Collections>,
    path: Option<String>,
    tree: crate::folders::TreeState,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
}
impl EventEmitter<Selected> for FolderBrowser {}
impl FolderBrowser {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            catalog: Arc::default(),
            path: None,
            tree: Default::default(),
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
        }
    }
    pub fn path(&self) -> Option<String> {
        self.path.clone()
    }
    pub fn synchronize(
        &mut self,
        catalog: Arc<crate::local_catalog::Collections>,
        reset: bool,
        cx: &mut Context<Self>,
    ) {
        let changed = !Arc::ptr_eq(&self.catalog, &catalog);
        self.catalog = catalog;
        let folders = &self.catalog.folders;
        let missing = self
            .path
            .as_ref()
            .is_none_or(|path| folders.get(path).is_none());
        if missing {
            self.path = folders.nodes.first().map(|folder| folder.path.clone());
        }
        if reset || missing {
            self.tree.reset(folders);
        } else if changed {
            self.tree.refresh(folders);
        }
        cx.notify();
    }
    pub fn deactivate(&mut self) {
        self.catalog = Arc::default();
        self.tree = Default::default();
    }
    fn select_folder(&mut self, path: String, cx: &mut Context<Self>) {
        self.tree.focus(path.clone());
        if self.path.as_ref() == Some(&path) {
            return;
        }
        self.path = Some(path.clone());
        cx.emit(Selected);
        cx.notify();
    }
    fn folder_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        use crate::folders::TreeKey;
        let key = match event.keystroke.key.as_str() {
            "up" => TreeKey::Up,
            "down" => TreeKey::Down,
            "home" => TreeKey::Home,
            "end" => TreeKey::End,
            "left" => TreeKey::Left,
            "right" => TreeKey::Right,
            "enter" | "space" => TreeKey::Select,
            _ => return,
        };
        if let Some(path) = self.tree.key(key, &self.catalog.folders) {
            self.select_folder(path, cx);
        }
        if let Some(row) = self.tree.focused_row(&self.catalog.folders) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn tree(&self, _: &mut Window, cx: &mut Context<Self>) -> Div {
        let visible = self.tree.visible.clone();
        div()
            .w(px(256.))
            .ml(px(12.))
            .mb(px(12.))
            .flex_shrink_0()
            .rounded(px(12.))
            .border_1()
            .border_color(tint(crate::theme::colors(cx).accent, 0.12))
            .bg(rgb(crate::theme::colors(cx).panel))
            .overflow_hidden()
            .py(px(8.))
            .pr(px(6.))
            .child(
                div()
                    .id("folder-tree-pane")
                    .relative()
                    .size_full()
                    .track_focus(&self.focus)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            window.focus(&this.focus, cx);
                        }),
                    )
                    .on_key_down(cx.listener(Self::folder_key))
                    .child(
                        uniform_list(
                            "folder-tree",
                            visible.len(),
                            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                                range
                                    .map(|row| this.folder_row(visible[row], window, cx))
                                    .collect()
                            }),
                        )
                        .track_scroll(&self.scroll)
                        .h_full(),
                    )
                    .child(crate::controls::scrollbar(
                        "library-folders-scrollbar",
                        &self.scroll,
                        crate::theme::colors(cx).ink,
                    )),
            )
    }

    fn folder_row(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let folder = &self.catalog.folders.nodes[index];
        let path = folder.path.clone();
        let toggle_path = path.clone();
        let selected = self.path.as_ref() == Some(&path);
        let expanded = self.tree.expanded(&path);
        let id = SharedString::from(path.clone());
        let angle = gpui_kit::base::motion::transition(
            (ElementId::from(id.clone()), "folder-angle"),
            if expanded {
                std::f32::consts::FRAC_PI_2
            } else {
                0.
            },
            standard(200),
            window,
            cx,
        );
        let hover =
            window.use_keyed_state((ElementId::from(id.clone()), "folder-hover"), cx, |_, _| {
                false
            });
        let amount = gpui_kit::base::motion::transition(
            (ElementId::from(id.clone()), "folder-fill"),
            if selected {
                0.12
            } else if *hover.read(cx) {
                0.06
            } else {
                0.
            },
            standard(150),
            window,
            cx,
        );
        let toggle = div()
            .w(px(16.))
            .flex_shrink_0()
            .when(folder.has_children, |el| {
                el.child(
                    div()
                        .id(("folder-toggle", index))
                        .size(px(16.))
                        .child(
                            svg()
                                .path(Icon::ChevronRight.path())
                                .size(px(16.))
                                .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                                .with_transformation(Transformation::rotate(radians(angle))),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus, cx);
                            this.tree.focus(toggle_path.clone());
                            this.tree.toggle(&toggle_path, &this.catalog.folders);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
            });
        div()
            .id(id)
            .h(px(40.))
            .px(px(8.))
            .py(px(2.))
            .child(
                div()
                    .h(px(36.))
                    .rounded(px(8.))
                    .bg(tint(
                        if selected {
                            crate::theme::colors(cx).accent
                        } else {
                            crate::theme::colors(cx).ink
                        },
                        amount,
                    ))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(8. + folder.depth as f32 * 16.))
                    .pr(px(8.))
                    .text_color(rgb(if selected {
                        crate::theme::colors(cx).accent
                    } else {
                        crate::theme::colors(cx).ink
                    }))
                    .cursor_pointer()
                    .child(toggle)
                    .child(icon(
                        if expanded && folder.has_children {
                            Icon::FolderOpen
                        } else {
                            Icon::Folder
                        },
                        16.,
                        if selected {
                            crate::theme::colors(cx).accent
                        } else {
                            crate::theme::colors(cx).ink
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(folder.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                            .child(folder.count.to_string()),
                    ),
            )
            .on_hover(move |value, _, cx| {
                hover.update(cx, |hover, cx| {
                    *hover = *value;
                    cx.notify();
                })
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.select_folder(path.clone(), cx);
            }))
            .into_any_element()
    }
}
impl Render for FolderBrowser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.tree(window, cx)
    }
}

impl LibraryView {
    pub(super) fn folder_heading(&self, cx: &App) -> Div {
        let folders = &self.snapshot.catalog.collections.folders;
        div()
            .h(px(68.))
            .px(px(20.))
            .pt(px(8.))
            .pb(px(24.))
            .flex_shrink_0()
            .flex()
            .items_start()
            .gap(px(16.))
            .child(
                div()
                    .text_size(px(30.))
                    .line_height(px(36.))
                    .font_weight(FontWeight::BOLD)
                    .child(crate::tr!("assets.folders")),
            )
            .child(
                div()
                    .mt(px(13.))
                    .line_height(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                icon(Icon::Folder, 14., crate::theme::colors(cx).muted)
                                    .opacity(0.5),
                            )
                            .child(crate::tf!("library.total", a0 = folders.nodes.len())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                icon(Icon::Music, 14., crate::theme::colors(cx).muted).opacity(0.5),
                            )
                            .child(crate::tf!("cloud.tracks", a0 = folders.track_count)),
                    ),
            )
    }

    pub(super) fn folder_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let folder = self
            .folders
            .read(cx)
            .path
            .as_deref()
            .and_then(|path| self.snapshot.catalog.collections.folders.get(path));
        let view = cx.entity().downgrade();
        div()
            .mx(px(12.))
            .mb(px(8.))
            .h(px(64.))
            .pl(px(12.))
            .pr(px(24.))
            .flex_shrink_0()
            .rounded(px(12.))
            .border_2()
            .border_color(tint(crate::theme::colors(cx).accent, 0.12))
            .bg(rgb(crate::theme::colors(cx).panel))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                circle(
                    "folder-batch",
                    "library.batch_actions",
                    Icon::ListChecks,
                    32.,
                    crate::theme::colors(cx).ink,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tracks
                        .update(cx, |tracks, cx| tracks.enter_selection(cx));
                    cx.notify();
                })),
            )
            .child(
                gpui_kit::base::Button::new("folder-play")
                    .h(px(32.))
                    .px(px(12.))
                    .rounded_full()
                    .bg(tint(crate::theme::colors(cx).accent, 0.16))
                    .hover(|el| el.bg(tint(crate::theme::colors(cx).accent, 0.22)))
                    .text_color(rgb(crate::theme::colors(cx).accent))
                    .disabled(self.tracks.read(cx).is_empty())
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .cursor_pointer()
                    .child(icon(Icon::Play, 16., crate::theme::colors(cx).accent))
                    .child(crate::tr!("cloud.play_all"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tracks.read(cx).play_all();
                    })),
            )
            .child(
                circle(
                    "folder-more",
                    "assets.more",
                    Icon::MoreHorizontal,
                    32.,
                    crate::theme::colors(cx).ink,
                )
                .glyph(16.)
                .fill(0.12)
                .dropdown_menu(move |menu, _, _| {
                    let view = view.clone();
                    menu.item(
                        MenuItem::new(crate::tr!("library.add_to_play_queue")).on_click(
                            move |_, _, cx| {
                                let _ = view
                                    .update(cx, |this, cx| this.tracks.read(cx).enqueue_visible());
                            },
                        ),
                    )
                }),
            )
            .child(
                div()
                    .w(px(1.))
                    .h(px(24.))
                    .mx(px(4.))
                    .bg(rgb(crate::theme::colors(cx).border)),
            )
            .child(icon(Icon::FolderOpen, 16., crate::theme::colors(cx).accent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(folder.map(|f| f.name.clone()).unwrap_or_default()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(tint(crate::theme::colors(cx).muted, 0.6))
                            .truncate()
                            .child(folder.map(|f| f.path.clone()).unwrap_or_default()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(tint(crate::theme::colors(cx).muted, 0.6))
                    .child(icon(Icon::Music, 14., crate::theme::colors(cx).muted).opacity(0.6))
                    .child(crate::tf!(
                        "cloud.tracks",
                        a0 = folder.map_or(0, |f| f.count)
                    )),
            )
    }
}
