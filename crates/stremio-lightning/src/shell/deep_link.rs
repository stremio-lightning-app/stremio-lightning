//! Shell adapter for focusing the window and opening deep links / launch targets.

use std::path::{Path, PathBuf};

use slint::ComponentHandle;
use stremio_core::models::player::Selected as PlayerSelected;
use stremio_core::runtime::msg::{Action, ActionLoad};
use stremio_core::runtime::RuntimeAction;
use stremio_core::types::resource::{Stream, StreamSource};
use url::Url;

use crate::plumbing::deep_link::{self, DeepLink};
use crate::plumbing::logs;
use crate::screens::player::SubtitleChoice;
use crate::screens::{addons, details, search};
use crate::shell::tray;
use crate::shell::wiring::Wiring;
use crate::{MainWindow, SearchUi, Section};

pub(crate) fn handle_targets(window: &MainWindow, wiring: &Wiring, targets: &[String]) {
    tray::focus_window(window);
    for raw in targets {
        let Some(target) = deep_link::parse(raw) else {
            wiring.app.logs().record(
                logs::Source::App,
                "DeepLink",
                logs::Level::Warn,
                &format!("ignored unrecognized launch target: {raw}"),
            );
            continue;
        };
        dispatch_one(window, wiring, target);
    }
}

pub(crate) fn handle_dropped_path(window: &MainWindow, wiring: &Wiring, path: PathBuf) {
    if window.global::<crate::ProfilesUi>().get_pin_modal_open() {
        return;
    }
    let Some(target) = deep_link::classify_dropped_path(path.clone()) else {
        wiring.app.logs().record(
            logs::Source::App,
            "DeepLink",
            logs::Level::Warn,
            &format!("ignored unrecognized dropped path: {}", path.display()),
        );
        return;
    };
    tray::focus_window(window);
    dispatch_one(window, wiring, target);
}

pub(crate) fn drop_hint(path: &Path, playing: bool) -> &'static str {
    match deep_link::classify_dropped_path(path.to_path_buf()) {
        Some(DeepLink::SubtitleFile(_)) if playing => "Drop to load subtitles",
        Some(DeepLink::SubtitleFile(_)) => "Open a video to load subtitles",
        Some(DeepLink::TorrentFile(_)) => "Drop to play torrent",
        Some(DeepLink::LocalMedia(_)) => "Drop to play file",
        _ => "",
    }
}

fn dispatch_one(window: &MainWindow, wiring: &Wiring, target: DeepLink) {
    match target {
        DeepLink::Addon(url) => {
            window.set_section(Section::Addons);
            if let Err(err) = addons::open_details(wiring.app.runtime(), &url) {
                wiring.app.logs().record(
                    logs::Source::App,
                    "DeepLink",
                    logs::Level::Warn,
                    &format!("addon deep link failed: {err}"),
                );
            }
        }
        DeepLink::Detail {
            meta_type,
            meta_id,
            video_id,
        } => {
            wiring.open_item(meta_id, meta_type, String::new());
            if let Some(vid) = video_id {
                wiring.app.details().set_picked(Some(vid.clone()));
                details::pick(wiring.app.runtime(), &vid);
            }
        }
        DeepLink::Search(query) => {
            window.set_section(Section::Search);
            window.global::<SearchUi>().set_query(query.clone().into());
            wiring.app.search().set_input(query.clone());
            let _ = search::actions::submit(wiring.app.runtime(), &query);
        }
        DeepLink::Magnet {
            info_hash,
            announce,
            title,
        } => {
            open_torrent(wiring, info_hash, announce, title);
        }
        DeepLink::TorrentFile(path) => match deep_link::parse_torrent_file(&path) {
            Ok(meta) => open_torrent(wiring, meta.info_hash, meta.announce, meta.title),
            Err(err) => {
                wiring.app.logs().record(
                    logs::Source::App,
                    "DeepLink",
                    logs::Level::Warn,
                    &format!("failed to open torrent file {}: {err}", path.display()),
                );
            }
        },
        DeepLink::LocalMedia(path) => open_local_media(wiring, &path),
        DeepLink::SubtitleFile(path) => load_subtitle_file(window, wiring, &path),
    }
}

fn open_torrent(
    wiring: &Wiring,
    info_hash: [u8; 20],
    announce: Vec<String>,
    title: Option<String>,
) {
    let stream = Stream {
        source: StreamSource::Torrent {
            info_hash,
            file_idx: None,
            announce,
            file_must_include: vec![],
        },
        name: title,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    dispatch_player(wiring, stream);
}

fn open_local_media(wiring: &Wiring, path: &Path) {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let Ok(url) = Url::from_file_path(&abs) else {
        wiring.app.logs().record(
            logs::Source::App,
            "DeepLink",
            logs::Level::Warn,
            &format!(
                "could not convert local media path to URL: {}",
                abs.display()
            ),
        );
        return;
    };
    let name = abs
        .file_name()
        .and_then(|n| n.to_str())
        .map(ToOwned::to_owned);
    let stream = Stream {
        source: StreamSource::Url { url },
        name,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    dispatch_player(wiring, stream);
}

fn load_subtitle_file(window: &MainWindow, wiring: &Wiring, path: &Path) {
    // shortcut: simultaneous video+subtitle drop requires an active player; queue when multi-drop is needed
    if !window.get_playing() {
        wiring.say("Open a video before loading subtitles");
        return;
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let Some(target) = abs.to_str() else {
        wiring.app.logs().record(
            logs::Source::App,
            "DeepLink",
            logs::Level::Warn,
            &format!("subtitle path is not valid UTF-8: {}", abs.display()),
        );
        return;
    };
    let title = abs
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("External subtitles");
    match wiring.video.add_subtitles(target, title, "Local") {
        Ok(()) => {
            *wiring.subtitle_auto.lock().unwrap() = true;
            *wiring.subtitle_choice.lock().unwrap() = SubtitleChoice::picked("Local", true);
            wiring.say(&format!("Loaded subtitles: {title}"));
        }
        Err(err) => {
            wiring.app.logs().record(
                logs::Source::App,
                "DeepLink",
                logs::Level::Warn,
                &format!("failed to load subtitles {}: {err}", abs.display()),
            );
            wiring.say("Could not load subtitle file");
        }
    }
}

fn dispatch_player(wiring: &Wiring, stream: Stream) {
    let selected = PlayerSelected {
        stream,
        stream_request: None,
        meta_request: None,
        subtitles_path: None,
    };
    wiring.app.runtime().dispatch(RuntimeAction {
        field: None,
        action: Action::Load(ActionLoad::Player(Box::new(selected))),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_hint_matches_file_kind_and_playback_state() {
        assert_eq!(
            drop_hint(Path::new("/tmp/movie.srt"), true),
            "Drop to load subtitles"
        );
        assert_eq!(
            drop_hint(Path::new("/tmp/movie.ass"), false),
            "Open a video to load subtitles"
        );
        assert_eq!(
            drop_hint(Path::new("/tmp/movie.vtt"), true),
            "Drop to load subtitles"
        );
        assert_eq!(
            drop_hint(Path::new("/tmp/show.torrent"), false),
            "Drop to play torrent"
        );
        assert_eq!(
            drop_hint(Path::new("/tmp/video.mkv"), false),
            "Drop to play file"
        );
        assert_eq!(drop_hint(Path::new("/tmp/not_a_real_folder"), false), "");
    }
}
