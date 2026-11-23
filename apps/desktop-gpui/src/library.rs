use crate::menu::{ContextMenuExt, DropdownMenu, MenuItem};
use crate::theme::tokens;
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
mod batch;
mod detail;
mod drag;
mod folders;
mod playlist;
mod roots;
pub struct LibraryView {
    row_actions: Entity<crate::list_actions::ListActions>,
    client: Arc<Client>,
    catalog: Catalog,
    active: bool,
    playlist_duration: f64,
    playlist_index: Arc<crate::track_filter::SearchIndex>,
    playlist_filter: Entity<crate::track_filter::TrackFilter>,
    album_layout: Arc<crate::track_filter::album::Layout>,
    _playlist_filter: Subscription,
    scroll: crate::paged_list::PagedList,
    selection: crate::selection::Selection<u64>,
    picker: Entity<crate::playlist_picker::PlaylistPicker>,
    mutation: Option<Task<()>>,
    confirm: Vec<(String, String)>,
    confirm_operation: Option<crate::local_actions::Operation>,
    confirm_focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
    refresh: Option<Task<()>>,
    drag: drag::State,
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
probe_content!(LibraryView, |view| {
    let playlist = matches!(view.route, Route::Playlist(_));
    (
        view.catalog.loading || (playlist && view.playlist_task.is_some()),
        view.catalog.error.is_some(),
        if playlist {
            view.playlist
                .as_ref()
                .is_some_and(|playlist| !playlist.ids.is_empty())
        } else {
            !view.catalog.library.tracks.is_empty()
        },
    )
});
impl LibraryView {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let playlist_filter = cx.new(|_| crate::track_filter::TrackFilter::default());
        let playlist_filter_sub = cx.subscribe(
            &playlist_filter,
            |this, filter, _: &crate::track_filter::Changed, cx| {
                if this.active {
                    this.catalog.visible = filter.read(cx).visible.clone();
                    this.album_layout = filter.read(cx).album.clone();
                    this.summarize_selection();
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
        let search = cx.new(|cx| crate::text_input::localized_state("assets.search", window, cx));
        let search_subscription = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter_playlist(cx);
                this.scroll.reset();
                cx.notify();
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
            row_actions: cx
                .new(|cx| crate::list_actions::ListActions::new(client.clone(), window, cx)),
            client: client.clone(),
            catalog: Catalog::default(),
            active: true,
            playlist_duration: 0.,
            playlist_index: Arc::default(),
            playlist_filter,
            album_layout: Arc::default(),
            _playlist_filter: playlist_filter_sub,
            scroll: crate::paged_list::PagedList::default(),
            selection: Default::default(),
            picker: cx
                .new(|cx| crate::playlist_picker::PlaylistPicker::new(client.clone(), window, cx)),
            mutation: None,
            confirm: vec![],
            confirm_operation: None,
            confirm_focus: cx.focus_handle(),
            restore_focus: None,
            refresh: None,
            drag: Default::default(),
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
                        self.playlist_index = Arc::default();
                    }
                }
            }
            current_row_changed |= !Arc::ptr_eq(&self.catalog.visible, &next.visible)
                || !Arc::ptr_eq(&self.catalog.library, &next.library);
            {
                if matches!(self.route, Route::Playlist(_)) {
                    next.loading = self.catalog.loading;
                    next.error = self.catalog.error.clone();
                }
                next.visible = if Arc::ptr_eq(&self.catalog.library, &next.library) {
                    self.catalog.visible.clone()
                } else {
                    Arc::default()
                };
            }
            let library_changed = !Arc::ptr_eq(&self.catalog.library, &next.library);
            self.retain_selection(&next);
            self.catalog = next;
            if library_changed || folders_changed {
                self.rebuild_index(cx);
            }
            self.filter_playlist(cx);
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
        self.selection.exit();
        self.drag.auto.stop();
        self.drag.gap = None;
        self.confirm.clear();
        self.confirm_operation = None;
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
                    self.rebuild_index(cx);
                    self.filter_playlist(cx);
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
        self.selection.exit();
        self.drag.auto.stop();
        self.drag.gap = None;
        self.confirm.clear();
        self.confirm_operation = None;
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
            self.rebuild_index(cx);
            self.filter_playlist(cx);
        }
        cx.notify();
    }
    fn filter(&self, _cx: &App) -> TrackFilter {
        TrackFilter {
            route: self.route.clone(),
            query: String::new(),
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
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.selection.active {
                    cx.stop_propagation();
                    cx.emit(Navigate(route.clone()));
                }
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
                            .child(crate::typography::label(crate::tr!("assets.library"))),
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
                                            icon(
                                                "assets.tracks",
                                                14.,
                                                crate::theme::colors(cx).muted,
                                            )
                                            .opacity(0.5),
                                        )
                                        .child(crate::tf!("daily.songs", count = count)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .child(
                                            icon(
                                                "assets.library_size",
                                                14.,
                                                crate::theme::colors(cx).muted,
                                            )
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
                crate::controls::ActionButton::labeled(
                    "play-all",
                    crate::tr!("cloud.play_all"),
                    "assets.play",
                    36.,
                )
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
            .when(self.refresh.is_some(), |el| {
                el.child(crate::typography::label(crate::tr!("library.scanning_312")))
            })
            .when(is_library, |el| {
                el.child(
                    circle(
                        "refresh",
                        if self.refresh.is_some() {
                            "library.refreshing"
                        } else {
                            "assets.refresh"
                        },
                        36.,
                        crate::theme::colors(cx).ink,
                    )
                    .glyph(18.)
                    .fill(0.12)
                    .hover_fill(0.18)
                    .disabled(self.refresh.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_library(cx))),
                )
                .child(
                    crate::controls::ActionButton::labeled(
                        "library-roots",
                        crate::tr!("library.manage_folders"),
                        "assets.manage_music_folders",
                        36.,
                    )
                    .fill(0.12)
                    .hover_fill(0.18)
                    .on_click(cx.listener(|this, _, window, cx| this.manage_roots(window, cx))),
                )
            })
            .child(
                circle(
                    "library-more",
                    "assets.more",
                    36.,
                    crate::theme::colors(cx).ink,
                )
                .disabled(disabled && !is_playlist)
                .glyph(18.)
                .fill(0.12)
                .hover_fill(0.18)
                .dropdown_menu(move |menu, _, _| {
                    let enqueue = view.clone();
                    let batch = view.clone();
                    let menu = menu.item(
                        MenuItem::new(crate::tr!("cloud.batch_manage"))
                            .disabled(disabled)
                            .on_click(move |_, _, cx| {
                                let _ = batch.update(cx, |this, cx| {
                                    this.selection.enter();
                                    cx.notify();
                                });
                            }),
                    );
                    let mut menu = menu.item(
                        MenuItem::new(crate::tr!("library.add_to_play_queue"))
                            .disabled(disabled)
                            .on_click(move |_, _, cx| {
                                let _ = enqueue.update(cx, |this, _| {
                                    this.enqueue_visible();
                                });
                            }),
                    );
                    if is_library {
                        let view = view.clone();
                        menu = menu.separator().item(
                            MenuItem::new(crate::tr!("assets.manage_music_folders")).on_click(
                                move |_, window, cx| {
                                    let _ =
                                        view.update(cx, |this, cx| this.manage_roots(window, cx));
                                },
                            ),
                        );
                    }
                    if is_playlist {
                        let refresh = view.clone();
                        let edit = view.clone();
                        let delete = view.clone();
                        menu = menu
                            .separator()
                            .item(MenuItem::new(crate::tr!("library.edit_playlist")).on_click(
                                move |_, window, cx| {
                                    let _ = edit.update(cx, |this, cx| {
                                        this.edit_playlist(false, window, cx)
                                    });
                                },
                            ))
                            .item(
                                MenuItem::new(crate::tr!("library.delete_playlist")).on_click(
                                    move |_, window, cx| {
                                        let _ = delete.update(cx, |this, cx| {
                                            this.edit_playlist(true, window, cx)
                                        });
                                    },
                                ),
                            )
                            .separator()
                            .item(MenuItem::new(crate::tr!("assets.refresh")).on_click(
                                move |_, _, cx| {
                                    let _ = refresh.update(cx, |this, cx| this.load_playlist(cx));
                                },
                            ));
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
        let client = self.client.clone();
        let mut target = crate::list_actions::Target::local(track);
        if let Route::Playlist(id) = &self.route {
            target.playlist = Some(id.clone());
        }
        let actions = self.row_actions.downgrade();
        let view = cx.entity().downgrade();
        let artist = self
            .metadata_link(
                ("track-artist", track.track_key),
                crate::local_catalog::artist(track).into(),
                Route::Artist(crate::local_catalog::artist(track).into()),
                cx,
            )
            .into_any_element();
        let album = (!matches!(self.route, Route::Album(_))).then(|| {
            self.metadata_link(
                ("track-album", track.track_key),
                track
                    .album
                    .clone()
                    .unwrap_or_else(|| crate::tr!("library.unknown_album").into()),
                Route::Album(crate::local_catalog::album(track).into()),
                cx,
            )
            .into_any_element()
        });
        let key = track.track_key;
        let play = cx.listener(move |this, _, _, cx| {
            if this.selection.active {
                this.selection.toggle_visible(key);
                cx.notify();
            } else {
                this.play(index);
            }
        });
        Some(
            self.drag_row(
                crate::local_track::presentation(
                    track,
                    &self.client,
                    crate::local_track::Options {
                        id: ("track", track.track_key).into(),
                        number: self
                            .album_layout
                            .numbers
                            .get(row)
                            .copied()
                            .unwrap_or(row + 1),
                        current,
                        size: self.route != Route::Folders,
                    },
                    artist,
                    album,
                    window,
                    cx,
                )
                .render_selection(
                    self.selection.active.then(|| self.selection.contains(key)),
                    window,
                    cx,
                    play,
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    if this.selection.active {
                        this.selection.toggle_visible(key);
                    } else if event.click_count() == 2 {
                        this.play(index);
                    }
                    cx.notify();
                })),
                index,
                cx,
            )
            .context_menu(move |menu, _, cx| {
                let view = view.clone();
                crate::list_actions::menu(menu, target.clone(), client.clone(), actions.clone(), cx)
                    .item(MenuItem::new(crate::tr!("library.batch_actions")).on_click(
                        move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.selection.enter();
                                this.selection.toggle_visible(key);
                                cx.notify();
                            });
                        },
                    ))
            })
            .into_any_element(),
        )
    }
}

