use super::{FocusContext, FocusEffects, FocusPlaybackState};

fn ctx(focused: bool, was_focused: bool, video_paused: bool) -> FocusContext {
    FocusContext {
        focused,
        was_focused,
        playing: true,
        pip_active: false,
        pause_on_lost_focus: true,
        video_paused,
    }
}

#[test]
fn focus_lost_pauses_when_playing_unpaused_and_enabled() {
    let mut state = FocusPlaybackState::default();
    assert_eq!(
        state.on_focus_change(ctx(false, true, false)),
        FocusEffects {
            sync_account: false,
            set_paused: Some(true),
        }
    );
}

#[test]
fn focus_gained_resumes_when_paused_by_focus_and_syncs_account() {
    let mut state = FocusPlaybackState::default();
    state.on_focus_change(ctx(false, true, false));

    assert_eq!(
        state.on_focus_change(ctx(true, false, true)),
        FocusEffects {
            sync_account: true,
            set_paused: Some(false),
        }
    );
    assert_eq!(
        state.on_focus_change(ctx(true, false, true)),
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
        state.on_focus_change(FocusContext {
            focused: true,
            was_focused: false,
            playing: false,
            pip_active: false,
            pause_on_lost_focus: false,
            video_paused: false,
        }),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
    assert_eq!(
        state.on_focus_change(FocusContext {
            focused: true,
            was_focused: false,
            playing: true,
            pip_active: true,
            pause_on_lost_focus: false,
            video_paused: true,
        }),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}

#[test]
fn manual_pause_before_focus_loss_stays_paused_on_focus_regain() {
    let mut state = FocusPlaybackState::default();
    assert_eq!(
        state.on_focus_change(ctx(false, true, true)),
        FocusEffects::default()
    );
    assert_eq!(
        state.on_focus_change(ctx(true, false, true)),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}

#[test]
fn clear_focus_pause_prevents_auto_resume_on_focus_regain() {
    let mut state = FocusPlaybackState::default();
    state.on_focus_change(ctx(false, true, false));
    state.clear_focus_pause();

    assert_eq!(
        state.on_focus_change(ctx(true, false, true)),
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
        state.on_focus_change(FocusContext {
            pip_active: true,
            ..ctx(false, true, false)
        }),
        FocusEffects::default()
    );

    state.on_focus_change(ctx(false, true, false));
    assert_eq!(
        state.on_focus_change(FocusContext {
            pip_active: true,
            ..ctx(true, false, true)
        }),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}

#[test]
fn disabled_plugin_or_stopped_player_does_not_auto_resume() {
    let mut state = FocusPlaybackState::default();
    state.on_focus_change(ctx(false, true, false));
    assert_eq!(
        state.on_focus_change(FocusContext {
            pause_on_lost_focus: false,
            ..ctx(true, false, true)
        }),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );

    state.on_focus_change(ctx(false, true, false));
    assert_eq!(
        state.on_focus_change(FocusContext {
            playing: false,
            ..ctx(true, false, true)
        }),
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
        state_a.on_focus_change(ctx(false, true, false)),
        FocusEffects {
            sync_account: false,
            set_paused: Some(true),
        }
    );
    state_a.on_minimize_pause();
    assert_eq!(
        state_a.on_focus_change(ctx(true, false, true)),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );

    let mut state_b = FocusPlaybackState::default();
    state_b.on_minimize_pause();
    assert_eq!(
        state_b.on_focus_change(ctx(false, true, false)),
        FocusEffects::default()
    );
    assert_eq!(
        state_b.on_focus_change(ctx(true, false, true)),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );

    assert_eq!(
        state_b.on_focus_change(ctx(false, true, false)),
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
        state.on_focus_change(ctx(false, true, false)),
        FocusEffects {
            sync_account: false,
            set_paused: Some(true),
        }
    );
    assert_eq!(
        state.on_focus_change(ctx(false, false, true)),
        FocusEffects::default()
    );
    assert_eq!(
        state.on_focus_change(ctx(true, false, true)),
        FocusEffects {
            sync_account: true,
            set_paused: Some(false),
        }
    );
    assert_eq!(
        state.on_focus_change(ctx(true, true, false)),
        FocusEffects::default()
    );
}

#[test]
fn minimize_while_already_unfocused_cancels_pending_focus_resume() {
    let mut state = FocusPlaybackState::default();
    assert_eq!(
        state.on_focus_change(ctx(false, true, false)),
        FocusEffects {
            sync_account: false,
            set_paused: Some(true),
        }
    );
    state.on_minimize_pause();
    assert_eq!(
        state.on_focus_change(ctx(true, false, true)),
        FocusEffects {
            sync_account: true,
            set_paused: None,
        }
    );
}
