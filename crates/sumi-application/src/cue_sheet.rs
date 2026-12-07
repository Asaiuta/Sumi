use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use encoding_rs::{Encoding, GB18030, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE};

const MAX_CUE_BYTES: u64 = 1024 * 1024;
const MAX_CUE_FILES: usize = 128;
const MAX_CUE_TRACKS: usize = 1000;
const FRAMES_PER_SECOND: u64 = 75;
pub const VIRTUAL_SOURCE_MARKER: &str = "::cue::";

pub fn virtual_source_path(physical_path: &str, cue_id: &str, track_number: u32) -> String {
    format!("{physical_path}{VIRTUAL_SOURCE_MARKER}{cue_id}:{track_number}")
}

pub fn frame_range_for_audio(
    start_tick: u64,
    end_tick: Option<u64>,
    sample_rate: u32,
    total_frames: Option<u64>,
    duration_secs: Option<f64>,
) -> Result<(u64, u64), String> {
    if sample_rate == 0 {
        return Err("CUE audio sample rate is zero".to_string());
    }
    let end_tick = match end_tick {
        Some(end_tick) => end_tick,
        None => {
            if let Some(total_frames) = total_frames {
                let start = tick_to_audio_frame(start_tick, sample_rate)?;
                if start >= total_frames {
                    return Err("CUE track starts past the audio file".to_string());
                }
                return Ok((start, total_frames));
            }
            let duration = duration_secs
                .filter(|duration| duration.is_finite() && *duration > 0.0)
                .ok_or_else(|| "CUE audio duration is unknown".to_string())?;
            let total = (duration * f64::from(sample_rate)).ceil();
            if total > u64::MAX as f64 {
                return Err("CUE audio duration exceeds the frame range".to_string());
            }
            return Ok((tick_to_audio_frame(start_tick, sample_rate)?, total as u64));
        }
    };
    let start = tick_to_audio_frame(start_tick, sample_rate)?;
    let end = tick_to_audio_frame(end_tick, sample_rate)?;
    if start >= end || total_frames.is_some_and(|total| end > total) {
        return Err("CUE track frame range is outside the audio file".to_string());
    }
    Ok((start, end))
}

