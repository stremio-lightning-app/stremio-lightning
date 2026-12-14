//! Integration tests for player popup keyboard navigation, Shift+Tab, mouse-to-key sync,
//! Subtitles column jumps, and AniSkip panel traversal.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use i_slint_core::items::PointerEventButton;
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, ModelRc, VecModel};
use stremio_lightning::{LanguageOption, MainWindow, PlayerTrack, PlayerUi};

use crate::support::ui_driver;

fn click_label(window: &MainWindow, label: &str) {
    let handle = ui_driver::find(window, label).expect(label);
    let pos = handle.absolute_position();
    let size = handle.size();
    let center = slint::LogicalPosition::new(pos.x + size.width / 2.0, pos.y + size.height / 2.0);
    window
        .window()
        .dispatch_event(WindowEvent::PointerMoved { position: center });
    ui_driver::pump(Duration::from_millis(20));
    window.window().dispatch_event(WindowEvent::PointerPressed {
        position: center,
        button: PointerEventButton::Left,
    });
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased {
            position: center,
            button: PointerEventButton::Left,
        });
    ui_driver::pump(Duration::from_millis(40));
}

fn temp_dir(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!(
        "stremio-lightning-popup-kbd-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temp data_dir");
    folder
}

fn setup_window(window: &MainWindow) {
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    ui_driver::pump_for(window);
    window.set_playing(true);
    let player_ui = window.global::<PlayerUi>();
    player_ui.set_loaded(true);
    ui_driver::pump(Duration::from_millis(40));
}

fn tap(window: &MainWindow, key: slint::SharedString) {
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text: key });
    ui_driver::pump(Duration::from_millis(20));
}

fn tap_shift_tab(window: &MainWindow) {
    let shift: slint::SharedString = Key::Shift.into();
    let tab: slint::SharedString = Key::Tab.into();
    window.window().dispatch_event(WindowEvent::KeyPressed {
        text: shift.clone(),
    });
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text: tab.clone() });
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text: tab });
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text: shift });
    ui_driver::pump(Duration::from_millis(20));
}

#[test]
fn speed_shift_tab_and_mouse_click_keep_keyboard_position() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let booted = stremio_lightning::boot(temp_dir("speed")).expect("app boots");
    let window = &booted.window;
    setup_window(window);
    let player_ui = window.global::<PlayerUi>();

    let speed = Rc::new(RefCell::new(1.0f32));
    let speed_cb = Rc::clone(&speed);
    player_ui.on_set_speed(move |v| *speed_cb.borrow_mut() = v);

    player_ui.set_speed(1.0);
    player_ui.set_menu("speed".into());
    ui_driver::pump(Duration::from_millis(40));

    // Down -> 0.5x, Tab -> 1x, Tab -> 1.25x, Shift+Tab -> back to 1x, Enter applies 1x.
    tap(window, Key::DownArrow.into());
    tap(window, Key::Tab.into());
    tap(window, Key::Tab.into());
    tap_shift_tab(window);
    tap(window, Key::Return.into());
    assert!((*speed.borrow() - 1.0).abs() < 0.01);

    // Click 2x chip directly, then Down moves focus to 4x (not back to 0.5x).
    click_label(window, "2x");
    assert!((*speed.borrow() - 2.0).abs() < 0.01);
    tap(window, Key::DownArrow.into());
    tap(window, Key::Return.into());
    assert!((*speed.borrow() - 4.0).abs() < 0.01);
}

#[test]
fn subtitles_right_and_tab_jump_between_columns() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let booted = stremio_lightning::boot(temp_dir("subtitles")).expect("app boots");
    let window = &booted.window;
    setup_window(window);
    let player_ui = window.global::<PlayerUi>();

    let chosen_lang = Rc::new(RefCell::new(None::<String>));
    let cl = Rc::clone(&chosen_lang);
    player_ui.on_choose_language(move |code| *cl.borrow_mut() = Some(code.to_string()));

    let chosen_sub = Rc::new(RefCell::new(None::<String>));
    let cs = Rc::clone(&chosen_sub);
    player_ui.on_choose_subtitles(move |id| *cs.borrow_mut() = Some(id.to_string()));

    let delay_step = Rc::new(RefCell::new(0i32));
    let ds = Rc::clone(&delay_step);
    player_ui.on_step_subtitles_offset(move |d| *ds.borrow_mut() += d);

    player_ui.set_subtitle_languages(ModelRc::new(VecModel::from(vec![
        LanguageOption {
            code: "eng".into(),
            label: "English".into(),
            selected: true,
        },
        LanguageOption {
            code: "deu".into(),
            label: "Deutsch".into(),
            selected: false,
        },
    ])));
    player_ui.set_subtitle_variants(ModelRc::new(VecModel::from(vec![PlayerTrack {
        id: "sub-1".into(),
        title: "English Subs".into(),
        language: "eng".into(),
        selected: true,
        external: false,
        origin: "Embedded".into(),
    }])));
    player_ui.set_subtitles_enabled(true);
    player_ui.set_menu("subtitles".into());
    ui_driver::pump(Duration::from_millis(40));

    // Down -> OFF, Right -> Variants (sub-1), Right -> Delay stepper, Right -> step +1.
    tap(window, Key::DownArrow.into());
    tap(window, Key::RightArrow.into());
    tap(window, Key::Return.into());
    assert_eq!(chosen_sub.borrow().as_deref(), Some("sub-1"));

    tap(window, Key::RightArrow.into());
    tap(window, Key::RightArrow.into());
    assert_eq!(*delay_step.borrow(), 1);

    // Step down to Vertical Position and test the real bottom-up position callback (5% -> 6% -> 5%).
    assert_eq!(player_ui.get_subtitles_position(), 5.0);
    tap(window, Key::DownArrow.into());
    tap(window, Key::DownArrow.into());
    tap(window, Key::RightArrow.into());
    assert_eq!(player_ui.get_subtitles_position(), 6.0);
    tap(window, Key::LeftArrow.into());
    assert_eq!(player_ui.get_subtitles_position(), 5.0);

    // Shift+Tab -> back to Variants, Left -> back to Languages (OFF), Enter chooses "".
    tap_shift_tab(window);
    tap(window, Key::LeftArrow.into());
    tap(window, Key::Return.into());
    assert_eq!(chosen_lang.borrow().as_deref(), Some(""));
}

