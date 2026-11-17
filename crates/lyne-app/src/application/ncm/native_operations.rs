//! Named native provider operations; no transport routes cross this boundary.
use super::{
    browse::{self, Entry, Id, Kind},
    cloud_page,
    collection::{self, CollectionKind, DetailRoute, PageRequest},
    favorites_page, ncm_id, NcmService, RequestContext,
};
use crate::{
    application::{jobs::Ticket, AppError},
    TrackId,
};
use ncm_api_rs::{ApiResponse, CryptoType, Query, RequestOption};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub struct SubscriptionCounts {
    pub playlists: u64,
    pub albums: u64,
    pub artists: u64,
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

impl NcmService {
    pub fn hot_search(&self) -> Result<Ticket<Vec<browse::HotWord>>, AppError> {
        self.perform(false, |context| async move {
            browse::hot_words(&checked(
                context.client.search_hot_detail(&query(&context)).await?,
            )?)
        })
    }

    pub fn search_suggestions(&self, keywords: String) -> Result<Ticket<Vec<Entry>>, AppError> {
        self.perform(false, |context| async move {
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
        self.perform(false, move |context| async move {
            let query = query(&context)
                .param("keywords", keyword(&keywords)?)
                .param("type", &kind.code().to_string())
                .param("limit", "50")
                .param("offset", &offset.to_string());
            browse::results(
                &checked(context.client.cloudsearch(&query).await?)?,
                kind,
                offset,
            )
        })
    }

    pub fn collection(&self, route: DetailRoute) -> Result<Ticket<collection::Detail>, AppError> {
        self.perform(false, move |context| async move {
            let query = query(&context).param("id", &positive(route.id)?.to_string());
            let response = match route.kind {
                CollectionKind::Album => context.client.album(&query).await?,
                CollectionKind::Artist => context.client.artists(&query).await?,
                CollectionKind::Playlist => context.client.playlist_detail(&query).await?,
            };
            let mut detail = collection::parse(route, &checked(response)?)?;
            if route.kind == CollectionKind::Artist {
                let page =
                    collection_page(&context, route, PageRequest::Albums { offset: 0 }).await?;
                detail.albums = page.items;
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
        self.perform(false, move |context| async move {
            collection_page(&context, route, request).await
        })
    }

    pub fn toggle_collection_subscription(
        &self,
        user: u64,
        route: DetailRoute,
    ) -> Result<Ticket<bool>, AppError> {
        self.perform(true, move |context| async move {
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

    pub fn subscription_counts(&self, user: u64) -> Result<Ticket<SubscriptionCounts>, AppError> {
        self.perform(false, move |context| async move {
            require_user(&context, user)?;
            let value = checked(context.client.user_subcount(&query(&context)).await?)?;
            Ok(SubscriptionCounts {
                playlists: value["createdPlaylistCount"]
                    .as_u64()
                    .unwrap_or_default()
                    .saturating_add(value["subPlaylistCount"].as_u64().unwrap_or_default()),
                albums: value["albumCount"].as_u64().unwrap_or_default(),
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
        self.perform(false, move |context| async move {
            require_user(&context, user)?;
            let query = query(&context)
                .param("uid", &user.to_string())
                .param("limit", "100")
                .param("offset", &offset.to_string());
            let response = match kind {
                Kind::Playlist => context.client.user_playlist(&query).await?,
                Kind::Album => context.client.album_sublist(&query).await?,
                Kind::Artist => context.client.artist_sublist(&query).await?,
                Kind::Song => {
                    return Err(AppError::InvalidInput("Unsupported collection kind".into()))
                }
            };
            favorites_page::parse(&checked(response)?, user, kind)
        })
    }

    pub fn cloud_page(
        &self,
        user: u64,
        offset: usize,
    ) -> Result<Ticket<cloud_page::Page>, AppError> {
        self.perform(false, move |context| async move {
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
        self.perform(true, move |context| async move {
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
                        RequestOption {
                            crypto: CryptoType::Weapi,
                            cookie: context.cookie.clone(),
                            ..Default::default()
                        },
                    )
                    .await?,
            )?;
            Ok(())
        })
    }

    pub fn account_liked_ids(&self, user: u64) -> Result<Ticket<Vec<TrackId>>, AppError> {
        self.perform(false, move |context| async move {
            require_user(&context, user)?;
            let value = checked(
                context
                    .client
                    .likelist(&query(&context).param("uid", &user.to_string()))
                    .await?,
            )?;
            let raw = value["ids"]
                .as_array()
                .ok_or_else(|| AppError::Upstream("Like list missing ids".into()))?;
            let mut seen = HashSet::new();
            Ok(raw
                .iter()
                .filter_map(Value::as_u64)
                .filter(|id| *id > 0 && seen.insert(*id))
                .map(TrackId::Ncm)
                .collect())
        })
    }

    pub fn set_online_liked(
        &self,
        user: u64,
        id: TrackId,
        liked: bool,
    ) -> Result<Ticket<()>, AppError> {
        self.perform(true, move |context| async move {
            require_user(&context, user)?;
            let query = query(&context)
                .param("id", &ncm_id(id)?.to_string())
                .param("like", if liked { "true" } else { "false" });
            checked(context.client.like(&query).await?)?;
            Ok(())
        })
    }

    /// One bounded page preserves caller ordering, including omitted provider rows.
    pub fn account_song_details(
        &self,
        user: u64,
        ids: Vec<TrackId>,
    ) -> Result<Ticket<Vec<Entry>>, AppError> {
        self.perform(false, move |context| async move {
            require_user(&context, user)?;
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
                .filter_map(|song| browse::entry(song, Kind::Song))
                .filter_map(|song| Some((song.id.track()?, song)))
                .collect();
            Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
        })
    }

    pub fn account_playlists(&self, user: u64) -> Result<Ticket<Vec<UserPlaylist>>, AppError> {
        self.perform(false, move |context| async move {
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
        self.perform(true, move |context| async move {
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
        self.perform(true, move |context| async move {
            require_user(&context, user)?;
            let query = query(&context)
                .param("pid", &positive(playlist)?.to_string())
                .param("tracks", &id_list(&ids)?)
                .param("op", "add");
            checked(context.client.playlist_tracks(&query).await?)?;
            Ok(())
        })
    }
}

fn require_user(context: &RequestContext, user: u64) -> Result<(), AppError> {
    if context.user_id != Some(positive(user)?) {
        return Err(AppError::Conflict("NCM account changed".into()));
    }
    Ok(())
}

fn query(context: &RequestContext) -> Query {
    let mut query = Query::new();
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

pub(super) fn checked(response: ApiResponse) -> Result<Value, AppError> {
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
    let (response, field, kind, offset) = match &request {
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
            Kind::Album,
            *offset,
        ),
        PageRequest::Tracks { offset, ids } if route.kind == CollectionKind::Playlist => (
            context
                .client
                .song_detail(&query.param("ids", &id_list(ids)?))
                .await?,
            "songs",
            Kind::Song,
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
            Kind::Song,
            *offset,
        ),
    };
    let value = checked(response)?;
    let raw = value[field]
        .as_array()
        .ok_or_else(|| AppError::Upstream("Collection page missing items".into()))?;
    let mut items = collection::entries(&value[field], kind);
    let consumed = if let PageRequest::Tracks { ids, .. } = &request {
        if route.kind == CollectionKind::Playlist {
            let position = |item: &Entry| ids.iter().position(|id| item.id == Id::Track(*id));
            items.retain(|item| position(item).is_some());
            items.sort_by_key(|item| position(item).unwrap_or(usize::MAX));
            ids.len()
        } else {
            raw.len()
        }
    } else {
        raw.len()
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
            std::env::temp_dir().join(format!("lyne-native-provider-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        // No active account: each call must terminate locally before any SDK call.
        assert!(matches!(
            services
                .ncm()
                .account_playlists(42)
                .unwrap()
                .blocking_result(),
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            services
                .ncm()
                .set_online_liked(42, TrackId::Ncm(1), true)
                .unwrap()
                .blocking_result(),
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            services
                .ncm()
                .create_online_playlist(42, "local".into(), false)
                .unwrap()
                .blocking_result(),
            Err(AppError::Conflict(_))
        ));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
