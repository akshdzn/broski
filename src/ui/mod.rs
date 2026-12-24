pub mod autocomplete;
pub mod blur;
pub mod clear_data_dialog;
pub mod downloads_popover;
pub mod find_bar;
pub mod icons;
pub mod library_sidebar;
pub mod more_options_popover;
pub mod permission_prompt;
pub mod popover_anim;
pub mod popup;
pub mod screenshot_overlay;
pub mod tab_sidebar;
pub mod theme;
pub mod window;

use gtk4::prelude::*;
use gtk4::{EventControllerScroll, EventControllerScrollFlags, PropagationPhase, Scale, ScrolledWindow, gdk, glib};

/// Prevents scroll wheel / touchpad scroll events over a [`Scale`] slider from changing its value.
/// If the slider lives inside a [`ScrolledWindow`], forwards the scroll delta so scrolling still works.
pub(crate) fn disable_scale_scroll(scale: &Scale) {
    let scroll = EventControllerScroll::new(EventControllerScrollFlags::BOTH_AXES);
    scroll.set_propagation_phase(PropagationPhase::Capture);
    scroll.connect_scroll(move |ctrl, dx, dy| {
        if let Some(widget) = ctrl.widget()
            && let Some(sw) = widget
                .ancestor(ScrolledWindow::static_type())
                .and_then(|w| w.downcast::<ScrolledWindow>().ok())
        {
            let step_mul = if ctrl.unit() == gdk::ScrollUnit::Surface {
                1.0
            } else {
                48.0
            };
            if dy != 0.0 {
                let vadj = sw.vadjustment();
                let upper = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                vadj.set_value((vadj.value() + dy * step_mul).clamp(vadj.lower(), upper));
            }
            if dx != 0.0 {
                let hadj = sw.hadjustment();
                let upper = (hadj.upper() - hadj.page_size()).max(hadj.lower());
                hadj.set_value((hadj.value() + dx * step_mul).clamp(hadj.lower(), upper));
            }
        }
        glib::Propagation::Stop
    });
    scale.add_controller(scroll);
}
