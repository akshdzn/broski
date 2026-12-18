use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DropDown, GestureDrag, Grid, InterfaceColorScheme, Label,
    ListBox, ListBoxRow, Orientation, Overflow, PolicyType, Revealer, RevealerTransitionType,
    ScrolledWindow, SearchEntry, SelectionMode, Stack, StackSwitcher, Switch, glib, pango,
};
use webkit6::Settings as WebKitSettings;

use crate::db::Database;
use crate::db::models::{AppSettings, TabLayoutMode, ThemeMode};

pub fn apply_theme(theme: ThemeMode) {
    let Some(gtk_settings) = gtk4::Settings::default() else {
        return;
    };
    match theme {
        ThemeMode::Device => gtk_settings.reset_property("gtk-interface-color-scheme"),
        ThemeMode::Light => {
            gtk_settings.set_gtk_interface_color_scheme(InterfaceColorScheme::Light);
        }
        ThemeMode::Dark => {
            gtk_settings.set_gtk_interface_color_scheme(InterfaceColorScheme::Dark);
        }
    }
}

#[derive(Clone)]
pub struct SidePanel {
    pub revealer: Revealer,
    stack: Stack,
    refresh_history: Rc<dyn Fn()>,
}

impl SidePanel {
    pub fn new(
        db: Database,
        current_settings: Rc<RefCell<AppSettings>>,
        webkit_settings: WebKitSettings,
        on_open_url: Rc<dyn Fn(&str)>,
        on_layout_changed: Rc<dyn Fn(TabLayoutMode)>,
    ) -> Self {
        let container = GtkBox::new(Orientation::Vertical, 8);
        container.set_size_request(240, -1);
        container.set_hexpand(false);
        container.add_css_class("side-panel");

        // Left-edge drag handle for resizing the sidebar
        let resize_handle = GtkBox::new(Orientation::Vertical, 0);
        resize_handle.set_size_request(5, -1);
        resize_handle.set_cursor_from_name(Some("col-resize"));

        let drag = GestureDrag::new();
        let start_width = Rc::new(Cell::new(220));
        {
            let container = container.clone();
            let start_width = start_width.clone();
            drag.connect_drag_begin(move |_, _, _| {
                start_width.set(container.width().max(180));
            });
        }
        {
            let container = container.clone();
            drag.connect_drag_update(move |_, offset_x, _| {
                let new_width = (start_width.get() - offset_x as i32).clamp(180, 500);
                container.set_size_request(new_width, -1);
            });
        }
        resize_handle.add_controller(drag);

        let wrapper = GtkBox::new(Orientation::Horizontal, 0);
        wrapper.set_overflow(Overflow::Hidden);
        wrapper.set_hexpand(false);
        wrapper.append(&resize_handle);
        wrapper.append(&container);

        let revealer = Revealer::new();
        revealer.set_transition_type(RevealerTransitionType::SlideLeft);
        revealer.set_transition_duration(220);
        revealer.set_hexpand(false);
        revealer.set_reveal_child(false);
        revealer.set_visible(false);
        revealer.set_child(Some(&wrapper));

        revealer.connect_child_revealed_notify(|r| {
            if !r.reveals_child() && !r.is_child_revealed() {
                r.set_visible(false);
            }
        });

        let stack = Stack::new();
        stack.set_vexpand(true);

        // Top bar: [ History | Settings ] switcher + Close button
        let header = GtkBox::new(Orientation::Horizontal, 6);

        let switcher = StackSwitcher::new();
        switcher.set_stack(Some(&stack));
        switcher.set_hexpand(true);

        let close_btn = Button::from_icon_name("window-close-symbolic");
        close_btn.set_has_frame(false);
        close_btn.set_tooltip_text(Some("Close Sidebar"));

        header.append(&switcher);
        header.append(&close_btn);

        container.append(&header);
        container.append(&stack);

        {
            let revealer_weak = revealer.downgrade();
            close_btn.connect_clicked(move |_| {
                if let Some(r) = revealer_weak.upgrade() {
                    r.set_reveal_child(false);
                }
            });
        }

        // --- History Page ---
        let (history_page, refresh_history) = Self::build_history_page(db.clone(), on_open_url);
        stack.add_titled(&history_page, Some("history"), "History");

        // --- Settings Page ---
        let settings_page = Self::build_settings_page(
            db,
            current_settings,
            webkit_settings,
            on_layout_changed,
        );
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
            revealer,
            stack,
            refresh_history,
        }
    }

    pub fn toggle(&self) {
        let next_visible = !self.revealer.reveals_child();
        if next_visible {
            if self.stack.visible_child_name().as_deref() == Some("history") {
                (self.refresh_history)();
            }
            self.revealer.set_visible(true);
        }
        self.revealer.set_reveal_child(next_visible);
    }

    pub fn toggle_page(&self, page_name: &str) {
        let is_visible = self.revealer.reveals_child();
        let current = self.stack.visible_child_name();
        if is_visible && current.as_deref() == Some(page_name) {
            self.revealer.set_reveal_child(false);
        } else {
            self.stack.set_visible_child_name(page_name);
            if page_name == "history" {
                (self.refresh_history)();
            }
            self.revealer.set_visible(true);
            self.revealer.set_reveal_child(true);
        }
    }

    fn build_history_page(
        db: Database,
        on_open_url: Rc<dyn Fn(&str)>,
    ) -> (GtkBox, Rc<dyn Fn()>) {
        let root = GtkBox::new(Orientation::Vertical, 8);

        let top_bar = GtkBox::new(Orientation::Horizontal, 6);
        let search_entry = SearchEntry::new();
        search_entry.set_placeholder_text(Some("Search..."));
        search_entry.set_width_chars(8);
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
        on_layout_changed: Rc<dyn Fn(TabLayoutMode)>,
    ) -> GtkBox {
        const HOMEPAGE_OPTIONS: &[(&str, &str)] = &[
            ("DuckDuckGo", "https://duckduckgo.com"),
            ("Google", "https://www.google.com"),
            ("Brave Search", "https://search.brave.com"),
            ("Bing", "https://www.bing.com"),
            ("Wikipedia", "https://en.wikipedia.org"),
            ("Blank Page", "about:blank"),
        ];

        const SEARCH_OPTIONS: &[(&str, &str)] = &[
            ("DuckDuckGo", "https://duckduckgo.com/?q=%s"),
            ("Google", "https://www.google.com/search?q=%s"),
            ("Brave Search", "https://search.brave.com/search?q=%s"),
            ("Bing", "https://www.bing.com/search?q=%s"),
            ("Startpage", "https://www.startpage.com/sp/search?query=%s"),
        ];

        const THEME_OPTIONS: &[(&str, ThemeMode)] = &[
            ("Device", ThemeMode::Device),
            ("Light", ThemeMode::Light),
            ("Dark", ThemeMode::Dark),
        ];

        const LAYOUT_OPTIONS: &[(&str, TabLayoutMode)] = &[
            ("Vertical", TabLayoutMode::Vertical),
            ("Horizontal", TabLayoutMode::Horizontal),
        ];

        let root = GtkBox::new(Orientation::Vertical, 8);

        let snapshot = current_settings.borrow().clone();

        let home_label = Label::new(Some("Homepage"));
        home_label.set_halign(Align::Start);
        let home_names: Vec<&str> = HOMEPAGE_OPTIONS.iter().map(|(name, _)| *name).collect();
        let home_dropdown = DropDown::from_strings(&home_names);
        let home_idx = HOMEPAGE_OPTIONS
            .iter()
            .position(|(_, url)| *url == snapshot.homepage)
            .unwrap_or(0);
        home_dropdown.set_selected(home_idx as u32);

        let search_label = Label::new(Some("Search Engine"));
        search_label.set_halign(Align::Start);
        let search_names: Vec<&str> = SEARCH_OPTIONS.iter().map(|(name, _)| *name).collect();
        let search_dropdown = DropDown::from_strings(&search_names);
        let search_idx = SEARCH_OPTIONS
            .iter()
            .position(|(_, tmpl)| *tmpl == snapshot.search_engine)
            .unwrap_or(0);
        search_dropdown.set_selected(search_idx as u32);

        let theme_label = Label::new(Some("Theme"));
        theme_label.set_halign(Align::Start);
        let theme_names: Vec<&str> = THEME_OPTIONS.iter().map(|(name, _)| *name).collect();
        let theme_dropdown = DropDown::from_strings(&theme_names);
        let theme_idx = THEME_OPTIONS
            .iter()
            .position(|(_, mode)| *mode == snapshot.theme)
            .unwrap_or(0);
        theme_dropdown.set_selected(theme_idx as u32);

        let layout_label = Label::new(Some("Tab Layout"));
        layout_label.set_halign(Align::Start);
        let layout_names: Vec<&str> = LAYOUT_OPTIONS.iter().map(|(name, _)| *name).collect();
        let layout_dropdown = DropDown::from_strings(&layout_names);
        let layout_idx = LAYOUT_OPTIONS
            .iter()
            .position(|(_, mode)| *mode == snapshot.tab_layout)
            .unwrap_or(0);
        layout_dropdown.set_selected(layout_idx as u32);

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

        root.append(&home_label);
        root.append(&home_dropdown);
        root.append(&search_label);
        root.append(&search_dropdown);
        root.append(&theme_label);
        root.append(&theme_dropdown);
        root.append(&layout_label);
        root.append(&layout_dropdown);
        root.append(&grid);

        let apply_and_save: Rc<dyn Fn()> = {
            let home_dropdown = home_dropdown.clone();
            let search_dropdown = search_dropdown.clone();
            let theme_dropdown = theme_dropdown.clone();
            let layout_dropdown = layout_dropdown.clone();
            let js_switch = js_switch.clone();
            let dev_switch = dev_switch.clone();
            Rc::new(move || {
                let h_idx = home_dropdown.selected() as usize;
                let s_idx = search_dropdown.selected() as usize;
                let t_idx = theme_dropdown.selected() as usize;
                let l_idx = layout_dropdown.selected() as usize;
                let theme = THEME_OPTIONS
                    .get(t_idx)
                    .unwrap_or(&THEME_OPTIONS[0])
                    .1;
                let tab_layout = LAYOUT_OPTIONS
                    .get(l_idx)
                    .unwrap_or(&LAYOUT_OPTIONS[0])
                    .1;
                let prev_layout = current_settings.borrow().tab_layout;
                let updated = AppSettings {
                    homepage: HOMEPAGE_OPTIONS
                        .get(h_idx)
                        .unwrap_or(&HOMEPAGE_OPTIONS[0])
                        .1
                        .to_string(),
                    search_engine: SEARCH_OPTIONS
                        .get(s_idx)
                        .unwrap_or(&SEARCH_OPTIONS[0])
                        .1
                        .to_string(),
                    theme,
                    tab_layout,
                    enable_javascript: js_switch.is_active(),
                    enable_developer_extras: dev_switch.is_active(),
                };

                if let Err(err) = db.save_settings(&updated) {
                    eprintln!("Failed to save settings: {err}");
                }

                apply_theme(updated.theme);
                webkit_settings.set_enable_javascript(updated.enable_javascript);
                webkit_settings.set_enable_developer_extras(updated.enable_developer_extras);
                *current_settings.borrow_mut() = updated;

                if tab_layout != prev_layout {
                    on_layout_changed(tab_layout);
                }
            })
        };

        {
            let apply = apply_and_save.clone();
            home_dropdown.connect_selected_notify(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            search_dropdown.connect_selected_notify(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            theme_dropdown.connect_selected_notify(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            layout_dropdown.connect_selected_notify(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            js_switch.connect_active_notify(move |_| apply());
        }
        {
            let apply = apply_and_save;
            dev_switch.connect_active_notify(move |_| apply());
        }

        root
    }
}
