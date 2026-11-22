//! Let lofty rewrite a bounded metadata skeleton, then stream the untouched audio.
use super::{MAX_FALLBACK_FILE_BYTES, MAX_TAG_BYTES};
use lofty::{
    config::WriteOptions,
    file::{AudioFile, FileType, TaggedFile, TaggedFileExt},
    tag::{TagExt, TagType},
};
use std::{
    fs::File,
    io::{Cursor, Read, Seek, SeekFrom, Write},
};

type Result<T> = std::result::Result<T, String>;

pub(super) fn write(
    input: &mut File,
    output: &mut File,
    tags: &TaggedFile,
    check: &impl Fn() -> Result<()>,
) -> Result<()> {
    match tags.file_type() {
        FileType::Wav | FileType::Aiff => chunks(input, output, tags, check),
        FileType::Flac => flac(input, output, tags, check),
        FileType::Mpeg | FileType::Aac | FileType::Ape | FileType::WavPack | FileType::Mpc => {
            framed(input, output, tags, check)
        }
        _ => {
            let size = input.metadata().map_err(error)?.len();
            if size > MAX_FALLBACK_FILE_BYTES {
                return Err("Container exceeds the 32 MiB write limit".into());
            }
            copy(input, output, 0, size, check)?;
            output.rewind().map_err(error)?;
            tags.save_to(output, WriteOptions::default()).map_err(error)
        }
    }
}

fn error(error: impl std::fmt::Display) -> String {
    format!("Write tags: {error}")
}

fn copy(
    input: &mut File,
    out: &mut impl Write,
    start: u64,
    size: u64,
    check: &impl Fn() -> Result<()>,
) -> Result<()> {
    input.seek(SeekFrom::Start(start)).map_err(error)?;
    let mut remaining = size;
    let mut buffer = [0u8; 64 * 1024];
    while remaining != 0 {
        check()?;
        let count = remaining.min(buffer.len() as u64) as usize;
        input.read_exact(&mut buffer[..count]).map_err(error)?;
        out.write_all(&buffer[..count]).map_err(error)?;
        remaining -= count as u64;
    }
    Ok(())
}

fn read_at<const N: usize>(file: &mut File, offset: u64) -> Result<[u8; N]> {
    file.seek(SeekFrom::Start(offset)).map_err(error)?;
    let mut bytes = [0; N];
    file.read_exact(&mut bytes).map_err(error)?;
    Ok(bytes)
}

fn append(input: &mut File, bytes: &mut Vec<u8>, start: u64, size: u64) -> Result<()> {
    if size > MAX_TAG_BYTES as u64 || bytes.len() as u64 + size > MAX_TAG_BYTES as u64 {
        return Err("Metadata exceeds 16 MiB".into());
    }
    copy(input, bytes, start, size, &|| Ok(()))
}

fn rewrite(bytes: Vec<u8>, tags: &TaggedFile) -> Result<Vec<u8>> {
    let mut file = Cursor::new(bytes);
    for tag in tags.tags() {
        file.rewind().map_err(error)?;
        // Lofty 0.22's generic APE writer emits `Disk`, while its reader and
        // typed writer agree on `Disc`. Use the typed serialization path.
        if tag.tag_type() == TagType::Ape {
            let ape: lofty::ape::ApeTag = tag.clone().into();
            ape.save_to(&mut file, WriteOptions::default())
                .map_err(error)?;
        } else {
            tag.save_to(&mut file, WriteOptions::default())
                .map_err(error)?;
        }
    }
    let bytes = file.into_inner();
    if bytes.len() > MAX_TAG_BYTES {
        return Err("Edited metadata exceeds 16 MiB".into());
    }
    Ok(bytes)
}

fn decode(bytes: [u8; 4], big: bool) -> u32 {
    if big {
        u32::from_be_bytes(bytes)
    } else {
        u32::from_le_bytes(bytes)
    }
}
fn encode(value: u32, big: bool) -> [u8; 4] {
    if big {
        value.to_be_bytes()
    } else {
        value.to_le_bytes()
    }
}

fn chunks(
    input: &mut File,
    output: &mut File,
    tags: &TaggedFile,
    check: &impl Fn() -> Result<()>,
) -> Result<()> {
    let big = tags.file_type() == FileType::Aiff;
    let audio = if big { *b"SSND" } else { *b"data" };
    let header = read_at::<12>(input, 0)?;
    let end = 8 + u64::from(decode(header[4..8].try_into().map_err(error)?, big));
    let file_size = input.metadata().map_err(error)?.len();
    if end > file_size || end < 12 {
        return Err("Invalid audio container length".into());
    }
    let mut skeleton = header.to_vec();
    let mut payload = None;
    let mut offset = 12;
    while offset < end {
        check()?;
        if offset + 8 > end {
            return Err("Truncated chunk header".into());
        }
        let chunk = read_at::<8>(input, offset)?;
        let size = u64::from(decode(chunk[4..8].try_into().map_err(error)?, big));
        let padded = size + size % 2;
        if offset + 8 + padded > end {
            return Err("Truncated audio chunk".into());
        }
        if chunk[..4] == audio {
            if payload.replace((offset + 8, size)).is_some() {
                return Err("Multiple audio chunks are not supported for editing".into());
            }
            skeleton.extend_from_slice(&audio);
            skeleton.extend_from_slice(&[0; 4]);
        } else {
            append(input, &mut skeleton, offset, 8 + padded)?;
        }
        offset += 8 + padded;
    }
    let (payload_at, payload_size) = payload.ok_or("No audio data chunk")?;
    let small_size = u32::try_from(skeleton.len() - 8).map_err(error)?;
    skeleton[4..8].copy_from_slice(&encode(small_size, big));
    let mut edited = rewrite(skeleton, tags)?;
    let new_size =
        u32::try_from(edited.len() as u64 - 8 + payload_size + payload_size % 2).map_err(error)?;
    edited[4..8].copy_from_slice(&encode(new_size, big));
    output.write_all(&edited[..12]).map_err(error)?;
    let mut offset = 12;
    let mut restored = false;
    while offset < edited.len() {
        let chunk = edited
            .get(offset..offset + 8)
            .ok_or("Invalid edited chunk")?;
        let size = decode(chunk[4..8].try_into().map_err(error)?, big) as usize;
        let next = offset
            .checked_add(8 + size + size % 2)
            .filter(|n| *n <= edited.len())
            .ok_or("Invalid edited chunk size")?;
        if chunk[..4] == audio {
            if size != 0 || restored {
                return Err("Tag writer altered audio placeholder".into());
            }
            restored = true;
            output.write_all(&audio).map_err(error)?;
            output
                .write_all(&encode(payload_size as u32, big))
                .map_err(error)?;
            copy(
                input,
                output,
                payload_at,
                payload_size + payload_size % 2,
                check,
            )?;
        } else {
            output.write_all(&edited[offset..next]).map_err(error)?;
        }
        offset = next;
    }
    if !restored {
        return Err("Tag writer removed the audio placeholder".into());
    }
    copy(input, output, end, file_size - end, check)
}

