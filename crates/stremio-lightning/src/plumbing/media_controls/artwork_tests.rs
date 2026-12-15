use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::artwork::{fetch_artwork_bytes, ArtworkError, ArtworkLoader, ArtworkRequest};

async fn spawn_http_server(
    handler: impl Fn(String) -> (String, Vec<u8>, Duration) + Send + Sync + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut req_buf = [0u8; 1024];
                let n = stream.read(&mut req_buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_owned();
                let (headers, body, delay) = handler(path);
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                let _ = stream.write_all(headers.as_bytes()).await;
                let _ = stream.write_all(&body).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    format!("http://{addr}")
}

#[test]
fn fetch_artwork_bytes_enforces_scheme_status_empty_and_size_caps() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        let base = spawn_http_server(|path| match path.as_str() {
            "/ok.jpg" => {
                let body = vec![0xFF, 0xD8, 0xFF, 0xD9];
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                (headers, body, Duration::ZERO)
            }
            "/too-large-header.jpg" => {
                let headers = "HTTP/1.1 200 OK\r\nContent-Length: 999999\r\nConnection: close\r\n\r\n".to_owned();
                (headers, vec![1, 2, 3], Duration::ZERO)
            }
            "/too-large-stream.jpg" => {
                // No Content-Length header so the streaming chunk cap is exercised.
                let headers = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_owned();
                (headers, vec![0xAB; 256], Duration::ZERO)
            }
            "/empty.jpg" => (
                "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                Vec::new(),
                Duration::ZERO,
            ),
            _ => (
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                Vec::new(),
                Duration::ZERO,
            ),
        })
        .await;

        let client = reqwest::Client::new();

        assert_eq!(
            fetch_artwork_bytes(&client, "file:///poster.jpg", 128).await,
            Err(ArtworkError::InvalidScheme)
        );
        assert_eq!(
            fetch_artwork_bytes(&client, &format!("{base}/ok.jpg"), 128).await,
            Ok(vec![0xFF, 0xD8, 0xFF, 0xD9])
        );
        assert_eq!(
            fetch_artwork_bytes(&client, &format!("{base}/too-large-header.jpg"), 128).await,
            Err(ArtworkError::TooLarge)
        );
        assert_eq!(
            fetch_artwork_bytes(&client, &format!("{base}/too-large-stream.jpg"), 128).await,
            Err(ArtworkError::TooLarge)
        );
        assert_eq!(
            fetch_artwork_bytes(&client, &format!("{base}/empty.jpg"), 128).await,
            Err(ArtworkError::EmptyBody)
        );
        assert_eq!(
            fetch_artwork_bytes(&client, &format!("{base}/missing.jpg"), 128).await,
            Err(ArtworkError::HttpStatus(404))
        );
    });
}

#[test]
fn artwork_loader_deduplicates_cancels_stale_fetches_and_clears() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    let base = rt.block_on(spawn_http_server(|path| match path.as_str() {
        "/slow.jpg" => {
            let body = b"stale-poster".to_vec();
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            (headers, body, Duration::from_millis(250))
        }
        "/fast.jpg" => {
            let body = b"fresh-poster".to_vec();
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            (headers, body, Duration::ZERO)
        }
        _ => (
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
            Vec::new(),
            Duration::ZERO,
        ),
    }));

    let mut loader = ArtworkLoader::new(rt.handle().clone());
    let delivered: Arc<Mutex<Vec<(u64, Vec<u8>)>>> = Arc::new(Mutex::new(Vec::new()));

    // Start slow fetch for Video A.
    let d1 = Arc::clone(&delivered);
    let slow_url = format!("{base}/slow.jpg");
    let first = loader.request(Some(&slow_url), move |gen, bytes| {
        d1.lock().unwrap().push((gen, bytes));
    });
    let ArtworkRequest::Started(gen1) = first else {
        panic!("expected Started for slow URL, got {first:?}");
    };
    assert!(loader.is_current(gen1));

    // Requesting the exact same URL again is a no-op.
    let dup = loader.request(Some(&slow_url), |_, _| {});
    assert_eq!(dup, ArtworkRequest::Unchanged);

    // Rapid switch to Video B cancels slow fetch and supersedes its generation.
    let d2 = Arc::clone(&delivered);
    let fast_url = format!("{base}/fast.jpg");
    let second = loader.request(Some(&fast_url), move |gen, bytes| {
        d2.lock().unwrap().push((gen, bytes));
    });
    let ArtworkRequest::Started(gen2) = second else {
        panic!("expected Started for fast URL, got {second:?}");
    };
    assert!(!loader.is_current(gen1));
    assert!(loader.is_current(gen2));

    // Wait past the slow server delay to confirm only Video B's artwork was delivered.
    std::thread::sleep(Duration::from_millis(350));
    let items = delivered.lock().unwrap().clone();
    assert_eq!(items, vec![(gen2, b"fresh-poster".to_vec())]);

    // Clearing invalidates the active generation and allows re-fetching the same URL later.
    assert_eq!(loader.request(None, |_, _| {}), ArtworkRequest::Cleared);
    assert!(!loader.is_current(gen2));
}
