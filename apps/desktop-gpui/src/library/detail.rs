use super::*;

impl LibraryView {
    pub(super) fn detail_heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let artist = matches!(self.route, Route::Artist(_) | Route::ArtistAlbums(_));
        let collection = self.snapshot.catalog.collections.detail(&self.route);
        let title = match &self.route {
            Route::Artist(name) | Route::ArtistAlbums(name) | Route::Album(name) => name.clone(),
            _ => String::new(),
        };
        let mut fields = Vec::new();
        if !artist {
            fields.push((
                Icon::Mic,
                collection.map(|c| c.artist.clone()).unwrap_or_default(),
            ));
        }
        fields.push((
            Icon::ListMusic,
            crate::tf!("cloud.tracks", a0 = collection.map_or(0, |c| c.count)),
        ));
        if artist {
            fields.push((
                Icon::Disc,
                crate::tf!(
                    "library.albums",
                    a0 = collection.map_or(0, |c| c.albums.len())
                ),
            ));
        }
        fields.push((
            Icon::Hourglass,
            crate::tf!(
                "library.about",
                a0 = timestamp(collection.map_or(0., |c| c.duration))
            ),
        ));
        crate::detail_header::DetailHeader {
            title,
            artist,
            image: collection.and_then(|item| self.client.covers.get(&item.cover_id, 160., window)),
            collapsed: self.detail_collapsed,
            description: (!artist).then(|| {
                div()
                    .flex_shrink_0()
                    .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                    .line_height(px(20.))
                    .child(crate::tr!("library.no_description_yet"))
                    .into_any_element()
            }),
            metadata: crate::detail_header::metadata(fields, cx).into_any_element(),
            badges: None,
            actions: self.actions(window, cx).into_any_element(),
        }
        .render(window, cx)
        .when(artist, |el| {
            let underline = gpui_kit::base::motion::transition(
                ("artist-tabs", "underline"),
                if self.show_albums() { 90. } else { 18. },
                standard(320),
                window,
                cx,
            );
            el.child(
                div()
                    .h(px(44.))
                    .relative()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .children(
                        [
                            (crate::tr!("library.songs"), false),
                            (crate::tr!("account.albums"), true),
                        ]
                        .map(|(label, albums)| {
                            let selected = self.show_albums() == albums;
                            gpui_kit::base::Button::new(("library-artist-tab", usize::from(albums)))
                                .w(px(60.))
                                .h(px(40.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(16.))
                                .text_color(rgb(if selected {
                                    crate::theme::colors(cx).accent
                                } else {
                                    crate::theme::colors(cx).muted
                                }))
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let name = match &this.route {
                                        Route::Artist(name) | Route::ArtistAlbums(name) => {
                                            name.clone()
                                        }
                                        _ => return,
                                    };
                                    cx.emit(Navigate(if albums {
                                        Route::ArtistAlbums(name)
                                    } else {
                                        Route::Artist(name)
                                    }));
                                }))
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom(px(2.))
                            .left(px(underline))
                            .w(px(24.))
                            .h(px(3.))
                            .rounded_full()
                            .bg(rgb(crate::theme::colors(cx).accent)),
                    ),
            )
        })
    }
}
