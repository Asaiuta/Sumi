use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

struct Scratch(std::path::PathBuf);
impl Scratch {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("download-transfer-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn file(&self) -> std::path::PathBuf {
        self.0.join("audio.part")
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
async fn fixture(
    responses: Vec<(&'static str, &'static [u8])>,
) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/song.mp3", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut requests = vec![];
        for (headers, body) in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![];
            loop {
                let mut byte = [0];
                stream.read_exact(&mut byte).await.unwrap();
                request.push(byte[0]);
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
                assert!(request.len() < 8192);
            }
            requests.push(String::from_utf8(request).unwrap());
            stream.write_all(headers.as_bytes()).await.unwrap();
            stream.write_all(body).await.unwrap();
        }
        requests
    });
    (url, task)
}
async fn fetch(
    url: &str,
    path: &Path,
    validator: Option<&str>,
    idle: Duration,
    maximum: u64,
) -> Result<Received, TransferError> {
    download(
        Transfer {
            client: &Client::builder().no_proxy().build().unwrap(),
            url,
            path,
            meter: &Meter::default(),
            cancel: &Cancellation::default(),
            idle,
            maximum,
        },
        &mut Resume {
            validator: validator.map(str::to_owned),
        },
        |_| Box::pin(async { Ok(()) }),
    )
    .await
}
#[tokio::test]
async fn resumes_only_matching_identity_and_range() {
    let dir = Scratch::new();
    std::fs::write(dir.file(), b"ID3").unwrap();
    let (url, server) = fixture(vec![("HTTP/1.1 206 Partial Content\r\nContent-Type: audio/mpeg\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nETag: \"one\"\r\nConnection: close\r\n\r\n",b"xyz")]).await;
    assert_eq!(
        fetch(
            &url,
            &dir.file(),
            Some("\"one\""),
            Duration::from_secs(1),
            100
        )
        .await
        .unwrap()
        .bytes,
        6
    );
    assert_eq!(std::fs::read(dir.file()).unwrap(), b"ID3xyz");
    let requests = server.await.unwrap();
    assert!(requests[0].contains("range: bytes=3-"));
    assert!(requests[0].contains("if-range: \"one\""));
}
#[tokio::test]
async fn changed_validator_and_ignored_range_replace_old_partial() {
    for first in [
        "HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nETag: \"two\"\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ] {
        let dir = Scratch::new();
        std::fs::write(dir.file(), b"old").unwrap();
        let (url,server)=fixture(vec![(first,b""),("HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"two\"\r\nConnection: close\r\n\r\n",b"ID3new")]).await;
        fetch(
            &url,
            &dir.file(),
            Some("\"one\""),
            Duration::from_secs(1),
            100,
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(dir.file()).unwrap(), b"ID3new");
        let requests = server.await.unwrap();
        assert!(!requests[1].contains("range:"));
    }
    let dir = Scratch::new();
    std::fs::write(dir.file(), b"stale").unwrap();
    let (url, server) = fixture(vec![(
        "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\n",
        b"ID3",
    )])
    .await;
    fetch(
        &url,
        &dir.file(),
        Some("\"one\""),
        Duration::from_secs(1),
        100,
    )
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(std::fs::read(dir.file()).unwrap(), b"ID3");
}
#[tokio::test]
async fn rejects_error_documents_empty_truncated_and_oversized_bodies() {
    for (headers, body, maximum) in [
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n",
            b"bad".as_slice(),
            100,
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\n",
            b"<x>".as_slice(),
            100,
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            b"".as_slice(),
            100,
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\n",
            b"ID3".as_slice(),
            100,
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\n",
            b"ID3".as_slice(),
            2,
        ),
    ] {
        let dir = Scratch::new();
        let (url, server) = fixture(vec![(headers, body)]).await;
        assert!(
            fetch(&url, &dir.file(), None, Duration::from_secs(1), maximum)
                .await
                .is_err()
        );
        server.await.unwrap();
    }
}
#[tokio::test]
async fn idle_deadline_and_cancel_interrupt_headers() {
    for cancelled in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        let (accepted, wait) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            accepted.send(()).unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
            drop(stream);
        });
        let cancel = Cancellation::default();
        let cloned = cancel.clone();
        let cancellation = tokio::spawn(async move {
            wait.await.unwrap();
            if cancelled {
                cloned.cancel();
            }
        });
        let dir = Scratch::new();
        let result = download(
            Transfer {
                client: &Client::builder().no_proxy().build().unwrap(),
                url: &url,
                path: &dir.file(),
                meter: &Meter::default(),
                cancel: &cancel,
                idle: Duration::from_millis(50),
                maximum: 100,
            },
            &mut Resume { validator: None },
            |_| Box::pin(async { Ok(()) }),
        )
        .await;
        if cancelled {
            assert!(matches!(
                result,
                Err(TransferError::Failed(AppError::Cancelled))
            ));
        } else {
            assert!(matches!(
                result,
                Err(TransferError::Failed(AppError::Timeout(_)))
            ));
        }
        cancellation.await.unwrap();
        server.await.unwrap();
    }
}
#[tokio::test]
async fn expired_url_preserves_partial_for_fresh_resolution_and_sniffs_container() {
    let dir = Scratch::new();
    std::fs::write(dir.file(), b"fLaC").unwrap();
    let (expired, server) = fixture(vec![(
        "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        b"",
    )])
    .await;
    let error = fetch(
        &expired,
        &dir.file(),
        Some("\"one\""),
        Duration::from_secs(1),
        100,
    )
    .await
    .err()
    .unwrap();
    assert!(matches!(
        error,
        TransferError::ExpiredUrl(StatusCode::FORBIDDEN)
    ));
    server.await.unwrap();
    assert_eq!(std::fs::read(dir.file()).unwrap(), b"fLaC");
    let (fresh, server) = fixture(vec![("HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\nContent-Range: bytes 4-7/8\r\nETag: \"one\"\r\nConnection: close\r\n\r\n", b"data")]).await;
    let received = fetch(
        &fresh,
        &dir.file(),
        Some("\"one\""),
        Duration::from_secs(1),
        100,
    )
    .await
    .unwrap();
    assert_eq!(received.extension, "flac");
    assert_eq!(received.bytes, 8);
    assert_eq!(std::fs::read(dir.file()).unwrap(), b"fLaCdata");
    server.await.unwrap();
}

#[tokio::test]
async fn ongoing_transfer_may_exceed_twelve_seconds() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/x", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 4096];
        assert_ne!(stream.read(&mut buffer).await.unwrap(), 0);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        for _ in 0..13 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            stream.write_all(b"A").await.unwrap();
        }
    });
    let dir = Scratch::new();
    let start = std::time::Instant::now();
    assert_eq!(
        fetch(&url, &dir.file(), None, Duration::from_secs(3), 100)
            .await
            .unwrap()
            .bytes,
        13
    );
    assert!(start.elapsed() > Duration::from_secs(12));
    server.await.unwrap();
}