fn id3_end(input: &mut File, size: u64) -> Result<u64> {
    if size < 10 {
        return Ok(0);
    }
    let header = read_at::<10>(input, 0)?;
    if &header[..3] != b"ID3" {
        return Ok(0);
    }
    if header[6..].iter().any(|v| v & 0x80 != 0) {
        return Err("Invalid ID3 size".into());
    }
    let length = header[6..]
        .iter()
        .fold(0u64, |n, v| (n << 7) | u64::from(*v));
    let end = 10
        + length
        + if header[3] == 4 && header[5] & 0x10 != 0 {
            10
        } else {
            0
        };
    if end > size || end > MAX_TAG_BYTES as u64 {
        return Err("Invalid or oversized ID3 tag".into());
    }
    Ok(end)
}

fn flac(
    input: &mut File,
    output: &mut File,
    tags: &TaggedFile,
    check: &impl Fn() -> Result<()>,
) -> Result<()> {
    let size = input.metadata().map_err(error)?.len();
    let prefix = id3_end(input, size)?;
    if read_at::<4>(input, prefix)? != *b"fLaC" {
        return Err("Invalid FLAC marker".into());
    }
    let mut end = prefix + 4;
    let mut last_header;
    loop {
        last_header = end;
        let header = read_at::<4>(input, end)?;
        let length = u32::from_be_bytes([0, header[1], header[2], header[3]]);
        end += 4 + u64::from(length);
        if end > size || end > MAX_TAG_BYTES as u64 {
            return Err("Invalid or oversized FLAC metadata".into());
        }
        if header[0] & 0x80 != 0 {
            break;
        }
    }
    let mut skeleton = Vec::new();
    append(input, &mut skeleton, 0, end)?;
    // Lofty 0.22's implicit padding insertion addresses the last block
    // incorrectly when no audio follows. Supply a terminal padding block.
    skeleton[last_header as usize] &= 0x7f;
    skeleton.extend_from_slice(&[0x81, 0, 0, 0]);
    let edited = rewrite(skeleton, tags)?;
    output.write_all(&edited).map_err(error)?;
    copy(input, output, end, size - end, check)
}

fn tail_start(file: &mut File, size: u64) -> Result<u64> {
    let mut end = size;
    if end >= 128 && read_at::<3>(file, end - 128)? == *b"TAG" {
        end -= 128;
    }
    if end >= 32 {
        let footer = read_at::<32>(file, end - 32)?;
        if &footer[..8] == b"APETAGEX" {
            let length = u64::from(u32::from_le_bytes(
                footer[12..16].try_into().map_err(error)?,
            ));
            let flags = u32::from_le_bytes(footer[20..24].try_into().map_err(error)?);
            let length = length + if flags & 0x8000_0000 != 0 { 32 } else { 0 };
            if length > end || length > MAX_TAG_BYTES as u64 {
                return Err("Invalid APE tag length".into());
            }
            end -= length;
        }
    }
    Ok(end)
}

fn framed(
    input: &mut File,
    output: &mut File,
    tags: &TaggedFile,
    check: &impl Fn() -> Result<()>,
) -> Result<()> {
    let size = input.metadata().map_err(error)?.len();
    let start = id3_end(input, size)?;
    let end = tail_start(input, size)?;
    if start > end {
        return Err("Overlapping audio tags".into());
    }
    let sample_size = (end - start).min(4096);
    let mut skeleton = Vec::new();
    append(input, &mut skeleton, 0, start + sample_size)?;
    append(input, &mut skeleton, end, size - end)?;
    let sample = skeleton[start as usize..(start + sample_size) as usize].to_vec();
    let edited = rewrite(skeleton, tags)?;
    // Reuse the physical tag boundary readers on the small scratch file.
    output.write_all(&edited).map_err(error)?;
    output.flush().map_err(error)?;
    let new_start = id3_end(output, edited.len() as u64)?;
    let new_end = tail_start(output, edited.len() as u64)?;
    if edited.get(new_start as usize..new_end as usize) != Some(sample.as_slice()) {
        return Err("Tag writer changed the audio sample".into());
    }
    output.rewind().map_err(error)?;
    output.set_len(0).map_err(error)?;
    output
        .write_all(&edited[..new_start as usize])
        .map_err(error)?;
    copy(input, output, start, end - start, check)?;
    output.write_all(&edited[new_end as usize..]).map_err(error)
}
