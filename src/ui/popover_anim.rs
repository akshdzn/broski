use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{Popover, Settings, glib};

const OPEN_DURATION_MS: f64 = 160.0;
const CLOSE_DURATION_MS: f64 = 110.0;

fn animations_enabled() -> bool {
    Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

/// Drives smooth frame-clock opacity + CSS scale pop-in/pop-out animations
/// for a `gtk4::Popover`.
#[derive(Clone)]
pub struct PopoverAnimator {
    popover: Popover,
    anim_gen: Rc<Cell<u64>>,
}

impl PopoverAnimator {
    pub fn new(popover: &Popover) -> Self {
        let anim_gen = Rc::new(Cell::new(0u64));
        if let Some(child) = popover.child() {
            child.add_css_class("popover-anim-content");
        }
        let pop = popover.clone();
        let gen_closed = anim_gen.clone();
        popover.connect_closed(move |_| {
            gen_closed.set(gen_closed.get().wrapping_add(1));
            pop.set_opacity(1.0);
            if let Some(child) = pop.child() {
                child.remove_css_class("popover-anim-open");
                child.remove_css_class("popover-anim-closing");
            }
        });
        Self {
            popover: popover.clone(),
            anim_gen,
        }
    }

    pub fn popup(&self) {
        self.popup_with_duration(OPEN_DURATION_MS);
    }

    pub fn popup_with_duration(&self, duration_ms: f64) {
        let id = self.anim_gen.get().wrapping_add(1);
        self.anim_gen.set(id);

        if !animations_enabled() {
            self.popover.set_opacity(1.0);
            if let Some(child) = self.popover.child() {
                child.remove_css_class("popover-anim-closing");
                child.add_css_class("popover-anim-open");
            }
            self.popover.popup();
            return;
        }

        if let Some(child) = self.popover.child() {
            child.add_css_class("popover-anim-content");
            child.remove_css_class("popover-anim-closing");
            child.remove_css_class("popover-anim-open");
        }
        self.popover.set_opacity(0.0);
        self.popover.popup();

        // Trigger the CSS transform transition on the next frame so GTK animates from the initial state.
        let pop_open = self.popover.clone();
        let gen_open = self.anim_gen.clone();
        glib::idle_add_local_once(move || {
            if gen_open.get() != id || !pop_open.is_visible() {
                return;
            }
            if let Some(child) = pop_open.child() {
                child.add_css_class("popover-anim-open");
            }
        });

        let start = Instant::now();
        let anim_gen = self.anim_gen.clone();
        self.popover.add_tick_callback(move |widget, _| {
            if anim_gen.get() != id || !widget.is_visible() {
                return glib::ControlFlow::Break;
            }
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            let t = (elapsed / duration_ms).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            widget.set_opacity(eased);
            if t >= 1.0 {
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    pub fn popdown(&self) {
        self.popdown_then(|| {});
    }

    pub fn popdown_then(&self, on_done: impl FnOnce() + 'static) {
        let id = self.anim_gen.get().wrapping_add(1);
        self.anim_gen.set(id);

        if !animations_enabled() || !self.popover.is_visible() {
            self.popover.popdown();
            self.popover.set_opacity(1.0);
            if let Some(child) = self.popover.child() {
                child.remove_css_class("popover-anim-open");
                child.remove_css_class("popover-anim-closing");
            }
            on_done();
            return;
        }

        if let Some(child) = self.popover.child() {
            child.remove_css_class("popover-anim-open");
            child.add_css_class("popover-anim-closing");
        }

        let start_opacity = self.popover.opacity().clamp(0.0, 1.0);
        let start = Instant::now();
        let anim_gen = self.anim_gen.clone();
        let on_done = Rc::new(std::cell::RefCell::new(Some(on_done)));

        // Defer completion slightly so the fade/scale completes before unmapping the surface.
        let popover = self.popover.clone();
        self.popover.add_tick_callback(move |widget, _| {
            if anim_gen.get() != id || !widget.is_visible() {
                return glib::ControlFlow::Break;
            }
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            let t = (elapsed / CLOSE_DURATION_MS).clamp(0.0, 1.0);
            let eased = 1.0 - t.powi(2);
            widget.set_opacity(start_opacity * eased);
            if t >= 1.0 {
                let pop = popover.clone();
                let on_done = on_done.clone();
                let gen_done = anim_gen.clone();
                glib::timeout_add_local_once(Duration::from_millis(0), move || {
                    if gen_done.get() != id {
                        return;
                    }
                    pop.popdown();
                    pop.set_opacity(1.0);
                    if let Some(child) = pop.child() {
                        child.remove_css_class("popover-anim-open");
                        child.remove_css_class("popover-anim-closing");
                    }
                    if let Some(cb) = on_done.borrow_mut().take() {
                        cb();
                    }
                });
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }
}
