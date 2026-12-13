//! Mouse-wheel scrolling bounds and section scroll-offset dispatch for `winit_host`.

use std::cell::RefCell;
use std::rc::Rc;

use i_slint_backend_winit::EventResult;
use i_slint_core::window::WindowInner;
use slint::{ComponentHandle, LogicalPosition, Weak};
use winit::event::MouseScrollDelta;

use crate::{MainWindow, Section};

/// Logical pixels scrolled per mouse-wheel detent (matches a 3-line browser scroll).
const LINE_STEP: f32 = 120.0;

#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) width: f32,
    pub(super) viewport: f32,
    pub(super) content: f32,
}

impl Bounds {
    pub(crate) fn max_scroll(self) -> f32 {
        (self.content - self.viewport).max(0.0)
    }
}

pub(crate) type ScrollBounds = Rc<RefCell<[Option<Bounds>; 6]>>;

#[derive(Clone, Copy)]
pub(super) enum Target {
    Board,
    Discover,
    Library,
    Addons,
    Settings,
    Search,
}

impl Target {
    pub(super) fn from_id(id: &str) -> Option<Self> {
        match id {
            "board" => Some(Self::Board),
            "discover" => Some(Self::Discover),
            "library" => Some(Self::Library),
            "addons" => Some(Self::Addons),
            "settings" => Some(Self::Settings),
            "search" => Some(Self::Search),
            _ => None,
        }
    }

    pub(super) fn index(self) -> usize {
        self as usize
    }

    fn current_offset(self, window: &MainWindow) -> f32 {
        match self {
            Self::Board => window.get_board_scroll(),
            Self::Discover => window.get_discover_scroll(),
            Self::Library => window.get_library_scroll(),
            Self::Addons => window.get_addons_scroll(),
            Self::Settings => window.get_settings_scroll(),
            Self::Search => window.get_search_scroll(),
        }
    }

    fn set_offset(self, window: &MainWindow, value: f32) {
        match self {
            Self::Board => window.set_board_scroll(value),
            Self::Discover => window.set_discover_scroll(value),
            Self::Library => window.set_library_scroll(value),
            Self::Addons => window.set_addons_scroll(value),
            Self::Settings => window.set_settings_scroll(value),
            Self::Search => window.set_search_scroll(value),
        }
    }
}

pub(super) fn handle_wheel(
    weak: &Weak<MainWindow>,
    slint_window: &slint::Window,
    bounds: &RefCell<[Option<Bounds>; 6]>,
    at: LogicalPosition,
    delta: MouseScrollDelta,
) -> EventResult {
    let Some(window) = weak.upgrade() else {
        return EventResult::Propagate;
    };
    if !WindowInner::from_pub(slint_window)
        .active_popups()
        .is_empty()
        || window.get_details_open()
        || window.get_playing()
        || super::shortcuts::any_modal_open(&window)
    {
        return EventResult::Propagate;
    }
    let target = match window.get_section() {
        Section::Board => Target::Board,
        Section::Discover => Target::Discover,
        Section::Library if window.global::<crate::SettingsUi>().get_data().logged_in => {
            Target::Library
        }
        Section::Addons => Target::Addons,
        Section::Settings => Target::Settings,
        Section::Search => Target::Search,
        _ => return EventResult::Propagate,
    };
    let down = match delta {
        MouseScrollDelta::LineDelta(_, lines) => -lines * LINE_STEP,
        MouseScrollDelta::PixelDelta(position) => {
            -(position.y / f64::from(slint_window.scale_factor())) as f32
        }
    };
    if down == 0.0 {
        return EventResult::Propagate;
    }
    if matches!(target, Target::Settings) && super::view::wheel_content_list(&window, at, down) {
        return EventResult::PreventDefault;
    }
    let Some(area) = bounds.borrow()[target.index()] else {
        return EventResult::Propagate;
    };
    if at.x < area.x || at.x > area.x + area.width || at.y < area.y || at.y > area.y + area.viewport
    {
        return EventResult::Propagate;
    }
    let furthest = area.max_scroll();
    target.set_offset(
        &window,
        (target.current_offset(&window) - down).clamp(-furthest, 0.0),
    );
    EventResult::PreventDefault
}
