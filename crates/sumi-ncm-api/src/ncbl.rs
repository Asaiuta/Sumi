//! NCM NCBL v3 encrypted playback-log framing.
//!
//! This only builds the wire payload. Account selection and request policy stay
//! with `NcmApiClient`.

use crate::NcmScrobbleReport;
use chacha20::cipher::{KeyIvInit, StreamCipher, StreamCipherSeek};
use rsa::BigUint;
use serde_json::Value;

const RSA_MODULUS_HEX: &str = "fd90bd466ff9bc8a3fec2fbcf263b90d5c564879fa5d7aab89b31c1d5cb4139d";
const RSA_EXPONENT: u32 = 65_537;
const HEADER_FIXED_LEN: usize = 70;
const META_BLOCK_TYPE: u16 = 0x4343;
const MAX_FRAME_BYTES: usize = 0x8000;
const MAX_ZSTD_BLOCK_BYTES: usize = 0x20000;

pub(crate) fn wrap_key(key: &[u8; 32]) -> Result<[u8; 32], String> {
    let modulus = BigUint::parse_bytes(RSA_MODULUS_HEX.as_bytes(), 16)
        .ok_or_else(|| "invalid NCBL RSA modulus".to_owned())?;
    let exponent = BigUint::from(RSA_EXPONENT);
    let wrapped = BigUint::from_bytes_be(key)
        .modpow(&exponent, &modulus)
        .to_bytes_be();
    if wrapped.len() > 32 {
        return Err("NCBL wrapped key exceeded its wire size".into());
    }
    let mut output = [0; 32];
    output[32 - wrapped.len()..].copy_from_slice(&wrapped);
    Ok(output)
}

fn chacha20_xor(
    key: &[u8; 32],
    counter: u32,
    nonce: &[u8; 12],
    input: &[u8],
) -> Result<Vec<u8>, String> {
    let mut output = input.to_vec();
    let mut cipher = chacha20::ChaCha20::new_from_slices(key, nonce)
        .map_err(|_| "invalid NCBL ChaCha20 key or nonce".to_owned())?;
    cipher.seek(u64::from(counter) * 64);
    cipher.apply_keystream(&mut output);
    Ok(output)
}

fn zstd_raw_frame(input: &[u8]) -> Result<Vec<u8>, String> {
    let content_size = u32::try_from(input.len())
        .map_err(|_| "NCBL log body exceeds the zstd frame size".to_owned())?;
    let block_count = input.len().div_ceil(MAX_ZSTD_BLOCK_BYTES).max(1);
    let mut output = Vec::with_capacity(input.len() + 9 + block_count * 3);
    output.extend_from_slice(b"\x28\xb5\x2f\xfd");
    // FCS flag 2 plus single-segment mode selects a 4-byte content size.
    output.push(0xa0);
    output.extend_from_slice(&content_size.to_le_bytes());
    for index in 0..block_count {
        let start = index * MAX_ZSTD_BLOCK_BYTES;
        let end = input.len().min(start + MAX_ZSTD_BLOCK_BYTES);
        let block = &input[start..end];
        let last = index + 1 == block_count;
        let header = ((block.len() as u32) << 3) | u32::from(last);
        output.extend_from_slice(&header.to_le_bytes()[..3]);
        output.extend_from_slice(block);
    }
    Ok(output)
}

pub(crate) fn encrypt(meta: &[u8], body: &[u8]) -> Result<Vec<u8>, String> {
    let mut key_a: [u8; 32] = rand::random();
    if key_a[0] >= 0xa3 {
        key_a[0] = 0xa2;
    }
    let uuid: [u8; 16] = rand::random();
    let base_seq = u16::from_le_bytes(rand::random());
    encrypt_with_values(meta, body, key_a, uuid, base_seq)
}

