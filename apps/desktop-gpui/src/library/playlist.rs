pub(super) mod source;

use super::*;
use crate::assets::Icon;

impl LibraryView {
    pub(super) fn edit_playlist(
        &mut self,
        delete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(detail) = &self.playlist_source.read(cx).snapshot().detail {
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
        let id = id.clone();
        self.playlist_source
            .update(cx, |source, cx| source.load(id, cx));
        cx.notify();
    }

    pub(super) fn playlist_heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let playlist = self
            .playlist_source
            .read(cx)
            .snapshot()
            .detail
            .as_ref()
            .map(|d| &d.playlist);
        let duration = self.playlist_source.read(cx).snapshot().duration;
        let colors = crate::theme::colors(cx);
        let mut fields = vec![(
            Icon::ListMusic,
            crate::tf!("cloud.tracks", a0 = playlist.map_or(0, |p| p.track_count)),
        )];
        if duration > 0. {
            fields.push((
                Icon::Hourglass,
                crate::tf!("library.about", a0 = timestamp(duration)),
            ));
        }
        if let Some(date) = playlist
            .and_then(|p| chrono::DateTime::from_timestamp(p.updated_at_epoch_secs, 0))
            .filter(|d| d.timestamp() > 0)
        {
            fields.push((
                Icon::CalendarDays,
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
                crate::detail_header::badges(Icon::HardDrive, Icon::ListMusic, cx)
                    .into_any_element(),
            ),
            actions: self.actions(window, cx).into_any_element(),
        }
        .render(window, cx)
    }
}
