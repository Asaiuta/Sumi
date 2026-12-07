use super::browse;
use crate::application::AppError;
use crate::application::catalog::CatalogTrack;
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, AppError>;
pub const LIMIT: usize = 200;
#[derive(Clone, Debug)]
pub struct Page {
    pub tracks: Vec<CatalogTrack>,
    pub consumed: usize,
    pub count: usize,
    pub used: u64,
    pub capacity: u64,
    pub more: bool,
}
fn number(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .unwrap_or(0)
}
pub(super) fn parse(value: &Value, offset: usize) -> Result<Page> {
    let raw = value["data"]
        .as_array()
        .ok_or_else(|| AppError::Upstream("Invalid cloud page".into()))?;
    let count = number(&value["count"]) as usize;
    let tracks: Vec<_> = raw
        .iter()
        .filter_map(|row| {
            let song = &row["simpleSong"];
            let normalized = json!({
                "cloud": true,
                "id": row.get("songId").or_else(||song.get("id")),
                "name": row.get("songName").or_else(||song.get("name")),
                "ar": song.get("ar").cloned().unwrap_or_else(||json!([{"name":row["artist"]}])),
                "al": song.get("al").cloned().unwrap_or_else(||json!({"name":row["album"]})),
                "dt":song["dt"], "h":song["h"], "sq":song["sq"], "hr":song["hr"]
            });
            browse::song(&normalized)
        })
        .collect();
    Ok(Page {
        tracks,
        consumed: raw.len(),
        count,
        used: number(&value["size"]),
        capacity: number(&value["maxSize"]),
        more: !raw.is_empty()
            && value["hasMore"]
                .as_bool()
                .unwrap_or(offset + raw.len() < count),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cloud_identity_fallback_and_pagination_preserve_raw_rows() {
        let page = parse(&json!({"data":[
            {"songId":8,"songName":"Cloud title","simpleSong":{"id":2,"name":"Catalogue title","dt":42000,"ar":[{"id":3,"name":"Artist"}],"al":{"id":4,"name":"Album"}}},
            {"songId":9,"songName":"Upload","artist":"Local artist","album":"Local album"},
            {"songName":"Missing identity"}
        ],"count":4,"size":"1024","maxSize":"4096"}),0).unwrap();
        assert_eq!(page.tracks.len(), 2);
        assert_eq!(page.tracks[0].id, crate::TrackId::Ncm(8));
        assert_eq!(page.tracks[0].duration_secs, Some(42.));
        assert_eq!(page.tracks[1].artist_names(), "Local artist");
        assert_eq!(page.consumed, 3);
        assert!(page.more);
        assert_eq!((page.used, page.capacity), (1024, 4096));
        assert!(
            !parse(&json!({"data":[],"count":4,"hasMore":true}), 3)
                .unwrap()
                .more
        );
    }
}