fn encrypt_with_values(
    meta: &[u8],
    body: &[u8],
    key_a: [u8; 32],
    mut uuid: [u8; 16],
    base_seq: u16,
) -> Result<Vec<u8>, String> {
    if key_a[0] >= 0xa3 {
        return Err("NCBL key is outside the expected RSA range".into());
    }
    uuid[6] = (uuid[6] & 0x0f) | 0x40;
    uuid[8] = (uuid[8] & 0x3f) | 0x80;
    let nonce: [u8; 12] = uuid[..12]
        .try_into()
        .map_err(|_| "invalid NCBL nonce".to_owned())?;
    let counter = u32::from_le_bytes(
        uuid[12..16]
            .try_into()
            .map_err(|_| "invalid NCBL counter".to_owned())?,
    ) >> 2;
    let key_b = wrap_key(&key_a)?;
    let encrypted_meta = chacha20_xor(&key_b, counter, &nonce, meta)?;
    let meta_len = u16::try_from(encrypted_meta.len())
        .map_err(|_| "NCBL metadata exceeds the header limit".to_owned())?;
    let header_len = u16::try_from(HEADER_FIXED_LEN + 4 + encrypted_meta.len())
        .map_err(|_| "NCBL header exceeds the wire limit".to_owned())?;
    let compressed = zstd_raw_frame(body)?;
    let frame_count = compressed.len().div_ceil(MAX_FRAME_BYTES).max(1);
    let mut trailing = Vec::with_capacity(compressed.len() + frame_count * 6);
    for index in 0..frame_count {
        let start = index * MAX_FRAME_BYTES;
        let end = compressed.len().min(start + MAX_FRAME_BYTES);
        let chunk = &compressed[start..end];
        let encrypted = chacha20_xor(&key_a, counter, &nonce, chunk)?;
        let length = u16::try_from(encrypted.len())
            .map_err(|_| "NCBL frame exceeds the wire limit".to_owned())?;
        trailing.extend_from_slice(&length.to_le_bytes());
        trailing.extend_from_slice(&u32::from(base_seq).wrapping_add(index as u32).to_le_bytes());
        trailing.extend_from_slice(&encrypted);
    }

    let mut header = [0; HEADER_FIXED_LEN];
    header[..4].copy_from_slice(b"NCBL");
    header[4..8].copy_from_slice(&3_u32.to_le_bytes());
    header[8..10].copy_from_slice(&header_len.to_le_bytes());
    header[10..26].copy_from_slice(&uuid);
    header[26..58].copy_from_slice(&key_b);
    header[58..62].copy_from_slice(&u32::from(base_seq).to_le_bytes());
    let last_seq = u32::from(base_seq).wrapping_add(frame_count as u32 - 1);
    header[62..66].copy_from_slice(&last_seq.to_le_bytes());
    let trailing_len = u32::try_from(trailing.len())
        .map_err(|_| "NCBL frames exceed the wire limit".to_owned())?;
    header[66..70].copy_from_slice(&trailing_len.to_le_bytes());

    let mut output = Vec::with_capacity(header.len() + 4 + encrypted_meta.len() + trailing.len());
    output.extend_from_slice(&header);
    output.extend_from_slice(&META_BLOCK_TYPE.to_le_bytes());
    output.extend_from_slice(&meta_len.to_le_bytes());
    output.extend_from_slice(&encrypted_meta);
    output.extend_from_slice(&trailing);
    Ok(output)
}

pub(crate) fn record(time: u64, action: &str, data: &Value) -> Result<Vec<u8>, String> {
    let data = serde_json::to_vec(data).map_err(|error| error.to_string())?;
    let mut record = Vec::with_capacity(20 + action.len() + data.len());
    record.extend_from_slice(time.to_string().as_bytes());
    record.push(1);
    record.extend_from_slice(action.as_bytes());
    record.push(1);
    record.extend_from_slice(&data);
    Ok(record)
}

/// Build the two NCBL records for one settled playback report. Keep provider
/// field names and defaults at this protocol boundary; application code only
/// supplies the captured, typed report and cookie-derived metadata.
pub(crate) fn playback_records(
    timestamp: u64,
    report: &NcmScrobbleReport,
    channel: &str,
    vip_type: &str,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let report = report.normalized();
    let source_type = report.source_kind.wire_value();
    let resource_type = report.resource_kind.wire_value();
    let plv = serde_json::json!({
        "mode": "circulation", "download": 0, "alg": "", "status": "front",
        "id": report.resource_id.to_string(), "bitrate": report.bitrate,
        "type": resource_type, "is_listentogether": 0, "source": source_type,
        "is_heart": 0, "resource_ratio": "", "resource_time": report.total_seconds,
        "musiceffect_id": "", "app_mode": 2, "bitrate_level": report.level,
        "vipType": vip_type, "fee": report.fee, "file": 4, "rightSource": 0,
        "sourceId": report.source_id.to_string(), "sourcetype": source_type,
        "libra_abt": "", "channel": channel, "curStartChannel": ""
    });
    let pld = serde_json::json!({
        "mode": "circulation", "download": 0, "alg": "", "status": "front",
        "id": report.resource_id.to_string(), "time": report.played_seconds,
        "type": resource_type, "is_listentogether": 0, "source": source_type,
        "is_heart": 0, "realtime": report.played_seconds, "resource_ratio": "",
        "resource_time": report.total_seconds, "musiceffect_id": "1001", "app_mode": 1,
        "lyriceffect": "default", "displayMode": "classic", "bitrate": report.bitrate,
        "bitrate_level": report.level, "vipType": vip_type, "fee": report.fee,
        "file": 4, "rightSource": 0, "sourceId": report.source_id.to_string(),
        "sourcetype": source_type, "end": "interrupt", "libra_abt": "",
        "channel": channel
    });
    Ok((
        record(timestamp, "_plv", &plv)?,
        record(timestamp, "_pld", &pld)?,
    ))
}

