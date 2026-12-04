//! Track-list interaction owns filtering, selection, virtual rows and mutations.
use crate::menu::ContextMenuExt;
use crate::theme::tokens;
use crate::{
    assets::{Icon, icon},
    controls::tint,
    modal::FocusRestore,
    navigation::{Navigate, Route},
    service_adapter::{Client, Command, state::Snapshot},
    theme::*,
};
use gpui_kit::{component::input::InputState, prelude::FluentBuilder, *};
use std::sync::Arc;
mod batch;
mod drag;

pub(super) enum Event {
    ReloadPlaylist,
    ManageRoots,
    CollapseDetail(bool),
}

pub(super) struct Tracks {
    client: Arc<Client>,
    snapshot: Arc<Snapshot>,
    route: Route,
    active: bool,
    visible: Arc<Vec<usize>>,
    track_index: Arc<crate::track_filter::SearchIndex>,
    scope: Option<crate::local_catalog::TrackScope>,
    scope_revision: u64,
    restriction: Option<crate::track_filter::IndexRestriction>,
    track_filter: Entity<crate::track_filter::TrackFilter>,
    album_layout: Arc<crate::track_filter::album::Layout>,
    _track_filter: Subscription,
    scroll: crate::paged_list::PagedList,
    selection: crate::selection::Selection<i64>,
    row_actions: Entity<crate::list_actions::ListActions>,
    mutation: Option<Task<()>>,
    confirm: Option<batch::PendingConfirmation>,
    confirm_focus: FocusHandle,
    restore_focus: FocusRestore,
    drag: drag::State,
    current_row: Option<usize>,
    search: Entity<InputState>,
    _search: Subscription,
    playlist: Arc<super::playlist::source::Snapshot>,
}
impl EventEmitter<Navigate> for Tracks {}
impl EventEmitter<Event> for Tracks {}
impl Tracks {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let track_filter = cx.new(|cx| crate::track_filter::TrackFilter::new(window, cx));
        let search = track_filter.read(cx).input.clone();
        let subscription = cx.subscribe(
            &track_filter,
            |this, filter, _: &crate::track_filter::Changed, cx| {
                if this.active {
                    this.visible = filter.read(cx).visible.clone();
                    this.album_layout = filter.read(cx).album.clone();
                    this.summarize_selection();
                    this.update_current_row();
                    cx.notify();
                }
            },
        );
        let search_subscription = cx.subscribe(
            &track_filter,
            |this, _, _: &crate::track_filter::QueryChanged, cx| {
                this.scroll.reset();
                cx.notify();
            },
        );
        Self {
            row_actions: cx.new(|cx| crate::list_actions::ListActions::new(client.clone(), cx)),
            snapshot: client.state.snapshot(),
            client,
            route: Route::Library,
            active: true,
            visible: Arc::default(),
            track_index: Arc::default(),
            scope: None,
            scope_revision: 0,
            restriction: None,
            track_filter,
            album_layout: Arc::default(),
            _track_filter: subscription,
            scroll: Default::default(),
            selection: Default::default(),
            mutation: None,
            confirm: None,
            confirm_focus: cx.focus_handle(),
            restore_focus: FocusRestore::default(),
            drag: Default::default(),
            current_row: None,
            search,
            _search: search_subscription,
            playlist: Arc::default(),
        }
    }

    pub fn configure(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        self.clear(cx);
        self.route = route;
        self.scroll.reset();
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
    }

    pub fn activate(&mut self) {
        self.active = true;
    }

    pub fn deactivate(&mut self, cx: &mut Context<Self>) {
        self.active = false;
        self.clear(cx);
        self.snapshot = Arc::default();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.track_index = Arc::default();
        self.scope = None;
        self.restriction = None;
        self.track_filter
            .update(cx, |filter, cx| filter.configure(Arc::default(), cx));
        self.playlist = Arc::default();
        self.selection.exit();
        self.drag.auto.stop();
        self.drag.gap = None;
        self.confirm = None;
        self.visible = Arc::default();
        self.current_row = None;
    }

    pub fn accept(
        &mut self,
        snapshot: Arc<Snapshot>,
        index: Arc<crate::track_filter::SearchIndex>,
        scope: Option<crate::local_catalog::TrackScope>,
        restriction: Option<crate::track_filter::IndexRestriction>,
        playlist: Arc<super::playlist::source::Snapshot>,
        cx: &mut Context<Self>,
    ) {
        let changed = !Arc::ptr_eq(&self.track_index, &index);
        let scope_changed = self.scope != scope
            || !Arc::ptr_eq(&self.snapshot.catalog.library, &snapshot.catalog.library);
        if scope_changed {
            self.scope_revision = self.scope_revision.wrapping_add(1);
        }
        let playing_changed = self.snapshot.playback.media_id != snapshot.playback.media_id;
        self.retain_selection(&snapshot.catalog);
        self.snapshot = snapshot;
        self.playlist = playlist;
        self.scope = scope;
        self.restriction = restriction;
        if changed || scope_changed {
            // Never interpret old indices against a replaced catalog.
            self.visible = Arc::default();
            self.current_row = None;
            self.track_index = index;
            if let Some(detail) = &self.playlist.detail {
                self.selection
                    .retain_available(detail.ids.iter().filter_map(|id| {
                        self.snapshot
                            .catalog
                            .collections
                            .media_indices
                            .get(id)
                            .map(|&i| self.snapshot.catalog.library.tracks[i].track_key)
                    }));
            }
            self.filter_tracks(cx);
        }
        if changed || playing_changed {
            self.update_current_row();
        }
        cx.notify();
    }

    pub fn sync_snapshot(&mut self, snapshot: Arc<Snapshot>, cx: &mut Context<Self>) {
        let changed = self.snapshot.playback.media_id != snapshot.playback.media_id;
        self.snapshot = snapshot;
        if changed {
            self.update_current_row();
        }
        cx.notify();
    }

    fn update_current_row(&mut self) {
        self.current_row = self.snapshot.playback.media_id.as_ref().and_then(|id| {
            self.visible
                .iter()
                .position(|&i| &self.snapshot.catalog.library.tracks[i].media_id == id)
        });
    }

    pub fn search(&self) -> Entity<InputState> {
        self.search.clone()
    }
    pub fn is_empty(&self) -> bool {
        self.visible.is_empty()
    }
    pub fn enter_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.enter();
        cx.notify();
    }
    pub fn play_all(&self) {
        if let Some(&index) = self.visible.first() {
            self.play(index);
        }
    }

    /// Mount dialogs at page level so album tabs and empty-list layouts do not
    /// change their lifetime or their containing layout.
    pub fn overlays(&self, cx: &mut Context<Self>) -> [AnyElement; 2] {
        [
            self.row_actions.clone().into_any_element(),
            self.deletion_dialog(cx).into_any_element(),
        ]
    }

    fn loading(&self) -> bool {
        if matches!(self.route, Route::Playlist(_)) {
            self.playlist.loading
        } else {
            self.snapshot.catalog.status.loading()
        }
    }
    fn error(&self) -> Option<&crate::i18n::Message> {
        if matches!(self.route, Route::Playlist(_)) {
            self.playlist.error.as_ref()
        } else {
            self.snapshot.catalog.status.error.as_ref()
        }
    }
    fn show_albums(&self) -> bool {
        matches!(self.route, Route::ArtistAlbums(_))
    }
    fn play(&self, index: usize) {
        if let Some(track) = self.snapshot.catalog.library.tracks.get(index) {
            self.client.send(Command::PlayLibrary {
                ids: self
                    .visible
                    .iter()
                    .filter_map(|i| self.snapshot.catalog.library.tracks.get(*i))
                    .map(|t| t.media_id.clone())
                    .collect::<Vec<_>>(),
                start: track.media_id.clone(),
            });
        }
    }
    pub fn enqueue_visible(&self) {
        let ids = self
            .visible
            .iter()
            .filter_map(|&i| self.snapshot.catalog.library.tracks.get(i))
            .map(|track| track.media_id.clone())
            .collect();
        self.client.send(Command::EnqueueMedia(ids));
    }
    pub(super) fn filter_tracks(&mut self, cx: &mut Context<Self>) {
        let sort = crate::track_sort::preference(self.sort_scope(), false, cx);
        let scope_revision = self.scope.as_ref().map(|_| self.scope_revision);
        let local_album = self
            .scope
            .as_ref()
            .is_some_and(|scope| matches!(scope.route, Route::Album(_)));
        let (visible, album) = self.track_filter.update(cx, |filter, cx| {
            match &self.restriction {
                Some(restriction) => filter.configure_sorted_with_restriction(
                    self.track_index.clone(),
                    sort,
                    restriction.clone(),
                    scope_revision,
                    local_album,
                    cx,
                ),
                _ => filter.configure_sorted(self.track_index.clone(), sort, cx),
            }
            (filter.visible.clone(), filter.album.clone())
        });
        self.visible = visible;
        self.album_layout = album;
        self.summarize_selection();
        self.update_current_row();
    }
    pub(super) fn sort_scope(&self) -> &'static str {
        match self.route {
            Route::Playlist(_) => "playlist",
            Route::Album(_) => "album",
            Route::Artist(_) | Route::ArtistAlbums(_) => "artist",
            Route::Folders => "folder",
            _ => "library",
        }
    }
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
    fn row(&self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let index = *self.visible.get(row)?;
        let track = self.snapshot.catalog.library.tracks.get(index)?;
        let current = self.snapshot.playback.media_id.as_ref() == Some(&track.media_id);
        let client = self.client.clone();
        let menu_catalog = self.snapshot.catalog.library.clone();
        let playlist = match &self.route {
            Route::Playlist(id) => Some(id.clone()),
            _ => None,
        };
        let actions = self.row_actions.downgrade();
        let artist = self
            .metadata_link(
                (
                    "track-artist",
                    crate::local_track::element_key(track.track_key),
                ),
                crate::local_catalog::artist_credit(track).into(),
                Route::Artist(crate::local_catalog::artist_credit(track).into()),
                cx,
            )
            .into_any_element();
        let album = (!matches!(self.route, Route::Album(_))).then(|| {
            self.metadata_link(
                (
                    "track-album",
                    crate::local_track::element_key(track.track_key),
                ),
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
            } else if let Some(scope) = this.client.row_play_scope(current, cx) {
                match scope {
                    crate::preferences::PlayScope::Track => {
                        this.client.send(Command::PlayMediaNow(
                            this.snapshot.catalog.library.tracks[index].media_id.clone(),
                        ))
                    }
                    crate::preferences::PlayScope::List => this.play(index),
                }
            }
        });
        Some(
            self.drag_row(
                crate::local_track::presentation(
                    track,
                    &self.client,
                    crate::local_track::Options {
                        id: ("track", crate::local_track::element_key(track.track_key)).into(),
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
                let mut target = crate::list_actions::Target::local(&menu_catalog.tracks[index]);
                target.playlist = playlist.clone();
                crate::list_actions::menu(menu, target, client.clone(), actions.clone(), cx)
            })
            .into_any_element(),
        )
    }
    fn track_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if !cx.has_active_drag() {
            self.drag.gap = None;
            self.drag.auto.stop();
        }
        let drop_top = self.drag.gap.map(|gap| {
            px(gap as f32 * crate::track_row::row_height(cx)) + self.scroll.handle.offset().y
        });
        let empty = self.snapshot.catalog.library.tracks.is_empty();
        let count = self.visible.len();
        if matches!(self.route, Route::Playlist(_)) && count == 0 {
            if let Some(error) = self.error().cloned() {
                return crate::surface::state(
                    None,
                    div().child(crate::typography::label(error)).child(
                        crate::controls::ActionButton::labeled(
                            "playlist-detail-retry",
                            crate::tr!("cloud.retry"),
                            32.,
                        )
                        .icon(Icon::Refresh)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::ReloadPlaylist))),
                    ),
                    true,
                    cx,
                );
            }
            return if self.search.read(cx).value().is_empty() {
                crate::surface::no_songs(self.loading(), cx)
            } else {
                crate::surface::no_matching_songs(cx)
            };
        }
        let full_empty = empty && !self.show_albums();
        let failed = full_empty && self.error().is_some();
        let empty_surface = if full_empty {
            let colors = crate::theme::colors(cx);
            let content = div()
                .when_some(self.error().cloned(), |el, error| {
                    el.child(crate::typography::label(error))
                })
                .when(!failed, |el| {
                    el.child(div().child(if self.loading() {
                        crate::tr!("collections.reading_your_music_library")
                    } else {
                        crate::tr!("library.library_is_empty")
                    }))
                    .child(
                        div()
                            .text_size(px(12.))
                            .opacity(0.7)
                            .child(crate::tr!("library.add_a_music_folder_to_get_started")),
                    )
                })
                .child(
                    gpui_kit::base::Button::new("scan")
                        .h(px(36.))
                        .px(px(14.))
                        .rounded(px(6.))
                        .bg(tint(colors.accent, 0.16))
                        .text_color(rgb(colors.accent))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .child(icon(Icon::FolderPlus, 18., colors.accent))
                        .child(crate::tr!("library.add_folder"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::ManageRoots))),
                );
            Some(crate::surface::state(
                Some(Icon::Music),
                content,
                failed,
                cx,
            ))
        } else {
            None
        };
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
                cx.emit(Event::CollapseDetail(y > px(10.)));
            }
        });
        div()
            .relative()
            .child(observer)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when_some(self.error(), |el, error| {
                if full_empty {
                    el
                } else {
                    el.child(
                        div()
                            .p_3()
                            .text_color(rgb(tokens::ERROR))
                            .child(error.clone()),
                    )
                }
            })
            .when_some(empty_surface, |el, state| el.child(state))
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
                            "library-scrollbar",
                            &self.scroll.handle,
                            crate::theme::colors(cx).ink,
                        ))
                        .when(self.visible.is_empty(), |el| {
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
                                        Icon::Locate,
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

impl Render for Tracks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.track_list(window, cx)
    }
}
