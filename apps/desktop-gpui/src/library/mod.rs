//! Route composition for local collections, folders and playlists.
use crate::menu::MenuItem;
use crate::{
    assets::{Icon, icon},
    controls::{standard, tint},
    formatting::timestamp,
    local_catalog::TrackScope,
    navigation::{Navigate, Route},
    service_adapter::{Client, Command, state::Snapshot},
    theme::*,
};
use gpui_kit::{prelude::FluentBuilder, *};
use std::sync::Arc;
mod detail;
mod folders;
mod playlist;
mod refresh;
mod roots;
mod tracks;

pub struct LibraryView {
    client: Arc<Client>,
    snapshot: Arc<Snapshot>,
    route: Route,
    active: bool,
    tracks: Entity<tracks::Tracks>,
    folders: Entity<folders::FolderBrowser>,
    albums: Entity<crate::collections::CollectionsView>,
    playlist_source: Entity<playlist::source::Source>,
    playlist_editor: Entity<crate::playlists::editor::PlaylistEditor>,
    roots: Entity<roots::RootManager>,
    detail_collapsed: bool,
    shared_cover_anchor: crate::shared_cover::Anchor,
    shared_cover_epoch: crate::shared_cover::FrameEpoch,
    cover_revision: u64,
    likes_revision: u64,
    refresh: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
    _updates: Task<()>,
    _playlist_updates: Task<()>,
}
impl EventEmitter<Navigate> for LibraryView {}

