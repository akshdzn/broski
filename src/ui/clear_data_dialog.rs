use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Label, Orientation, PositionType, Scale, Switch, Window,
};

use crate::browser::favicon;
use crate::browser::site_data::{self, ClearRange};
use crate::db::Database;

/// Opens the modal "Clear Browsing Data" dialog with a step slider for date range
/// (`Last 15 minutes` through `Everything`) and a toggle for cookies & site data.
pub fn show_clear_data_dialog(
    parent: Option<&Window>,
    db: Database,
    on_cleared: Rc<dyn Fn()>,
) {
    let dialog = Window::builder()
        .title("Clear Browsing Data")
        .modal(true)
        .resizable(false)
        .default_width(380)
        .build();
    dialog.add_css_class("clear-data-dialog");
    if let Some(win) = parent {
        dialog.set_transient_for(Some(win));
    }

    let content = GtkBox::new(Orientation::Vertical, 16);
    content.set_margin_top(20);
    content.set_margin_bottom(20);
    content.set_margin_start(20);
    content.set_margin_end(20);

    // Date range header + live label
    let range_header = GtkBox::new(Orientation::Horizontal, 8);
    let range_title = Label::new(Some("Time range"));
    range_title.set_halign(Align::Start);
    range_title.set_hexpand(true);
    range_title.add_css_class("side-panel-section-title");

    let initial_range = ClearRange::LastHour;
    let range_label = Label::new(Some(initial_range.label()));
    range_label.set_halign(Align::End);
    range_label.add_css_class("clear-data-range-label");

    range_header.append(&range_title);
    range_header.append(&range_label);

    // Discrete step slider (0 = Last 15 min .. 5 = Everything)
    let scale = Scale::with_range(Orientation::Horizontal, 0.0, ClearRange::MAX_STEP, 1.0);
    scale.set_draw_value(false);
    scale.set_round_digits(0);
    scale.set_value(1.0);
    scale.set_hexpand(true);
    crate::ui::disable_scale_scroll(&scale);
    for step in 0..=(ClearRange::MAX_STEP as i32) {
        scale.add_mark(f64::from(step), PositionType::Bottom, None);
    }

    let slider_hints = GtkBox::new(Orientation::Horizontal, 8);
    let min_lbl = Label::new(Some("15 min"));
    min_lbl.set_halign(Align::Start);
    min_lbl.set_hexpand(true);
    min_lbl.add_css_class("clear-data-subtitle");
    let max_lbl = Label::new(Some("Everything"));
    max_lbl.set_halign(Align::End);
    max_lbl.add_css_class("clear-data-subtitle");
    slider_hints.append(&min_lbl);
    slider_hints.append(&max_lbl);

    let slider_box = GtkBox::new(Orientation::Vertical, 4);
    slider_box.append(&range_header);
    slider_box.append(&scale);
    slider_box.append(&slider_hints);
    content.append(&slider_box);

    // Toggle for clearing cookies and site data
    let site_row = GtkBox::new(Orientation::Horizontal, 12);
    site_row.add_css_class("clear-data-option-row");
    let site_text = GtkBox::new(Orientation::Vertical, 2);
    site_text.set_hexpand(true);
    let site_title = Label::new(Some("Cookies & site data"));
    site_title.set_halign(Align::Start);
    let site_sub = Label::new(Some("Signs you out of most sites and clears cached storage"));
    site_sub.set_halign(Align::Start);
    site_sub.set_wrap(true);
    site_sub.add_css_class("clear-data-subtitle");
    site_text.append(&site_title);
    site_text.append(&site_sub);

    let cookies_switch = Switch::new();
    cookies_switch.set_valign(Align::Center);
    cookies_switch.set_active(false);

    site_row.append(&site_text);
    site_row.append(&cookies_switch);
    content.append(&site_row);

    // Footer buttons
    let actions = GtkBox::new(Orientation::Horizontal, 8);
    actions.set_halign(Align::End);
    actions.set_margin_top(4);

    let cancel_btn = Button::with_label("Cancel");
    let clear_btn = Button::with_label("Clear Data");
    clear_btn.add_css_class("destructive-action");

    actions.append(&cancel_btn);
    actions.append(&clear_btn);
    content.append(&actions);

    dialog.set_child(Some(&content));

    {
        let range_label = range_label.clone();
        scale.connect_value_changed(move |s| {
            let step = s.value().round().max(0.0) as u32;
            range_label.set_text(ClearRange::from_step(step).label());
        });
    }

    {
        let dialog = dialog.clone();
        cancel_btn.connect_clicked(move |_| {
            dialog.close();
        });
    }

    {
        let dialog = dialog.clone();
        let scale = scale.clone();
        let cookies_switch = cookies_switch.clone();
        clear_btn.connect_clicked(move |_| {
            let step = scale.value().round().max(0.0) as u32;
            let range = ClearRange::from_step(step);
            match range.seconds() {
                None => {
                    if let Err(err) = db.clear_history() {
                        eprintln!("Failed to clear history: {err}");
                    }
                    favicon::clear_favicon_cache();
                    if let Some(favicon_db) = webkit6::NetworkSession::default()
                        .and_then(|s| s.website_data_manager())
                        .and_then(|dm| dm.favicon_database())
                    {
                        favicon_db.clear();
                    }
                }
                Some(secs) => {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    if let Err(err) = db.clear_history_since(now.saturating_sub(secs)) {
                        eprintln!("Failed to clear history for range: {err}");
                    }
                }
            }

            if cookies_switch.is_active() {
                site_data::clear_site_data(range);
            }

            on_cleared();
            dialog.close();
        });
    }

    dialog.present();
}
