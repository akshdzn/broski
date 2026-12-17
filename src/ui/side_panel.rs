use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Entry, Grid, Label, ListBox, ListBoxRow, Orientation,
    PolicyType, ScrolledWindow, SearchEntry, SelectionMode, Separator, Stack, StackSwitcher,
    Switch, glib, pango,
};
use webkit6::Settings as WebKitSettings;

use crate::db::Database;
use crate::db::models::AppSettings;

#[derive(Clone)]
pub struct SidePanel {
    pub container: GtkBox,
    stack: Stack,
    refresh_history: Rc<dyn Fn()>,
}

impl SidePanel {
    pub fn new(
        db: Database,
        current_settings: Rc<RefCell<AppSettings>>,
        webkit_settings: WebKitSettings,
        on_open_url: Rc<dyn Fn(&str)>,
    ) -> Self {
        let container = GtkBox::new(Orientation::Vertical, 0);
        container.set_size_request(320, -1);
        container.add_css_class("side-panel");
        container.set_visible(false);

        let stack = Stack::new();
        stack.set_vexpand(true);

        // Top bar: [ History | Settings ] switcher + Close button
        let header = GtkBox::new(Orientation::Horizontal, 6);
        header.set_margin_top(6);
        header.set_margin_bottom(6);
        header.set_margin_start(8);
        header.set_margin_end(8);

        let switcher = StackSwitcher::new();
        switcher.set_stack(Some(&stack));
        switcher.set_hexpand(true);

        let close_btn = Button::from_icon_name("window-close-symbolic");
        close_btn.set_has_frame(false);
        close_btn.set_tooltip_text(Some("Close Sidebar"));

        header.append(&switcher);
        header.append(&close_btn);

        container.append(&header);
        container.append(&Separator::new(Orientation::Horizontal));
        container.append(&stack);

        {
            let container_weak = container.downgrade();
            close_btn.connect_clicked(move |_| {
                if let Some(c) = container_weak.upgrade() {
                    c.set_visible(false);
                }
            });
        }

        // --- History Page ---
        let (history_page, refresh_history) = Self::build_history_page(db.clone(), on_open_url);
        stack.add_titled(&history_page, Some("history"), "History");

        // --- Settings Page ---
        let settings_page =
            Self::build_settings_page(db, current_settings, webkit_settings);
        stack.add_titled(&settings_page, Some("settings"), "Settings");

        {
            let refresh_history = refresh_history.clone();
            stack.connect_visible_child_name_notify(move |s| {
                if s.visible_child_name().as_deref() == Some("history") {
                    refresh_history();
                }
            });
        }

        Self {
            container,
            stack,
            refresh_history,
        }
    }

    pub fn toggle_page(&self, page_name: &str) {
        let is_visible = self.container.is_visible();
        let current = self.stack.visible_child_name();
        if is_visible && current.as_deref() == Some(page_name) {
            self.container.set_visible(false);
        } else {
            self.stack.set_visible_child_name(page_name);
            if page_name == "history" {
                (self.refresh_history)();
            }
            self.container.set_visible(true);
        }
    }