#[test]
fn skip_panel_navigates_chips_fields_submit_and_closes_on_escape() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let booted = stremio_lightning::boot(temp_dir("skip")).expect("app boots");
    let window = &booted.window;
    setup_window(window);
    let player_ui = window.global::<PlayerUi>();

    let picked = Rc::new(RefCell::new(String::new()));
    let pk = Rc::clone(&picked);
    player_ui.on_pick_skip_kind(move |k| *pk.borrow_mut() = k.to_string());

    let submitted = Rc::new(RefCell::new(None::<(String, String, String)>));
    let sb = Rc::clone(&submitted);
    player_ui.on_submit_skip(move |k, s, e| {
        *sb.borrow_mut() = Some((k.to_string(), s.to_string(), e.to_string()));
    });

    player_ui.set_skip_kind("op".into());
    player_ui.set_skip_start(String::new().into());
    player_ui.set_skip_end("1:20".into());
    player_ui.set_menu("skip".into());
    ui_driver::pump(Duration::from_millis(40));

    // Down -> Opening (0), Tab -> Ending (1), Space picks Ending, Right -> Recap (2), Enter picks Recap.
    tap(window, Key::DownArrow.into());
    tap(window, Key::Tab.into());
    tap(window, " ".into());
    assert_eq!(picked.borrow().as_str(), "ed");
    tap(window, Key::RightArrow.into());
    tap(window, Key::Return.into());
    assert_eq!(picked.borrow().as_str(), "recap");

    // Tab to Start field (3), type "0:15", then Tab -> Now (4) -> End (5) -> Now (6) -> Submit (7) and activate.
    tap(window, Key::Tab.into());
    for ch in "0:15".chars() {
        tap(window, ch.to_string().into());
    }
    for _ in 0..4 {
        tap(window, Key::Tab.into());
    }
    tap(window, Key::Return.into());
    assert_eq!(
        submitted.borrow().as_ref(),
        Some(&("op".to_owned(), "0:15".to_owned(), "1:20".to_owned()))
    );

    // Shift+Tab back from Submit to End Now works, and Escape dismisses Skip panel.
    tap_shift_tab(window);
    tap(window, Key::Escape.into());
    assert_eq!(player_ui.get_menu().as_str(), "");
}

fn audio_tracks_model(selected: &str) -> ModelRc<PlayerTrack> {
    let rows = [("1", "English"), ("2", "Español"), ("3", "Deutsch")];
    ModelRc::new(VecModel::from(
        rows.into_iter()
            .map(|(id, lang)| PlayerTrack {
                id: id.into(),
                title: format!("{lang} Audio").into(),
                language: lang.into(),
                selected: id == selected,
                origin: Default::default(),
                external: false,
            })
            .collect::<Vec<_>>(),
    ))
}

#[test]
fn audio_tracks_navigation_starts_from_selected_track() {
    i_slint_backend_testing::init_integration_test_with_mock_time();
    let booted = stremio_lightning::boot(temp_dir("audio")).expect("app boots");
    let window = &booted.window;
    setup_window(window);
    let player_ui = window.global::<PlayerUi>();
    let picked = Rc::new(RefCell::new(None::<String>));
    let pk = Rc::clone(&picked);
    player_ui.on_select_audio(move |id| *pk.borrow_mut() = Some(id.to_string()));
    let reopen = |selected: &str| {
        player_ui.set_audio_tracks(audio_tracks_model(selected));
        player_ui.set_menu(String::new().into());
        ui_driver::pump(Duration::from_millis(40));
        player_ui.set_menu("audio".into());
        ui_driver::pump(Duration::from_millis(40));
    };

    reopen("1");
    click_label(window, "Español");
    assert_eq!(picked.borrow().as_deref(), Some("2"));

    reopen("2");
    tap(window, Key::DownArrow.into());
    tap(window, Key::Return.into());
    assert_eq!(picked.borrow().as_deref(), Some("3"));

    player_ui.set_audio_tracks(audio_tracks_model("3"));
    tap(window, Key::Escape.into());
    assert_eq!(player_ui.get_menu().as_str(), "");
    player_ui.set_menu("audio".into());
    ui_driver::pump(Duration::from_millis(40));
    tap(window, Key::UpArrow.into());
    tap(window, Key::UpArrow.into());
    tap(window, " ".into());
    assert_eq!(picked.borrow().as_deref(), Some("1"));

    *picked.borrow_mut() = None;
    reopen("");
    tap(window, Key::DownArrow.into());
    tap(window, Key::Return.into());
    assert_eq!(picked.borrow().as_deref(), Some("1"));
}
