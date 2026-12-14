//! Verifies that `App::start` restores persisted local `stremio-core` buckets on restart.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use stremio_core::models::common::{Loadable, ResourceLoadable};
use stremio_core::models::library_with_filters::{
    LibraryRequest, LibraryRequestPage, Selected as LibrarySelected, Sort,
};
use stremio_core::models::meta_details::Selected as DetailsSelected;
use stremio_core::runtime::msg::{Action, ActionLoad};
use stremio_core::runtime::RuntimeAction;
use stremio_core::types::addon::{ResourcePath, ResourceRequest};
use stremio_core::types::profile::Profile;
use stremio_core::types::resource::{MetaItem, Stream};
use stremio_lightning::app::{App, AppModel};
use stremio_lightning::screens;
use url::Url;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "stremio-lightning-storage-restore-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp data_dir");
    dir
}

fn write_json(dir: &Path, name: &str, value: &Value) {
    let bytes = serde_json::to_vec(value).expect("serialize test json");
    std::fs::write(dir.join(name), bytes).expect("write test json");
}

fn signed_in_profile_json(uid: &str) -> Value {
    let mut profile = serde_json::to_value(Profile::default()).expect("default profile");
    profile["auth"] = json!({
        "key": "test-auth-key",
        "user": {
            "_id": uid,
            "email": "user@example.com",
            "lastModified": "2026-10-03T00:00:00Z",
            "dateRegistered": "2026-01-01T00:00:00Z",
            "premium_expire": null,
            "gdpr_consent": { "tos": true, "privacy": true, "marketing": false, "from": null }
        }
    });
    profile
}

fn library_item_json(id: &str, name: &str, kind: &str, video_id: &str, offset: u64) -> Value {
    json!({
        "_id": id, "name": name, "type": kind,
        "poster": format!("https://images.example.com/{id}.jpg"),
        "posterShape": "poster", "removed": false, "temp": false,
        "_mtime": "2026-10-03T00:00:00Z",
        "state": {
            "timeWatched": offset, "timeOffset": offset, "overallTimeWatched": offset,
            "timesWatched": 0, "flaggedWatched": 0, "duration": 120_000, "video_id": video_id
        }
    })
}

fn stream_entry_json(meta_id: &str, video_id: &str, kind: &str, url: &str) -> Value {
    json!([
        { "metaId": meta_id, "videoId": video_id },
        {
            "stream": { "url": url, "name": "1080p" }, "type": kind,
            "metaId": meta_id, "videoId": video_id,
            "metaTransportUrl": "https://v3-cinemeta.strem.io/manifest.json",
            "streamTransportUrl": "https://torrentio.strem.fun/manifest.json",
            "state": null, "_mtime": "2026-10-03T00:00:00Z"
        }
    ])
}

fn details_with_streams(
    model: &AppModel,
    meta_id: &str,
    kind: &str,
    video_id: &str,
    urls: &[&str],
) -> AppModel {
    let mut cloned = model.clone();
    let meta: MetaItem = serde_json::from_value(
        json!({ "id": meta_id, "type": kind, "name": "Title", "videos": [] }),
    )
    .expect("meta item");
    let streams: Vec<Stream> = urls
        .iter()
        .enumerate()
        .map(|(i, u)| serde_json::from_value(json!({ "url": u, "name": format!("S{i}") })).unwrap())
        .collect();
    let meta_path = ResourcePath::without_extra("meta", kind, meta_id);
    let stream_path = ResourcePath::without_extra("stream", kind, video_id);
    cloned.meta_details.selected = Some(DetailsSelected {
        meta_path: meta_path.clone(),
        stream_path: Some(stream_path.clone()),
        guess_stream: false,
    });
    cloned.meta_details.meta_items = vec![ResourceLoadable {
        request: ResourceRequest {
            base: Url::parse("https://v3-cinemeta.strem.io/manifest.json").unwrap(),
            path: meta_path,
        },
        content: Some(Loadable::Ready(meta)),
    }];
    cloned.meta_details.streams = vec![ResourceLoadable {
        request: ResourceRequest {
            base: Url::parse("https://torrentio.strem.fun/manifest.json").unwrap(),
            path: stream_path,
        },
        content: Some(Loadable::Ready(streams)),
    }];
    cloned
}

fn tokio_rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
}

