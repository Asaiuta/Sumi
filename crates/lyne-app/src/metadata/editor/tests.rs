use super::*;
use lofty::{config::WriteOptions, file::AudioFile, tag::TagType};

struct Case(PathBuf);
impl Case {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("lyne-tags-{:016x}", rand::random::<u64>()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn wave(&self) -> PathBuf {
        let path = self.0.join("music.wav");
        let size = 48000u32 * 40 * 2;
        let mut file = File::create(&path).unwrap();
        file.write_all(b"RIFF").unwrap();
        file.write_all(&(36 + size).to_le_bytes()).unwrap();
        file.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x01\0").unwrap();
        file.write_all(&48000u32.to_le_bytes()).unwrap();
        file.write_all(&96000u32.to_le_bytes()).unwrap();
        file.write_all(b"\x02\0\x10\0data").unwrap();
        file.write_all(&size.to_le_bytes()).unwrap();
        // Nonzero deterministic PCM detects accidental truncation/reordering.
        let bytes: Vec<u8> = (0..4096).map(|v| (v % 251) as u8).collect();
        let mut remaining = size as usize;
        while remaining != 0 {
            let count = remaining.min(bytes.len());
            file.write_all(&bytes[..count]).unwrap();
            remaining -= count;
        }
        path
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn payload(path: &Path) -> Vec<u8> {
    let bytes = fs::read(path).unwrap();
    let mut offset = 12;
    while offset + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        if &bytes[offset..offset + 4] == b"data" {
            return bytes[offset + 8..offset + 8 + size].to_vec();
        }
        offset += 8 + size + size % 2;
    }
    panic!("No WAV payload");
}

#[test]
fn wave_round_trip_preserves_pcm_unknown_tags_and_explicit_clears() {
    let case = Case::new();
    let path = case.wave();
    let pcm = payload(&path);
    let mut tags = read_tags(&path).unwrap();
    let mut tag = Tag::new(TagType::Id3v2);
    tag.insert_text(ItemKey::Comment, "unrelated comment".into());
    tags.insert_tag(tag);
    tags.save_to_path(&path, WriteOptions::default()).unwrap();
    let snapshot = read("stable-id".into(), path.clone()).unwrap();
    let mut patch = Patch::default();
    patch.fields[0] = Some("新标题".into());
    patch.fields[1] = Some("艺术家".into());
    patch.fields[3] = Some("专辑艺人".into());
    patch.fields[5] = Some("2026".into());
    patch.fields[6] = Some("9999".into());
    patch.fields[7] = Some("999".into());
    patch.fields[8] = Some("[00:01.00]歌词".into());
    let saved = prepare(snapshot, &patch, || Ok(()))
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(saved.media_id, "stable-id");
    assert_eq!(saved.fields.title, "新标题");
    assert_eq!(saved.fields.album_artist, "专辑艺人");
    assert_eq!(payload(&path), pcm);
    assert_eq!(
        read_tags(&path)
            .unwrap()
            .primary_tag()
            .unwrap()
            .get_string(&ItemKey::Comment),
        Some("unrelated comment")
    );
    let mut clear = Patch::default();
    clear.fields[0] = Some(String::new());
    clear.fields[6] = Some(String::new());
    clear.fields[8] = Some(String::new());
    let cleared = prepare(saved, &clear, || Ok(())).unwrap().commit().unwrap();
    assert!(cleared.fields.title.is_empty());
    assert!(cleared.fields.track.is_empty());
    assert!(cleared.fields.lyrics.is_empty());
    assert_eq!(cleared.fields.artist, "艺术家");
    assert_eq!(payload(&path), pcm);
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 1);
}

#[test]
fn conflict_and_cancellation_preserve_original_and_remove_temporaries() {
    let case = Case::new();
    let path = case.wave();
    let before = fs::read(&path).unwrap();
    let snapshot = read("id".into(), path.clone()).unwrap();
    let mut patch = Patch::default();
    patch.fields[0] = Some("new".into());
    assert!(prepare(snapshot.clone(), &patch, || Err("cancelled".into())).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    let prepared = prepare(snapshot, &patch, || Ok(())).unwrap();
    OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"changed")
        .unwrap();
    assert!(prepared.commit().is_err());
    assert!(fs::read(&path).unwrap().ends_with(b"changed"));
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 1);
}

