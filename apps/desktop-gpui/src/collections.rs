//! Virtual artist/album grids shared by local destinations and artist details.
use crate::theme::tokens;
use crate::{
    assets::{Icon, icon},
    controls::tint,
    local_catalog::Collection,
    navigation::{Navigate, Route},
    service_adapter::Client,
    theme::*,
};
use gpui_kit::{prelude::FluentBuilder, *};
use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Sort {
    #[default]
    Default,
    Name,
    Count,
}
impl Sort {
    const ALL: [Self; 3] = [Self::Default, Self::Name, Self::Count];

    fn label(self) -> &'static str {
        match self {
            Self::Default => crate::tr!("collections.default"),
            Self::Name => crate::tr!("collections.sort_by_name"),
            Self::Count => crate::tr!("collections.sort_by_song_count"),
        }
    }
}

pub struct CollectionsView {
    active: bool,
    client: Arc<Client>,
    collections: Arc<crate::local_catalog::Collections>,
    status: crate::service_adapter::CatalogStatus,
    route: Route,
    sort: Sort,
    indices: Vec<usize>,
    requests:
        crate::latest_request::LatestRequest<(Arc<crate::local_catalog::Collections>, Route, Sort)>,
    work: Option<Task<()>>,
    scroll: crate::paged_list::PagedList,
    width: Pixels,
    shared_anchors: crate::shared_cover::AnchorSet,
    _updates: Task<()>,
}
impl EventEmitter<Navigate> for CollectionsView {}

