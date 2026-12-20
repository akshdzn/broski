use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Entry, EventControllerKey, Label, Orientation, PropagationPhase,
    Revealer, RevealerTransitionType, Separator, gdk, glib,
};

/// Floating find-in-page overlay bar anchored to the top of the web view.
#[derive(Clone)]
pub struct FindBar {
    pub revealer: Revealer,
    entry: Entry,
    count_label: Label,
    prev_btn: Button,
    next_btn: Button,
}

impl FindBar {
    pub fn new(
        on_query_changed: Rc<dyn Fn(&str)>,
        on_next: Rc<dyn Fn()>,
        on_prev: Rc<dyn Fn()>,
        on_close: Rc<dyn Fn()>,
    ) -> Self {
        let card = GtkBox::new(Orientation::Horizontal, 4);
        card.set_valign(Align::Center);
        card.add_css_class("find-bar");

        let entry = Entry::new();
        entry.set_has_frame(false);
        entry.set_width_chars(24);
        entry.set_placeholder_text(Some("Find in page..."));
        entry.set_icon_from_icon_name(gtk4::EntryIconPosition::Primary, Some("edit-find-symbolic"));
        entry.add_css_class("find-bar-entry");

        let count_label = Label::new(None);
        count_label.set_valign(Align::Center);
        count_label.set_margin_start(4);
        count_label.set_margin_end(4);
        count_label.set_visible(false);
        count_label.add_css_class("find-bar-count");

        let sep = Separator::new(Orientation::Vertical);
        sep.set_margin_top(5);
        sep.set_margin_bottom(5);
        sep.add_css_class("find-bar-sep");

        let prev_btn = Button::from_icon_name("go-up-symbolic");
        prev_btn.set_has_frame(false);
        prev_btn.set_focus_on_click(false);
        prev_btn.set_sensitive(false);
        prev_btn.set_tooltip_text(Some("Previous match (Shift+Enter)"));
        prev_btn.add_css_class("find-bar-btn");

        let next_btn = Button::from_icon_name("go-down-symbolic");
        next_btn.set_has_frame(false);
        next_btn.set_focus_on_click(false);
        next_btn.set_sensitive(false);
        next_btn.set_tooltip_text(Some("Next match (Enter)"));
        next_btn.add_css_class("find-bar-btn");

        let close_btn = Button::from_icon_name("window-close-symbolic");
        close_btn.set_has_frame(false);
        close_btn.set_focus_on_click(false);
        close_btn.set_tooltip_text(Some("Close (Esc)"));
        close_btn.add_css_class("find-bar-btn");

        card.append(&entry);
        card.append(&count_label);
        card.append(&sep);
        card.append(&prev_btn);
        card.append(&next_btn);
        card.append(&close_btn);

        let revealer = Revealer::new();
        revealer.set_transition_type(RevealerTransitionType::SlideDown);
        revealer.set_transition_duration(160);
        revealer.set_halign(Align::End);
        revealer.set_valign(Align::Start);
        revealer.set_margin_top(16);
        revealer.set_margin_end(20);
        revealer.set_reveal_child(false);
        revealer.set_visible(false);
        revealer.set_child(Some(&card));

        revealer.connect_child_revealed_notify(|r| {
            if !r.reveals_child() && !r.is_child_revealed() {
                r.set_visible(false);
            }
        });

        {
            let on_query_changed = on_query_changed.clone();
            entry.connect_changed(move |e| {
                on_query_changed(e.text().as_str());
            });
        }

        {
            let on_next = on_next.clone();
            let on_prev = on_prev.clone();
            let on_close = on_close.clone();
            let key_ctrl = EventControllerKey::new();
            key_ctrl.set_propagation_phase(PropagationPhase::Capture);
            key_ctrl.connect_key_pressed(move |_, key, _, state| match key {
                gdk::Key::Escape => {
                    on_close();
                    glib::Propagation::Stop
                }
                gdk::Key::Return | gdk::Key::KP_Enter => {
                    if state.contains(gdk::ModifierType::SHIFT_MASK) {
                        on_prev();
                    } else {
                        on_next();
                    }
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            });
            entry.add_controller(key_ctrl);
        }

        {
            let on_prev = on_prev.clone();
            prev_btn.connect_clicked(move |_| on_prev());
        }
        {
            let on_next = on_next.clone();
            next_btn.connect_clicked(move |_| on_next());
        }
        {
            let on_close = on_close.clone();
            close_btn.connect_clicked(move |_| on_close());
        }

        Self {
            revealer,
            entry,
            count_label,
            prev_btn,
            next_btn,
        }
    }

    pub fn open(&self) {
        self.revealer.set_visible(true);
        self.revealer.set_reveal_child(true);
        self.focus_entry();
    }

    pub fn close(&self) {
        self.revealer.set_reveal_child(false);
    }

    pub fn is_open(&self) -> bool {
        self.revealer.reveals_child()
    }

    pub fn query(&self) -> String {
        self.entry.text().to_string()
    }

    pub fn focus_entry(&self) {
        let entry_weak = self.entry.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(entry) = entry_weak.upgrade() {
                entry.grab_focus();
                entry.select_region(0, -1);
            }
        });
    }

    pub fn set_match_state(&self, current: u32, total: u32, has_query: bool, capped: bool) {
        if !has_query {
            self.count_label.set_text("");
            self.count_label.set_visible(false);
            self.count_label.remove_css_class("no-matches");
            self.prev_btn.set_sensitive(false);
            self.next_btn.set_sensitive(false);
            return;
        }

        let label_text = if total == 0 {
            self.count_label.add_css_class("no-matches");
            "0/0".to_string()
        } else {
            self.count_label.remove_css_class("no-matches");
            if capped {
                format!("{current}/{total}+")
            } else {
                format!("{current}/{total}")
            }
        };

        self.count_label.set_text(&label_text);
        self.count_label.set_visible(true);
        let has_matches = total > 0;
        self.prev_btn.set_sensitive(has_matches);
        self.next_btn.set_sensitive(has_matches);
    }
}