#[test]
fn numeric_tags_are_checked_before_writing() {
    for (index, values) in [
        (5, vec!["-1", "4294967296", "10000", "0"]),
        (6, vec!["-1", "9999999999999"]),
        (7, vec!["1000", "3.5"]),
    ] {
        for value in values {
            let mut patch = Patch::default();
            patch.fields[index] = Some(value.into());
            assert!(patch.validate().is_err(), "{index}: {value}");
        }
    }
}

fn png() -> Arc<[u8]> {
    let mut bytes = io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        12,
        8,
        image::Rgba([30, 120, 210, 255]),
    ))
    .write_to(&mut bytes, image::ImageFormat::Png)
    .unwrap();
    Arc::from(bytes.into_inner())
}

#[test]
fn artwork_replace_keep_remove_and_invalid_cover_are_atomic() {
    let case = Case::new();
    let path = case.wave();
    let pcm = payload(&path);
    let original = read("id".into(), path.clone()).unwrap();
    let cover = png();
    let patch = Patch {
        cover: CoverChange::Replace(cover.clone()),
        ..Default::default()
    };
    let saved = prepare(original, &patch, || Ok(()))
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(saved.cover.as_deref(), Some(cover.as_ref()));
    let mut patch = Patch::default();
    patch.fields[0] = Some("preserve cover".into());
    let kept = prepare(saved, &patch, || Ok(())).unwrap().commit().unwrap();
    assert_eq!(kept.cover.as_deref(), Some(cover.as_ref()));
    let before = fs::read(&path).unwrap();
    let bad = Patch {
        cover: CoverChange::Replace(Arc::from([1u8, 2, 3])),
        ..Default::default()
    };
    assert!(prepare(kept.clone(), &bad, || Ok(())).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    let remove = Patch {
        cover: CoverChange::Remove,
        ..Default::default()
    };
    let removed = prepare(kept, &remove, || Ok(())).unwrap().commit().unwrap();
    assert!(removed.cover.is_none());
    assert_eq!(payload(&path), pcm);
}

#[test]
fn flac_and_mpeg_skeletons_preserve_encoded_payloads() {
    let case = Case::new();
    for kind in ["flac", "mp3"] {
        let path = case.0.join(format!("audio.{kind}"));
        let mut bytes = Vec::new();
        let audio = if kind == "flac" {
            bytes.extend_from_slice(b"fLaC\x80\0\0\x22");
            let mut info = [0u8; 34];
            info[..4].copy_from_slice(&[0x10, 0, 0x10, 0]);
            let packed = (48000u64 << 44) | (15u64 << 36) | 48000;
            info[10..18].copy_from_slice(&packed.to_be_bytes());
            bytes.extend_from_slice(&info);
            // Container test: opaque encoded frames are never interpreted by writer.
            vec![0x5a; 64 * 1024]
        } else {
            let mut frames = vec![0; 417 * 200];
            for frame in frames.as_chunks_mut::<417>().0 {
                frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x64]);
            }
            frames
        };
        bytes.extend_from_slice(&audio);
        fs::write(&path, bytes).unwrap();
        let original = read("id".into(), path.clone()).unwrap();
        let mut patch = Patch {
            cover: CoverChange::Replace(png()),
            ..Default::default()
        };
        patch.fields[0] = Some("新标签".into());
        patch.fields[8] = Some("[00:00.00]歌词".into());
        let saved = prepare(original, &patch, || Ok(()))
            .unwrap()
            .commit()
            .unwrap();
        assert_eq!(saved.fields.title, "新标签");
        assert!(
            fs::read(&path).unwrap().ends_with(&audio),
            "{kind} payload changed"
        );
    }
}

#[test]
fn editing_a_legacy_secondary_tag_keeps_its_other_fields() {
    let case = Case::new();
    let path = case.0.join("legacy.mp3");
    let mut audio = vec![0; 417 * 200];
    for frame in audio.as_chunks_mut::<417>().0 {
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x64]);
    }
    fs::write(&path, &audio).unwrap();
    let mut legacy = Tag::new(TagType::Id3v1);
    legacy.set_artist("Kept artist".into());
    legacy.set_album("Kept album".into());
    legacy.save_to_path(&path, WriteOptions::default()).unwrap();
    let original = read("id".into(), path.clone()).unwrap();
    assert_eq!(original.fields.artist, "Kept artist");
    let mut patch = Patch::default();
    patch.fields[0] = Some("新标题".into());
    let saved = prepare(original, &patch, || Ok(()))
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(saved.fields.artist, "Kept artist");
    assert_eq!(saved.fields.album, "Kept album");
}

