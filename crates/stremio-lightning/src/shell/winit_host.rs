//! Unified winit host adapter for `MainWindow`: window icon, focus sync, minimize hook,
//! global keyboard shortcuts, and instant mouse-wheel scrolling via one `on_winit_window_event`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use i_slint_backend_winit::{EventResult, WinitWindowAccessor};
use i_slint_core::window::WindowInner;
use slint::{ComponentHandle, LogicalPosition, Weak};
use winit::event::{ElementState, WindowEvent};
use winit::keyboard::ModifiersState;
use winit::window::{Icon, Window};

use crate::app::App;
use crate::shell::pip::PipController;
use crate::MainWindow;

pub(crate) use super::winit_wheel::ScrollBounds;
use super::winit_wheel::{handle_wheel, Bounds, Target};

/// Embedded 128x128 RGBA application icon shared with Linux packaging and top bar.
const LOGO: &[u8] = include_bytes!("../../../../assets/icons/128x128.png");

/// Installs the winit window-event hook and returns shared scroll bounds for wheel/gamepad clamp.
pub(crate) fn install(
    window: &MainWindow,
    app: Arc<App>,
    pip: PipController,
    focused_flag: Arc<AtomicBool>,
    shell_id: u64,
    on_focus_change: impl Fn(bool, bool) + 'static,
    on_minimize: impl Fn() + 'static,
) -> ScrollBounds {
    let bounds: ScrollBounds = Rc::new(RefCell::new([None; 6]));
    let shared_bounds = bounds.clone();
    {
        let bounds = bounds.clone();
        window.on_scroll_bounds(move |id, x, y, width, viewport, content| {
            if let Some(target) = Target::from_id(id.as_str()) {
                bounds.borrow_mut()[target.index()] = Some(Bounds {
                    x,
                    y,
                    width,
                    viewport,
                    content,
                });
            }
        });
    }

    let weak: Weak<MainWindow> = window.as_weak();
    let x11_weak = weak.clone();
    let cursor = Rc::new(Cell::new(LogicalPosition::new(0.0, 0.0)));
    let icon_installed = Rc::new(Cell::new(false));
    let frame_state = super::windows_frame::FrameState::default();
    let was_focused = Rc::new(Cell::new(true));
    let modifiers = Rc::new(Cell::new(ModifiersState::empty()));

    window
        .window()
        .on_winit_window_event(move |slint_window, event| {
            if !icon_installed.get()
                && slint_window
                    .with_winit_window(|winit_window: &Window| {
                        super::x11_minimize::install(winit_window, &x11_weak, shell_id);
                        match icon() {
                            Ok(icon) => winit_window.set_window_icon(Some(icon)),
                            Err(error) => eprintln!("[window] {error}"),
                        }
                    })
                    .is_some()
            {
                icon_installed.set(true);
            }
            frame_state.handle_event(slint_window, event);

            match event {
                WindowEvent::Focused(focused) => {
                    focused_flag.store(*focused, Ordering::Relaxed);
                    if !*focused {
                        modifiers.set(ModifiersState::empty());
                        pip.end_drag();
                        if minimize_triggered(event, is_window_minimized(slint_window)) {
                            on_minimize();
                        }
                    }
                    on_focus_change(*focused, was_focused.get());
                    was_focused.set(*focused);
                    EventResult::Propagate
                }
                WindowEvent::Occluded(true) => {
                    if minimize_triggered(event, is_window_minimized(slint_window)) {
                        on_minimize();
                    }
                    EventResult::Propagate
                }
                WindowEvent::ModifiersChanged(next) => {
                    modifiers.set(next.state());
                    EventResult::Propagate
                }
                WindowEvent::KeyboardInput { event, .. } => {
                    let Some(w) = weak.upgrade() else {
                        return EventResult::Propagate;
                    };
                    let inner = WindowInner::from_pub(slint_window);
                    if !inner.active_popups().is_empty() {
                        return EventResult::Propagate;
                    }
                    if let Some(action) = super::shortcuts::classify(
                        &event.logical_key,
                        event.state == ElementState::Pressed,
                        event.repeat,
                        modifiers.get(),
                        inner.text_input_focused(),
                        w.get_playing(),
                    ) {
                        if super::shortcuts::execute(&w, &app, action) {
                            return EventResult::PreventDefault;
                        }
                    }
                    EventResult::Propagate
                }
                WindowEvent::Resized(size) => {
                    if minimize_triggered(event, is_window_minimized(slint_window)) {
                        on_minimize();
                    } else {
                        pip.on_window_resized(*size, f64::from(slint_window.scale_factor()));
                    }
                    EventResult::Propagate
                }
                WindowEvent::Moved(position) => {
                    pip.on_window_moved(*position);
                    EventResult::Propagate
                }
                WindowEvent::MouseInput {
                    state: ElementState::Released,
                    ..
                } => {
                    pip.end_drag();
                    EventResult::Propagate
                }
                WindowEvent::CursorMoved { position, .. } => {
                    pip.update_drag(slint_window);
                    let scale = f64::from(slint_window.scale_factor());
                    cursor.set(LogicalPosition::new(
                        (position.x / scale) as f32,
                        (position.y / scale) as f32,
                    ));
                    EventResult::Propagate
                }
                WindowEvent::MouseWheel { delta, .. } => {
                    handle_wheel(&weak, slint_window, &bounds, cursor.get(), *delta)
                }
                _ => EventResult::Propagate,
            }
        });
    shared_bounds
}

fn is_window_minimized(slint_window: &slint::Window) -> bool {
    slint_window
        .with_winit_window(|w: &Window| w.is_minimized().unwrap_or(false))
        .unwrap_or(false)
}

pub(super) fn minimize_triggered(event: &WindowEvent, is_minimized: bool) -> bool {
    match event {
        WindowEvent::Resized(size) => size.width == 0 || size.height == 0 || is_minimized,
        WindowEvent::Focused(false) | WindowEvent::Occluded(true) => is_minimized,
        _ => false,
    }
}

fn icon() -> Result<Icon, String> {
    decode().and_then(|(pixels, width, height)| {
        Icon::from_rgba(pixels, width, height)
            .map_err(|error| format!("the window icon is not a valid rgba bitmap: {error}"))
    })
}

fn decode() -> Result<(Vec<u8>, u32, u32), String> {
    let image = image::load_from_memory(LOGO)
        .map_err(|error| format!("the window icon could not be decoded: {error}"))?
        .to_rgba8();
    Ok((image.as_raw().clone(), image.width(), image.height()))
}

#[cfg(test)]
#[path = "winit_host_tests.rs"]
mod tests;
