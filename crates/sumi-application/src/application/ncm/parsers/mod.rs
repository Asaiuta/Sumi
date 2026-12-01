mod discover;
mod home_feed;
mod playlists;
mod tracks;

use serde_json::Value;

pub(crate) use discover::*;
pub(crate) use home_feed::*;
pub(crate) use playlists::*;
pub(crate) use tracks::*;

pub(crate) fn read_non_empty_string(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn read_artists(value: Option<&Value>) -> Option<String> {
    let names = value?
        .as_array()?
        .iter()
        .filter_map(|item| item.get("name").and_then(read_non_empty_string))
        .collect::<Vec<_>>();
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
}
