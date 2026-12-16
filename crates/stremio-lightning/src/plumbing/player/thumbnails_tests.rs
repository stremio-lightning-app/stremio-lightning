use std::sync::{Arc, Mutex};

use super::{DecodedThumb, ThumbnailWorker};

#[test]
fn worker_stays_lazy_until_hover_and_ignores_invalid_or_disabled_requests() {
    let worker = ThumbnailWorker::new(Arc::new(|_, _, _| {}));
    assert!(!worker.is_running());

    worker.set_stream(Some("https://example.com/movie.mkv".to_owned()));
    assert!(!worker.is_running());

    worker.set_enabled(false);
    assert!(worker.request(12.0).is_none());
    assert!(!worker.is_running());

    worker.set_enabled(true);
    assert!(worker.request(-1.0).is_none());
    assert!(worker.request(f64::NAN).is_none());
    assert!(!worker.is_running());

    worker.clear();
    assert!(worker.request(10.0).is_none());
    assert!(!worker.is_running());
}

#[test]
fn stream_changes_and_disable_advance_generation_and_clear_cache() {
    let received: Arc<Mutex<Vec<(u64, f64, Option<DecodedThumb>)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&received);
    let worker = ThumbnailWorker::new(Arc::new(move |gen, ts, frame| {
        sink.lock().unwrap().push((gen, ts, frame));
    }));

    let g0 = worker.generation();
    worker.set_stream(Some("https://example.com/a.mkv".to_owned()));
    let g1 = worker.generation();
    assert!(g1 > g0);

    // Seed bucket 5 (10.0s..12.0s) and verify instant cache hit without spawning worker.
    let thumb = DecodedThumb {
        width: 2,
        height: 2,
        rgba: vec![255; 16],
    };
    worker.cache.lock().unwrap().insert(5, thumb.clone());
    assert_eq!(worker.request(11.4), Some(g1));
    assert!(!worker.is_running());
    assert_eq!(
        received.lock().unwrap().as_slice(),
        &[(g1, 10.0, Some(thumb))]
    );

    // Same URL is a no-op; different URL clears cache and bumps generation.
    worker.set_stream(Some("https://example.com/a.mkv".to_owned()));
    assert_eq!(worker.generation(), g1);

    worker.set_stream(Some("https://example.com/b.mkv".to_owned()));
    assert!(worker.generation() > g1);
    assert_eq!(worker.cache.lock().unwrap().len(), 0);

    let g2 = worker.generation();
    worker.set_enabled(false);
    assert!(worker.generation() > g2);
}
