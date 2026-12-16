use super::state::{
    should_quit_on_close, AlwaysOnTopDecision, CloseDecision, TrayVisibilityDecision,
    WindowPolicyState,
};
use crate::shell::focus_playback::FocusContext;

#[test]
fn close_policy_respects_quit_on_close_and_tray_availability() {
    assert!(should_quit_on_close(true, true));
    assert!(should_quit_on_close(true, false));
    assert!(should_quit_on_close(false, false));
    assert!(!should_quit_on_close(false, true));
}

#[test]
fn close_to_tray_and_tray_hide_both_mark_minimize_pause_and_block_focus_auto_resume() {
    let mut state = WindowPolicyState::default();
    state.on_tray_ready();

    assert_eq!(
        state.on_close_request(false, true, true),
        CloseDecision::HideToTray { pause_video: true }
    );
    // Focus loss right after close-to-tray must NOT set paused_by_focus, and focus gain must NOT auto-resume.
    let lost = state.on_focus_change(FocusContext {
        focused: false,
        was_focused: true,
        playing: true,
        pip_active: false,
        pause_on_lost_focus: true,
        video_paused: false,
    });
    assert_eq!(lost.set_paused, None);

    let gained = state.on_focus_change(FocusContext {
        focused: true,
        was_focused: false,
        playing: true,
        pip_active: false,
        pause_on_lost_focus: true,
        video_paused: true,
    });
    assert!(gained.sync_account);
    assert_eq!(gained.set_paused, None);

    // Restoring via tray toggle shows window; toggling again hides and pauses uniformly.
    assert_eq!(
        state.on_tray_toggle_visible(true, true),
        TrayVisibilityDecision::Show
    );
    assert_eq!(
        state.on_tray_toggle_visible(true, true),
        TrayVisibilityDecision::Hide { pause_video: true }
    );
}

#[test]
fn always_on_top_toggle_is_blocked_during_fullscreen_or_pip() {
    let mut state = WindowPolicyState::default();
    assert!(!state.always_on_top());
    assert_eq!(
        state.on_tray_toggle_always_on_top(true),
        AlwaysOnTopDecision::SyncTrayOnly(false)
    );
    assert!(!state.always_on_top());

    assert_eq!(
        state.on_tray_toggle_always_on_top(false),
        AlwaysOnTopDecision::Apply(true)
    );
    assert!(state.always_on_top());
    assert_eq!(
        state.on_tray_toggle_always_on_top(true),
        AlwaysOnTopDecision::SyncTrayOnly(true)
    );
    assert!(state.always_on_top());
}

#[test]
fn quit_on_close_clears_tray_availability() {
    let mut state = WindowPolicyState::default();
    state.on_tray_ready();
    assert_eq!(
        state.on_close_request(true, true, true),
        CloseDecision::Quit
    );
    // Subsequent close request without tray ready also quits.
    assert_eq!(
        state.on_close_request(false, true, true),
        CloseDecision::Quit
    );
}