fn tick_to_audio_frame(tick: u64, sample_rate: u32) -> Result<u64, String> {
    u128::from(tick)
        .checked_mul(u128::from(sample_rate))
        .map(|frames| frames / u128::from(FRAMES_PER_SECOND))
        .and_then(|frames| u64::try_from(frames).ok())
        .ok_or_else(|| "CUE tick exceeds the audio frame range".to_string())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CueTextEncoding {
    #[default]
    Auto,
    Utf8,
    Utf16Le,
    Utf16Be,
    Gb18030,
    ShiftJis,
}

impl CueTextEncoding {
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Utf8,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Gb18030,
        Self::ShiftJis,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Utf8 => "utf-8",
            Self::Utf16Le => "utf-16le",
            Self::Utf16Be => "utf-16be",
            Self::Gb18030 => "gb18030",
            Self::ShiftJis => "shift-jis",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "auto" => Self::Auto,
            "utf-8" => Self::Utf8,
            "utf-16le" => Self::Utf16Le,
            "utf-16be" => Self::Utf16Be,
            "gb18030" => Self::Gb18030,
            "shift-jis" => Self::ShiftJis,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueFile {
    pub path: PathBuf,
    pub file_type: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueTrack {
    pub number: u32,
    pub file_index: usize,
    pub title: Option<String>,
    pub performer: Option<String>,
    pub index00: Option<u64>,
    pub start_frame: u64,
    pub end_frame: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueSheet {
    pub cue_id: String,
    pub source_path: PathBuf,
    pub encoding: CueTextEncoding,
    pub title: Option<String>,
    pub performer: Option<String>,
    pub files: Vec<CueFile>,
    pub tracks: Vec<CueTrack>,
}

#[derive(Default)]
struct RawTrack {
    number: u32,
    file_index: usize,
    audio: bool,
    title: Option<String>,
    performer: Option<String>,
    index00: Option<u64>,
    index01: Option<u64>,
}

pub fn parse_file(
    cue_path: &Path,
    allowed_roots: &[PathBuf],
    encoding: CueTextEncoding,
) -> Result<CueSheet, String> {
    if allowed_roots.is_empty() {
        return Err("CUE parsing requires at least one authorized library root".to_string());
    }

    let canonical_roots = allowed_roots
        .iter()
        .map(|root| {
            root.canonicalize()
                .map_err(|error| format!("Failed to resolve CUE library root: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let source_path = cue_path
        .canonicalize()
        .map_err(|error| format!("Failed to resolve CUE file: {error}"))?;
    ensure_authorized(&source_path, &canonical_roots)?;

    let input =
        File::open(&source_path).map_err(|error| format!("Failed to open CUE file: {error}"))?;
    let mut bytes = Vec::new();
    read_bounded(input, &mut bytes)?;
    let (text, encoding) = decode_text(&bytes, encoding)?;
    let cue_id = cue_sheet_id(&source_path);
    parse_text(&source_path, &canonical_roots, &text, encoding, cue_id)
}

fn cue_sheet_id(source_path: &Path) -> String {
    use sha2::{Digest, Sha256};

    let source_path = source_path.to_string_lossy();
    let identity = crate::library_catalog::path::normalize_media_path_for_id(&source_path);
    hex::encode(Sha256::digest(identity))
}

fn read_bounded(input: File, bytes: &mut Vec<u8>) -> Result<(), String> {
    input
        .take(MAX_CUE_BYTES + 1)
        .read_to_end(bytes)
        .map_err(|error| format!("Failed to read CUE file: {error}"))?;
    if bytes.len() as u64 > MAX_CUE_BYTES {
        return Err(format!("CUE file exceeds the {MAX_CUE_BYTES}-byte limit"));
    }
    Ok(())
}

fn decode_with(encoding: &'static Encoding, bytes: &[u8]) -> Option<String> {
    encoding
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(std::borrow::Cow::into_owned)
}

fn decode_text(
    bytes: &[u8],
    requested: CueTextEncoding,
) -> Result<(String, CueTextEncoding), String> {
    if requested != CueTextEncoding::Auto {
        let (encoding, skip_bom) = match requested {
            CueTextEncoding::Auto => unreachable!(),
            CueTextEncoding::Utf8 => (UTF_8, bytes.starts_with(&[0xEF, 0xBB, 0xBF]) as usize * 3),
            CueTextEncoding::Utf16Le => (UTF_16LE, bytes.starts_with(&[0xFF, 0xFE]) as usize * 2),
            CueTextEncoding::Utf16Be => (UTF_16BE, bytes.starts_with(&[0xFE, 0xFF]) as usize * 2),
            CueTextEncoding::Gb18030 => (GB18030, 0),
            CueTextEncoding::ShiftJis => (SHIFT_JIS, 0),
        };
        return decode_with(encoding, &bytes[skip_bom..])
            .map(|text| (text, requested))
            .ok_or_else(|| format!("CUE is invalid for the selected {requested:?} encoding"));
    }

    if let Some(bytes) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return decode_with(UTF_8, bytes)
            .map(|text| (text, CueTextEncoding::Utf8))
            .ok_or_else(|| "CUE contains invalid UTF-8 after its BOM".to_string());
    }
    if let Some(bytes) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_with(UTF_16LE, bytes)
            .map(|text| (text, CueTextEncoding::Utf16Le))
            .ok_or_else(|| "CUE contains invalid UTF-16LE after its BOM".to_string());
    }
    if let Some(bytes) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_with(UTF_16BE, bytes)
            .map(|text| (text, CueTextEncoding::Utf16Be))
            .ok_or_else(|| "CUE contains invalid UTF-16BE after its BOM".to_string());
    }
    if let Some(text) = decode_with(UTF_8, bytes) {
        return Ok((text, CueTextEncoding::Utf8));
    }

    let gb18030 = decode_with(GB18030, bytes);
    let shift_jis = decode_with(SHIFT_JIS, bytes);
    match (gb18030, shift_jis) {
        (Some(text), None) => Ok((text, CueTextEncoding::Gb18030)),
        (None, Some(text)) => Ok((text, CueTextEncoding::ShiftJis)),
        (Some(_), Some(_)) => Err(
            "CUE encoding is ambiguous between GB18030 and Shift-JIS; select an encoding"
                .to_string(),
        ),
        (None, None) => {
            Err("CUE is not valid UTF-8, GB18030, or Shift-JIS; select an encoding".to_string())
        }
    }
}

fn parse_text(
    source_path: &Path,
    canonical_roots: &[PathBuf],
    text: &str,
    encoding: CueTextEncoding,
    cue_id: String,
) -> Result<CueSheet, String> {
    let cue_directory = source_path
        .parent()
        .ok_or_else(|| "CUE file has no parent directory".to_string())?;
    let mut files = Vec::new();
    let mut tracks = Vec::<RawTrack>::new();
    let mut track_numbers = HashSet::new();
    let mut current_track = None;
    let mut title = None;
    let mut performer = None;

    for (line_index, line) in text.lines().enumerate() {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() {
            continue;
        }
        let Some((command, value)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let command = command.to_ascii_uppercase();
        let value = value.trim();
        match command.as_str() {
            "FILE" => {
                if files.len() == MAX_CUE_FILES {
                    return Err(format!("CUE exceeds the {MAX_CUE_FILES}-file limit"));
                }
                let (file_name, file_type) = split_value_and_tail(value)?;
                if file_name.is_empty() || file_type.is_empty() {
                    return Err(line_error(line_index, "FILE requires a path and file type"));
                }
                let requested_path = Path::new(&file_name);
                let joined_path = if requested_path.is_absolute() {
                    requested_path.to_path_buf()
                } else {
                    cue_directory.join(requested_path)
                };
                let path = joined_path.canonicalize().map_err(|error| {
                    line_error(
                        line_index,
                        &format!("Failed to resolve referenced audio: {error}"),
                    )
                })?;
                ensure_authorized(&path, canonical_roots)
                    .map_err(|error| line_error(line_index, &error))?;
                files.push(CueFile {
                    path,
                    file_type: file_type.to_ascii_uppercase(),
                });
                current_track = None;
            }
            "TRACK" => {
                let (number, kind) = split_value_and_tail(value)?;
                let number = number
                    .parse::<u32>()
                    .map_err(|_| line_error(line_index, "TRACK number is invalid"))?;
                if number == 0 || files.is_empty() {
                    return Err(line_error(line_index, "TRACK requires a preceding FILE"));
                }
                if tracks.len() == MAX_CUE_TRACKS {
                    return Err(format!("CUE exceeds the {MAX_CUE_TRACKS}-track limit"));
                }
                if !track_numbers.insert(number) {
                    return Err(line_error(line_index, "TRACK number is duplicated"));
                }
                tracks.push(RawTrack {
                    number,
                    file_index: files.len() - 1,
                    audio: kind.eq_ignore_ascii_case("AUDIO"),
                    ..RawTrack::default()
                });
                current_track = Some(tracks.len() - 1);
            }
            "TITLE" => {
                let value = parse_text_value(value)?;
                if let Some(index) = current_track {
                    tracks[index].title = Some(value);
                } else {
                    title = Some(value);
                }
            }
            "PERFORMER" => {
                let value = parse_text_value(value)?;
                if let Some(index) = current_track {
                    tracks[index].performer = Some(value);
                } else {
                    performer = Some(value);
                }
            }
            "INDEX" => {
                let (index_number, timestamp) = split_value_and_tail(value)?;
                let frame =
                    parse_timestamp(timestamp).map_err(|error| line_error(line_index, &error))?;
                let index = current_track
                    .ok_or_else(|| line_error(line_index, "INDEX requires a preceding TRACK"))?;
                match index_number.parse::<u8>() {
                    Ok(0) if tracks[index].index00.replace(frame).is_none() => {}
                    Ok(1) if tracks[index].index01.replace(frame).is_none() => {}
                    Ok(0 | 1) => {
                        return Err(line_error(line_index, "INDEX number is duplicated"));
                    }
                    Ok(_) => {}
                    Err(_) => return Err(line_error(line_index, "INDEX number is invalid")),
                }
            }
            _ => {}
        }
    }

    if tracks.is_empty() || files.is_empty() {
        return Err("CUE must contain at least one FILE and TRACK".to_string());
    }

    for track in &tracks {
        let index01 = track
            .index01
            .ok_or_else(|| format!("TRACK {:02} has no INDEX 01", track.number))?;
        if track.index00.is_some_and(|index00| index00 > index01) {
            return Err(format!(
                "TRACK {:02} INDEX 00 is after INDEX 01",
                track.number
            ));
        }
    }

    let mut audio_tracks = Vec::with_capacity(tracks.iter().filter(|track| track.audio).count());
    let mut next_start_by_file = HashMap::with_capacity(files.len());
    for track in tracks.iter().rev() {
        let start_frame = track.index01.unwrap_or_default();
        let end_frame = next_start_by_file.get(&track.file_index).copied();
        if end_frame.is_some_and(|end| end <= start_frame) {
            return Err(format!(
                "TRACK {:02} has a non-positive audio range",
                track.number
            ));
        }
        if track.audio {
            audio_tracks.push(CueTrack {
                number: track.number,
                file_index: track.file_index,
                title: track.title.clone(),
                performer: track.performer.clone().or_else(|| performer.clone()),
                index00: track.index00,
                start_frame,
                end_frame,
            });
        }
        next_start_by_file.insert(track.file_index, start_frame);
    }
    audio_tracks.reverse();
    if audio_tracks.is_empty() {
        return Err("CUE contains no AUDIO tracks".to_string());
    }

    Ok(CueSheet {
        cue_id,
        source_path: source_path.to_path_buf(),
        encoding,
        title,
        performer,
        files,
        tracks: audio_tracks,
    })
}

fn split_value_and_tail(value: &str) -> Result<(String, &str), String> {
    if let Some(quoted) = value.strip_prefix('"') {
        let mut escaped = false;
        for (index, character) in quoted.char_indices() {
            if character == '"' && !escaped {
                let token = quoted[..index].replace("\\\"", "\"").replace("\\\\", "\\");
                return Ok((token, quoted[index + 1..].trim()));
            }
            escaped = character == '\\' && !escaped;
            if character != '\\' {
                escaped = false;
            }
        }
        return Err("quoted CUE value is unterminated".to_string());
    }
    let Some(split) = value.find(char::is_whitespace) else {
        return Ok((value.to_string(), ""));
    };
    Ok((value[..split].to_string(), value[split..].trim()))
}

fn parse_text_value(value: &str) -> Result<String, String> {
    let (text, tail) = split_value_and_tail(value)?;
    if !tail.is_empty() {
        return Err("unexpected text after quoted CUE value".to_string());
    }
    Ok(text)
}

fn parse_timestamp(value: &str) -> Result<u64, String> {
    let mut parts = value.split(':');
    let minutes = parts
        .next()
        .and_then(|part| part.parse::<u64>().ok())
        .ok_or_else(|| "INDEX timestamp has invalid minutes".to_string())?;
    let seconds = parts
        .next()
        .and_then(|part| part.parse::<u64>().ok())
        .filter(|seconds| *seconds < 60)
        .ok_or_else(|| "INDEX timestamp has invalid seconds".to_string())?;
    let frames = parts
        .next()
        .and_then(|part| part.parse::<u64>().ok())
        .filter(|frames| *frames < FRAMES_PER_SECOND)
        .ok_or_else(|| "INDEX timestamp has invalid frame number".to_string())?;
    if parts.next().is_some() {
        return Err("INDEX timestamp contains too many fields".to_string());
    }
    minutes
        .checked_mul(60 * FRAMES_PER_SECOND)
        .and_then(|value| value.checked_add(seconds * FRAMES_PER_SECOND))
        .and_then(|value| value.checked_add(frames))
        .ok_or_else(|| "INDEX timestamp exceeds the supported range".to_string())
}

fn ensure_authorized(path: &Path, roots: &[PathBuf]) -> Result<(), String> {
    if roots.iter().any(|root| path.starts_with(root)) {
        Ok(())
    } else {
        Err("CUE path is outside every authorized library root".to_string())
    }
}

fn line_error(line_index: usize, message: &str) -> String {
    format!("CUE line {}: {message}", line_index + 1)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::{CueTextEncoding, decode_text, decode_with, parse_file, parse_text};
    use encoding_rs::{GB18030, SHIFT_JIS, UTF_8};

    #[test]
    fn decodes_utf8_bom_and_strict_utf8_without_replacement() {
        let (text, encoding) =
            decode_text(b"\xEF\xBB\xBFTITLE \"Album\"", CueTextEncoding::Auto).expect("UTF-8 BOM");
        assert_eq!(text, "TITLE \"Album\"");
        assert_eq!(encoding, CueTextEncoding::Utf8);
        assert!(decode_text(b"\xFF", CueTextEncoding::Utf8).is_err());
    }

    #[test]
    fn ambiguous_legacy_bytes_require_an_explicit_encoding() {
        let bytes = (0x80_u16..=0xFF)
            .flat_map(|first| (0x80_u16..=0xFF).map(move |second| [first as u8, second as u8]))
            .find(|bytes| {
                decode_with(GB18030, bytes).is_some()
                    && decode_with(SHIFT_JIS, bytes).is_some()
                    && decode_with(UTF_8, bytes).is_none()
            })
            .expect("find a legacy byte pair valid for both encodings");
        let result = decode_text(&bytes, CueTextEncoding::Auto);
        assert!(result.is_err());
        assert_eq!(
            decode_text(&[0x82, 0xA0, 0x82, 0xA2], CueTextEncoding::ShiftJis)
                .expect("explicit Shift-JIS")
                .0,
            "あい"
        );
    }

    #[test]
    fn detects_only_unambiguous_legacy_sequences() {
        let (bytes, _, _) = GB18030.encode("😀");
        let (decoded, encoding) =
            decode_text(bytes.as_ref(), CueTextEncoding::Auto).expect("unambiguous GB18030");
        assert_eq!(decoded, "😀");
        assert_eq!(encoding, CueTextEncoding::Gb18030);

        let bytes = [0xB6];
        let (decoded, encoding) =
            decode_text(&bytes, CueTextEncoding::Auto).expect("unambiguous Shift-JIS");
        assert_eq!(decoded, "ｶ");
        assert_eq!(encoding, CueTextEncoding::ShiftJis);
    }

    #[test]
    fn cue_ticks_map_to_checked_sample_frame_ranges() {
        assert_eq!(
            super::frame_range_for_audio(75, Some(150), 44_100, Some(88_200), Some(2.0)).unwrap(),
            (44_100, 88_200)
        );
        assert_eq!(
            super::frame_range_for_audio(37, Some(75), 48_000, Some(96_000), Some(2.0)).unwrap(),
            (23_680, 48_000)
        );
        assert_eq!(
            super::frame_range_for_audio(75, None, 48_000, Some(96_000), Some(2.0)).unwrap(),
            (48_000, 96_000)
        );
        assert!(super::frame_range_for_audio(150, Some(75), 44_100, None, None).is_err());
    }

    #[test]
    fn cue_sheet_identity_is_stable_when_document_contents_change() {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = workspace.join(".trellis/tmp").join(format!(
            "cue-stable-id-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create fixture root");
        let cue_path = root.join("album.cue");
        fs::write(root.join("disc.flac"), []).expect("create referenced audio");
        let first = "FILE \"disc.flac\" WAVE\nTRACK 01 AUDIO\nTITLE \"First\"\nINDEX 01 00:00:00\n";
        fs::write(&cue_path, first).expect("write first CUE version");
        let authorized_root = root.canonicalize().expect("resolve fixture root");
        let original = parse_file(
            &cue_path,
            std::slice::from_ref(&authorized_root),
            CueTextEncoding::Auto,
        )
        .expect("parse first CUE version");

        let edited = first.replace("First", "Revised");
        fs::write(&cue_path, edited).expect("write edited CUE version");
        let revised = parse_file(
            &cue_path,
            std::slice::from_ref(&authorized_root),
            CueTextEncoding::Auto,
        )
        .expect("parse edited CUE version");

        assert_eq!(original.cue_id, revised.cue_id);
        assert_ne!(
            super::cue_sheet_id(std::path::Path::new("Album.cue")),
            super::cue_sheet_id(std::path::Path::new("album.cue"))
        );
        assert_eq!(original.tracks[0].title.as_deref(), Some("First"));
        assert_eq!(revised.tracks[0].title.as_deref(), Some("Revised"));
        fs::remove_dir_all(root).expect("remove fixture root");
    }

    #[test]
    fn parses_multiple_files_and_assigns_pregap_to_the_previous_track() {
        let root = std::env::temp_dir().join(format!("cue-sheet-{}", std::process::id()));
        fs::create_dir_all(&root).expect("create fixture root");
        let cue_path = root.join("album.cue");
        fs::write(root.join("disc-a.flac"), []).expect("create audio A");
        fs::write(root.join("disc-b.flac"), []).expect("create audio B");
        let cue = r#"TITLE "Album"
PERFORMER "Artist"
FILE "disc-a.flac" WAVE
  TRACK 01 AUDIO
    TITLE "One"
    INDEX 00 00:00:00
    INDEX 01 00:00:10
  TRACK 02 AUDIO
    TITLE "Two"
    INDEX 00 00:10:00
    INDEX 01 00:10:15
FILE "disc-b.flac" WAVE
  TRACK 03 AUDIO
    TITLE "Three"
    INDEX 01 00:00:00
"#;
        let canonical_root = root.canonicalize().expect("canonical root");
        let parsed = parse_text(
            &cue_path,
            std::slice::from_ref(&canonical_root),
            cue,
            CueTextEncoding::Utf8,
            "fixture-cue-id".to_string(),
        )
        .expect("parse CUE");
        assert_eq!(parsed.tracks.len(), 3);
        assert_eq!(parsed.tracks[0].start_frame, 10);
        assert_eq!(parsed.tracks[0].end_frame, Some(765));
        assert_eq!(parsed.tracks[1].start_frame, 765);
        assert_eq!(parsed.tracks[1].end_frame, None);
        assert_eq!(parsed.tracks[2].file_index, 1);
        assert_eq!(parsed.tracks[0].performer.as_deref(), Some("Artist"));
        fs::remove_dir_all(root).expect("remove fixture root");
    }

    #[test]
    fn rejects_invalid_frame_bounds_and_paths_outside_authorized_roots() {
        let root = std::env::temp_dir().join(format!("cue-security-{}", std::process::id()));
        fs::create_dir_all(&root).expect("create fixture root");
        let cue = r#"FILE "../outside.flac" WAVE
TRACK 01 AUDIO
INDEX 01 00:00:75
"#;
        let canonical_root = root.canonicalize().expect("canonical root");
        let error = parse_text(
            &root.join("x.cue"),
            std::slice::from_ref(&canonical_root),
            cue,
            CueTextEncoding::Utf8,
            "fixture-cue-id".to_string(),
        )
        .expect_err("outside path must be rejected");
        assert!(
            error.contains("outside every authorized library root")
                || error.contains("Failed to resolve")
        );
        assert!(super::parse_timestamp("00:00:75").is_err());
        fs::remove_dir_all(root).expect("remove fixture root");
    }
}
