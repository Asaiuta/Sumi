use crate::menu::{ContextMenuExt, DropdownMenu, MenuItem};
use crate::{
    assets::icon,
    client::{Catalog, Client, Command},
    controls::{standard, tint},
    local_catalog::TrackFilter,
    model::timestamp,
    navigation::{Navigate, Route},
    theme::*,
};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};
use std::sync::Arc;
mod detail;
mod folders;
mod playlist;
mod roots;
pub struct LibraryView {
    client: Arc<Client>,
    catalog: Catalog,
    active: bool,
    playlist_duration: f64,
    playlist_index: Arc<crate::track_filter::SearchIndex>,
    playlist_filter: Entity<crate::track_filter::TrackFilter>,
    _playlist_filter: Subscription,
    scroll: crate::paged_list::PagedList,
    selected: Option<usize>,
    cover_revision: u64,
    likes_revision: u64,
    current: Option<String>,
    current_row: Option<usize>,
    search: Entity<InputState>,
    route: Route,
    albums: Entity<crate::collections::CollectionsView>,
    folder_path: Option<String>,
    folder_tree: crate::folders::TreeState,
    folder_focus: FocusHandle,
    folder_scroll: UniformListScrollHandle,
    detail_collapsed: bool,
    playlist: Option<crate::playlists::data::Detail>,
    playlist_lane: crate::latest_request::LatestRequest<String>,
    playlist_task: Option<Task<()>>,
    playlist_editor: Entity<crate::playlists::editor::PlaylistEditor>,
    roots: Entity<roots::RootManager>,
    _playlist_navigation: Subscription,
    _playlist_updates: Task<()>,
    _navigate: Subscription,
    _search: Subscription,
    _updates: Task<()>,
}
impl EventEmitter<Navigate> for LibraryView {}
impl LibraryView {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let playlist_filter = cx.new(|_| crate::track_filter::TrackFilter::default());
        let playlist_filter_sub = cx.subscribe(
            &playlist_filter,
            |this, filter, _: &crate::track_filter::Changed, cx| {
                if this.active
                    && this.playlist.is_some()
                    && matches!(this.route, Route::Playlist(_))
                {
                    this.catalog.visible = filter.read(cx).visible.clone();
                    this.current_row = this.current.as_ref().and_then(|id| {
                        this.catalog
                            .visible
                            .iter()
                            .position(|&i| &this.catalog.library.tracks[i].media_id == id)
                    });
                    cx.notify();
                }
            },
        );
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索"));
        let search_subscription = cx.subscribe(&search, |this, state, event, cx| {
            if matches!(event, InputEvent::Change) {
                if matches!(this.route, Route::Playlist(_)) {
                    this.filter_playlist(cx);
                    this.scroll.reset();
                    cx.notify();
                    return;
                }
                this.client.send(Command::Filter(TrackFilter {
                    query: state.read(cx).value().to_string(),
                    route: this.route.clone(),
                    folder_path: if this.route == Route::Folders {
                        this.folder_path.clone()
                    } else {
                        None
                    },
                }));
            }
        });
        let updates = client.updates.subscribe(
            crate::updates::CATALOG
                | crate::updates::TRACK
                | crate::updates::COVERS
                | crate::updates::LIKES,
        );
        let updates_task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if this.active {
                            this.sync_catalog(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let albums = cx.new(|cx| crate::collections::CollectionsView::new(client.clone(), cx));
        let playlist_editor =
            cx.new(|cx| crate::playlists::editor::PlaylistEditor::new(client.clone(), window, cx));
        let roots = cx.new(|cx| roots::RootManager::new(client.clone(), cx));
        let playlist_navigation = cx.subscribe(&playlist_editor, |_, _, event: &Navigate, cx| {
            cx.emit(Navigate(event.0.clone()))
        });
        let playlist_updates = client.updates.subscribe(crate::updates::PLAYLISTS);
        let playlist_updates_task = cx.spawn(async move |this, cx| {
            while playlist_updates.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.load_playlist(cx)).is_err() {
                    break;
                }
            }
        });
        let navigate = cx.subscribe(&albums, |_, _, event: &Navigate, cx| {
            cx.emit(Navigate(event.0.clone()))
        });
        Self {
            client,
            catalog: Catalog::default(),
            active: true,
            playlist_duration: 0.,
            playlist_index: Arc::default(),
            playlist_filter,
            _playlist_filter: playlist_filter_sub,
            scroll: crate::paged_list::PagedList::default(),
            selected: None,
            cover_revision: 0,
            likes_revision: 0,
            current: None,
            current_row: None,
            search,
            route: Route::Library,
            albums,
            folder_path: None,
            folder_tree: crate::folders::TreeState::default(),
            folder_focus: cx.focus_handle(),
            folder_scroll: UniformListScrollHandle::new(),
            detail_collapsed: false,
            playlist: None,
            playlist_lane: crate::latest_request::LatestRequest::default(),
            playlist_task: None,
            playlist_editor,
            roots,
            _playlist_navigation: playlist_navigation,
            _playlist_updates: playlist_updates_task,
            _navigate: navigate,
            _search: search_subscription,
            _updates: updates_task,
        }
    }
    fn sync_catalog(&mut self, cx: &mut Context<Self>) {
        let likes_revision = self.client.likes.snapshot().revision;
        if likes_revision != self.likes_revision {
            self.likes_revision = likes_revision;
            cx.notify();
        }
        let cover_revision = self.client.covers.revision();
        if cover_revision != self.cover_revision {
            self.cover_revision = cover_revision;
            cx.notify();
        }
        let next = self.client.catalog.lock().ok().map(|c| c.clone());
        let current = self
            .client
            .playback
            .lock()
            .ok()
            .and_then(|p| p.media_id.clone());
        let mut current_row_changed = current != self.current;
        if current_row_changed {
            self.current = current;
            cx.notify();
        }
        if let Some(mut next) = next
            && next.revision != self.catalog.revision
            && (next.filter.route == self.route || matches!(self.route, Route::Playlist(_)))
        {
            let mut folders_changed = !Arc::ptr_eq(&self.catalog.collections, &next.collections);
            if self.route == Route::Folders {
                let folders = &next.collections.folders;
                if self
                    .folder_path
                    .as_ref()
                    .is_none_or(|path| folders.get(path).is_none())
                {
                    let first = folders.nodes.first().map(|folder| folder.path.clone());
                    let changed = first != self.folder_path;
                    folders_changed |= changed;
                    self.folder_path = first;
                    self.folder_tree.reset(folders);
                    if changed {
                        self.client.send(Command::Filter(self.filter(cx)));
                    }
                }
            }
            if next.filter != self.filter(cx) {
                next.visible = Arc::new(Vec::new());
            }
            current_row_changed |= !Arc::ptr_eq(&self.catalog.visible, &next.visible)
                || !Arc::ptr_eq(&self.catalog.library, &next.library);
            if matches!(self.route, Route::Playlist(_)) {
                next.loading = self.catalog.loading;
                next.error = self.catalog.error.clone();
                next.visible = if Arc::ptr_eq(&self.catalog.library, &next.library) {
                    self.catalog.visible.clone()
                } else {
                    Arc::default()
                };
            }
            let library_changed = !Arc::ptr_eq(&self.catalog.library, &next.library);
            self.catalog = next;
            if matches!(self.route, Route::Playlist(_)) {
                if library_changed {
                    self.update_playlist_duration();
                }
                self.filter_playlist(cx);
            }
            if folders_changed {
                self.folder_tree.refresh(&self.catalog.collections.folders);
            }
            cx.notify();
        }
        if current_row_changed {
            self.current_row = self.current.as_ref().and_then(|id| {
                self.catalog
                    .visible
                    .iter()
                    .position(|&i| &self.catalog.library.tracks[i].media_id == id)
            });
        }
    }
    pub fn deactivate(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        self.active = false;
        self.roots.update(cx, |roots, cx| roots.dismiss(cx));
        self.playlist_lane.invalidate();
        self.playlist = None;
        self.playlist_index = Arc::default();
        self.playlist_filter
            .update(cx, |filter, cx| filter.configure(Arc::default(), "", cx));
        self.playlist_duration = 0.;
        self.catalog = Catalog::default();
        self.current_row = None;
        self.selected = None;
        self.folder_tree = Default::default();
    }
    pub fn configure(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if self.route == route {
            if !self.active {
                self.active = true;
                self.sync_catalog(cx);
                if matches!(route, Route::Playlist(_)) {
                    self.load_playlist(cx);
                } else {
                    self.client.send(Command::Filter(self.filter(cx)));
                }
                cx.notify();
            }
            return;
        }
        self.active = true;
        self.roots.update(cx, |roots, cx| roots.dismiss(cx));
        let same_artist = match (&self.route, &route) {
            (
                Route::Artist(a) | Route::ArtistAlbums(a),
                Route::Artist(b) | Route::ArtistAlbums(b),
            ) => a == b,
            _ => false,
        };
        if !same_artist {
            self.detail_collapsed = false;
        }
        if matches!(route, Route::ArtistAlbums(_)) {
            self.detail_collapsed = true;
        }
        self.route = route.clone();
        self.playlist_lane.invalidate();
        self.playlist = None;
        self.playlist_index = Arc::default();
        self.playlist_filter
            .update(cx, |filter, cx| filter.configure(Arc::default(), "", cx));
        self.playlist_duration = 0.;
        self.selected = None;
        self.catalog.visible = Arc::new(Vec::new());
        self.current_row = None;
        self.scroll.reset();
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.albums
            .update(cx, |view, cx| view.configure(route.clone(), cx));
        if matches!(route, Route::Playlist(_)) {
            if let Ok(catalog) = self.client.catalog.lock() {
                self.catalog = catalog.clone();
            }
            self.catalog.visible = Arc::new(Vec::new());
            self.load_playlist(cx);
        } else {
            self.sync_catalog(cx);
            self.client.send(Command::Filter(self.filter(cx)));
        }
        cx.notify();
    }
    fn filter(&self, cx: &App) -> TrackFilter {
        TrackFilter {
            route: self.route.clone(),
            query: self.search.read(cx).value().to_string(),
            folder_path: if self.route == Route::Folders {
                self.folder_path.clone()
            } else {
                None
            },
        }
    }
    fn show_albums(&self) -> bool {
        matches!(self.route, Route::ArtistAlbums(_))
    }
    fn manage_roots(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.roots.update(cx, |roots, cx| roots.open(window, cx));
    }
    fn play(&self, index: usize) {
        if let Some(track) = self.catalog.library.tracks.get(index) {
            self.client.send(Command::PlayLibrary {
                ids: self
                    .catalog
                    .visible
                    .iter()
                    .filter_map(|i| self.catalog.library.tracks.get(*i))
                    .map(|t| t.media_id.clone())
                    .collect::<Vec<_>>(),
                start: track.media_id.clone(),
            });
        }
    }
    fn enqueue_visible(&self) {
        let ids = self
            .catalog
            .visible
            .iter()
            .filter_map(|&i| self.catalog.library.tracks.get(i))
            .map(|track| track.media_id.clone())
            .collect();
        self.client.send(Command::EnqueueMedia(ids));
    }
}