impl LibraryView {
    fn track_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if !cx.has_active_drag() {
            self.drag.gap = None;
            self.drag.auto.stop();
        }
        let drop_top = self.drag.gap.map(|gap| {
            px(gap as f32 * crate::track_row::row_height(cx)) + self.scroll.handle.offset().y
        });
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
                            crate::tr!("cloud.retry"),
                            "assets.refresh",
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
        self.scroll.sync_sections(
            count,
            px(crate::track_row::row_height(cx)),
            &self.album_layout.headers,
        );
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
                el.child(
                    div()
                        .p_3()
                        .text_color(rgb(tokens::ERROR))
                        .child(error.clone()),
                )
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
                                icon("assets.tracks", 48., crate::theme::colors(cx).muted)
                                    .opacity(0.15)
                                    .mb(px(12.)),
                            )
                            .child(div().mb(px(4.)).child(if self.catalog.loading {
                                crate::tr!("collections.reading_your_music_library")
                            } else {
                                crate::tr!("library.library_is_empty")
                            }))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .opacity(0.7)
                                    .mb(px(16.))
                                    .child(crate::tr!("library.add_a_music_folder_to_get_started")),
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
                                        "assets.manage_music_folders",
                                        18.,
                                        crate::theme::colors(cx).accent,
                                    ))
                                    .child(crate::tr!("library.add_folder"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.manage_roots(window, cx)
                                    })),
                            ),
                    ),
                )
            })
            .when(!empty && !self.show_albums(), |el| {
                el.child(if self.selection.active {
                    self.batch_toolbar(window, cx)
                } else {
                    crate::track_row::heading_with(
                        !matches!(self.route, Route::Album(_)),
                        self.route != Route::Folders,
                        crate::track_sort::trigger(
                            self.sort_scope(),
                            false,
                            Self::sort_changed,
                            cx,
                        ),
                        cx,
                    )
                })
                .child(
                    div()
                        .id("playlist-drop-surface")
                        .on_drag_move(cx.listener(
                            |this, event: &DragMoveEvent<drag::Drag>, _, cx| {
                                this.drag_move(event, cx)
                            },
                        ))
                        .on_drop(
                            cx.listener(|this, event: &drag::Drag, _, cx| {
                                this.drop_track(event, cx)
                            }),
                        )
                        .capture_any_mouse_up(cx.listener(|this, _, _, _| this.drag.auto.stop()))
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .pr(px(6.))
                        .child(
                            self.scroll
                                .render("library-list", cx, move |this, row, window, cx| {
                                    if row == count {
                                        crate::paged_list::footer(crate::tr!("cloud.no_more"), cx)
                                            .into_any_element()
                                    } else {
                                        let track = this
                                            .row(row, window, cx)
                                            .unwrap_or_else(|| div().into_any_element());
                                        this.album_layout.wrap(row, track, cx)
                                    }
                                })
                                .h_full()
                                .min_h_0(),
                        )
                        .when_some(drop_top, |el, top| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(top)
                                    .left(px(14.))
                                    .right(px(14.))
                                    .h(px(2.))
                                    .bg(rgb(crate::theme::colors(cx).accent)),
                            )
                        })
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
                                    .child(crate::tr!("library.no_data")),
                            )
                        })
                        .when(self.current_row.is_some() && !self.selection.active, |el| {
                            el.child(
                                div().absolute().right(px(26.)).bottom(px(20.)).child(
                                    circle(
                                        "library-locate",
                                        "assets.locate_current_track",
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
                            .child(self.track_list(window, cx)),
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
                page.child(self.track_list(window, cx))
            };
        }
        page.child(self.row_actions.clone())
            .child(self.picker.clone())
            .child(self.deletion_dialog(cx))
            .child(self.playlist_editor.clone())
            .child(self.roots.clone())
    }
}
