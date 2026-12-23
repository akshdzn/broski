use gtk4::ApplicationWindow;
use gtk4::prelude::*;

const BLUR_CSS_CLASS: &str = "blur-enabled";

/// Manages window transparency and compositor-side background blur.
///
/// GTK 4.24+ natively implements the Wayland `ext-background-effect-v1`
/// protocol (the same protocol used by Vicinae) driven directly by CSS
/// `backdrop-filter: blur(...)`. Toggling the `.blur-enabled` class lets
/// GTK automatically compute rounded blur regions and sync them with the
/// compositor without creating a conflicting second background-effect object.
#[derive(Clone)]
pub struct BlurController {
    window: ApplicationWindow,
}

impl BlurController {
    pub fn new(window: &ApplicationWindow, initial_enabled: bool) -> Self {
        let controller = Self {
            window: window.clone(),
        };
        controller.set_enabled(initial_enabled);
        controller
    }

    pub fn set_enabled(&self, enabled: bool) {
        if enabled {
            self.window.add_css_class(BLUR_CSS_CLASS);
        } else {
            self.window.remove_css_class(BLUR_CSS_CLASS);
        }
        self.window.queue_draw();
    }
}