impl LibraryView {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tracks = cx.new(|cx| tracks::Tracks::new(client.clone(), window, cx));
        let folders = cx.new(folders::FolderBrowser::new);
        let albums = cx.new(|cx| crate::collections::CollectionsView::new(client.clone(), cx));
        let playlist_source = cx.new(|_| playlist::source::Source::new(client.services.clone()));
        let playlist_editor =
            cx.new(|cx| crate::playlists::editor::PlaylistEditor::new(client.clone(), window, cx));
        let roots = cx.new(|cx| roots::RootManager::new(client.clone(), cx));
        let subscriptions = vec![
            cx.subscribe(&tracks, |_, _, event: &Navigate, cx| {
                cx.emit(Navigate(event.0.clone()))
            }),
            cx.subscribe_in(
                &tracks,
                window,
                |this, _, event: &tracks::Event, window, cx| match event {
                    tracks::Event::ReloadPlaylist => this.load_playlist(cx),
                    tracks::Event::ManageRoots => this.manage_roots(window, cx),
                    tracks::Event::AvailabilityChanged => cx.notify(),
                    tracks::Event::CollapseDetail(collapsed) => {
                        if this.detail_collapsed != *collapsed {
                            this.detail_collapsed = *collapsed;
                            cx.notify();
                        }
                    }
                },
            ),
            cx.subscribe_in(
                &folders,
                window,
                |this, _, _: &folders::Selected, window, cx| {
                    if this.active && this.route == Route::Folders {
                        this.tracks.update(cx, |tracks, cx| {
                            tracks.configure(Route::Folders, window, cx)
                        });
                        this.project_tracks(cx);
                        cx.notify();
                    }
                },
            ),
            cx.subscribe(&albums, |_, _, event: &Navigate, cx| {
                cx.emit(Navigate(event.0.clone()))
            }),
            cx.subscribe(&playlist_editor, |_, _, event: &Navigate, cx| {
                cx.emit(Navigate(event.0.clone()))
            }),
            cx.subscribe(
                &playlist_source,
                |this, source, changed: &playlist::source::Changed, cx| {
                    if this.active
                        && matches!(this.route, Route::Playlist(_))
                        && Arc::ptr_eq(&changed.0, source.read(cx).snapshot())
                    {
                        this.project_tracks(cx);
                        cx.notify();
                    }
                },
            ),
        ];
        let updates = client.updates.subscribe(
            crate::updates::CATALOG
                | crate::updates::TRACK
                | crate::updates::COVERS
                | crate::updates::LIKES,
        );
        let updates_task = crate::updates::observe(updates, cx, |this, cx| {
            if this.active {
                this.sync_catalog(cx);
            }
        });
        let playlist_updates = client.updates.subscribe(crate::updates::PLAYLISTS);
        let playlist_updates_task =
            crate::updates::observe(playlist_updates, cx, Self::load_playlist);
        let shared_cover_epoch = crate::shared_cover::FrameEpoch::default();
        let shared_cover_anchor =
            crate::shared_cover::Anchor::with_frame_epoch(shared_cover_epoch.clone());
        let mut this = Self {
            cover_revision: client.covers.revision(),
            likes_revision: client.likes.snapshot().revision,
            snapshot: client.state.snapshot(),
            client,
            route: Route::Library,
            active: true,
            tracks,
            folders,
            albums,
            playlist_source,
            playlist_editor,
            roots,
            detail_collapsed: false,
            shared_cover_epoch,
            shared_cover_anchor,
            refresh: None,
            _subscriptions: subscriptions,
            _updates: updates_task,
            _playlist_updates: playlist_updates_task,
        };
        this.project_tracks(cx);
        this
    }

    fn sync_catalog(&mut self, cx: &mut Context<Self>) {
        let next = self.client.state.snapshot();
        let catalog_changed = !Arc::ptr_eq(&self.snapshot.catalog.library, &next.catalog.library)
            || !Arc::ptr_eq(
                &self.snapshot.catalog.collections,
                &next.catalog.collections,
            );
        let status_changed = self.snapshot.catalog.status != next.catalog.status;
        let cover_revision = self.client.covers.revision();
        let covers_changed = self.cover_revision != cover_revision;
        self.cover_revision = cover_revision;
        let likes_revision = self.client.likes.snapshot().revision;
        let likes_changed = self.likes_revision != likes_revision;
        self.likes_revision = likes_revision;
        self.snapshot = next;
        if catalog_changed {
            if self.route == Route::Folders {
                self.folders.update(cx, |folders, cx| {
                    folders.synchronize(self.snapshot.catalog.collections.clone(), false, cx)
                });
            }
            self.project_tracks(cx);
        } else {
            let rows_changed = status_changed || covers_changed || likes_changed;
            self.tracks.update(cx, |tracks, cx| {
                tracks.sync_snapshot(self.snapshot.clone(), rows_changed, cx)
            });
        }
        if catalog_changed || status_changed || covers_changed {
            cx.notify();
        }
    }

    fn project_tracks(&mut self, cx: &mut Context<Self>) {
        let (index, scope, restriction, playlist) = if matches!(self.route, Route::Playlist(_)) {
            self.playlist_source.update(cx, |source, _| {
                source.set_catalog(self.snapshot.catalog.clone())
            });
            let playlist = self.playlist_source.read(cx).snapshot().clone();
            (playlist.index.clone(), None, None, playlist)
        } else {
            let scope = TrackScope {
                route: self.route.clone(),
                folder_path: if self.route == Route::Folders {
                    self.folders.read(cx).path()
                } else {
                    None
                },
            };
            let library = self.snapshot.catalog.library.clone();
            let restriction_scope = scope.clone();
            let restriction: crate::track_filter::IndexRestriction = Arc::new(move |cancelled| {
                restriction_scope.indices_cancellable(&library, cancelled)
            });
            let index = Arc::new(self.snapshot.catalog.collections.search.clone());
            (index, Some(scope), Some(restriction), Arc::default())
        };
        self.tracks.update(cx, |tracks, cx| {
            tracks.accept(
                self.snapshot.clone(),
                index,
                scope,
                restriction,
                playlist,
                cx,
            )
        });
    }

    pub fn deactivate(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        self.active = false;
        self.shared_cover_epoch.advance();
        self.shared_cover_anchor.invalidate();
        self.albums
            .update(cx, |albums, cx| albums.activate(false, cx));
        self.roots.update(cx, |roots, cx| roots.dismiss(cx));
        self.tracks.update(cx, |tracks, cx| tracks.deactivate(cx));
        self.playlist_source.update(cx, |source, _| source.reset());
        self.folders.update(cx, |folders, _| folders.deactivate());
        self.snapshot = Arc::default();
    }

    pub fn configure(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if self.route == route {
            if !self.active {
                self.activate(cx);
            }
            return;
        }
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
        self.shared_cover_epoch.advance();
        if matches!(route, Route::ArtistAlbums(_)) {
            self.detail_collapsed = true;
        }
        self.route = route.clone();
        self.roots.update(cx, |roots, cx| roots.dismiss(cx));
        self.playlist_source.update(cx, |source, _| source.reset());
        self.tracks
            .update(cx, |tracks, cx| tracks.configure(route.clone(), window, cx));
        if should_configure_embedded_albums(&route) {
            self.albums
                .update(cx, |view, cx| view.configure(route.clone(), cx));
        }
        if route != Route::Folders {
            self.folders.update(cx, |folders, _| folders.deactivate());
        }
        self.activate(cx);
    }

    pub fn shared_cover_anchor(&self) -> crate::shared_cover::Anchor {
        self.shared_cover_anchor.clone()
    }

    pub fn shared_collection_anchor(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> crate::shared_cover::Anchor {
        self.albums
            .update(cx, |albums, _| albums.shared_anchor(key))
    }

    /// Reacquire released data while retaining this route's query and scroll.
    fn activate(&mut self, cx: &mut Context<Self>) {
        self.active = true;
        self.albums
            .update(cx, |albums, cx| albums.activate(self.show_albums(), cx));
        self.snapshot = self.client.state.snapshot();
        self.tracks.update(cx, |tracks, _| tracks.activate());
        if self.route == Route::Folders {
            self.folders.update(cx, |folders, cx| {
                folders.synchronize(self.snapshot.catalog.collections.clone(), true, cx)
            });
        }
        self.project_tracks(cx);
        if matches!(self.route, Route::Playlist(_)) {
            self.load_playlist(cx);
        }
        cx.notify();
    }

    pub(crate) fn page_filter(
        &self,
        cx: &App,
    ) -> Option<Entity<gpui_kit::component::input::InputState>> {
        (self.route != Route::Folders && !self.show_albums()).then(|| self.tracks.read(cx).search())
    }

    fn show_albums(&self) -> bool {
        matches!(self.route, Route::ArtistAlbums(_))
    }
    fn manage_roots(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.roots.update(cx, |roots, cx| roots.open(window, cx));
    }
    fn heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let count = self.snapshot.catalog.library.stats.total_count;
        let size =
            crate::formatting::format_bytes(self.snapshot.catalog.library.stats.total_size_bytes);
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
                                            icon(Icon::Music, 14., crate::theme::colors(cx).muted)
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
                                                Icon::HardDrive,
                                                14.,
                                                crate::theme::colors(cx).muted,
                                            )
                                            .opacity(0.5),
                                        )
                                        .child(size.clone()),
                                ),
                        )
                    }),
            )
            .child(self.actions(window, cx))
    }

    fn actions(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let disabled = self.tracks.read(cx).is_empty() || self.show_albums();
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
                    36.,
                )
                .icon(Icon::Play)
                .tonal(crate::theme::colors(cx).accent)
                .round()
                .glyph(18.)
                .disabled(disabled)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tracks.read(cx).play_all();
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
                        Icon::Refresh,
                        36.,
                        crate::theme::colors(cx).ink,
                    )
                    .glyph(18.)
                    .fill(0.12)
                    .hover_fill(0.18)
                    .disabled(self.refresh.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_library(cx))),
                )
            })
            .child(
                circle(
                    "library-more",
                    "assets.more",
                    Icon::MoreHorizontal,
                    36.,
                    crate::theme::colors(cx).ink,
                )
                .disabled(disabled && !is_playlist && !is_library)
                .glyph(18.)
                .fill(0.12)
                .hover_fill(0.18)
                .dropdown_menu(move |menu, _, _| {
                    let enqueue = view.clone();
                    let batch = view.clone();
                    let menu = menu.item(
                        MenuItem::new(crate::tr!("cloud.batch_manage"))
                            .icon(Icon::ListChecks)
                            .disabled(disabled)
                            .on_click(move |_, _, cx| {
                                let _ = batch.update(cx, |this, cx| {
                                    this.tracks
                                        .update(cx, |tracks, cx| tracks.enter_selection(cx));
                                });
                            }),
                    );
                    let mut menu = menu.item(
                        MenuItem::new(crate::tr!("library.add_to_play_queue"))
                            .icon(Icon::ListEnd)
                            .disabled(disabled)
                            .on_click(move |_, _, cx| {
                                let _ = enqueue.update(cx, |this, cx| {
                                    this.tracks.read(cx).enqueue_visible();
                                });
                            }),
                    );
                    if is_library {
                        let view = view.clone();
                        menu = menu.separator().item(
                            MenuItem::new(crate::tr!("assets.manage_music_folders"))
                                .icon(Icon::FolderOpen)
                                .on_click(move |_, window, cx| {
                                    let _ =
                                        view.update(cx, |this, cx| this.manage_roots(window, cx));
                                }),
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
                &self.tracks.read(cx).search(),
                self.show_albums(),
                window,
                cx,
            ))
    }
}

fn should_configure_embedded_albums(route: &Route) -> bool {
    matches!(route, Route::ArtistAlbums(_))
}

#[cfg(test)]
mod tests {
    use super::should_configure_embedded_albums;
    use crate::navigation::Route;

    #[test]
    fn embedded_albums_are_not_reconfigured_when_leaving_artist_albums() {
        assert!(!should_configure_embedded_albums(&Route::Album(
            "Album".into()
        )));
        assert!(!should_configure_embedded_albums(&Route::Artist(
            "Artist".into()
        )));
        assert!(should_configure_embedded_albums(&Route::ArtistAlbums(
            "Artist".into()
        )));
    }
}
impl Render for LibraryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::LIBRARY);
        let mut page = div().size_full().min_h_0().flex().flex_col();
        let shared_cover_epoch = self.shared_cover_epoch.clone();
        page = page.child(
            canvas(
                move |_, _, _| {
                    shared_cover_epoch.advance();
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );
        if self.route == Route::Folders {
            page = page.child(self.folder_heading(cx)).child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.folders.clone())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(self.folder_toolbar(cx))
                            .child(self.tracks.clone()),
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
                page.child(self.tracks.clone())
            };
        }
        page.children(self.tracks.update(cx, |tracks, cx| tracks.overlays(cx)))
            .child(self.playlist_editor.clone())
            .child(self.roots.clone())
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;
