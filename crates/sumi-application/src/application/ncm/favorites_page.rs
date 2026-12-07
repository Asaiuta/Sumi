use super::browse::{Kind, collection};
use crate::application::AppError;
use crate::application::catalog::CatalogCollection;
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
type Result<T> = std::result::Result<T, AppError>;
pub const PAGE_SIZE: usize = 100;
// The desktop tab strip uses this domain-owned order directly.
pub const KINDS: [Kind; 3] = [Kind::Playlist, Kind::Album, Kind::Artist];
#[derive(Clone, Debug)]
pub struct Page {
    pub items: Vec<CatalogCollection>,
    pub consumed: usize,
    pub more: bool,
}

pub(super) fn parse(value: &Value, user: u64, kind: Kind) -> Result<Page> {
    let field = if kind == Kind::Playlist {
        "playlist"
    } else {
        "data"
    };
    let raw = value[field]
        .as_array()
        .ok_or_else(|| AppError::Upstream("Invalid favorites page".into()))?;
    let items = raw
        .iter()
        .filter(|item| kind != Kind::Playlist || item["creator"]["userId"].as_u64() != Some(user))
        .filter_map(|item| collection(item, kind))
        .collect();
    Ok(Page {
        items,
        consumed: raw.len(),
        more: !raw.is_empty()
            && value
                .get("more")
                .or_else(|| value.get("hasMore"))
                .and_then(Value::as_bool)
                .unwrap_or(raw.len() == PAGE_SIZE),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn subscription_filter_preserves_provider_offset_and_rejects_broken_pages() {
        let page = parse(
            &json!({"playlist":[
            {"id":1,"name":"Mine","creator":{"userId":7}},
            {"id":2,"name":"Saved","creator":{"userId":8},"trackCount":25},
            {"name":"Missing identity"}
        ],"more":true}),
            7,
            Kind::Playlist,
        )
        .unwrap();
        assert_eq!(page.consumed, 3);
        assert!(page.more);
        assert_eq!(
            page.items
                .iter()
                .map(|entry| entry.id.native_id())
                .collect::<Vec<_>>(),
            ["2"]
        );
        assert_eq!(page.items[0].track_count, Some(25));
        assert!(
            !parse(&json!({"data":[],"hasMore":true}), 7, Kind::Album)
                .unwrap()
                .more
        );
        assert!(parse(&json!({"code":200}), 7, Kind::Artist).is_err());
    }
}
