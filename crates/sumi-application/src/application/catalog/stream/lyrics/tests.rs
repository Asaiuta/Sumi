use super::*;
use crate::application::test_support::{respond_http, serve_http_once};
use std::net::TcpListener;

const MID: &str = "001qvvgF38HVc4";
const MAIN: &str =
    r#"MusicJsonCallback({"code":0,"retcode":0,"lyric":"[00:01.123]Hello\n[00:05]World"});"#;
const SEARCH: &str = r#"{"candidates":[{"id":42,"accesskey":"fixture"}]}"#;
const LRC: &str = r#"{"fmt":"lrc","content":"WzAwOjAyLjAwMF1wbGFpbg=="}"#;

fn client() -> Client {
    Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap()
}

fn request() -> CatalogLyricsRequest {
    CatalogLyricsRequest {
        track_id: TrackId::Kugou([1; 16]),
        title: "Song".into(),
        artist: None,
        metadata: None,
        duration_secs: Some(90.),
        format_order: OnlineLyricFormat::default_order(),
    }
}

#[tokio::test]
async fn qq_supplements_only_the_translation_for_the_requested_mid() {
    let (primary, server) = serve_http_once(200, MAIN);
    let (translation, extra) = serve_http_once(
        200,
        r#"{"code":0,"req_0":{"code":0,"data":{"lyric":"ignore","trans":"WzAwOjAxLjEyM13kvaDlpb0="}}}"#,
    );
    let lyrics = fetch_qq_lyric(
        &client(),
        MID,
        Instant::now() + Duration::from_secs(12),
        &primary,
        &translation,
    )
    .await
    .unwrap();
    assert_eq!(lyrics.format, OnlineLyricFormat::Lrc);
    assert_eq!(lyrics.lines[0].time, 1.123);
    assert_eq!(lyrics.lines[0].text, "Hello");
    assert_eq!(lyrics.lines[0].translated.as_deref(), Some("你好"));
    assert_eq!(lyrics.lines[1].translated, None);
    let primary = String::from_utf8(server.join().unwrap()).unwrap();
    assert!(primary.contains("songmid=001qvvgF38HVc4"));
    let sent = String::from_utf8(extra.join().unwrap()).unwrap();
    let body: Value = serde_json::from_str(sent.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["req_0"]["method"], "GetPlayLyricInfo");
    assert_eq!(body["req_0"]["param"]["songMID"], MID);
    assert_eq!(body["req_0"]["param"]["trans"], 1);
}