#[test]
fn app_start_restores_local_buckets_for_board_details_library_and_settings() {
    let dir = temp_dir("valid");
    let uid = "user-a";
    write_json(&dir, "profile.json", &signed_in_profile_json(uid));
    write_json(
        &dir,
        "library_recent.json",
        &json!({ "uid": uid, "items": { "tt1": library_item_json("tt1", "Series One", "series", "tt1:1:1", 30_000) } }),
    );
    write_json(
        &dir,
        "library.json",
        &json!({ "uid": uid, "items": { "tt2": library_item_json("tt2", "Older Movie", "movie", "tt2", 0) } }),
    );
    write_json(
        &dir,
        "streams.json",
        &json!({
            "uid": uid,
            "items": [
                stream_entry_json("tt1", "tt1:1:1", "series", "https://example.com/s1e1.mkv"),
                stream_entry_json("tt2", "tt2", "movie", "https://example.com/movie.mkv")
            ]
        }),
    );
    write_json(
        &dir,
        "notifications.json",
        &json!({
            "uid": uid,
            "items": { "tt1": { "tt1:1:2": { "metaId": "tt1", "videoId": "tt1:1:2", "videoReleased": "2026-10-04T00:00:00Z" } } },
            "lastUpdated": "2026-10-04T00:00:00Z", "created": "2026-10-01T00:00:00Z"
        }),
    );
    write_json(
        &dir,
        "streaming_server_urls.json",
        &json!({
            "uid": uid,
            "items": { "http://127.0.0.1:11470/": "2026-10-01T00:00:00Z", "http://192.168.1.50:11470/": "2026-10-03T00:00:00Z" }
        }),
    );
    write_json(
        &dir,
        "search_history.json",
        &json!({ "uid": uid, "items": { "dune": "2026-10-03T00:00:00Z" } }),
    );

    let tokio = tokio_rt();
    let app = App::start(dir.clone(), tokio.handle()).expect("app starts");

    let board = app.snapshot().board;
    let cw = board.rows.first().expect("eager Continue Watching row");
    assert_eq!(cw.title, "Continue Watching");
    assert_eq!(cw.cards.len(), 1);
    assert_eq!(cw.cards[0].id, "tt1");
    assert!(cw.cards[0].playable);

    let model = app.runtime().model().expect("model");
    let series_model = details_with_streams(
        &model,
        "tt1",
        "series",
        "tt1:1:1",
        &[
            "https://example.com/other.mkv",
            "https://example.com/s1e1.mkv",
        ],
    );
    let series_details = screens::details::data(&series_model, None, Some("tt1:1:1"), None, "");
    assert!(!series_details.streams[0].last_used);
    assert!(series_details.streams[1].last_used);

    let movie_model = details_with_streams(
        &model,
        "tt2",
        "movie",
        "tt2",
        &[
            "https://example.com/movie.mkv",
            "https://example.com/alt.mkv",
        ],
    );
    let movie_details = screens::details::data(&movie_model, None, Some("tt2"), None, "");
    assert!(movie_details.streams[0].last_used);
    assert!(!movie_details.streams[1].last_used);
    drop(model);

    app.runtime().dispatch(RuntimeAction {
        field: None,
        action: Action::Load(ActionLoad::LibraryWithFilters(LibrarySelected {
            request: LibraryRequest {
                r#type: None,
                sort: Sort::LastWatched,
                page: LibraryRequestPage::default(),
            },
        })),
    });
    let lib = screens::library::data(&app.runtime().model().expect("model"));
    assert_eq!(lib.cards.len(), 2);
    let tt1 = lib.cards.iter().find(|c| c.id == "tt1").expect("tt1 card");
    assert_eq!(tt1.new_videos, 1);
    assert!(tt1.playable);

    let settings = app.settings().view();
    assert!(settings
        .streaming
        .server_urls
        .iter()
        .any(|entry| entry.url == "http://192.168.1.50:11470/"));
    assert_eq!(app.search().popup_view().history, vec!["dune"]);

    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn app_start_ignores_corrupt_and_foreign_uid_buckets() {
    let dir = temp_dir("foreign");
    std::fs::write(dir.join("profile.json"), b"{not valid json").expect("corrupt profile");
    write_json(
        &dir,
        "library_recent.json",
        &json!({ "uid": "other-user", "items": { "tt9": library_item_json("tt9", "Foreign", "movie", "tt9", 30_000) } }),
    );
    write_json(
        &dir,
        "library.json",
        &json!({ "uid": "other-user", "items": { "tt8": library_item_json("tt8", "Foreign 2", "movie", "tt8", 0) } }),
    );
    write_json(
        &dir,
        "streams.json",
        &json!({ "uid": "other-user", "items": [stream_entry_json("tt9", "tt9", "movie", "https://example.com/foreign.mkv")] }),
    );
    write_json(
        &dir,
        "streaming_server_urls.json",
        &json!({ "uid": "other-user", "items": { "http://192.168.1.99:11470/": "2026-10-03T00:00:00Z" } }),
    );
    std::fs::write(dir.join("notifications.json"), b"{not valid json").expect("corrupt json");
    std::fs::write(dir.join("search_history.json"), b"{not valid json").expect("corrupt json");

    let tokio = tokio_rt();
    let app = App::start(dir.clone(), tokio.handle()).expect("app starts");

    assert!(app.snapshot().board.rows.is_empty());
    let model = app.runtime().model().expect("model");
    assert!(model.ctx.library.items.is_empty());
    assert!(model.ctx.streams.items.is_empty());
    assert!(model.ctx.notifications.items.is_empty());
    assert!(model.ctx.search_history.items.is_empty());
    drop(model);

    let settings = app.settings().view();
    assert!(!settings
        .streaming
        .server_urls
        .iter()
        .any(|entry| entry.url == "http://192.168.1.99:11470/"));

    let log_texts: Vec<String> = app.logs().entries().into_iter().map(|e| e.text).collect();
    assert!(log_texts.iter().any(|t| t.contains("profile")));
    assert!(log_texts.iter().any(|t| t.contains("notifications")));
    assert!(log_texts.iter().any(|t| t.contains("search_history")));

    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}
