//! Named native provider operations; no transport routes cross this boundary.
use super::{
    browse::{self, Kind},
    cloud_page,
    collection::{self, CollectionKind, DetailRoute, PageItems, PageRequest},
    favorites_page, ncm_id, read_likelist_ids, NcmCatalogService, NcmCloudService,
    NcmPlaylistService, RequestContext,
};
use crate::application::catalog::{
    CatalogEntry, CatalogError, CatalogKind, CatalogPage, CatalogPageRequest, CatalogTrack,
    ParsedCatalogPage, Provider,
};
use crate::{
    application::{
        jobs::{Cancellation, Ticket},
        AppError,
    },
    TrackId,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use sumi_ncm_api::{NcmApiResponse, NcmCrypto, NcmQuery, NcmRequestOptions};

#[derive(Clone, Debug, Default)]
pub struct SubscriptionCounts {
    pub playlists: u64,
    pub albums: u64,
    pub artists: u64,
}

pub struct AccountLikes {
    pub members: HashSet<TrackId>,
    pub ordered: Vec<TrackId>,
}

#[derive(Clone, Debug)]
pub struct UserPlaylist {
    pub id: u64,
    pub name: String,
    pub creator_id: u64,
    pub track_count: usize,
    pub cover_url: Option<String>,
    pub description: Option<String>,
    pub favorite: bool,
    pub updated_at_epoch_secs: i64,
}

impl NcmCatalogService {
    pub fn hot_search(&self) -> Result<Ticket<Vec<browse::HotWord>>, AppError> {
        self.0.perform(false, |context| async move {
            browse::hot_words(&checked(
                context.client.search_hot_detail(&query(&context)).await?,
            )?)
        })
    }

    pub fn search_suggestions(
        &self,
        keywords: String,
    ) -> Result<Ticket<Vec<CatalogEntry>>, AppError> {
        self.0.perform(false, |context| async move {
            let query = query(&context).param("keywords", keyword(&keywords)?);
            browse::suggestions(&checked(context.client.search_suggest(&query).await?)?)
        })
    }

    pub fn search_catalog(
        &self,
        keywords: String,
        kind: Kind,
        offset: usize,
    ) -> Result<Ticket<browse::Page>, AppError> {
        self.0.perform(false, move |context| {
            search_catalog_request(context, keywords, kind, offset, 50)
        })
    }

    pub fn search_catalog_with_cancellation(
        &self,
        keywords: String,
        kind: Kind,
        offset: usize,
        cancel: Cancellation,
    ) -> Result<Ticket<browse::Page>, AppError> {
        self.0.perform_cancellable(cancel, move |context| {
            search_catalog_request(context, keywords, kind, offset, 50)
        })
    }

    pub(crate) fn search_catalog_page(
        &self,
        request: CatalogPageRequest,
        cancel: Cancellation,
    ) -> Result<Ticket<CatalogPage>, AppError> {
        self.0
            .perform_cancellable(cancel, move |context| async move {
                let query = request.query();
                if query.provider() != Provider::Ncm {
                    return Err(AppError::InvalidInput(
                        "NCM catalog adapter received a different provider".into(),
                    ));
                }
                if query
                    .account_revision()
                    .is_some_and(|revision| revision != context.revision)
                {
                    return Err(AppError::Conflict(
                        "NCM account changed before catalog request started".into(),
                    ));
                }
                let offset = match request.position() {
                    crate::application::catalog::CatalogPosition::NcmOffset(offset) => {
                        usize::try_from(offset).map_err(|_| {
                            AppError::InvalidInput("NCM catalog offset is too large".into())
                        })?
                    }
                    crate::application::catalog::CatalogPosition::Page(_) => {
                        return Err(AppError::InvalidInput(
                            "NCM catalog continuation must use offsets".into(),
                        ));
                    }
                };
                let kind = match query.kind() {
                    CatalogKind::Track => Kind::Song,
                    CatalogKind::Album => Kind::Album,
                    CatalogKind::Artist => Kind::Artist,
                    CatalogKind::Playlist => Kind::Playlist,
                };
                let page = search_catalog_request(
                    context,
                    query.keywords().to_owned(),
                    kind,
                    offset,
                    query.page_size(),
                )
                .await?;
                let raw_item_count = page.next_offset.checked_sub(offset).ok_or_else(|| {
                    AppError::Upstream("NCM search offset moved backwards".into())
                })?;
                let entries = page.items;
                let has_more = page.more;
                let rejected_count = raw_item_count.saturating_sub(entries.len());
                let parsed = ParsedCatalogPage::new(entries, raw_item_count, rejected_count, None);
                request
                    .finish_with_more(parsed, has_more)
                    .map_err(catalog_error_to_app)
            })
    }

    pub fn collection(&self, route: DetailRoute) -> Result<Ticket<collection::Detail>, AppError> {
        self.0.perform(false, move |context| async move {
            let query = query(&context).param("id", &positive(route.id)?.to_string());
            let response = match route.kind {
                CollectionKind::Album => context.client.album(&query).await?,
                CollectionKind::Artist => context.client.artists(&query).await?,
                CollectionKind::Playlist => context.client.playlist_detail(&query).await?,
            };
            let mut detail = collection::parse(route, &checked(response)?)?;
            detail.account = context
                .user_id
                .and_then(|id| u64::try_from(id).ok())
                .map(|id| (id, context.revision));
            if route.kind == CollectionKind::Artist {
                let page =
                    collection_page(&context, route, PageRequest::Albums { offset: 0 }).await?;
                let PageItems::Albums(albums) = page.items else {
                    return Err(AppError::Upstream(
                        "Artist album request returned tracks".into(),
                    ));
                };
                detail.albums = albums;
                detail.albums_offset = page.next_offset;
                detail.more_albums = page.more;
            }
            Ok(detail)
        })
    }

    pub fn collection_page(
        &self,
        route: DetailRoute,
        request: PageRequest,
    ) -> Result<Ticket<collection::Page>, AppError> {
        self.0.perform(false, move |context| async move {
            collection_page(&context, route, request).await
        })
    }

    pub fn toggle_collection_subscription(
        &self,
        user: u64,
        route: DetailRoute,
    ) -> Result<Ticket<bool>, AppError> {
        self.0.perform(true, move |context| async move {
            require_user(&context, user)?;
            let selected = subscribed(&context, route).await?;
            context.commit(|_| Ok(())).await?;
            let query = query(&context)
                .param("id", &positive(route.id)?.to_string())
                .param("t", if selected { "2" } else { "1" });
            checked(match route.kind {
                CollectionKind::Album => context.client.album_sub(&query).await?,
                CollectionKind::Artist => context.client.artist_sub(&query).await?,
                CollectionKind::Playlist => context.client.playlist_subscribe(&query).await?,
            })?;
            Ok(!selected)
        })
    }

    pub fn subscription_counts(
        &self,
        account: (u64, u64),
    ) -> Result<Ticket<SubscriptionCounts>, AppError> {
        self.0.perform(false, move |context| async move {
            require_account_revision(&context, account)?;
            let query = query(&context);
            let (value, albums) = tokio::try_join!(
                async { checked(context.client.user_subcount(&query).await?) },
                favorite_album_count(&context, account.0),
            )?;
            Ok(SubscriptionCounts {
                playlists: value["createdPlaylistCount"]
                    .as_u64()
                    .unwrap_or_default()
                    .saturating_add(value["subPlaylistCount"].as_u64().unwrap_or_default()),
                albums,
                artists: value["artistCount"].as_u64().unwrap_or_default(),
            })
        })
    }

    pub fn favorites_page(
        &self,
        user: u64,
        kind: Kind,
        offset: usize,
    ) -> Result<Ticket<favorites_page::Page>, AppError> {
        self.0.perform(false, move |context| async move {
            require_user(&context, user)?;
            favorites_page(&context, user, kind, offset).await
        })
    }
}

async fn favorite_album_count(context: &RequestContext, user: u64) -> Result<u64, AppError> {
    let mut offset = 0;
    let mut count = 0;
    loop {
        let page = favorites_page(context, user, Kind::Album, offset).await?;
        count += page.items.len() as u64;
        if !page.more {
            return Ok(count);
        }
        offset += page.consumed;
        if offset >= 100_000 {
            return Err(AppError::Upstream("Album pagination limit exceeded".into()));
        }
    }
}

async fn favorites_page(
    context: &RequestContext,
    user: u64,
    kind: Kind,
    offset: usize,
) -> Result<favorites_page::Page, AppError> {
    let query = query(context)
        .param("uid", &user.to_string())
        .param("limit", &favorites_page::PAGE_SIZE.to_string())
        .param("offset", &offset.to_string());
    let response = match kind {
        Kind::Playlist => context.client.user_playlist(&query).await?,
        Kind::Album => context.client.album_sublist(&query).await?,
        Kind::Artist => context.client.artist_sublist(&query).await?,
        Kind::Song => return Err(AppError::InvalidInput("Unsupported collection kind".into())),
    };
    favorites_page::parse(&checked(response)?, user, kind)
}

impl NcmCloudService {
    pub fn cloud_page(
        &self,
        user: u64,
        offset: usize,
    ) -> Result<Ticket<cloud_page::Page>, AppError> {
        self.0.perform(false, move |context| async move {
            require_user(&context, user)?;
            let query = query(&context)
                .param("limit", "200")
                .param("offset", &offset.to_string());
            cloud_page::parse(&checked(context.client.user_cloud(&query).await?)?, offset)
        })
    }

    pub fn delete_cloud_tracks(
        &self,
        user: u64,
        ids: Vec<TrackId>,
    ) -> Result<Ticket<()>, AppError> {
        self.0.perform(true, move |context| async move {
            require_user(&context, user)?;
            // The SDK's single-song helper wraps `id` in one array element;
            // passing a comma list there would delete neither requested song.
            let payload = cloud_delete_payload(&ids)?;
            checked(
                context
                    .client
                    .request(
                        "/api/cloud/del",
                        payload,
                        NcmRequestOptions {
                            crypto: NcmCrypto::Weapi,
                            cookie: context.cookie.clone(),
                            ..Default::default()
                        },
                    )
                    .await?,
            )?;
            Ok(())
        })
    }

    pub fn set_online_liked(
        &self,
        account: (u64, u64),
        id: TrackId,
        liked: bool,
    ) -> Result<Ticket<()>, AppError> {
        self.0.perform(true, move |context| async move {
            require_account_revision(&context, account)?;
            let query = query(&context)
                .param("id", &ncm_id(id)?.to_string())
                .param("like", if liked { "true" } else { "false" });
            checked(context.client.like(&query).await?)?;
            Ok(())
        })
    }
}

impl NcmCatalogService {
    /// One bounded page preserves caller ordering, including omitted provider rows.
    pub fn account_song_details(
        &self,
        account: (u64, u64),
        ids: Vec<TrackId>,
    ) -> Result<Ticket<Vec<CatalogTrack>>, AppError> {
        self.0.perform(false, move |context| async move {
            require_account_revision(&context, account)?;
            let value = checked(
                context
                    .client
                    .song_detail(&query(&context).param("ids", &id_list(&ids)?))
                    .await?,
            )?;
            let songs = value["songs"]
                .as_array()
                .ok_or_else(|| AppError::Upstream("Song details missing".into()))?;
            let mut by_id: HashMap<_, _> = songs
                .iter()
                .filter_map(browse::song)
                .map(|song| (song.id, song))
                .collect();
            Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
        })
    }
}

impl NcmPlaylistService {
    pub fn account_likes(&self, account: (u64, u64)) -> Result<Ticket<AccountLikes>, AppError> {
        self.0.perform(false, move |context| async move {
            require_account_revision(&context, account)?;
            let (user, _) = account;
            let query = query(&context).param("uid", &user.to_string());
            let (likes, ordered) = tokio::try_join!(
                async { checked(context.client.likelist(&query).await?) },
                liked_playlist_order(&context, &query, user),
            )?;
            if !likes["ids"].is_array() && !likes["data"]["ids"].is_array() {
                return Err(AppError::Upstream("Like list missing ids".into()));
            }
            Ok(AccountLikes {
                members: read_likelist_ids(&likes).into_iter().collect(),
                ordered,
            })
        })
    }

    pub fn account_playlists(&self, user: u64) -> Result<Ticket<Vec<UserPlaylist>>, AppError> {
        self.0.perform(false, move |context| async move {
            require_user(&context, user)?;
            let mut output = Vec::new();
            let mut seen = HashSet::new();
            let mut offset = 0;
            loop {
                let query = query(&context)
                    .param("uid", &user.to_string())
                    .param("limit", "1000")
                    .param("offset", &offset.to_string());
                let value = checked(context.client.user_playlist(&query).await?)?;
                let rows = value["playlist"]
                    .as_array()
                    .ok_or_else(|| AppError::Upstream("Playlist list missing".into()))?;
                offset += rows.len();
                for row in rows {
                    let (Some(id), Some(name), Some(creator)) = (
                        row["id"].as_u64(),
                        row["name"].as_str(),
                        row["creator"]["userId"].as_u64(),
                    ) else {
                        continue;
                    };
                    if id == 0 || !seen.insert(id) {
                        continue;
                    }
                    output.push(UserPlaylist {
                        id,
                        name: name.into(),
                        creator_id: creator,
                        track_count: row["trackCount"].as_u64().unwrap_or_default() as usize,
                        cover_url: row["coverImgUrl"].as_str().map(str::to_owned),
                        description: row["description"].as_str().map(str::to_owned),
                        favorite: row["specialType"].as_u64() == Some(5),
                        updated_at_epoch_secs: row["updateTime"].as_i64().unwrap_or_default()
                            / 1000,
                    });
                }
                if rows.is_empty() || !value["more"].as_bool().unwrap_or(rows.len() == 1000) {
                    break;
                }
                if offset >= 100_000 {
                    return Err(AppError::Upstream(
                        "Playlist pagination limit exceeded".into(),
                    ));
                }
            }
            Ok(output)
        })
    }

    pub fn create_online_playlist(
        &self,
        user: u64,
        name: String,
        private: bool,
    ) -> Result<Ticket<u64>, AppError> {
        self.0.perform(true, move |context| async move {
            require_user(&context, user)?;
            let query = query(&context)
                .param("name", keyword(&name)?)
                .param("privacy", if private { "10" } else { "0" });
            let value = checked(context.client.playlist_create(&query).await?)?;
            value["playlist"]["id"]
                .as_u64()
                .or_else(|| value["id"].as_u64())
                .filter(|id| *id > 0)
                .ok_or_else(|| AppError::Upstream("Created playlist missing identity".into()))
        })
    }

    pub fn add_online_playlist_tracks(
        &self,
        user: u64,
        playlist: u64,
        ids: Vec<TrackId>,
    ) -> Result<Ticket<()>, AppError> {
        self.0.perform(true, move |context| async move {
            require_user(&context, user)?;
            let query = query(&context)
                .param("pid", &positive(playlist)?.to_string())
                .param("tracks", &id_list(&ids)?)
                .param("op", "add");
            checked(context.client.playlist_tracks(&query).await?)?;
            Ok(())
        })
    }

    /// Destructive playlist edits bind to the account revision shown in the detail.
    pub fn edit_online_playlist(
        &self,
        account: (u64, u64),
        playlist: u64,
        edit: PlaylistEdit,
    ) -> Result<Ticket<()>, AppError> {
        self.0.perform(true, move |context| async move {
            let data = &context;
            edit_playlist_with(
                &context,
                account,
                playlist,
                edit,
                |q| async move { data.client.playlist_detail(&q).await },
                |edit, q| async move {
                    match edit {
                        PlaylistEdit::RemoveTracks(_) => data.client.playlist_tracks(&q).await,
                        PlaylistEdit::Rename(_) => data.client.playlist_name_update(&q).await,
                        PlaylistEdit::Delete => data.client.playlist_delete(&q).await,
                    }
                },
            )
            .await
        })
    }
}

async fn liked_playlist_order(
    context: &RequestContext,
    query: &NcmQuery,
    user: u64,
) -> Result<Vec<TrackId>, AppError> {
    let value = checked(
        context
            .client
            .user_playlist(&query.clone().param("limit", "1"))
            .await?,
    )?;
    let Some(id) = liked_playlist_id(&value, user)? else {
        return Ok(Vec::new());
    };
    let value = checked(
        context
            .client
            .playlist_detail(&query.clone().param("id", &id.to_string()))
            .await?,
    )?;
    read_liked_playlist_order(id, &value)
}

fn read_liked_playlist_order(id: u64, value: &Value) -> Result<Vec<TrackId>, AppError> {
    let detail = collection::parse(DetailRoute::new(CollectionKind::Playlist, id), value)?;
    Ok(detail
        .tracks
        .into_iter()
        .map(|track| track.id)
        .chain(detail.missing)
        .collect())
}

fn liked_playlist_id(value: &Value, user: u64) -> Result<Option<u64>, AppError> {
    let lists = value["playlist"]
        .as_array()
        .ok_or_else(|| AppError::Upstream("Playlist list missing".into()))?;
    lists
        .first()
        .map(|row| {
            row["id"]
                .as_u64()
                .filter(|id| *id > 0 && row["creator"]["userId"].as_u64() == Some(user))
                .ok_or_else(|| AppError::Upstream("Liked playlist identity missing".into()))
        })
        .transpose()
}

async fn search_catalog_request(
    context: RequestContext,
    keywords: String,
    kind: Kind,
    offset: usize,
    limit: usize,
) -> Result<browse::Page, AppError> {
    let query = query(&context)
        .param("keywords", keyword(&keywords)?)
        .param("type", &kind.code().to_string())
        .param("limit", &limit.to_string())
        .param("offset", &offset.to_string());
    browse::results(
        &checked(context.client.cloudsearch(&query).await?)?,
        kind,
        offset,
    )
}

fn catalog_error_to_app(error: CatalogError) -> AppError {
    AppError::Upstream(error.to_string())
}

#[derive(Clone)]
pub enum PlaylistEdit {
    RemoveTracks(Vec<TrackId>),
    Rename(String),
    Delete,
}

// Keep account, ownership and response checks on the same path for provider calls
// and deterministic tests that hold a detail response across an account switch.
async fn edit_playlist_with<D, DF, M, MF>(
    context: &RequestContext,
    account: (u64, u64),
    playlist: u64,
    edit: PlaylistEdit,
    detail: D,
    mutate: M,
) -> Result<(), AppError>
where
    D: FnOnce(NcmQuery) -> DF,
    DF: std::future::Future<Output = Result<NcmApiResponse, sumi_ncm_api::NcmApiError>>,
    M: FnOnce(PlaylistEdit, NcmQuery) -> MF,
    MF: std::future::Future<Output = Result<NcmApiResponse, sumi_ncm_api::NcmApiError>>,
{
    require_account_revision(context, account)?;
    let id = positive(playlist)?.to_string();
    let mutation = match &edit {
        PlaylistEdit::RemoveTracks(ids) => query(context)
            .param("pid", &id)
            .param("tracks", &id_list(ids)?)
            .param("op", "del"),
        PlaylistEdit::Rename(name) => query(context)
            .param("id", &id)
            .param("name", keyword(name)?),
        PlaylistEdit::Delete => query(context).param("id", &id),
    };
    let detail = checked(detail(query(context).param("id", &id)).await?)?;
    if detail["playlist"]["id"].as_u64() != Some(playlist)
        || detail["playlist"]["creator"]["userId"].as_u64() != Some(account.0)
        || detail["playlist"]["specialType"].as_u64() == Some(5)
    {
        return Err(AppError::Conflict(
            "Only the playlist owner may edit it".into(),
        ));
    }
    require_account_revision(context, account)?;
    checked(mutate(edit, mutation).await?)?;
    context
        .commit(|state| {
            state.changes.publish(&[super::Domain::Playlists]);
            Ok(())
        })
        .await
}

fn require_account_revision(context: &RequestContext, account: (u64, u64)) -> Result<(), AppError> {
    require_user(context, account.0)?;
    if context.revision != account.1
        || context
            .state
            .online
            .account_revision
            .load(std::sync::atomic::Ordering::Acquire)
            != account.1
    {
        return Err(AppError::Conflict("NetEase account changed".into()));
    }
    Ok(())
}

#[cfg(test)]
mod playlist_account_tests {
    use super::{edit_playlist_with, liked_playlist_id, read_liked_playlist_order, PlaylistEdit};
    use crate::application::{AppError, AppOptions, AppRuntime, AppServices};
    use crate::TrackId;
    use serde_json::{json, Value};
    use sumi_ncm_api::NcmApiResponse;

    #[test]
    fn liked_collection_keeps_playlist_order_when_membership_order_differs() {
        let playlists = json!({"playlist": [{"id": 12, "creator": {"userId": 42}}]});
        let id = liked_playlist_id(&playlists, 42).unwrap().unwrap();
        assert!(liked_playlist_id(&playlists, 43).is_err());

        let detail = json!({"code": 200, "playlist": {
            "id": 12, "name": "Liked songs",
            "tracks": [{"id": 90, "name": "First"}, {"id": 50, "name": "Second"}],
            "trackIds": [{"id": 90}, {"id": 50}, {"id": 70}, {"id": 10}]
        }});
        let order = read_liked_playlist_order(id, &detail).unwrap();
        assert_eq!(order, [90, 50, 70, 10].map(TrackId::Ncm));
        let membership = super::read_likelist_ids(&json!({"ids": [10, 50, 70, 90]}));
        assert_ne!(order, membership);
    }

    fn account(app: &AppServices, id: i64) -> u64 {
        app.accounts()
            .save(crate::app_database::NcmAccountUpsert {
                user_id: id,
                cookie: "local-fixture".into(),
                nickname: None,
                avatar_url: None,
                vip_type: None,
                level: None,
                signin_at_ms: None,
            })
            .unwrap()
            .blocking_result()
            .unwrap()
            .revision
    }
    fn response(body: Value) -> NcmApiResponse {
        NcmApiResponse {
            status: 200,
            body,
            cookie: vec![],
        }
    }
    fn detail() -> Value {
        json!({"code":200,"playlist":{"id":9,"creator":{"userId":1},"specialType":0}})
    }

    #[test]
    fn ownership_and_special_playlists_reject_before_mutation() {
        let directory =
            std::env::temp_dir().join(format!("sumi-playlist-owner-{}", rand::random::<u64>()));
        let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let revision = account(&app, 1);
        for body in [
            json!({"code":200,"playlist":{"id":9,"creator":{"userId":2}}}),
            json!({"code":200,"playlist":{"id":10,"creator":{"userId":1}}}),
            json!({"code":200,"playlist":{"id":9,"creator":{"userId":1},"specialType":5}}),
            json!({"code":200}),
        ] {
            let result = app
                .ncm()
                .0
                .perform(true, move |context| async move {
                    edit_playlist_with(
                        &context,
                        (1, revision),
                        9,
                        PlaylistEdit::Delete,
                        |_| async move { Ok(response(body)) },
                        |_, _| async { panic!("unowned playlist reached mutation") },
                    )
                    .await
                })
                .unwrap()
                .blocking_result();
            assert!(matches!(result, Err(AppError::Conflict(_))));
        }
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn edit_payloads_and_business_results_publish_only_confirmed_success() {
        let directory =
            std::env::temp_dir().join(format!("sumi-playlist-edit-{}", rand::random::<u64>()));
        let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let revision = account(&app, 1);
        for edit in [
            PlaylistEdit::Rename("  New name  ".into()),
            PlaylistEdit::Delete,
            PlaylistEdit::RemoveTracks(vec![crate::TrackId::Ncm(7), crate::TrackId::Ncm(8)]),
        ] {
            for success in [false, true] {
                let edit = edit.clone();
                let before = app.subscribe().unwrap().initial;
                let result = app
                    .ncm()
                    .0
                    .perform(true, move |context| async move {
                        edit_playlist_with(
                            &context,
                            (1, revision),
                            9,
                            edit,
                            |q| async move {
                                assert_eq!(q.params["id"], "9");
                                assert_eq!(q.cookie.as_deref(), Some("local-fixture"));
                                Ok(response(detail()))
                            },
                            move |edit, q| async move {
                                assert_eq!(q.cookie.as_deref(), Some("local-fixture"));
                                match edit {
                                    PlaylistEdit::RemoveTracks(_) => {
                                        assert_eq!(q.params["pid"], "9");
                                        assert_eq!(q.params["tracks"], "7,8");
                                        assert_eq!(q.params["op"], "del");
                                    }
                                    PlaylistEdit::Rename(_) => {
                                        assert_eq!(q.params["id"], "9");
                                        assert_eq!(q.params["name"], "New name");
                                    }
                                    PlaylistEdit::Delete => assert_eq!(q.params["id"], "9"),
                                }
                                Ok(response(if success {
                                    json!({"code":200})
                                } else {
                                    json!({"code":403,"message":"owned rejection"})
                                }))
                            },
                        )
                        .await
                    })
                    .unwrap()
                    .blocking_result();
                if success {
                    result.unwrap();
                } else {
                    assert!(
                        matches!(result, Err(AppError::Upstream(message)) if message == "owned rejection")
                    );
                }
                let after = app.subscribe().unwrap().initial;
                assert_eq!(after.providers > before.providers, success);
                assert_eq!(after.playlists > before.playlists, success);
            }
        }
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn account_round_trip_while_fetching_detail_prevents_mutation() {
        let directory =
            std::env::temp_dir().join(format!("sumi-playlist-race-{}", rand::random::<u64>()));
        let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let revision = account(&app, 1);
        let before = app.subscribe().unwrap().initial.providers;
        let (entered, observed) = std::sync::mpsc::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let pending = app
            .ncm()
            .0
            .perform(true, move |context| async move {
                edit_playlist_with(
                    &context,
                    (1, revision),
                    9,
                    PlaylistEdit::Delete,
                    move |_| async move {
                        entered.send(()).unwrap();
                        wait.await.unwrap();
                        Ok(response(detail()))
                    },
                    |_, _| async { panic!("stale detail dispatched mutation") },
                )
                .await
            })
            .unwrap();
        observed
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        account(&app, 2);
        account(&app, 1);
        release.send(()).unwrap();
        assert!(matches!(
            pending.blocking_result(),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(app.subscribe().unwrap().initial.providers, before);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn stale_account_and_relogin_reject_all_edits_before_network_dispatch() {
        let directory =
            std::env::temp_dir().join(format!("sumi-playlist-account-{}", rand::random::<u64>()));
        let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let save = |id| {
            app.accounts()
                .save(crate::app_database::NcmAccountUpsert {
                    user_id: id,
                    cookie: "local-fixture".into(),
                    nickname: None,
                    avatar_url: None,
                    vip_type: None,
                    level: None,
                    signin_at_ms: None,
                })
                .unwrap()
                .blocking_result()
                .unwrap()
        };
        save(1);
        let old = app
            .accounts()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap();
        save(2);
        let revision = app.subscribe().unwrap().initial.providers;
        for edit in [
            PlaylistEdit::Rename("Name".into()),
            PlaylistEdit::Delete,
            PlaylistEdit::RemoveTracks(vec![crate::TrackId::Ncm(7)]),
        ] {
            assert!(matches!(
                app.ncm_playlists()
                    .edit_online_playlist((1, old.revision), 9, edit)
                    .unwrap()
                    .blocking_result(),
                Err(AppError::Conflict(_))
            ));
        }
        save(1);
        assert!(matches!(
            app.ncm_playlists()
                .edit_online_playlist((1, old.revision), 9, PlaylistEdit::Delete)
                .unwrap()
                .blocking_result(),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(app.subscribe().unwrap().initial.providers, revision);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

pub(in crate::application) fn require_user(
    context: &RequestContext,
    user: u64,
) -> Result<(), AppError> {
    if context.user_id != Some(positive(user)?) {
        return Err(AppError::Conflict("NCM account changed".into()));
    }
    if context
        .cookie
        .as_deref()
        .is_none_or(|cookie| cookie.trim().is_empty())
    {
        return Err(AppError::Conflict(
            "NCM account is not authenticated".into(),
        ));
    }
    Ok(())
}

fn query(context: &RequestContext) -> NcmQuery {
    let mut query = NcmQuery::new();
    query.cookie = context.cookie.clone();
    query
}

fn positive(id: u64) -> Result<i64, AppError> {
    i64::try_from(id)
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| AppError::InvalidInput("Provider identity must be positive".into()))
}

fn keyword(value: &str) -> Result<&str, AppError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(AppError::InvalidInput("Text must not be empty".into()));
    }
    Ok(value)
}

fn id_list(ids: &[TrackId]) -> Result<String, AppError> {
    if ids.is_empty() || ids.len() > 1000 {
        return Err(AppError::InvalidInput(
            "Expected 1 to 1000 track ids".into(),
        ));
    }
    ids.iter()
        .map(|id| ncm_id(*id).map(|id| id.to_string()))
        .collect::<Result<Vec<_>, _>>()
        .map(|ids| ids.join(","))
}

pub(super) fn checked(response: NcmApiResponse) -> Result<Value, AppError> {
    if response.body["code"].as_i64() != Some(200) {
        return Err(AppError::Upstream(
            response.body["message"]
                .as_str()
                .or_else(|| response.body["msg"].as_str())
                .unwrap_or("Provider rejected request")
                .into(),
        ));
    }
    Ok(response.body)
}

fn cloud_delete_payload(ids: &[TrackId]) -> Result<Value, AppError> {
    id_list(ids)?;
    Ok(serde_json::json!({"songIds": ids.iter().map(|id| id.local()).collect::<Vec<_>>()}))
}

async fn subscribed(context: &RequestContext, route: DetailRoute) -> Result<bool, AppError> {
    let query = query(context).param("id", &positive(route.id)?.to_string());
    let response = match route.kind {
        CollectionKind::Album => context.client.album_detail_dynamic(&query).await?,
        CollectionKind::Artist => context.client.artists(&query).await?,
        CollectionKind::Playlist => context.client.playlist_detail(&query).await?,
    };
    let value = checked(response)?;
    match route.kind {
        CollectionKind::Album => value["isSub"].as_bool(),
        CollectionKind::Artist => value["artist"]["followed"].as_bool(),
        CollectionKind::Playlist => value["playlist"]["subscribed"].as_bool(),
    }
    .ok_or_else(|| AppError::Upstream("Subscription state missing".into()))
}

async fn collection_page(
    context: &RequestContext,
    route: DetailRoute,
    request: PageRequest,
) -> Result<collection::Page, AppError> {
    let query = query(context).param("id", &positive(route.id)?.to_string());
    let (response, field, offset) = match &request {
        PageRequest::Albums { offset } => (
            context
                .client
                .artist_album(
                    &query
                        .param("offset", &offset.to_string())
                        .param("limit", "200"),
                )
                .await?,
            "hotAlbums",
            *offset,
        ),
        PageRequest::Tracks { offset, ids } if route.kind == CollectionKind::Playlist => (
            context
                .client
                .song_detail(&query.param("ids", &id_list(ids)?))
                .await?,
            "songs",
            *offset,
        ),
        PageRequest::Tracks { offset, .. } => (
            context
                .client
                .artist_songs(
                    &query
                        .param("offset", &offset.to_string())
                        .param("limit", "50")
                        .param("order", "hot"),
                )
                .await?,
            "songs",
            *offset,
        ),
    };
    let value = checked(response)?;
    let raw = value[field]
        .as_array()
        .ok_or_else(|| AppError::Upstream("Collection page missing items".into()))?;
    let (items, consumed) = match &request {
        PageRequest::Albums { .. } => (
            PageItems::Albums(collection::albums(&value[field])),
            raw.len(),
        ),
        PageRequest::Tracks { ids, .. } => {
            let mut tracks = collection::tracks(&value[field]);
            let consumed = if route.kind == CollectionKind::Playlist {
                let position = |track: &CatalogTrack| ids.iter().position(|id| track.id == *id);
                tracks.retain(|track| position(track).is_some());
                tracks.sort_by_key(|track| position(track).unwrap_or(usize::MAX));
                ids.len()
            } else {
                raw.len()
            };
            (PageItems::Tracks(tracks), consumed)
        }
    };
    Ok(collection::Page {
        items,
        next_offset: offset.saturating_add(consumed),
        more: value["more"].as_bool().unwrap_or(false) && !raw.is_empty(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{AppOptions, AppRuntime};

    #[test]
    fn cloud_batch_deletion_encodes_each_song_as_an_id() {
        assert_eq!(
            cloud_delete_payload(&[TrackId::Ncm(11), TrackId::Ncm(22)]).unwrap(),
            serde_json::json!({"songIds":["11","22"]})
        );
        assert!(cloud_delete_payload(&[TrackId::Ncm(0)]).is_err());
        assert!(cloud_delete_payload(&[]).is_err());
    }

    #[test]
    fn original_account_is_checked_before_any_remote_operation() {
        let directory =
            std::env::temp_dir().join(format!("sumi-native-provider-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        // No active account: each call must terminate locally before any SDK call.
        assert!(matches!(
            services
                .ncm_playlists()
                .account_playlists(42)
                .unwrap()
                .blocking_result(),
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            services
                .ncm_cloud()
                .set_online_liked((42, 0), TrackId::Ncm(1), true)
                .unwrap()
                .blocking_result(),
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            services
                .ncm_playlists()
                .create_online_playlist(42, "local".into(), false)
                .unwrap()
                .blocking_result(),
            Err(AppError::Conflict(_))
        ));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
