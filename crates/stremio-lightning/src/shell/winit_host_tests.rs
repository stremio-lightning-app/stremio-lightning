use super::*;

#[test]
fn the_logo_decodes_and_is_drawn() {
    let (pixels, width, height) = decode().expect("the embedded logo is a valid PNG");
    assert_eq!((width, height), (128, 128));
    let drawn = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[3] > 0)
        .count();
    assert!(
        drawn > (128 * 128 / 3),
        "only {drawn} of 16384 pixels are drawn: assets/icons/128x128.png is not the logo"
    );
}

#[test]
fn winit_accepts_the_logo() {
    let icon = icon();
    assert!(icon.is_ok(), "winit rejected the logo: {:?}", icon.err());
}

#[test]
fn minimize_triggered_detects_x11_macos_and_windows_paths() {
    use winit::dpi::PhysicalSize;

    // Windows: 0x0 resize on minimize.
    assert!(minimize_triggered(
        &WindowEvent::Resized(PhysicalSize::new(0, 0)),
        false
    ));
    assert!(!minimize_triggered(
        &WindowEvent::Resized(PhysicalSize::new(1280, 720)),
        false
    ));
    assert!(minimize_triggered(
        &WindowEvent::Resized(PhysicalSize::new(1280, 720)),
        true
    ));

    // Linux X11 (Openbox etc.): Focused(false) while _NET_WM_STATE_HIDDEN is set.
    assert!(minimize_triggered(&WindowEvent::Focused(false), true));
    assert!(!minimize_triggered(&WindowEvent::Focused(false), false));
    assert!(!minimize_triggered(&WindowEvent::Focused(true), true));

    // macOS / X11 VisibilityNotify: Occluded(true) while minimized, but not when merely covered.
    assert!(minimize_triggered(&WindowEvent::Occluded(true), true));
    assert!(!minimize_triggered(&WindowEvent::Occluded(true), false));
    assert!(!minimize_triggered(&WindowEvent::Occluded(false), true));
}
