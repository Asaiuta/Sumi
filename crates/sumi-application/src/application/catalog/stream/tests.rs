use super::kugou::kugou_quality_candidates;
use super::qq::{parse_qq_stream, qq_quality_candidates};
use super::url_policy::{StreamProvider, secure_provider_url};
use crate::stream_quality::{QqQuality, QualityPreference, StreamQuality};
use crate::track_metadata::{KugouQuality, KugouQualityHash};
use serde_json::json;

#[test]
fn qq_stream_parser_uses_the_requested_filename_and_provider_host() {
    assert!(qq_quality_candidates(Some(QualityPreference::NcmMaster)).is_err());
    let candidates = qq_quality_candidates(Some(QualityPreference::Lossless)).unwrap();
    let payload = json!({
        "code": 0,
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://isure.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename":"F000001qvvgF38HVc4003AbCdE567FG8.flac","purl":""},
                    {
                        "filename":"M800001qvvgF38HVc4003AbCdE567FG8.mp3",
                        "purl":"M800001qvvgF38HVc4003AbCdE567FG8.mp3?token=x",
                        "songmid":"001qvvgF38HVc4",
                        "result":0
                    }
                ]
            }
        }
    });

    assert_eq!(
        parse_qq_stream(
            &payload,
            &candidates,
            "001qvvgF38HVc4",
            Some("003AbCdE567FG8")
        )
        .unwrap(),
        (
            "https://isure.stream.qqmusic.qq.com/M800001qvvgF38HVc4003AbCdE567FG8.mp3?token=x"
                .into(),
            StreamQuality::Qq(QqQuality::Mp3_320)
        )
    );
}

#[test]
fn qq_stream_rejects_conflicting_identity_preview_and_failed_entries() {
    let candidates = qq_quality_candidates(Some(QualityPreference::Exhigh)).unwrap();
    let filename = "M800001qvvgF38HVc4001qvvgF38HVc4.mp3";
    let url = "https://isure.stream.qqmusic.qq.com/audio/M800001qvvgF38HVc4001qvvgF38HVc4.mp3";
    let mut payload = json!({
        "code": 0,
        "req_0": {"code": 0, "data": {"midurlinfo": [{"filename":filename,"purl":url}]}}
    });
    let resolve =
        |payload: &serde_json::Value| parse_qq_stream(payload, &candidates, "001qvvgF38HVc4", None);
    assert_eq!(resolve(&payload).unwrap().0, url);
    for (field, value) in [
        ("songmid", json!("001qvvgf38HVc4")),
        ("result", json!(104003)),
        ("result", json!("invalid")),
        ("preview", json!(true)),
        ("filename", json!("M800001qvvgF38HVc4.mp3")),
        ("purl", json!("RS02001qvvgF38HVc4.mp3?preview=1")),
        ("purl", json!("M800001qvvgF38HVc4003AbCdE567FG8.mp3")),
        ("purl", json!("M500001qvvgF38HVc4001qvvgF38HVc4.mp3")),
        (
            "purl",
            json!("https://example.test/M800001qvvgF38HVc4001qvvgF38HVc4.mp3"),
        ),
    ] {
        payload["req_0"]["data"]["midurlinfo"][0] = json!({"filename":filename,"purl":url});
        payload["req_0"]["data"]["midurlinfo"][0][field] = value;
        assert!(resolve(&payload).is_err(), "accepted conflicting {field}");
    }
}

#[test]
fn stream_url_policy_upgrades_http_and_rejects_unrelated_or_credentialed_hosts() {
    assert_eq!(
        secure_provider_url("http://webfs.kugou.com/song.mp3", StreamProvider::Kugou).unwrap(),
        "https://webfs.kugou.com/song.mp3"
    );
    for denied in [
        "https://kugou.com.evil.test/song.mp3",
        "https://user@webfs.kugou.com/song.mp3",
        "https://webfs.kugou.com:444/song.mp3",
        "http://example.test/song.mp3",
    ] {
        assert!(
            secure_provider_url(denied, StreamProvider::Kugou).is_err(),
            "{denied}"
        );
    }
}

#[test]
fn kugou_quality_candidates_respect_the_requested_ceiling_and_fallback_hash() {
    let hashes = vec![
        KugouQualityHash {
            quality: KugouQuality::K320,
            hash: [2; 16],
        },
        KugouQualityHash {
            quality: KugouQuality::Flac,
            hash: [3; 16],
        },
    ];

    assert_eq!(
        kugou_quality_candidates(Some(QualityPreference::Higher), &hashes, &[1; 16]).unwrap(),
        vec![(KugouQuality::K320, [2; 16]), (KugouQuality::K128, [1; 16])]
    );
    assert!(
        kugou_quality_candidates(Some(QualityPreference::NcmSpatial), &hashes, &[1; 16]).is_err()
    );
}
