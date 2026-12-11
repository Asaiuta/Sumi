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
        let header = crate::detail_header::DetailHeader {
            title,
            artist,
            image: collection.and_then(|item| {
                if artist {
                    self.client.covers.get_artist(&item.cover_id, 160., window)
                } else {
                    self.client.covers.get(&item.cover_id, 160., window)
                }
            }),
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
        };
        let header = header.render_shared(self.shared_cover_anchor.clone(), window, cx);
        header.when(artist, |el| {
            let view = cx.entity().downgrade();
            el.child(
                crate::controls::BarTabs::new(
                    "library-artist-tabs",
                    [crate::tr!("library.songs"), crate::tr!("account.albums")],
                    usize::from(self.show_albums()),
                )
                .large()
                .on_change(move |index, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let name = match &this.route {
                            Route::Artist(name) | Route::ArtistAlbums(name) => name.clone(),
                            _ => return,
                        };
                        cx.emit(Navigate(if index == 1 {
                            Route::ArtistAlbums(name)
                        } else {
                            Route::Artist(name)
                        }));
                    });
                }),
            )
        })
    }
}