pub(crate) fn multipart_body(boundary: &str, file_name: &str, payload: &[u8]) -> Vec<u8> {
    let header = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: multipart/form-data\r\n\r\n"
    );
    let footer = format!("\r\n--{boundary}--\r\n");
    let mut body = Vec::with_capacity(header.len() + payload.len() + footer.len());
    body.extend_from_slice(header.as_bytes());
    body.extend_from_slice(payload);
    body.extend_from_slice(footer.as_bytes());
    body
}

#[cfg(test)]
mod tests {
    use super::{
        encrypt_with_values, multipart_body, playback_records, record, wrap_key, zstd_raw_frame,
    };
    use crate::{NcmScrobbleReport, NcmScrobbleResourceKind, NcmScrobbleSourceKind};
    use serde_json::json;

    fn record_json(record: &[u8]) -> serde_json::Value {
        let payload = record
            .splitn(3, |byte| *byte == 1)
            .nth(2)
            .expect("NCBL record has a payload separator");
        serde_json::from_slice(payload).unwrap()
    }

    #[test]
    fn zstd_raw_frame_has_exact_single_segment_layout() {
        assert_eq!(
            zstd_raw_frame(b"abc").unwrap(),
            b"\x28\xb5\x2f\xfd\xa0\x03\x00\x00\x00\x19\x00\x00abc"
        );
    }

    #[test]
    fn wraps_a_fixed_size_key_and_emits_ncbl_v3_header() {
        let key = [1; 32];
        assert_eq!(wrap_key(&key).unwrap().len(), 32);
        let mut uuid = [0x35; 16];
        let encrypted = encrypt_with_values(b"{}", b"record", key, uuid, 7).unwrap();
        assert_eq!(&encrypted[..4], b"NCBL");
        assert_eq!(u32::from_le_bytes(encrypted[4..8].try_into().unwrap()), 3);
        assert_eq!(encrypted[16] & 0xf0, 0x40);
        assert_eq!(encrypted[18] & 0xc0, 0x80);
        assert_eq!(
            u16::from_le_bytes(encrypted[70..72].try_into().unwrap()),
            0x4343
        );
        assert_eq!(u16::from_le_bytes(encrypted[72..74].try_into().unwrap()), 2);
        assert!(encrypted.len() > 70 + 4 + 2);
        uuid[0] ^= 1;
        assert_ne!(
            encrypt_with_values(b"{}", b"record", key, uuid, 7).unwrap(),
            encrypted
        );
    }

    #[test]
    fn records_and_multipart_keep_exact_wire_separators() {
        let record = record(42, "_pld", &json!({"time": 9})).unwrap();
        assert!(record.starts_with(b"42\x01_pld\x01"));
        let multipart = multipart_body("boundary", "file.bin", b"payload");
        assert!(multipart.starts_with(b"--boundary\r\n"));
        assert!(multipart.windows(7).any(|window| window == b"payload"));
        assert!(multipart.ends_with(b"\r\n--boundary--\r\n"));
    }

    #[test]
    fn playback_records_own_the_ncbl_report_schema() {
        let report = NcmScrobbleReport {
            resource_id: 42,
            resource_kind: NcmScrobbleResourceKind::Song,
            played_seconds: 25,
            total_seconds: 180,
            source_id: 700,
            source_kind: NcmScrobbleSourceKind::Playlist,
            bitrate: 320,
            level: "exhigh".into(),
            fee: 0,
        };
        let (plv, pld) = playback_records(1_700_000_000, &report, "netease", "1").unwrap();
        let plv = record_json(&plv);
        let pld = record_json(&pld);

        assert_eq!(plv["id"], "42");
        assert_eq!(plv["sourceId"], "700");
        assert_eq!(plv["sourcetype"], "list");
        assert_eq!(plv["resource_time"], 180);
        assert_eq!(pld["time"], 25);
        assert_eq!(pld["source"], "list");
        assert_eq!(pld["channel"], "netease");
    }
}