    fn build_history_page(
        db: Database,
        on_open_url: Rc<dyn Fn(&str)>,
    ) -> (GtkBox, Rc<dyn Fn()>) {
        let root = GtkBox::new(Orientation::Vertical, 8);
        root.set_margin_top(8);
        root.set_margin_bottom(8);
        root.set_margin_start(8);
        root.set_margin_end(8);

        let top_bar = GtkBox::new(Orientation::Horizontal, 6);
        let search_entry = SearchEntry::new();
        search_entry.set_placeholder_text(Some("Search history..."));
        search_entry.set_hexpand(true);

        let clear_btn = Button::with_label("Clear");
        clear_btn.add_css_class("destructive-action");
        clear_btn.set_tooltip_text(Some("Clear History"));

        top_bar.append(&search_entry);
        top_bar.append(&clear_btn);
        root.append(&top_bar);

        let list_box = ListBox::new();
        list_box.set_selection_mode(SelectionMode::None);

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vexpand(true)
            .child(&list_box)
            .build();
        root.append(&scrolled);

        let populate = {
            let db = db.clone();
            let list_box = list_box.clone();
            Rc::new(move |query: &str| {
                while let Some(child) = list_box.first_child() {
                    list_box.remove(&child);
                }
                let entries = match db.search_history(query, 200) {
                    Ok(e) => e,
                    Err(err) => {
                        eprintln!("Failed to query history: {err}");
                        return;
                    }
                };

                if entries.is_empty() {
                    let empty_label = Label::new(Some("No history entries"));
                    empty_label.set_margin_top(24);
                    empty_label.set_margin_bottom(24);
                    empty_label.add_css_class("dim-label");
                    list_box.append(&empty_label);
                    return;
                }

                for entry in entries {
                    let row_box = GtkBox::new(Orientation::Vertical, 2);
                    row_box.set_margin_top(6);
                    row_box.set_margin_bottom(6);
                    row_box.set_margin_start(6);
                    row_box.set_margin_end(6);

                    let display_title = if entry.title.is_empty() {
                        entry.url.clone()
                    } else {
                        entry.title.clone()
                    };
                    let title_lbl = Label::new(Some(&display_title));
                    title_lbl.set_xalign(0.0);
                    title_lbl.set_ellipsize(pango::EllipsizeMode::End);

                    let meta_box = GtkBox::new(Orientation::Horizontal, 8);
                    let url_lbl = Label::new(Some(&entry.url));
                    url_lbl.set_xalign(0.0);
                    url_lbl.set_hexpand(true);
                    url_lbl.set_ellipsize(pango::EllipsizeMode::End);
                    url_lbl.add_css_class("dim-label");

                    let time_str = glib::DateTime::from_unix_local(entry.visited_at)
                        .and_then(|dt| dt.format("%H:%M"))
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    let time_lbl = Label::new(Some(&time_str));
                    time_lbl.add_css_class("dim-label");

                    meta_box.append(&url_lbl);
                    meta_box.append(&time_lbl);

                    row_box.append(&title_lbl);
                    row_box.append(&meta_box);

                    let row = ListBoxRow::new();
                    row.set_child(Some(&row_box));
                    row.set_widget_name(&entry.url);
                    list_box.append(&row);
                }
            })
        };

        populate("");

        {
            let populate = populate.clone();
            search_entry.connect_search_changed(move |entry| {
                populate(entry.text().as_str());
            });
        }

        {
            let db = db.clone();
            let populate = populate.clone();
            let search_entry = search_entry.clone();
            clear_btn.connect_clicked(move |_| {
                if let Err(err) = db.clear_history() {
                    eprintln!("Failed to clear history: {err}");
                }
                populate(search_entry.text().as_str());
            });
        }

        list_box.connect_row_activated(move |_, row| {
            let url = row.widget_name();
            if !url.is_empty() {
                on_open_url(url.as_str());
            }
        });

        let refresh: Rc<dyn Fn()> = {
            let populate = populate;
            let search_entry = search_entry;
            Rc::new(move || populate(search_entry.text().as_str()))
        };

        (root, refresh)
    }

    fn build_settings_page(
        db: Database,
        current_settings: Rc<RefCell<AppSettings>>,
        webkit_settings: WebKitSettings,
    ) -> GtkBox {
        let root = GtkBox::new(Orientation::Vertical, 12);
        root.set_margin_top(12);
        root.set_margin_bottom(12);
        root.set_margin_start(12);
        root.set_margin_end(12);

        let snapshot = current_settings.borrow().clone();

        let home_label = Label::new(Some("Homepage"));
        home_label.set_halign(Align::Start);
        let home_entry = Entry::new();
        home_entry.set_text(&snapshot.homepage);

        let search_label = Label::new(Some("Search Engine (%s)"));
        search_label.set_halign(Align::Start);
        let search_entry = Entry::new();
        search_entry.set_text(&snapshot.search_engine);

        let grid = Grid::builder()
            .row_spacing(10)
            .column_spacing(12)
            .build();

        let js_label = Label::new(Some("JavaScript"));
        js_label.set_halign(Align::Start);
        js_label.set_hexpand(true);
        let js_switch = Switch::new();
        js_switch.set_active(snapshot.enable_javascript);
        js_switch.set_halign(Align::End);

        let dev_label = Label::new(Some("Developer Extras"));
        dev_label.set_halign(Align::Start);
        dev_label.set_hexpand(true);
        let dev_switch = Switch::new();
        dev_switch.set_active(snapshot.enable_developer_extras);
        dev_switch.set_halign(Align::End);

        grid.attach(&js_label, 0, 0, 1, 1);
        grid.attach(&js_switch, 1, 0, 1, 1);
        grid.attach(&dev_label, 0, 1, 1, 1);
        grid.attach(&dev_switch, 1, 1, 1, 1);

        let status_label = Label::new(None);
        status_label.set_halign(Align::Start);
        status_label.add_css_class("dim-label");

        let save_btn = Button::with_label("Save Settings");
        save_btn.add_css_class("suggested-action");

        root.append(&home_label);
        root.append(&home_entry);
        root.append(&search_label);
        root.append(&search_entry);
        root.append(&grid);
        root.append(&save_btn);
        root.append(&status_label);

        save_btn.connect_clicked(move |_| {
            let updated = AppSettings {
                homepage: home_entry.text().trim().to_string(),
                search_engine: search_entry.text().trim().to_string(),
                enable_javascript: js_switch.is_active(),
                enable_developer_extras: dev_switch.is_active(),
            };

            match db.save_settings(&updated) {
                Ok(()) => status_label.set_text("Settings saved"),
                Err(err) => {
                    eprintln!("Failed to save settings: {err}");
                    status_label.set_text("Failed to save settings");
                }
            }

            webkit_settings.set_enable_javascript(updated.enable_javascript);
            webkit_settings.set_enable_developer_extras(updated.enable_developer_extras);
            *current_settings.borrow_mut() = updated;
        });

        root
    }
}