impl LibraryView {
    fn metadata_link(
        &self,
        id: impl Into<ElementId>,
        text: String,
        route: Route,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .truncate()
            .cursor_pointer()
            .hover(|el| el.opacity(0.7))
            .child(crate::typography::label(text))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(Navigate(route.clone()));
            }))
    }
    fn heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let count = self.catalog.library.total_count;
        let size = self.catalog.library.total_size_bytes as f64 / 1048576.;
        div()
            .px(px(20.))
            .pt(px(8.))
            .pb(px(8.))
            .flex_shrink_0()
            .child(
                div()
                    .h(px(36.))
                    .mb(px(16.))
                    .flex()
                    .items_start()
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(30.))
                            .line_height(px(36.))
                            .font_weight(FontWeight::BOLD)
                            .child(crate::typography::label("音乐库")),
                    )
                    .when(count > 0, |el| {
                        el.child(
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
                                            icon("曲目数量", 14., crate::theme::colors(cx).muted)
                                                .opacity(0.5),
                                        )
                                        .child(format!("共 {count} 首")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .child(
                                            icon("资料库大小", 14., crate::theme::colors(cx).muted)
                                                .opacity(0.5),
                                        )
                                        .child(format!("{size:.1} MB")),
                                ),
                        )
                    }),
            )
            .child(self.actions(window, cx))
    }

    fn actions(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let count = self.catalog.visible.len();
        let disabled = count == 0 || self.show_albums();
        let view = cx.entity().downgrade();
        let is_library = self.route == Route::Library;
        let is_playlist = matches!(self.route, Route::Playlist(_));
        div()
            .h(px(36.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                crate::controls::ActionButton::labeled("play-all", "播放全部", "播放", 36.)
                    .tonal(crate::theme::colors(cx).accent)
                    .round()
                    .glyph(18.)
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, _, _| {
                        if let Some(index) = this.catalog.visible.first() {
                            this.play(*index);
                        }
                    })),
            )
            .when(is_library, |el| {
                el.child(
                    circle("refresh", "刷新", 36., crate::theme::colors(cx).ink)
                        .glyph(18.)
                        .fill(0.12)
                        .hover_fill(0.18)
                        .disabled(self.catalog.loading)
                        .on_click(cx.listener(|this, _, _, _| this.client.send(Command::Library))),
                )
                .child(
                    crate::controls::ActionButton::labeled(
                        "library-roots",
                        "目录管理",
                        "本地目录管理",
                        36.,
                    )
                    .fill(0.12)
                    .hover_fill(0.18)
                    .on_click(cx.listener(|this, _, window, cx| this.manage_roots(window, cx))),
                )
            })
            .child(
                circle("library-more", "更多", 36., crate::theme::colors(cx).ink)
                    .disabled(disabled && !is_playlist)
                    .glyph(18.)
                    .fill(0.12)
                    .hover_fill(0.18)
                    .dropdown_menu(move |menu, _, _| {
                        let enqueue = view.clone();
                        let mut menu =
                            menu.item(MenuItem::new("加入播放队列").disabled(disabled).on_click(
                                move |_, _, cx| {
                                    let _ = enqueue.update(cx, |this, _| {
                                        this.enqueue_visible();
                                    });
                                },
                            ));
                        if is_library {
                            let view = view.clone();
                            menu = menu
                                .separator()
                                .item(MenuItem::new("本地目录管理").on_click(
                                    move |_, window, cx| {
                                        let _ = view
                                            .update(cx, |this, cx| this.manage_roots(window, cx));
                                    },
                                ));
                        }
                        if is_playlist {
                            let refresh = view.clone();
                            let edit = view.clone();
                            let delete = view.clone();
                            menu = menu
                                .separator()
                                .item(MenuItem::new("编辑歌单").on_click(move |_, window, cx| {
                                    let _ = edit.update(cx, |this, cx| {
                                        this.edit_playlist(false, window, cx)
                                    });
                                }))
                                .item(MenuItem::new("删除歌单").on_click(move |_, window, cx| {
                                    let _ = delete.update(cx, |this, cx| {
                                        this.edit_playlist(true, window, cx)
                                    });
                                }))
                                .separator()
                                .item(MenuItem::new("刷新").on_click(move |_, _, cx| {
                                    let _ = refresh.update(cx, |this, cx| this.load_playlist(cx));
                                }));
                        }
                        menu
                    }),
            )
            .child(div().flex_1())
            .child(crate::filter_input::filter_input(
                "library-filter",
                &self.search,
                self.show_albums(),
                window,
                cx,
            ))
    }

    fn row(&self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let index = *self.catalog.visible.get(row)?;
        let track = self.catalog.library.tracks.get(index)?;
        let current = self.current.as_ref() == Some(&track.media_id);
        let artwork = self
            .client
            .covers
            .get(&track.media_id, crate::track_row::cover_edge(cx), window)
            .map(|image| img(image).size_full().rounded(px(8.)).into_any_element())
            .unwrap_or_else(|| cover(crate::track_row::cover_edge(cx), 8.).into_any_element());
        let client = self.client.clone();
        let library = self.catalog.library.clone();
        let view = cx.entity().downgrade();
        let subtitle = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .when_some(track.quality(), |el, quality| {
                el.child(crate::track_row::quality_tag(
                    quality,
                    crate::theme::colors(cx).muted,
                ))
            })
            .child(self.metadata_link(
                ("track-artist", track.track_key),
                track.artist.clone().unwrap_or_else(|| "未知歌手".into()),
                Route::Artist(crate::local_catalog::artist(track).into()),
                cx,
            ));
        let album = (!matches!(self.route, Route::Album(_))).then(|| {
            self.metadata_link(
                ("track-album", track.track_key),
                track.album.clone().unwrap_or_else(|| "未知专辑".into()),
                Route::Album(crate::local_catalog::album(track).into()),
                cx,
            )
            .into_any_element()
        });
        let play = cx.listener(move |this, _, _, _| this.play(index));
        Some(
            crate::track_row::TrackRow {
                like: crate::likes::button(
                    ("local-like", track.track_key),
                    &self.client,
                    Some(&track.media_id),
                    28.,
                    20.,
                    crate::theme::colors(cx).accent,
                )
                .into_any_element(),
                id: ("track", track.track_key).into(),
                number: row + 1,
                current,
                title: crate::typography::label(track.label().to_owned()).into_any_element(),
                subtitle: subtitle.into_any_element(),
                album,
                artwork,
                duration: timestamp(track.duration_secs.unwrap_or(0.)),
                size: (self.route != Route::Folders).then(|| {
                    track
                        .size_bytes
                        .map(|n| format!("{:.1} MB", n as f64 / 1048576.))
                        .unwrap_or_default()
                }),
            }
            .render(window, cx, play)
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.selected = Some(index);
                if event.click_count() == 2 {
                    this.play(index);
                }
                cx.notify();
            }))
            .context_menu(move |menu, _, _| {
                let track = &library.tracks[index];
                let view = view.clone();
                let client = client.clone();
                let media_id = track.media_id.clone();
                let text = format!(
                    "{} - {}",
                    track.label(),
                    track.artist.as_deref().unwrap_or("未知艺术家")
                );
                menu.min_w(px(130.))
                    .label(track.label().to_owned())
                    .item(MenuItem::new("播放").on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, _| this.play(index));
                    }))
                    .item(MenuItem::new("加入播放队列").on_click(move |_, _, _| {
                        client.send(Command::EnqueueMedia(vec![media_id.clone()]));
                    }))
                    .separator()
                    .item(MenuItem::new("复制歌曲信息").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    }))
            })
            .into_any_element(),
        )
    }
}

