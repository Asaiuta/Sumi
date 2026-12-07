//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn request_audit_thumbnail(view: &Shell, serial: u32) -> serde_json::Value {
    let covers = &view.client.covers;
    let revision = covers.revision();
    let _ = covers.get_pixels(&format!("sumi-native-audit-local-miss-{serial}"), 64);
    serde_json::json!({ "before": revision })
}

pub(crate) fn publish_playback(view: &Shell, track_id: Option<u64>) {
    crate::service_adapter::probe::publish_track_id(
        &view.client,
        track_id.map(sumi_application::TrackId::Ncm),
    );
}

pub(crate) struct ProbeViews {
    pub account: Entity<crate::account::AccountView>,
    pub cloud: Option<Entity<crate::cloud::CloudView>>,
    pub liked: Option<Entity<crate::liked::LikedView>>,
    pub search: Option<Entity<crate::search::SearchView>>,
    pub online: Option<Entity<crate::online::OnlineView>>,
    pub daily: Option<Entity<crate::daily::DailyView>>,
}

pub(crate) fn state(
    view: &Shell,
    route: Option<crate::native_probe::ProbeRoute>,
    cx: &App,
) -> serde_json::Value {
    let account = view.account.read(cx);
    let (login, menu) = crate::account::probe::surfaces(account);
    use crate::native_probe::content_state;
    let content = match view.displayed_route.page() {
        Page::Daily => Some(content_state(
            view.daily
                .as_ref()
                .expect("active page initialized")
                .read(cx),
            cx,
        )),
        Page::Favorites => Some(content_state(
            view.favorites
                .as_ref()
                .expect("active page initialized")
                .read(cx),
            cx,
        )),
        Page::Downloads => Some(content_state(
            view.downloads
                .as_ref()
                .expect("active page initialized")
                .read(cx),
            cx,
        )),
        Page::Recent => Some(content_state(
            view.recent
                .as_ref()
                .expect("active page initialized")
                .read(cx),
            cx,
        )),
        Page::Collections => Some(content_state(
            view.collections
                .as_ref()
                .expect("active page initialized")
                .read(cx),
            cx,
        )),
        Page::Library => Some(content_state(view.library.read(cx), cx)),
        Page::Search => Some(content_state(
            view.search
                .as_ref()
                .expect("active page initialized")
                .read(cx),
            cx,
        )),
        Page::Online => Some(content_state(
            view.online
                .as_ref()
                .expect("active page initialized")
                .read(cx),
            cx,
        )),
        Page::Liked => Some(content_state(
            view.liked
                .as_ref()
                .expect("active page initialized")
                .read(cx),
            cx,
        )),
        Page::Cloud => Some(content_state(
            view.cloud
                .as_ref()
                .expect("active page initialized")
                .read(cx),
            cx,
        )),
        Page::Home | Page::Statistics | Page::MediaSources => None,
    };
    serde_json::json!({
        "route": format!("{:?}", view.displayed_route),
        "thumbnail_revision": view.client.covers.revision(),
        "motion_preferences": {
            "seamless_transition": cx.global::<Preferences>().seamless_transition,
            "route_transition": cx.global::<Preferences>().route_transition,
            "reduce_motion_preference": cx.global::<Preferences>().reduce_motion,
            "reduce_motion_effective": cx.reduce_motion(),
            "player_layout": cx.global::<Preferences>().player_layout,
        },
        "route_motion": view.route_motion.as_ref().map(|motion| {
            let (opacity, offset, scale, moving) = motion.sample();
            serde_json::json!({
                "opacity": opacity,
                "offset": f32::from(offset),
                "scale": scale,
                "moving": moving,
                "leaving": motion.leaving,
                "elapsed_ms": motion.started.elapsed().as_secs_f32() * 1000.,
            })
        }),
        "shared_cover": view.shared_cover.as_ref().map(|shared| {
            crate::shared_cover::probe::state(&shared.motion, Some(&shared.key))
        }),
        "initialized_pages": {
            "library": true, "home": view.home.is_some(), "statistics": view.statistics.is_some(),
            "recent": view.recent.is_some(), "liked": view.liked.is_some(), "daily": view.daily.is_some(),
            "favorites": view.favorites.is_some(), "cloud": view.cloud.is_some(),
            "downloads": view.downloads.is_some(), "media_sources": view.media_sources.is_some(),
            "online": view.online.is_some(), "search": view.search.is_some(),
            "collections": view.collections.is_some(),
        },
        "playlist_pickers_created": crate::render_probe::playlist_pickers_created(),
        "route_matches": route.is_none_or(|route| view.displayed_route == Route::from(route))
            && view.displayed_route == view.history.read(cx).current,
        "account_id": account.active_user_id(),
        "login_dialog": login,
        "account_menu": menu,
        "cloud_upload_dialog": view.cloud.as_ref().is_some_and(|view| crate::cloud::probe::upload_open(view.read(cx), cx)),
        "liked_online": view.liked.as_ref().is_some_and(|view| crate::liked::probe::online(view.read(cx))),
        "content": content,
        "settings_open": crate::settings::probe::category(view.settings.read(cx)).is_some(),
        "online": view.online.as_ref().map(|view| crate::online::probe::detail(view.read(cx))),
    })
}

pub(crate) fn views(view: &Shell) -> ProbeViews {
    ProbeViews {
        account: view.account.clone(),
        cloud: view.cloud.clone(),
        liked: view.liked.clone(),
        search: view.search.clone(),
        online: view.online.clone(),
        daily: view.daily.clone(),
    }
}