impl CollectionsView {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        let updates = client.updates.subscribe(crate::updates::CATALOG);
        let (collections, status) = {
            let catalog = client.state.snapshot().catalog.clone();
            (catalog.collections.clone(), catalog.status.clone())
        };
        let updates_task = crate::updates::observe(updates, cx, |this, cx| {
            if this.active {
                this.refresh(cx);
            }
        });
        let mut this = Self {
            active: false,
            client,
            collections,
            status,
            route: Route::Artists,
            sort: Sort::Default,
            indices: Vec::new(),
            requests: Default::default(),
            work: None,
            scroll: crate::paged_list::PagedList::default(),
            width: px(0.),
            shared_anchors: crate::shared_cover::AnchorSet::default(),
            _updates: updates_task,
        };
        this.reindex(cx);
        this
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active && !active {
            self.shared_anchors.advance_frame();
        }
        self.active = active;
        if active {
            self.refresh(cx);
            self.pump(cx);
            cx.notify();
        }
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let catalog = self.client.state.snapshot().catalog.clone();
        let next = (catalog.collections.clone(), catalog.status.clone());
        let mut changed = false;
        {
            let (collections, status) = next;
            if !Arc::ptr_eq(&collections, &self.collections) {
                self.collections = collections;
                self.reindex(cx);
                changed = true;
            }
            changed |= status != self.status;
            self.status = status;
        }
        if changed {
            cx.notify();
        }
    }
    pub fn configure(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.route == route {
            return;
        }
        self.shared_anchors.advance_frame();
        self.route = route;
        self.sort = Sort::Default;
        self.scroll.reset();
        self.reindex(cx);
        cx.notify();
    }
    fn artists(&self) -> bool {
        self.route == Route::Artists
    }
    fn items(&self) -> &[Collection] {
        if self.artists() {
            &self.collections.artists
        } else {
            &self.collections.albums
        }
    }
    pub fn shared_anchor(&self, key: &str) -> crate::shared_cover::Anchor {
        self.shared_anchors.shared_anchor(key)
    }
    fn reindex(&mut self, cx: &mut Context<Self>) {
        self.indices.clear();
        self.requests
            .replace((self.collections.clone(), self.route.clone(), self.sort));
        self.pump(cx);
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let Some((generation, (collections, route, sort))) = self.requests.start() else {
            return;
        };
        let work = cx.background_executor().spawn(async move {
            let items = if route == Route::Artists {
                &collections.artists
            } else {
                &collections.albums
            };
            let names = collections.detail(&route).map(|c| &c.albums);
            let mut indices: Vec<_> = (0..items.len())
                .filter(|&i| names.is_none_or(|n| n.contains(&items[i].name)))
                .collect();
            if sort != Sort::Default {
                let keys: Vec<_> = items
                    .iter()
                    .map(|c| crate::track_sort::text_key(&c.name))
                    .collect();
                indices.sort_by(|&a, &b| {
                    let count = if sort == Sort::Count {
                        items[b].count.cmp(&items[a].count)
                    } else {
                        std::cmp::Ordering::Equal
                    };
                    count.then_with(|| keys[a].cmp(&keys[b])).then(a.cmp(&b))
                });
            }
            indices
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let indices = work.await;
            let _ = this.update(cx, |this, cx| {
                this.work = None;
                if this.requests.finish(generation) {
                    this.indices = indices;
                    if this.active {
                        cx.notify();
                    }
                }
                this.pump(cx);
            });
        }));
    }
    fn card(
        &self,
        index: usize,
        edge: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &self.items()[index];
        let artist = self.artists();
        let route = if artist {
            Route::Artist(item.name.clone())
        } else {
            Route::Album(item.name.clone())
        };
        let key = crate::shared_cover::key_for_route(&route)
            .expect("collection cards navigate to local collection details");
        let anchor = self.shared_anchor(&key);
        let image = if artist {
            self.client
                .covers
                .get_artist(&item.cover_id, edge * 1.1, window)
        } else {
            self.client.covers.get(&item.cover_id, edge * 1.1, window)
        };
        crate::cover_card::CoverCard {
            id: SharedString::from(format!(
                "{}:{}",
                if artist { "artist" } else { "album" },
                item.name
            ))
            .into(),
            title: item.name.clone(),
            subtitle: if artist || matches!(self.route, Route::ArtistAlbums(_)) {
                crate::tf!("cloud.tracks", a0 = item.count)
            } else {
                item.artist.clone()
            },
            image,
            artist,
            edge,
        }
        .render_shared(anchor, window, cx)
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(Navigate(route.clone()))))
        .into_any_element()
    }
    fn heading(&self, cx: &mut Context<Self>) -> Div {
        let artist = self.artists();
        let count = self.indices.len();
        let view = cx.entity().downgrade();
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
                    .child(if artist {
                        crate::tr!("account.artists")
                    } else {
                        crate::tr!("account.albums")
                    }),
            )
            .when(count > 0, |el| {
                el.child(
                    div()
                        .mt(px(13.))
                        .line_height(px(20.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                        .child(
                            icon(
                                if artist { Icon::Users } else { Icon::Disc },
                                14.,
                                crate::theme::colors(cx).muted,
                            )
                            .opacity(0.5),
                        )
                        .child(if artist {
                            crate::tf!("collections.artists", count = count)
                        } else {
                            crate::tf!("collections.albums", count = count)
                        }),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .mt(px(7.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                        .child(icon(Icon::Sort, 14., crate::theme::colors(cx).muted).opacity(0.7))
                        .child(crate::tr!("assets.sort_mode")),
                )
                .child(
                    div().mt(px(1.)).child(
                        crate::select_field::SelectField::new(
                            "collection-sort",
                            crate::tr!("assets.sort_mode"),
                            &Sort::ALL.map(Sort::label),
                            Sort::ALL
                                .iter()
                                .position(|sort| *sort == self.sort)
                                .unwrap_or(0),
                        )
                        .width(if artist { 128. } else { 160. })
                        .on_change(move |index, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.sort = Sort::ALL[index];
                                this.reindex(cx);
                                this.scroll.reset();
                                cx.notify();
                            });
                        }),
                    ),
                )
            })
    }
}
impl Render for CollectionsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::COLLECTIONS);
        let embedded = matches!(self.route, Route::Artist(_) | Route::ArtistAlbums(_));
        let width = (f32::from(self.width) - 6. - 40.).max(120.);
        let columns = ((width + 20.) / (if self.artists() { 120. } else { 140. } + 20.))
            .floor()
            .clamp(1., u16::MAX as f32) as u16;
        let edge = (width - (columns - 1) as f32 * 20.) / columns as f32;
        let rows = self.indices.len().div_ceil(usize::from(columns));
        let empty_surface = if rows == 0 {
            let failure = self.status.error.clone();
            let glyph = if self.artists() {
                Icon::Users
            } else {
                Icon::Disc
            };
            let failed = failure.is_some();
            let content = if let Some(error) = failure {
                div().child(error)
            } else {
                div().child(crate::typography::label(if self.status.loading() {
                    crate::tr!("collections.reading_your_music_library")
                } else {
                    crate::tr!("collections.add_a_music_folder_to_start_your_local_library")
                }))
            };
            Some(crate::surface::state(Some(glyph), content, failed, cx))
        } else {
            None
        };
        self.scroll.sync(rows, usize::from(columns), px(edge + 96.));
        div()
            .relative()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                canvas(
                    {
                        let view = cx.entity().downgrade();
                        let frame_epoch = self.shared_anchors.frame_epoch();
                        move |bounds, _, cx| {
                            frame_epoch.advance();
                            let _ = view.update(cx, |view, cx| {
                                if view.width != bounds.size.width {
                                    view.width = bounds.size.width;
                                    cx.notify();
                                }
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when(!embedded, |el| el.child(self.heading(cx)))
            .when_some(
                self.status.error.clone().filter(|_| rows > 0),
                |el, error| el.child(div().p_3().text_color(rgb(tokens::ERROR)).child(error)),
            )
            .when_some(empty_surface, |el, state| el.child(state))
            .when(rows > 0, |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .pr(px(6.))
                        .child(
                            self.scroll
                                .render(
                                    "collection-list",
                                    cx,
                                    move |this, row: usize, window, cx| {
                                        if row == rows {
                                            return crate::paged_list::footer(
                                                crate::tr!("cloud.no_more"),
                                                cx,
                                            )
                                            .into_any_element();
                                        }
                                        let mut element = div()
                                            .w_full()
                                            .font(app_font(cx))
                                            .h(px(edge + 96.))
                                            .px(px(20.))
                                            .grid()
                                            .grid_cols(columns)
                                            .items_start()
                                            .gap(px(20.));
                                        for i in row * usize::from(columns)
                                            ..((row + 1) * usize::from(columns))
                                                .min(this.indices.len())
                                        {
                                            element = element.child(this.card(
                                                this.indices[i],
                                                edge,
                                                window,
                                                cx,
                                            ));
                                        }
                                        element.into_any_element()
                                    },
                                )
                                .h_full(),
                        )
                        .child(crate::controls::scrollbar(
                            "collections-scrollbar",
                            &self.scroll.handle,
                            crate::theme::colors(cx).ink,
                        )),
                )
            })
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;
