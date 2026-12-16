use std::time::{Duration, Instant};

use super::{
    extra_http_headers, quantize_bucket, PendingSlot, ReadyAction, ThumbCache, DEBOUNCE,
    ENGINEFS_BG_HEADER,
};
use crate::plumbing::player::thumbnails_sw::DecodedThumb;

fn sample_thumb(tag: u8) -> DecodedThumb {
    DecodedThumb {
        width: 2,
        height: 2,
        rgba: vec![tag; 16],
    }
}

#[test]
fn quantize_bucket_groups_two_second_intervals_and_rejects_invalid() {
    assert_eq!(quantize_bucket(-0.1), None);
    assert_eq!(quantize_bucket(f64::NAN), None);
    assert_eq!(quantize_bucket(f64::INFINITY), None);

    assert_eq!(quantize_bucket(0.0), Some((0, 0.0)));
    assert_eq!(quantize_bucket(1.99), Some((0, 0.0)));
    assert_eq!(quantize_bucket(2.0), Some((1, 2.0)));
    assert_eq!(quantize_bucket(10.1), Some((5, 10.0)));
    assert_eq!(quantize_bucket(11.9), Some((5, 10.0)));
}

#[test]
fn lru_cache_promotes_hits_evicts_oldest_and_clears() {
    let mut cache = ThumbCache::new(2);
    cache.insert(1, sample_thumb(1));
    cache.insert(2, sample_thumb(2));
    assert_eq!(cache.len(), 2);

    // Promote bucket 1 to MRU so bucket 2 becomes LRU.
    assert_eq!(cache.get(1), Some(sample_thumb(1)));

    cache.insert(3, sample_thumb(3));
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.get(2), None);
    assert_eq!(cache.get(1), Some(sample_thumb(1)));
    assert_eq!(cache.get(3), Some(sample_thumb(3)));

    // Updating an existing key keeps capacity intact.
    cache.insert(1, sample_thumb(9));
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.get(1), Some(sample_thumb(9)));

    cache.clear();
    assert_eq!(cache.len(), 0);
    assert_eq!(cache.get(1), None);
}

#[test]
fn pending_slot_debounces_and_supersedes_with_latest_wins() {
    let mut slot = PendingSlot::default();
    let t0 = Instant::now();
    assert_eq!(slot.poll_ready(t0), ReadyAction::Idle);

    let seq1 = slot.schedule(1, 5, 10.0, t0 + DEBOUNCE);
    assert!(slot.is_current(seq1));

    let t1 = t0 + Duration::from_millis(40);
    assert_eq!(
        slot.poll_ready(t1),
        ReadyAction::Wait(Duration::from_millis(80))
    );

    // A newer hover before debounce expires supersedes seq1.
    let seq2 = slot.schedule(1, 12, 24.0, t1 + DEBOUNCE);
    assert!(!slot.is_current(seq1));
    assert!(slot.is_current(seq2));

    let ready = slot.poll_ready(t1 + DEBOUNCE);
    match ready {
        ReadyAction::Run(target) => {
            assert_eq!(target.bucket, 12);
            assert_eq!(target.time_secs, 24.0);
            assert_eq!(target.seq, seq2);
        }
        other => panic!("expected ReadyAction::Run, got {other:?}"),
    }

    // Hover-end or cache hit invalidates in-flight seq2.
    slot.supersede();
    assert!(!slot.is_current(seq2));
    assert_eq!(slot.poll_ready(t1 + DEBOUNCE), ReadyAction::Idle);

    slot.request_shutdown();
    assert_eq!(slot.poll_ready(t1 + DEBOUNCE), ReadyAction::Shutdown);
}

#[test]
fn extra_http_headers_routes_only_local_stream_server_to_background_priority() {
    assert_eq!(
        extra_http_headers("http://127.0.0.1:11470/abcdef/0"),
        Some(ENGINEFS_BG_HEADER)
    );
    assert_eq!(
        extra_http_headers("http://localhost:11470/abcdef/0?transcode=0"),
        Some(ENGINEFS_BG_HEADER)
    );
    assert_eq!(
        extra_http_headers("http://[::1]:11470/abcdef/0"),
        Some(ENGINEFS_BG_HEADER)
    );
    assert_eq!(
        extra_http_headers("HTTP://127.0.0.1:11470"),
        Some(ENGINEFS_BG_HEADER)
    );

    assert_eq!(extra_http_headers("https://example.com/movie.mkv"), None);
    assert_eq!(extra_http_headers("http://127.0.0.1:8080/movie.mkv"), None);
    assert_eq!(
        extra_http_headers("http://127.0.0.1:114700/movie.mkv"),
        None
    );
    assert_eq!(extra_http_headers("file:///tmp/movie.mkv"), None);
}