#[test]
fn read_only_and_hardlinks_are_rejected_without_writing() {
    let case = Case::new();
    let path = case.wave();
    let snapshot = read("id".into(), path.clone()).unwrap();
    let mut patch = Patch::default();
    patch.fields[0] = Some("new".into());
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    let original_permissions = permissions.clone();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    assert!(prepare(snapshot, &patch, || Ok(())).is_err());
    fs::set_permissions(&path, original_permissions).unwrap();
    fs::hard_link(&path, case.0.join("alias.wav")).unwrap();
    assert!(read("id".into(), path).is_err());
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 2);
}

#[cfg(windows)]
#[test]
fn occupied_file_replace_failure_preserves_bytes_and_retires_temporary() {
    use std::os::windows::fs::OpenOptionsExt;
    let case = Case::new();
    let path = case.wave();
    let before = fs::read(&path).unwrap();
    let original = read("id".into(), path.clone()).unwrap();
    let mut patch = Patch::default();
    patch.fields[0] = Some("new".into());
    let prepared = prepare(original, &patch, || Ok(())).unwrap();
    let handle = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    assert!(prepared.commit().is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    drop(handle);
    assert_eq!(fs::read_dir(&case.0).unwrap().count(), 1);
}

#[test]
#[ignore = "requires locally generated LYNE_TAG_FIXTURES; external PCM comparison follows"]
fn external_format_fixtures_roundtrip_tags_and_cover() {
    let directory =
        PathBuf::from(std::env::var_os("LYNE_TAG_FIXTURES").expect("fixture directory"));
    let formats =
        std::env::var("LYNE_TAG_FORMATS").unwrap_or_else(|_| "wav,aiff,flac,mp3,ogg,opus".into());
    for extension in formats.split(',') {
        let path = directory.join(format!("edited.{extension}"));
        fs::copy(directory.join(format!("original.{extension}")), &path).unwrap();
        let original = read("format-id".into(), path.clone()).unwrap();
        let mut patch = Patch {
            cover: CoverChange::Replace(png()),
            ..Default::default()
        };
        for (slot, text) in patch.fields.iter_mut().zip([
            "标题 Title",
            "艺人",
            "专辑",
            "专辑艺人",
            "Electronic",
            "2026",
            "12",
            "2",
            "[00:00.00]测试歌词",
        ]) {
            *slot = Some(text.into());
        }
        let saved = prepare(original, &patch, || Ok(()))
            .unwrap_or_else(|e| panic!("{extension}: {e}"))
            .commit()
            .unwrap();
        assert_eq!(saved.fields.album_artist, "专辑艺人");
        assert!(saved.cover.is_some());
        fs::copy(&path, directory.join(format!("tagged.{extension}"))).unwrap();
        let clear = Patch {
            fields: std::array::from_fn(|_| Some(String::new())),
            cover: CoverChange::Remove,
        };
        let cleared = prepare(saved, &clear, || Ok(()))
            .unwrap_or_else(|e| panic!("clear {extension}: {e}"))
            .commit()
            .unwrap();
        assert!(cleared.fields.values().iter().all(|v| v.is_empty()));
        assert!(cleared.cover.is_none());
    }
}

#[test]
#[ignore = "writes a 512 MiB local fixture for process-memory acceptance"]
fn large_wave_edit_streams_audio_without_retaining_it() {
    let case = Case::new();
    let path = case.wave();
    let size = 512 * 1024 * 1024u32;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    file.set_len(u64::from(size) + 44).unwrap();
    file.seek(SeekFrom::Start(4)).unwrap();
    file.write_all(&(size + 36).to_le_bytes()).unwrap();
    file.seek(SeekFrom::Start(40)).unwrap();
    file.write_all(&size.to_le_bytes()).unwrap();
    drop(file);
    let original = read("large".into(), path.clone()).unwrap();
    let mut patch = Patch::default();
    patch.fields[0] = Some("large streamed file".into());
    let saved = prepare(original, &patch, || Ok(()))
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(saved.fields.title, "large streamed file");
    let mut file = File::open(path).unwrap();
    let mut header = [0; 8];
    file.seek(SeekFrom::Start(12)).unwrap();
    loop {
        file.read_exact(&mut header).unwrap();
        let length = u32::from_le_bytes(header[4..8].try_into().unwrap());
        if &header[..4] == b"data" {
            assert_eq!(length, size);
            break;
        }
        file.seek(SeekFrom::Current(i64::from(length + length % 2)))
            .unwrap();
    }
}
