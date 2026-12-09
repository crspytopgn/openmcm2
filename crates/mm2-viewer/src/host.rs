//! What the game asks of the window it draws in. A desktop or a browser
//! has a winit window ([`WinitHost`]); a front end without one (a games
//! console, say) answers with its own [`Host`], and what makes no sense
//! there (a title bar, a mouse pointer, full screen) does nothing.

use std::sync::Arc;

use winit::window::{CursorGrabMode, Fullscreen, Window};

/// The window the game draws in.
pub trait Host {
    /// The picture's size in pixels (the window's inside).
    fn size(&self) -> (u32, u32);
    /// The screen's refresh rate, in thousandths of a hertz, when known.
    fn refresh_millihertz(&self) -> Option<u32> {
        None
    }
    /// The title bar's text.
    fn set_title(&self, _title: &str) {}
    /// Shows or hides the system's mouse pointer.
    fn set_cursor_visible(&self, _visible: bool) {}
    /// Puts the system's mouse pointer here, in pixels.
    fn set_cursor_position(&self, _x: f64, _y: f64) {}
    /// Holds the mouse pointer in place while the mouse looks around.
    fn set_cursor_grab(&self, _grab: bool) {}
    /// Between full screen and a window (Alt+Enter).
    fn toggle_fullscreen(&self) {}
    /// Each frame, before anything is drawn: the Graphics page's window
    /// changes.
    fn tick(&self) {}
    /// Just before the frame is shown.
    fn pre_present(&self) {}
    /// Asks for the next frame.
    fn request_redraw(&self) {}
}

/// A winit window: the desktop's and the browser's.
pub struct WinitHost(pub Arc<Window>);

impl Host for WinitHost {
    fn size(&self) -> (u32, u32) {
        let size = self.0.inner_size();
        (size.width, size.height)
    }

    fn refresh_millihertz(&self) -> Option<u32> {
        self.0.current_monitor().and_then(|m| m.refresh_rate_millihertz())
    }

    fn set_title(&self, title: &str) {
        self.0.set_title(title);
    }

    fn set_cursor_visible(&self, visible: bool) {
        self.0.set_cursor_visible(visible);
    }

    fn set_cursor_position(&self, x: f64, y: f64) {
        let _ = self.0.set_cursor_position(winit::dpi::PhysicalPosition::new(x, y));
    }

    fn set_cursor_grab(&self, grab: bool) {
        let mode = if grab { CursorGrabMode::Locked } else { CursorGrabMode::None };
        // Some platforms only support Confined; looking still works without a grab.
        let _ = self.0.set_cursor_grab(mode).or_else(|_| self.0.set_cursor_grab(CursorGrabMode::Confined));
    }

    fn toggle_fullscreen(&self) {
        let full = self.0.fullscreen().is_none();
        self.0.set_fullscreen(full.then_some(Fullscreen::Borderless(None)));
    }

    fn tick(&self) {
        crate::display::tick(&self.0);
    }

    fn pre_present(&self) {
        self.0.pre_present_notify();
    }

    fn request_redraw(&self) {
        self.0.request_redraw();
    }
}