#[tokio::test]
async fn qq_uses_inline_lyrics_without_a_second_request_and_respects_the_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let extra = format!("http://{}/unused", listener.local_addr().unwrap());
    for (body, remaining, expected) in [
        (
            r#"{"code":0,"lyric":"[00:01]Hello","trans":"[00:01]你好"}"#,
            12,
            Some("你好"),
        ),
        (
            r#"{"code":0,"lyric":"[00:01]Hello","trans":"WzAwOjAxLjEyM13kvaDlpb0="}"#,
            12,
            Some("你好"),
        ),
        (MAIN, 0, None),
    ] {
        let (endpoint, server) = serve_http_once(200, body);
        let lyrics = fetch_qq_lyric(
            &client(),
            MID,
            Instant::now() + Duration::from_secs(remaining),
            &endpoint,
            &extra,
        )
        .await
        .unwrap();
        assert_eq!(lyrics.lines[0].translated.as_deref(), expected);
        server.join().unwrap();
    }
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn qq_translation_errors_do_not_discard_the_original() {
    for (status, body) in [
        (429, "{}"),
        (
            200,
            r#"{"code":0,"req_0":{"code":0,"subcode":1,"data":{"trans":"WzAwOjAxLjEyM13kvaDlpb0="}}}"#,
        ),
        (200, r#"{"code":0,"req_0":{"code":0,"data":{"trans":"!"}}}"#),
        (
            200,
            r#"{"code":0,"req_0":{"code":0,"data":{"trans":"/w=="}}}"#,
        ),
    ] {
        let (endpoint, server) = serve_http_once(200, MAIN);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let extra = format!("http://{}/translation", listener.local_addr().unwrap());
        let (sent, received) = tokio::sync::oneshot::channel();
        let translation = std::thread::spawn(move || {
            sent.send(respond_http(&listener, status, body)).unwrap();
        });
        let result = fetch_qq_lyric(
            &client(),
            MID,
            Instant::now() + Duration::from_secs(12),
            &endpoint,
            &extra,
        )
        .await
        .unwrap();
        server.join().unwrap();
        tokio::time::timeout(Duration::from_secs(3), received)
            .await
            .expect("expected the translation request")
            .unwrap();
        translation.join().unwrap();
        assert_eq!(result.lines.len(), 2);
        assert_eq!(result.lines[1].text, "World");
        assert!(result.lines.iter().all(|line| line.translated.is_none()));
    }
}

#[tokio::test]
async fn kugou_keeps_real_word_times_and_obeys_the_requested_format_order() {
    let krc = r#"{"fmt":"krc","contenttype":0,"content":"a3JjMTjb6kFqBkSXUCeAG8joyCn2xvww+LD5fsFTM8vzPTdkQN70fhI="}"#;
    for (format, response, expected) in [
        ("krc", krc, OnlineLyricFormat::Krc),
        ("lrc", LRC, OnlineLyricFormat::Lrc),
    ] {
        let (search, server) = serve_http_once(200, SEARCH);
        let (download, data) = serve_http_once(200, response);
        let mut request = request();
        if expected == OnlineLyricFormat::Lrc {
            request.format_order = vec![OnlineLyricFormat::Lrc];
        }
        let lyrics = fetch_kugou_lyric(&client(), &[1; 16], &request, &search, &download)
            .await
            .unwrap();
        let search_request = String::from_utf8(server.join().unwrap()).unwrap();
        assert!(search_request.contains("timelength=90000"));
        let sent = String::from_utf8(data.join().unwrap()).unwrap();
        assert!(sent.contains(&format!("fmt={format}")));
        assert_eq!(lyrics.format, expected);
        if expected == OnlineLyricFormat::Krc {
            assert_eq!(lyrics.lines[0].words.as_ref().unwrap()[1].start_time, 1.8);
        } else {
            assert_eq!(lyrics.lines[0].text, "plain");
        }
    }
}

#[tokio::test]
async fn kugou_falls_back_to_next_candidate_when_first_yields_no_lyrics() {
    let candidates =
        r#"{"candidates":[{"id":42,"accesskey":"first"},{"id":99,"accesskey":"second"}]}"#;
    let (search, server) = serve_http_once(200, candidates);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/download", listener.local_addr().unwrap());
    let (sent, received) = tokio::sync::oneshot::channel();
    let worker = std::thread::spawn(move || {
        let first_krc = respond_http(&listener, 200, r#"{"fmt":"krc","content":""}"#);
        let first_lrc = respond_http(&listener, 200, r#"{"fmt":"lrc","content":""}"#);
        let second_krc = respond_http(
            &listener,
            200,
            r#"{"fmt":"krc","contenttype":0,"content":"a3JjMTjb6kFqBkSXUCeAG8joyCn2xvww+LD5fsFTM8vzPTdkQN70fhI="}"#,
        );
        sent.send([first_krc, first_lrc, second_krc]).unwrap();
    });
    let lyrics = fetch_kugou_lyric(&client(), &[1; 16], &request(), &search, &endpoint)
        .await
        .unwrap();
    assert_eq!(lyrics.format, OnlineLyricFormat::Krc);
    assert_eq!(lyrics.lines[0].words.as_ref().unwrap()[1].start_time, 1.8);
    let requests = tokio::time::timeout(Duration::from_secs(3), received)
        .await
        .unwrap()
        .unwrap();
    assert!(
        String::from_utf8(requests[0].clone())
            .unwrap()
            .contains("id=42&accesskey=first&fmt=krc")
    );
    assert!(
        String::from_utf8(requests[1].clone())
            .unwrap()
            .contains("id=42&accesskey=first&fmt=lrc")
    );
    assert!(
        String::from_utf8(requests[2].clone())
            .unwrap()
            .contains("id=99&accesskey=second&fmt=krc")
    );
    worker.join().unwrap();
    server.join().unwrap();
}

#[tokio::test]
async fn kugou_reuses_the_candidate_once_for_corrupt_krc() {
    let (search, server) = serve_http_once(200, SEARCH);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/download", listener.local_addr().unwrap());
    let (sent, received) = tokio::sync::oneshot::channel();
    let worker = std::thread::spawn(move || {
        let krc = respond_http(&listener, 200, r#"{"fmt":"krc","content":"a3JjMQ=="}"#);
        let lrc = respond_http(&listener, 200, LRC);
        sent.send([krc, lrc]).unwrap();
    });
    let lyrics = fetch_kugou_lyric(&client(), &[1; 16], &request(), &search, &endpoint)
        .await
        .unwrap();
    assert_eq!(lyrics.format, OnlineLyricFormat::Lrc);
    assert_eq!(lyrics.lines[0].text, "plain");
    let requests = tokio::time::timeout(Duration::from_secs(3), received)
        .await
        .unwrap()
        .unwrap();
    for (bytes, format) in requests.into_iter().zip(["krc", "lrc"]) {
        let sent = String::from_utf8(bytes).unwrap();
        assert!(sent.contains(&format!("id=42&accesskey=fixture&fmt={format}")));
    }
    worker.join().unwrap();
    server.join().unwrap();
}

#[tokio::test]
async fn kugou_auth_and_rate_limit_errors_stop_format_fallback() {
    for status in [403, 429] {
        let (search, server) = serve_http_once(200, SEARCH);
        let (download, data) = serve_http_once(status, "{}");
        let result = fetch_kugou_lyric(&client(), &[1; 16], &request(), &search, &download).await;
        server.join().unwrap();
        data.join().unwrap();
        assert!(matches!(
            (status, result),
            (403, Err(AppError::Unauthorized(_))) | (429, Err(AppError::RateLimited(_)))
        ));
    }
}
