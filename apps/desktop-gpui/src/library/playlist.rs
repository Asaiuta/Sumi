use super::*;

impl LibraryView {
    pub(super) fn edit_playlist(
        &mut self,
        delete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(detail) = &self.playlist {
            let playlist = detail.playlist.clone();
            self.playlist_editor
                .update(cx, |view, cx| view.open(playlist, delete, window, cx));
        }
    }
    pub(super) fn load_playlist(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let Route::Playlist(id) = &self.route else {
            return;
        };
        self.playlist_lane.replace(id.clone());
        self.catalog.loading = true;
        self.catalog.error = None;
        self.pump_playlist(cx);
    }
    fn pump_playlist(&mut self, cx: &mut Context<Self>) {
        let Some((generation, id)) = self.playlist_lane.start() else {
            return;
        };
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            crate::playlists::data::detail(&app, &id)
                .await
                .map_err(|e| crate::i18n::error(&e))
        });
        self.playlist_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.playlist_task = None;
                if this.playlist_lane.finish(generation) {
                    this.catalog.loading = false;
                    match result {
                        Ok(detail) => {
                            this.selection
                                .retain_available(detail.ids.iter().filter_map(|id| {
                                    this.catalog
                                        .collections
                                        .media_indices
                                        .get(id)
                                        .map(|&i| this.catalog.library.tracks[i].track_key)
                                }));
                            this.playlist = Some(detail);
                            this.update_playlist_duration();
                            this.filter_playlist(cx);
                        }
                        Err(error) => this.catalog.error = Some(error),
                    }
                    cx.notify();
                }
                this.pump_playlist(cx);
            });
        }));
    }
    pub(super) fn filter_playlist(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let sort = crate::track_sort::preference(self.sort_scope(), false, cx);
        let (visible, album) = self.playlist_filter.update(cx, |filter, cx| {
            filter.configure_sorted(self.playlist_index.clone(), &query, sort, cx);
            (filter.visible.clone(), filter.album.clone())
        });
        self.catalog.visible = visible;
        self.album_layout = album;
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
    pub(super) fn rebuild_index(&mut self, cx: &App) {
        if matches!(self.route, Route::Playlist(_)) {
            self.update_playlist_duration();
        } else {
            self.playlist_index = Arc::new(
                self.catalog
                    .collections
                    .search
                    .scoped(self.catalog.library.clone(), self.filter(cx)),
            );
        }
    }
    pub(super) fn update_playlist_duration(&mut self) {
        let order = self
            .playlist
            .as_ref()
            .map_or_else(Vec::new, |detail| detail.order(&self.catalog.collections));
        self.playlist_index = Arc::new(self.catalog.collections.search.in_order(order));
        self.playlist_duration = self
            .playlist
            .as_ref()
            .into_iter()
            .flat_map(|d| d.ids.iter())
            .filter_map(|id| self.catalog.collections.media_indices.get(id))
            .filter_map(|&i| self.catalog.library.tracks[i].duration_secs)
            .sum();
    }
    pub(super) fn playlist_heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let playlist = self.playlist.as_ref().map(|d| &d.playlist);
        let duration = self.playlist_duration;
        let colors = crate::theme::colors(cx);
        let mut fields = vec![(
            "account.play_queue",
            crate::tf!("cloud.tracks", a0 = playlist.map_or(0, |p| p.track_count)),
        )];
        if duration > 0. {
            fields.push((
                "assets.duration",
                crate::tf!("library.about", a0 = timestamp(duration)),
            ));
        }
        if let Some(date) = playlist
            .and_then(|p| chrono::DateTime::from_timestamp(p.updated_at_epoch_secs, 0))
            .filter(|d| d.timestamp() > 0)
        {
            fields.push((
                "assets.updated",
                date.with_timezone(&chrono::Local)
                    .format("%Y/%-m/%-d")
                    .to_string(),
            ));
        }
        crate::detail_header::DetailHeader {
            title: playlist.map_or_else(
                || crate::tr!("account.playlists").into(),
                |p| p.name.clone(),
            ),
            artist: false,
            image: playlist
                .and_then(|p| p.cover_media_id.as_ref().or(p.cover_url.as_ref()))
                .and_then(|id| self.client.covers.get(id, 160., window)),
            collapsed: self.detail_collapsed,
            description: Some(
                div()
                    .flex_shrink_0()
                    .text_color(tint(colors.muted, 0.7))
                    .line_height(px(20.))
                    .child(
                        playlist
                            .and_then(|p| p.description.clone())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| crate::tr!("library.no_description_yet").into()),
                    )
                    .into_any_element(),
            ),
            metadata: crate::detail_header::metadata(fields, cx).into_any_element(),
            badges: Some(
                crate::detail_header::badges("assets.local", "account.play_queue", cx)
                    .into_any_element(),
            ),
            actions: self.actions(window, cx).into_any_element(),
        }
        .render(window, cx)
    }
}
