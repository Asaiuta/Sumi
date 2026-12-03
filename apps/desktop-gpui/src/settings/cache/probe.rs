use super::*;

pub(in crate::settings) fn state(view: &Usage) -> serde_json::Value {
    serde_json::json!({
        "busy": view.request.is_some(),
        "confirmation": view.confirm.map(|category| format!("{category:?}")),
        "bytes": view.snapshot.as_ref().map(|usage| [usage.song_bytes, usage.lyric_bytes]),
        "error": view.error.as_ref().map(ToString::to_string),
    })
}
