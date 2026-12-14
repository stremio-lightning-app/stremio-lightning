use super::should_rebuild_session_on_shader_change;

#[test]
fn rebuilds_session_only_when_clearing_active_shaders_on_software_gl() {
    assert!(should_rebuild_session_on_shader_change(
        Some(true),
        true,
        "",
        true,
        true
    ));
    assert!(!should_rebuild_session_on_shader_change(
        Some(false),
        true,
        "",
        true,
        true
    ));
    assert!(!should_rebuild_session_on_shader_change(
        None, true, "", true, true
    ));
    assert!(!should_rebuild_session_on_shader_change(
        Some(true),
        false,
        "",
        true,
        true
    ));
    assert!(!should_rebuild_session_on_shader_change(
        Some(true),
        true,
        "KrigBilateral.glsl",
        true,
        true
    ));
    assert!(!should_rebuild_session_on_shader_change(
        Some(true),
        true,
        "",
        false,
        true
    ));
    assert!(!should_rebuild_session_on_shader_change(
        Some(true),
        true,
        "",
        true,
        false
    ));
}

use super::HostState;
use crate::plumbing::player::{ExternalSubtitle, Status, StreamRestore, Track};

fn track(id: &str, title: &str, language: &str, selected: bool, external: bool) -> Track {
    Track {
        id: id.to_owned(),
        title: title.to_owned(),
        language: language.to_owned(),
        selected,
        external,
    }
}

#[test]
fn snapshot_reload_before_first_poll_keeps_player_config_defaults() {
    let state = HostState {
        active_url: Some("https://example.com/video.mkv".to_owned()),
        status: Status {
            paused: Some(true),
            ..Status::default()
        },
        ..HostState::default()
    };
    let reload = state.snapshot_reload().expect("reload request");
    assert_eq!(reload.resume_at, 0.0);
    assert_eq!(
        reload.restore,
        StreamRestore {
            paused: true,
            ..StreamRestore::default()
        }
    );
}

#[test]
fn snapshot_reload_preserves_subtitles_off_and_active_tracks() {
    let mut state = HostState {
        active_url: Some("https://example.com/video.mkv".to_owned()),
        status: Status {
            loaded: true,
            time: Some(42.5),
            paused: Some(false),
            audio: vec![
                track("1", "AAC", "jpn", false, false),
                track("2", "AC3", "eng", true, false),
            ],
            subtitles: vec![track("1", "English", "eng", false, false)],
            subtitles_scale: 1.25,
            subtitles_delay: -0.5,
            subtitles_position: 90.0,
            ..Status::default()
        },
        ..HostState::default()
    };
    let off = state.snapshot_reload().expect("reload with subs off");
    assert_eq!(off.resume_at, 42.5);
    assert_eq!(off.restore.audio_id.as_deref(), Some("2"));
    assert_eq!(off.restore.sub_id.as_deref(), Some("no"));
    assert_eq!(off.restore.sub_scale, Some(1.25));
    assert_eq!(off.restore.sub_delay, Some(-0.5));
    assert_eq!(off.restore.sub_pos, Some(90.0));

    state.external_subs = vec![
        ExternalSubtitle {
            url: "https://sub.test/1.srt".to_owned(),
            title: "First".to_owned(),
            language: "eng".to_owned(),
        },
        ExternalSubtitle {
            url: "https://sub.test/2.srt".to_owned(),
            title: "Second".to_owned(),
            language: "spa".to_owned(),
        },
    ];
    state.status.subtitles = vec![
        track("3", "First", "eng", true, true),
        track("4", "Second", "spa", false, true),
    ];
    let ext = state
        .snapshot_reload()
        .expect("reload with selected earlier external sub");
    assert_eq!(ext.restore.sub_id, None);
    assert_eq!(
        ext.restore.external_sub,
        Some(ExternalSubtitle {
            url: "https://sub.test/1.srt".to_owned(),
            title: "First".to_owned(),
            language: "eng".to_owned(),
        })
    );

    state.status.subtitles = vec![track("5", "Local Sidecar", "fre", true, true)];
    let sidecar = state
        .snapshot_reload()
        .expect("reload with unmatched external sidecar sub");
    assert_eq!(sidecar.restore.external_sub, None);
    assert_eq!(sidecar.restore.sub_id.as_deref(), Some("5"));
}
