use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Notify};

use super::artwork::{fetch_bounded_bytes, ArtworkLoader, MAX_ARTWORK_BYTES};
use super::macos_state::{
    build_now_playing_snapshot, effective_playback_rate, sanitize_seek_position,
    sanitize_skip_interval, MacPlaybackState, NowPlayingSnapshot, RemoteCommandFlags,
    DEFAULT_SKIP_INTERVAL_SECS,
};
use super::{MediaCapabilities, MediaMetadata, PlaybackStatus, TimelineState};

#[test]
fn now_playing_snapshot_maps_playing_paused_stopped_and_sanitizes_values() {
    let meta = MediaMetadata {
        title: "Good News About Hell (1x1)".into(),
        artist: Some("  Severance  ".into()),
        album: None,
        artwork_url: Some("https://img.example/poster.jpg".into()),
    };
    let timeline = TimelineState {
        position_secs: 125.5,
        duration_secs: Some(3400.0),
        rate: 1.5,
    };

    assert_eq!(
        build_now_playing_snapshot(&meta, PlaybackStatus::Playing, timeline),
        NowPlayingSnapshot {
            title: "Good News About Hell (1x1)".into(),
            artist: Some("Severance".into()),
            duration_secs: Some(3400.0),
            elapsed_secs: 125.5,
            playback_rate: 1.5,
            playback_state: MacPlaybackState::Playing,
        }
    );

    // Paused and Stopped must advertise playback_rate 0.0 so macOS pauses its elapsed clock.
    let paused = build_now_playing_snapshot(&meta, PlaybackStatus::Paused, timeline);
    assert_eq!(paused.playback_rate, 0.0);
    assert_eq!(paused.playback_state, MacPlaybackState::Paused);

    let stopped = build_now_playing_snapshot(&meta, PlaybackStatus::Stopped, timeline);
    assert_eq!(stopped.playback_rate, 0.0);
    assert_eq!(stopped.playback_state, MacPlaybackState::Stopped);

    // Non-finite or negative values sanitize cleanly; blank artist becomes None.
    let film = MediaMetadata {
        title: "Dune: Part Two".into(),
        artist: Some("   ".into()),
        album: None,
        artwork_url: None,
    };
    let bad_timeline = TimelineState {
        position_secs: -10.0,
        duration_secs: Some(f64::NAN),
        rate: 0.0,
    };
    let snap = build_now_playing_snapshot(&film, PlaybackStatus::Playing, bad_timeline);
    assert_eq!(snap.artist, None);
    assert_eq!(snap.elapsed_secs, 0.0);
    assert_eq!(snap.duration_secs, None);
    assert_eq!(snap.playback_rate, 1.0);
    assert_eq!(
        effective_playback_rate(PlaybackStatus::Playing, f64::INFINITY),
        1.0
    );
}

#[test]
fn remote_command_flags_and_inbound_event_sanitizers_work() {
    let active = RemoteCommandFlags::for_active(MediaCapabilities {
        can_go_next: true,
        can_go_previous: false,
        can_seek: true,
    });
    assert!(active.play && active.pause && active.toggle_play_pause && active.stop);
    assert!(active.next_track);
    assert!(!active.previous_track);
    assert!(active.change_playback_position && active.skip_forward && active.skip_backward);

    let unseekable = RemoteCommandFlags::for_active(MediaCapabilities {
        can_go_next: false,
        can_go_previous: true,
        can_seek: false,
    });
    assert!(!unseekable.next_track);
    assert!(unseekable.previous_track);
    assert!(!unseekable.change_playback_position);
    assert!(!unseekable.skip_forward && !unseekable.skip_backward);

    assert_eq!(
        RemoteCommandFlags::disabled(),
        RemoteCommandFlags {
            play: false,
            pause: false,
            toggle_play_pause: false,
            stop: false,
            next_track: false,
            previous_track: false,
            change_playback_position: false,
            skip_forward: false,
            skip_backward: false,
        }
    );

    assert_eq!(sanitize_seek_position(42.5), Some(42.5));
    assert_eq!(sanitize_seek_position(-3.0), Some(0.0));
    assert_eq!(sanitize_seek_position(f64::NAN), None);
    assert_eq!(sanitize_seek_position(f64::INFINITY), None);

    assert_eq!(DEFAULT_SKIP_INTERVAL_SECS, 10.0);
    assert_eq!(
        sanitize_skip_interval(DEFAULT_SKIP_INTERVAL_SECS, true),
        Some(10.0)
    );
    assert_eq!(sanitize_skip_interval(15.0, false), Some(-15.0));
    assert_eq!(sanitize_skip_interval(0.0, true), None);
    assert_eq!(sanitize_skip_interval(-5.0, false), None);
    assert_eq!(sanitize_skip_interval(f64::NAN, true), None);
}

