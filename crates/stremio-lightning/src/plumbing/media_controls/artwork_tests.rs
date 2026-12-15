use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;

use super::*;

fn test_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn rejects_non_https_urls_and_deduplicates_identical_requests() {
    let rt = test_runtime();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = Arc::clone(&calls);
    let loader = ArtworkLoader::with_fetcher(rt.handle().clone(), move |url| {
        calls_c.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            Ok(ArtworkData {
                url,
                bytes: vec![1, 2, 3],
                content_type: Some("image/jpeg".to_owned()),
            })
        })
    });

    assert_eq!(loader.request("http://img.example/a.jpg", |_, _| {}), None);
    assert_eq!(loader.request("file:///tmp/a.jpg", |_, _| {}), None);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let (tx, rx) = std::sync::mpsc::channel();
    let gen1 = loader.request("https://img.example/a.jpg", move |g, data| {
        let _ = tx.send((g, data));
    });
    assert_eq!(gen1, Some(1));
    // Duplicate URL while active is deduplicated.
    assert_eq!(loader.request("https://img.example/a.jpg", |_, _| {}), None);
    let (g, data) = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(g, 1);
    assert_eq!(data.bytes, vec![1, 2, 3]);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Clearing resets deduplication and advances generation.
    assert_eq!(loader.clear(), 2);
    let (tx2, rx2) = std::sync::mpsc::channel();
    assert_eq!(
        loader.request("https://img.example/a.jpg", move |g, data| {
            let _ = tx2.send((g, data));
        }),
        Some(3)
    );
    let (g2, _) = rx2.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(g2, 3);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn cancels_stale_fetches_on_newer_request_and_clear() {
    let rt = test_runtime();
    let gate = Arc::new(Notify::new());
    let gate_c = Arc::clone(&gate);
    let delivered = Arc::new(Mutex::new(Vec::new()));

    let loader = ArtworkLoader::with_fetcher(rt.handle().clone(), move |url| {
        let gate = Arc::clone(&gate_c);
        Box::pin(async move {
            if url.ends_with("slow.jpg") {
                gate.notified().await;
            }
            Ok(ArtworkData {
                url,
                bytes: vec![9, 9],
                content_type: None,
            })
        })
    });

    let d1 = Arc::clone(&delivered);
    assert_eq!(
        loader.request("https://img.example/slow.jpg", move |g, data| {
            d1.lock().unwrap().push((g, data.url));
        }),
        Some(1)
    );

    // Newer request supersedes gen 1 before it completes.
    let (tx, rx) = std::sync::mpsc::channel();
    let d2 = Arc::clone(&delivered);
    assert_eq!(
        loader.request("https://img.example/fast.jpg", move |g, data| {
            d2.lock().unwrap().push((g, data.url.clone()));
            let _ = tx.send(g);
        }),
        Some(2)
    );
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 2);
    gate.notify_waiters();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        *delivered.lock().unwrap(),
        vec![(2, "https://img.example/fast.jpg".to_owned())]
    );
}

#[test]
fn clears_last_url_on_failure_so_transient_errors_retry() {
    let rt = test_runtime();
    let attempt = Arc::new(AtomicUsize::new(0));
    let attempt_c = Arc::clone(&attempt);
    let failed = Arc::new(Notify::new());
    let failed_c = Arc::clone(&failed);

    let loader = ArtworkLoader::with_fetcher(rt.handle().clone(), move |url| {
        let n = attempt_c.fetch_add(1, Ordering::SeqCst);
        let failed = Arc::clone(&failed_c);
        Box::pin(async move {
            if n == 0 {
                failed.notify_one();
                Err("transient network error".to_owned())
            } else {
                Ok(ArtworkData {
                    url,
                    bytes: vec![7; 4],
                    content_type: Some("image/png".to_owned()),
                })
            }
        })
    });

    assert_eq!(
        loader.request("https://img.example/flaky.png", |_, _| {
            panic!("first failing request must not invoke callback");
        }),
        Some(1)
    );
    rt.block_on(async {
        failed.notified().await;
        tokio::time::sleep(Duration::from_millis(30)).await;
    });

    // Same URL must now be accepted and succeed on retry.
    let (tx, rx) = std::sync::mpsc::channel();
    assert_eq!(
        loader.request("https://img.example/flaky.png", move |g, data| {
            let _ = tx.send((g, data));
        }),
        Some(2)
    );
    let (g, data) = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(g, 2);
    assert_eq!(data.bytes, vec![7; 4]);
}

#[test]
fn fetch_response_enforces_content_length_and_streaming_size_caps() {
    let rt = test_runtime();
    rt.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        // Direct fetch_artwork rejects plain http://.
        assert!(fetch_artwork(&client, "http://127.0.0.1/poster.jpg")
            .await
            .is_err());

        // 1. Valid small response succeeds with content-type preserved.
        let url_ok = serve_once(
            "HTTP/1.1 200 OK\r\nContent-Type: image/webp\r\nContent-Length: 4\r\n\r\nWEBP",
        )
        .await;
        let data = fetch_response(&client, &url_ok, 16).await.unwrap();
        assert_eq!(data.bytes, b"WEBP");
        assert_eq!(data.content_type.as_deref(), Some("image/webp"));

        // 2. Content-Length pre-check rejects oversized header immediately.
        let url_cl = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 1024\r\n\r\nabcd").await;
        assert!(fetch_response(&client, &url_cl, 16).await.is_err());

        // 3. Streaming chunk cap rejects oversized body without Content-Length.
        let oversized_body = "x".repeat(64);
        let raw_chunked = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            oversized_body.len(),
            oversized_body
        );
        let url_stream = serve_once(&raw_chunked).await;
        assert!(fetch_response(&client, &url_stream, 16).await.is_err());
    });
}

async fn serve_once(response: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let payload = response.as_bytes().to_vec();
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            let _ = stream.write_all(&payload).await;
            let _ = stream.shutdown().await;
        }
    });
    format!("http://{addr}/poster.jpg")
}
