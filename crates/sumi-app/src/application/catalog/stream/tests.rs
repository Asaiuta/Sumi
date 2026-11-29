use super::kugou::kugou_quality_candidates;
use super::qq::{parse_qq_stream, qq_quality_candidates};
use super::url_policy::{secure_provider_url, StreamProvider};
use crate::application::catalog::{KugouQuality, KugouQualityHash};
use serde_json::json;

#[test]
fn qq_stream_parser_uses_the_requested_filename_and_provider_host() {
    let candidates = qq_quality_candidates(Some("lossless"));
    let payload = json!({
        "code": 0,
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://isure.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename":"F000media.flac","purl":""},
                    {"filename":"M800media.mp3","purl":"song.mp3?token=x"}
                ]
            }
        }
    });

    assert_eq!(
        parse_qq_stream(&payload, &candidates, "media").unwrap(),
        (
            "https://isure.stream.qqmusic.qq.com/song.mp3?token=x".into(),
            "hq".into()
        )
    );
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
        kugou_quality_candidates(Some("higher"), &hashes, &[1; 16]),
        vec![(KugouQuality::K320, [2; 16]), (KugouQuality::K128, [1; 16])]
    );
}