async fn spawn_http_server(
    handler: impl Fn(String) -> (String, Vec<u8>) + Send + Sync + 'static,
) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&hits);
    let handler = Arc::new(handler);

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let hits = Arc::clone(&hits_clone);
            let handler = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut req_buf = [0u8; 1024];
                let n = socket.read(&mut req_buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_owned();
                hits.fetch_add(1, Ordering::SeqCst);
                let (head, body) = handler(path);
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.shutdown().await;
            });
        }
    });

    (format!("http://{addr}"), hits)
}

#[tokio::test]
async fn fetch_bounded_bytes_enforces_status_and_size_caps() {
    let (base, _hits) = spawn_http_server(|path| match path.as_str() {
        "/ok.png" => {
            let body = b"PNGDATA".to_vec();
            (
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                ),
                body,
            )
        }
        "/too-big-header.png" => (
            "HTTP/1.1 200 OK\r\nContent-Length: 9999\r\nConnection: close\r\n\r\n".into(),
            vec![0u8; 32],
        ),
        "/too-big-stream.png" => (
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".into(),
            vec![7u8; 64],
        ),
        _ => (
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            Vec::new(),
        ),
    })
    .await;

    let client = reqwest::Client::new();
    assert_eq!(MAX_ARTWORK_BYTES, 5 * 1024 * 1024);
    assert_eq!(
        fetch_bounded_bytes(&client, &format!("{base}/ok.png"), 32).await,
        Some(b"PNGDATA".to_vec())
    );
    assert_eq!(
        fetch_bounded_bytes(&client, &format!("{base}/too-big-header.png"), 32).await,
        None
    );
    assert_eq!(
        fetch_bounded_bytes(&client, &format!("{base}/too-big-stream.png"), 32).await,
        None
    );
    assert_eq!(
        fetch_bounded_bytes(&client, &format!("{base}/missing.png"), 32).await,
        None
    );
    assert_eq!(
        fetch_bounded_bytes(&client, "file:///etc/passwd", 32).await,
        None
    );
}

#[tokio::test]
async fn artwork_loader_deduplicates_and_cancels_on_video_change_or_clear() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let slow_entered = Arc::new(Notify::new());
    let release_slow = Arc::new(Notify::new());
    let hits = Arc::new(AtomicUsize::new(0));
    let (entered_srv, release_srv, hits_srv) = (
        Arc::clone(&slow_entered),
        Arc::clone(&release_slow),
        Arc::clone(&hits),
    );

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (entered, release, hits) = (
                Arc::clone(&entered_srv),
                Arc::clone(&release_srv),
                Arc::clone(&hits_srv),
            );
            tokio::spawn(async move {
                let mut req_buf = [0u8; 1024];
                let n = socket.read(&mut req_buf).await.unwrap_or(0);
                let path = String::from_utf8_lossy(&req_buf[..n])
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_owned();
                hits.fetch_add(1, Ordering::SeqCst);
                if path == "/slow.png" {
                    entered.notify_one();
                    release.notified().await;
                }
                let body = path.as_bytes().to_vec();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.shutdown().await;
            });
        }
    });

    let base = format!("http://{addr}");
    let mut loader = ArtworkLoader::with_handle(tokio::runtime::Handle::current(), 1024);
    let (tx, mut rx) = mpsc::unbounded_channel();

    // Start slow request for Video A, then immediately switch to Video B.
    let tx_a = tx.clone();
    let gen_a = loader.request(Some(&format!("{base}/slow.png")), move |g, b| {
        let _ = tx_a.send((g, b));
    });
    assert_eq!(gen_a, Some(1));

    // Wait until Video A's request is genuinely in-flight on the server.
    tokio::time::timeout(Duration::from_secs(3), slow_entered.notified())
        .await
        .unwrap();

    // Duplicate URL for Video A must not re-fetch.
    assert_eq!(
        loader.request(Some(&format!("{base}/slow.png")), |_, _| {}),
        None
    );

    let tx_b = tx.clone();
    let gen_b = loader.request(Some(&format!("{base}/fast.png")), move |g, b| {
        let _ = tx_b.send((g, b));
    });
    assert_eq!(gen_b, Some(2));
    release_slow.notify_waiters();

    let (delivered_gen, delivered_bytes) = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(delivered_gen, 2);
    assert_eq!(delivered_bytes, b"/fast.png");

    // Request another slow image, then clear/cancel before it completes.
    let tx_c = tx.clone();
    let gen_c = loader.request(Some(&format!("{base}/slow.png")), move |g, b| {
        let _ = tx_c.send((g, b));
    });
    assert_eq!(gen_c, Some(3));
    assert_eq!(loader.cancel(), 4);
    release_slow.notify_waiters();

    assert!(tokio::time::timeout(Duration::from_millis(150), rx.recv())
        .await
        .is_err());
    assert!(hits.load(Ordering::SeqCst) >= 2);
}
