use super::*;
use crate::{
    local_catalog::TrackPresentation as _,
    navigation::{Navigate, Route},
};
use sumi_application::{
    TrackId,
    application::{
        catalog::{CollectionId, CollectionKind, CollectionReference, Provider, TrackDisplay},
        jobs::Cancellation,
        ncm::types::ResolveNcmTrackSupplementRequest,
    },
    library_catalog::split_artist_names,
    stream_quality::{NcmQuality, QqQuality, StreamQuality},
    track_metadata::KugouQuality,
};

pub(in crate::player) fn local_track(snapshot: &Snapshot) -> Option<&crate::local_catalog::Track> {
    let playback = &snapshot.playback;
    if playback.track_id.is_some() {
        return None;
    }
    let index = snapshot
        .catalog
        .collections
        .media_indices
        .get(playback.media_id.as_ref()?)?;
    snapshot.catalog.library.tracks.get(*index)
}

#[derive(Default)]
pub(in crate::player) struct MetadataRequest {
    track: Option<TrackId>,
    cancel: Cancellation,
    task: Option<Task<()>>,
    display: TrackDisplay,
}

impl PlayerView {
    pub(in crate::player) fn sync_full_metadata(&mut self, cx: &mut Context<Self>) {
        let playback = &self.snapshot.playback;
        let display = &playback.track_display;
        let needs_detail = !display.cloud
            && (!display.artists.iter().any(|artist| artist.id.is_some())
                || display
                    .album
                    .as_ref()
                    .is_none_or(|album| album.id.is_none()));
        let track = playback
            .track_id
            .filter(|id| self.full && needs_detail && id.ncm().is_some());
        if track == self.full_metadata.track {
            return;
        }
        self.full_metadata.cancel.cancel();
        self.full_metadata = MetadataRequest {
            track,
            ..Default::default()
        };
        let Some(track) = track else {
            return;
        };
        let ticket = self
            .client
            .services
            .ncm()
            .track_supplement_with_cancellation(
                ResolveNcmTrackSupplementRequest {
                    song_id: track,
                    dynamic_cover: None,
                },
                self.full_metadata.cancel.clone(),
            );
        self.full_metadata.task = Some(cx.spawn(async move |this, cx| {
            let Ok(ticket) = ticket else {
                return;
            };
            let Ok(response) = ticket.result().await else {
                return;
            };
            if response.song_id != track {
                return;
            }
            let reference = |kind, name, id: Option<i64>| CollectionReference {
                id: id.and_then(|id| CollectionId::new(Provider::Ncm, kind, id.to_string()).ok()),
                name,
            };
            let display = TrackDisplay {
                artists: response
                    .artists
                    .into_iter()
                    .map(|artist| reference(CollectionKind::Artist, artist.name, Some(artist.id)))
                    .collect(),
                album: response
                    .album
                    .map(|name| reference(CollectionKind::Album, name, response.album_id)),
                alias: response.alias,
                cloud: false,
            };
            let _ = this.update(cx, |player, cx| {
                if player.full_metadata.track == Some(track) {
                    player.full_metadata.display = display;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn metadata(&self, show_source: bool) -> TrackMetadata {
        let playback = &self.snapshot.playback;
        let local = local_track(&self.snapshot);
        let display = &playback.track_display;
        let supplemental = &self.full_metadata.display;
        let artists = if display.artists.iter().any(|artist| artist.id.is_some())
            || supplemental.artists.is_empty()
        {
            &display.artists
        } else {
            &supplemental.artists
        };
        let mut artists: Vec<_> = artists
            .iter()
            .filter(|artist| !artist.name.trim().is_empty())
            .map(InfoLink::online)
            .collect();
        if artists.is_empty() {
            let credit = local
                .and_then(|track| track.artist.as_deref())
                .unwrap_or(&playback.artist);
            artists.extend(split_artist_names(Some(credit)).map(|name| InfoLink {
                text: name.to_owned(),
                route: local.map(|_| Route::Artist(name.to_owned())),
            }));
        }
        if artists.is_empty() {
            artists.push(InfoLink {
                text: crate::tr!("recent.unknown_artist").into(),
                route: None,
            });
        }
        let album = display
            .album
            .as_ref()
            .filter(|album| album.id.is_some())
            .or(supplemental.album.as_ref())
            .or(display.album.as_ref())
            .filter(|album| !album.name.trim().is_empty())
            .map(InfoLink::online)
            .or_else(|| {
                let name = local
                    .and_then(|track| track.album.as_deref())
                    .unwrap_or(&playback.album)
                    .trim();
                (!name.is_empty()).then(|| InfoLink {
                    text: name.to_owned(),
                    route: local.map(|_| Route::Album(name.to_owned())),
                })
            });
        let source = show_source.then(|| match playback.track_id {
            Some(TrackId::Ncm(_)) if display.cloud => crate::tr!("player.source_cloud"),
            Some(TrackId::Ncm(_)) => crate::tr!("player.comments_netease"),
            Some(TrackId::Qq(_)) => crate::tr!("player.comments_qq"),
            Some(TrackId::Kugou(_)) => crate::tr!("player.comments_kugou"),
            None if playback.is_stream() => {
                if local.is_some() {
                    "WebDAV"
                } else {
                    crate::tr!("player.source_stream")
                }
            }
            None => crate::tr!("player.source_local"),
        });
        let quality = playback.stream_quality.map(quality_label).or_else(|| {
            local
                .and_then(|track| track.quality())
                .map(|label| match label {
                    "SQ" => (crate::tr!("player.quality_lossless"), true),
                    "Hi-Res" => ("Hi-Res", true),
                    label => (label, false),
                })
        });
        TrackMetadata {
            artists,
            album,
            alias: display
                .alias
                .as_ref()
                .or(supplemental.alias.as_ref())
                .filter(|s| !s.trim().is_empty())
                .cloned(),
            source,
            quality,
            lyric: self.snapshot.lyrics.format,
        }
    }
}

fn quality_label(quality: StreamQuality) -> (&'static str, bool) {
    use StreamQuality::*;
    match quality {
        Ncm(NcmQuality::Jymaster) => (crate::tr!("player.quality_master"), false),
        Ncm(NcmQuality::Sky) => (crate::tr!("player.quality_spatial"), false),
        Ncm(NcmQuality::Jyeffect) => (crate::tr!("player.quality_surround"), false),
        Ncm(NcmQuality::Hires) | Qq(QqQuality::HiRes) | Kugou(KugouQuality::Flac24) => {
            ("Hi-Res", true)
        }
        Ncm(NcmQuality::Lossless) | Qq(QqQuality::Flac) | Kugou(KugouQuality::Flac) => {
            (crate::tr!("player.quality_lossless"), true)
        }
        Ncm(NcmQuality::Exhigh) | Qq(QqQuality::Mp3_320) | Kugou(KugouQuality::K320) => {
            ("HQ", false)
        }
        Ncm(NcmQuality::Higher) => ("MQ", false),
        Ncm(NcmQuality::Standard)
        | Qq(QqQuality::Aac | QqQuality::Mp3_128)
        | Kugou(KugouQuality::K128) => ("LQ", false),
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct TrackMetadata {
    artists: Vec<InfoLink>,
    pub album: Option<InfoLink>,
    pub alias: Option<String>,
    source: Option<&'static str>,
    quality: Option<(&'static str, bool)>,
    lyric: Option<&'static str>,
}

#[derive(Clone, PartialEq)]
pub(super) struct InfoLink {
    text: String,
    route: Option<Route>,
}

impl InfoLink {
    fn online(reference: &CollectionReference) -> Self {
        Self {
            text: reference.name.clone(),
            route: crate::online_track::reference_route(reference),
        }
    }

    pub fn render(
        &self,
        id: impl Into<ElementId>,
        ink: u32,
        player: &WeakEntity<PlayerView>,
    ) -> Stateful<Div> {
        self.link(id, ink, player, false)
    }

    fn link(
        &self,
        id: impl Into<ElementId>,
        ink: u32,
        player: &WeakEntity<PlayerView>,
        apple_artist: bool,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .min_w_0()
            .truncate()
            .child(crate::typography::label(self.text.clone()))
            .when_some(self.route.clone(), |el, route| {
                let player = player.clone();
                el.role(Role::Link)
                    .tab_index(0)
                    .tab_stop(true)
                    .cursor_pointer()
                    .when(!apple_artist, |el| el.text_color(tint(ink, 0.6)))
                    .hover(move |style| {
                        if apple_artist {
                            style.text_color(tint(ink, 0.8))
                        } else {
                            style.text_color(rgb(ink)).underline()
                        }
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = player.update(cx, |player, cx| {
                            if player.full {
                                player.mode(false, window, cx);
                                cx.emit(Navigate(route.clone()));
                            }
                        });
                    })
            })
    }
}

impl TrackMetadata {
    pub fn artists(&self, ink: u32, player: &WeakEntity<PlayerView>, apple: bool) -> Div {
        div()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_hidden()
            .children(self.artists.iter().enumerate().map(|(index, artist)| {
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .when(index > 0, |el| {
                        if apple {
                            el.child(", ")
                        } else {
                            el.child(div().px(px(4.)).opacity(0.5).child("/"))
                        }
                    })
                    .child(artist.link(("full-artist", index), ink, player, apple))
            }))
    }

    pub fn badges(&self, font: f32, ink: u32, player: &WeakEntity<PlayerView>) -> Div {
        let badge = |label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(6.))
                .py(px(TrackInfoStyle::BADGE_PADDING_Y))
                .rounded(px(6.))
                .border_1()
                .border_color(tint(ink, 0.3))
                .text_color(tint(ink, 0.6))
                .text_size(px(font))
                .line_height(px(font))
                .child(label)
        };
        let player = player.clone();
        let (quality, lossless) = self
            .quality
            .unwrap_or((crate::tr!("player.quality_unknown"), false));
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .when_some(self.source, |el, source| el.child(badge(source)))
            .child(
                badge(quality)
                    .id("full-quality")
                    .tab_index(0)
                    .tab_stop(true)
                    .role(Role::Button)
                    .aria_label(crate::tr!("assets.output_information"))
                    .cursor_pointer()
                    .hover(|style| style.border_color(tint(ink, 0.6)))
                    .when(lossless, |el| {
                        el.child(
                            icon(Icon::Lossless, font * 1.35, ink)
                                .h(px(font))
                                .opacity(0.6),
                        )
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = player.update(cx, |player, cx| {
                            if player.full {
                                player.toolbox.open(toolbox::Tool::Output, window, cx);
                            }
                        });
                    }),
            )
            .child(crate::menu::dropdown_trigger(
                "full-lyric-source-menu",
                badge(self.lyric.unwrap_or("NO-LRC"))
                    .id("full-lyric-source")
                    .tab_index(0)
                    .tab_stop(true)
                    .role(Role::Button)
                    .aria_label(crate::tr!("settings.option_lyric_source_preference"))
                    .cursor_pointer()
                    .hover(|style| style.border_color(tint(ink, 0.6))),
                Anchor::BottomCenter,
                move |menu, _, cx| lyric_source_menu(menu.cover_select(ink), cx),
            ))
    }
}

fn lyric_source_menu(mut menu: crate::menu::Menu, cx: &App) -> crate::menu::Menu {
    use sumi_application::application::assets::LyricSourcePreference;
    let current = cx
        .global::<crate::preferences::Preferences>()
        .lyric_resolution
        .source_preference;
    for mode in LyricSourcePreference::ALL {
        menu = menu.item(
            MenuItem::new(crate::preferences::lyric_source_label(mode))
                .checked(mode == current)
                .on_click(move |_, _, cx| {
                    crate::preferences::change(cx, |p| p.lyric_resolution.source_preference = mode);
                }),
        );
    }
    menu
}
