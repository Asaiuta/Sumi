//! Apple page metadata and the finite, unencrypted fMP4 playlists we can cache.
use super::{AppError, Url, format_error};
use html5ever::tokenizer::{
    BufferQueue, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts, states::RawKind,
};
use serde_json::Value;
use std::ops::Range;

#[derive(Default)]
struct ServerData {
    collecting: bool,
    json: Option<String>,
}

impl TokenSink for ServerData {
    type Handle = ();

    fn process_token(&mut self, token: Token, _: u64) -> TokenSinkResult<()> {
        match token {
            Token::TagToken(tag) if tag.name.as_ref() == "script" => {
                if tag.kind == html5ever::tokenizer::StartTag {
                    self.collecting = self.json.is_none()
                        && tag.attrs.iter().any(|attribute| {
                            attribute.name.local.as_ref() == "id"
                                && attribute.value.as_ref() == "serialized-server-data"
                        });
                    if self.collecting {
                        self.json = Some(String::new());
                    }
                    return TokenSinkResult::RawData(RawKind::ScriptData);
                }
                self.collecting = false;
            }
            Token::CharacterTokens(text) if self.collecting => {
                if let Some(json) = &mut self.json {
                    json.push_str(&text);
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

pub(super) fn video_url(html: &str) -> Result<Option<Url>, AppError> {
    let mut input = BufferQueue::default();
    input.push_back(html.into());
    let mut tokenizer = Tokenizer::new(ServerData::default(), TokenizerOpts::default());
    let _ = tokenizer.feed(&mut input);
    tokenizer.end();
    let json = tokenizer.sink.json.ok_or_else(format_error)?;
    let data: Value = serde_json::from_str(&json).map_err(|_| format_error())?;
    let header = album_header(&data).ok_or_else(format_error)?;
    let video = header
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|item| {
            item.pointer("/videoArtwork/dictionary/motionDetailSquare/video")
                .and_then(Value::as_str)
        });
    video
        .map(|url| Url::parse(url).map_err(|_| format_error()))
        .transpose()
}

fn album_header(value: &Value) -> Option<&Value> {
    if value
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(|id| id.starts_with("album-detail-header"))
    {
        return Some(value);
    }
    match value {
        Value::Array(values) => values.iter().find_map(album_header),
        Value::Object(values) => values.values().find_map(album_header),
        _ => None,
    }
}

// Prefer the smallest square-cover rendition with sufficient detail. Fall back
// to the largest available AVC rendition when none reaches the target edge.
const TARGET_EDGE: u64 = 768;

pub(super) fn variant(master: &[u8]) -> Result<String, AppError> {
    let playlist = m3u8_rs::parse_master_playlist_res(master).map_err(|_| format_error())?;
    if playlist
        .session_key
        .iter()
        .any(|key| key.0.method != m3u8_rs::KeyMethod::None)
    {
        return Err(format_error());
    }
    playlist
        .variants
        .into_iter()
        .filter_map(|variant| {
            let avc = variant
                .codecs
                .as_deref()?
                .split(',')
                .any(|codec| codec.trim().starts_with("avc1"));
            if !avc || variant.is_i_frame {
                return None;
            }
            let resolution = variant.resolution?;
            let edge = resolution.width.min(resolution.height);
            Some((
                (
                    edge < TARGET_EDGE,
                    if edge >= TARGET_EDGE {
                        edge
                    } else {
                        u64::MAX - edge
                    },
                    std::cmp::Reverse(variant.bandwidth),
                ),
                variant.uri,
            ))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, uri)| uri)
        .ok_or_else(format_error)
}

#[derive(Debug, PartialEq)]
pub(super) struct Part {
    pub url: Url,
    pub range: Option<Range<u64>>,
}

pub(super) fn media_parts(base: &Url, media: &[u8]) -> Result<Vec<Part>, AppError> {
    let playlist = m3u8_rs::parse_media_playlist_res(media).map_err(|_| format_error())?;
    if !playlist.end_list || playlist.segments.is_empty() || playlist.segments.len() > 128 {
        return Err(format_error());
    }
    let mut parts = Vec::new();
    let mut current_map = None;
    for segment in playlist.segments {
        if segment.discontinuity
            || segment
                .key
                .as_ref()
                .is_some_and(|key| key.method != m3u8_rs::KeyMethod::None)
        {
            return Err(format_error());
        }
        if let Some(map) = segment.map {
            if current_map.as_ref() != Some(&map) {
                // A codec/timeline change requires remuxing, outside a cached
                // cover clip. Never concatenate incompatible initialization data.
                if current_map.is_some() {
                    return Err(format_error());
                }
                push_part(&mut parts, base, &map.uri, map.byte_range.as_ref())?;
                current_map = Some(map);
            }
        }
        if current_map.is_none() {
            return Err(format_error());
        }
        push_part(&mut parts, base, &segment.uri, segment.byte_range.as_ref())?;
    }
    Ok(parts)
}

fn push_part(
    parts: &mut Vec<Part>,
    base: &Url,
    uri: &str,
    range: Option<&m3u8_rs::ByteRange>,
) -> Result<(), AppError> {
    let url = base.join(uri).map_err(|_| format_error())?;
    let range = range
        .map(|range| {
            let start = range
                .offset
                .or_else(|| {
                    parts
                        .last()
                        .filter(|previous| parts.len() > 1 && previous.url == url)
                        .and_then(|previous| previous.range.as_ref().map(|range| range.end))
                })
                .ok_or_else(format_error)?;
            let end = start
                .checked_add(range.length)
                .filter(|end| *end > start)
                .ok_or_else(format_error)?;
            Ok::<_, AppError>(start..end)
        })
        .transpose()?;
    parts.push(Part { url, range });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_attributes_and_framework_wrappers_do_not_define_album_identity() {
        let html = r#"<script>const text = '<div id="serialized-server-data">';</script>
        <SCRIPT type='application/json' ID = 'serialized-server-data'>
        {"newWrapper":[{"ignored":true},{"sections":[{"id":"album-detail-header-42","items":[{},
        {"videoArtwork":{"dictionary":{"motionDetailSquare":{"video":"https://a.mzstatic.com/cover.m3u8"}}}}]}]}]}
        </SCRIPT>"#;
        assert_eq!(
            video_url(html).unwrap().unwrap().as_str(),
            "https://a.mzstatic.com/cover.m3u8"
        );
    }

    #[test]
    fn absent_page_metadata_and_absent_album_video_are_distinct() {
        assert!(video_url("no album page").is_err());
        assert_eq!(video_url(r#"<script id=serialized-server-data>{"id":"album-detail-header","items":[]}</script>"#).unwrap(), None);
    }

    #[test]
    fn codec_attribute_can_contain_commas_and_variant_uri_can_follow_a_comment() {
        let master = b"#EXTM3U\n#EXT-X-STREAM-INF:RESOLUTION=1024x1024,CODECS=\"avc1.640028,mp4a.40.2\",BANDWIDTH=300\nbig\n#EXT-X-STREAM-INF:RESOLUTION=768x768,CODECS=\"avc1.640028\",BANDWIDTH=500\n# a comment\nbest\n";
        assert_eq!(variant(master).unwrap(), "best");
        assert!(variant(b"#EXTM3U\n#EXT-X-SESSION-KEY:METHOD=AES-128,URI=\"key\"\n#EXT-X-STREAM-INF:RESOLUTION=768x768,CODECS=\"avc1.640028\"\nlocked.m3u8\n").is_err());
    }

    #[test]
    fn finite_clip_includes_initialization_and_every_media_range() {
        let base = Url::parse("https://a.mzstatic.com/cover/list.m3u8").unwrap();
        let media = b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MAP:URI=\"clip.mp4\",BYTERANGE=\"100@0\"\n#EXTINF:2,\n#EXT-X-BYTERANGE:200@100\nclip.mp4\n#EXTINF:2,\n#EXT-X-BYTERANGE:150\nclip.mp4\n#EXT-X-ENDLIST\n";
        let parts = media_parts(&base, media).unwrap();
        assert_eq!(
            parts
                .iter()
                .map(|part| part.range.clone())
                .collect::<Vec<_>>(),
            vec![Some(0..100), Some(100..300), Some(300..450)]
        );
        assert!(
            parts
                .iter()
                .all(|part| part.url.as_str() == "https://a.mzstatic.com/cover/clip.mp4")
        );
    }

    #[test]
    fn segment_files_resolve_relative_to_the_media_manifest() {
        let base = Url::parse("https://a.mzstatic.com/cover/rendition/list.m3u8").unwrap();
        let parts = media_parts(&base, b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MAP:URI=\"../init.mp4\"\n#EXTINF:2,\nfirst.m4s\n#EXTINF:2,\nsecond.m4s\n#EXT-X-ENDLIST\n").unwrap();
        assert_eq!(
            parts.iter().map(|part| part.url.path()).collect::<Vec<_>>(),
            [
                "/cover/init.mp4",
                "/cover/rendition/first.m4s",
                "/cover/rendition/second.m4s"
            ]
        );
        assert!(parts.iter().all(|part| part.range.is_none()));
        // An omitted segment offset refers to a preceding media segment, not
        // to the initialization map's range.
        assert!(media_parts(&base, b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MAP:URI=\"clip.mp4\",BYTERANGE=\"100@0\"\n#EXTINF:2,\n#EXT-X-BYTERANGE:100\nclip.mp4\n#EXT-X-ENDLIST\n").is_err());
    }

    #[test]
    fn live_and_encrypted_playlists_are_rejected() {
        let base = Url::parse("https://a.mzstatic.com/list.m3u8").unwrap();
        assert!(
            media_parts(
                &base,
                b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\npart.m4s\n"
            )
            .is_err()
        );
        assert!(media_parts(&base, b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n#EXTINF:2,\npart.m4s\n#EXT-X-ENDLIST\n").is_err());
    }
}