impl LibraryView {
    fn track_list(&mut self, cx: &mut Context<Self>) -> Div {
        let empty = self.catalog.library.tracks.is_empty();
        let count = self.catalog.visible.len();
        if matches!(self.route, Route::Playlist(_)) && count == 0 {
            if let Some(error) = self.catalog.error.clone() {
                return div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_col()
                    .gap(px(12.))
                    .child(error)
                    .child(
                        crate::controls::ActionButton::labeled(
                            "playlist-detail-retry",
                            "重试",
                            "刷新",
                            32.,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.load_playlist(cx))),
                    );
            }
            return if self.search.read(cx).value().is_empty() {
                crate::surface::no_songs(self.catalog.loading, cx)
            } else {
                crate::surface::no_matching_songs(cx)
            };
        }
        self.scroll
            .sync(count, 1, px(crate::track_row::row_height(cx)));
        let observer = self.scroll.observe(cx, |this, y, cx| {
            if matches!(
                this.route,
                Route::Artist(_) | Route::Album(_) | Route::Playlist(_)
            ) {
                let collapsed = y > px(10.);
                if this.detail_collapsed != collapsed {
                    this.detail_collapsed = collapsed;
                    cx.notify();
                }
            }
        });
        div()
            .relative()
            .child(observer)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when_some(self.catalog.error.as_ref(), |el, error| {
                el.child(div().p_3().text_color(rgb(0xb33636)).child(error.clone()))
            })
            .when(empty && !self.show_albums(), |el| {
                el.child(
                    div().flex_1().flex().items_center().justify_center().child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                            .child(
                                icon("曲目数量", 48., crate::theme::colors(cx).muted)
                                    .opacity(0.15)
                                    .mb(px(12.)),
                            )
                            .child(div().mb(px(4.)).child(if self.catalog.loading {
                                "正在读取音乐库…"
                            } else {
                                "音乐库为空"
                            }))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .opacity(0.7)
                                    .mb(px(16.))
                                    .child("添加音乐文件夹开始使用"),
                            )
                            .child(
                                gpui_kit::base::Button::new("scan")
                                    .h(px(36.))
                                    .px(px(14.))
                                    .rounded(px(6.))
                                    .bg(tint(crate::theme::colors(cx).accent, 0.16))
                                    .text_color(rgb(crate::theme::colors(cx).accent))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .cursor_pointer()
                                    .child(icon(
                                        "本地目录管理",
                                        18.,
                                        crate::theme::colors(cx).accent,
                                    ))
                                    .child("添加文件夹")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.manage_roots(window, cx)
                                    })),
                            ),
                    ),
                )
            })
            .when(!empty && !self.show_albums(), |el| {
                el.child(
                    div()
                        .h(px(40.))
                        .px(px(26.))
                        .pr(px(44.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .text_color(tint(crate::theme::colors(cx).muted, 0.6))
                        .child(div().w(px(32.)).text_center().child("#"))
                        .child(div().flex_1().child("标题"))
                        .when(!matches!(self.route, Route::Album(_)), |el| {
                            el.child(div().flex_1().child("专辑"))
                        })
                        .child(div().w(px(48.)).text_center().child("操作"))
                        .child(div().w(px(64.)).text_center().child("时长"))
                        .when(self.route != Route::Folders, |el| {
                            el.child(div().w(px(64.)).text_center().child("大小"))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .pr(px(6.))
                        .child(
                            self.scroll
                                .render("library-list", cx, move |this, row, window, cx| {
                                    if row == count {
                                        crate::paged_list::footer("没有更多了 ~", cx)
                                            .into_any_element()
                                    } else {
                                        this.row(row, window, cx)
                                            .unwrap_or_else(|| div().into_any_element())
                                    }
                                })
                                .h_full()
                                .min_h_0(),
                        )
                        .child(crate::controls::scrollbar(
                            &self.scroll.handle,
                            crate::theme::colors(cx).ink,
                        ))
                        .when(self.catalog.visible.is_empty(), |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                                    .child("暂无数据"),
                            )
                        })
                        .when(self.current_row.is_some(), |el| {
                            el.child(
                                div().absolute().right(px(26.)).bottom(px(20.)).child(
                                    circle(
                                        "library-locate",
                                        "定位当前",
                                        40.,
                                        crate::theme::colors(cx).accent,
                                    )
                                    .glyph(20.)
                                    .bg(rgb(crate::theme::colors(cx).panel))
                                    .border_1()
                                    .border_color(tint(crate::theme::colors(cx).accent, 0.3))
                                    .shadow_lg()
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if let Some(index) = this.current_row {
                                                this.scroll
                                                    .handle
                                                    .scroll_to_item(index, ScrollStrategy::Center);
                                                cx.notify();
                                            }
                                        },
                                    )),
                                ),
                            )
                        }),
                )
            })
    }
}

impl Render for LibraryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::LIBRARY);
        let mut page = div().size_full().min_h_0().flex().flex_col();
        if self.route == Route::Folders {
            page = page.child(self.folder_heading(cx)).child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.folder_tree(window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(self.folder_toolbar(cx))
                            .child(self.track_list(cx)),
                    ),
            );
        } else {
            page = page.child(if self.route == Route::Library {
                self.heading(window, cx)
            } else if matches!(self.route, Route::Playlist(_)) {
                self.playlist_heading(window, cx)
            } else {
                self.detail_heading(window, cx)
            });
            page = if self.show_albums() {
                page.child(self.albums.clone())
            } else {
                page.child(self.track_list(cx))
            };
        }
        page.child(self.playlist_editor.clone())
            .child(self.roots.clone())
    }
}
