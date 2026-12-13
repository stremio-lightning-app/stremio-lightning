use super::{FocusEffects, FocusPlaybackState};

#[test]
fn focus_lost_pauses_when_playing_unpaused_and_enabled() {
    let mut state = FocusPlaybackState::default();
    let effects = state.on_focus_change(false, true, true, false, true, false);
    assert_eq!(
        effects,
        FocusEffects {
            sync_account: false,
            set_paused: Some(true),
        }
    );
}

#[test]
fn focus_gained_resumes_when_paused_by_focus_and_syncs_account() {
    let mut state = FocusPlaybackState::default();
    state.on_focus_change(false, true, true, false, true, false);

    let effects = state.on_focus_change(true, false, true, false, true, true);
    assert_eq!(
        effects,
        FocusEffects {
            sync_account: true,
            set_paused: Some(false),
        }
    );

    let effects_again = state.on_focus_change(true, false, true, false, true, true);
    assert_eq!(
        effects_again,
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}

#[test]
fn focus_gained_always_syncs_account_even_when_not_playing_or_disabled() {
    let mut state = FocusPlaybackState::default();
    assert_eq!(
        state.on_focus_change(true, false, false, false, false, false),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
    assert_eq!(
        state.on_focus_change(true, false, true, true, false, true),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}

#[test]
fn manual_pause_before_focus_loss_stays_paused_on_focus_regain() {
    let mut state = FocusPlaybackState::default();
    let lost = state.on_focus_change(false, true, true, false, true, true);
    assert_eq!(lost, FocusEffects::default());

    let gained = state.on_focus_change(true, false, true, false, true, true);
    assert_eq!(
        gained,
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}

#[test]
fn clear_focus_pause_prevents_auto_resume_on_focus_regain() {
    let mut state = FocusPlaybackState::default();
    state.on_focus_change(false, true, true, false, true, false);
    state.clear_focus_pause();

    let gained = state.on_focus_change(true, false, true, false, true, true);
    assert_eq!(
        gained,
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}

#[test]
fn pip_active_prevents_focus_pause_and_auto_resume() {
    let mut state = FocusPlaybackState::default();
    assert_eq!(
        state.on_focus_change(false, true, true, true, true, false),
        FocusEffects::default()
    );

    state.on_focus_change(false, true, true, false, true, false);
    let gained = state.on_focus_change(true, false, true, true, true, true);
    assert_eq!(
        gained,
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}

#[test]
fn disabled_plugin_or_stopped_player_does_not_auto_resume() {
    let mut state = FocusPlaybackState::default();
    state.on_focus_change(false, true, true, false, true, false);
    assert_eq!(
        state.on_focus_change(true, false, true, false, false, true),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );

    state.on_focus_change(false, true, true, false, true, false);
    assert_eq!(
        state.on_focus_change(true, false, false, false, true, true),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}

#[test]
fn minimize_pause_never_auto_resumes_regardless_of_event_order() {
    let mut state_a = FocusPlaybackState::default();
    assert_eq!(
        state_a.on_focus_change(false, true, true, false, true, false),
        FocusEffects {
            sync_account: false,
            set_paused: Some(true),
        }
    );
    state_a.on_minimize_pause();
    assert_eq!(
        state_a.on_focus_change(true, false, true, false, true, true),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );

    let mut state_b = FocusPlaybackState::default();
    state_b.on_minimize_pause();
    assert_eq!(
        state_b.on_focus_change(false, true, true, false, true, false),
        FocusEffects::default()
    );
    assert_eq!(
        state_b.on_focus_change(true, false, true, false, true, true),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );

    assert_eq!(
        state_b.on_focus_change(false, true, true, false, true, false),
        FocusEffects {
            sync_account: false,
            set_paused: Some(true),
        }
    );
}

#[test]
fn repeated_focus_events_preserve_pending_resume_without_double_firing() {
    let mut state = FocusPlaybackState::default();
    assert_eq!(
        state.on_focus_change(false, true, true, false, true, false),
        FocusEffects {
            sync_account: false,
            set_paused: Some(true),
        }
    );
    assert_eq!(
        state.on_focus_change(false, false, true, false, true, true),
        FocusEffects::default()
    );
    assert_eq!(
        state.on_focus_change(true, false, true, false, true, true),
        FocusEffects {
            sync_account: true,
            set_paused: Some(false),
        }
    );
    assert_eq!(
        state.on_focus_change(true, true, true, false, true, false),
        FocusEffects::default()
    );
}

#[test]
fn minimize_while_already_unfocused_cancels_pending_focus_resume() {
    let mut state = FocusPlaybackState::default();
    assert_eq!(
        state.on_focus_change(false, true, true, false, true, false),
        FocusEffects {
            sync_account: false,
            set_paused: Some(true),
        }
    );
    state.on_minimize_pause();
    assert_eq!(
        state.on_focus_change(true, false, true, false, true, true),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}
