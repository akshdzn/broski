use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Application, ApplicationWindow, Box as GtkBox, Button, CssProvider, Entry, HeaderBar,
    Orientation, ProgressBar, Separator, Stack, gdk, gio,
};
use webkit6::Settings as WebKitSettings;
use webkit6::prelude::*;

use crate::browser::tab::{BrowserTab, TabCallbacks};
use crate::browser::url::normalize_input;
use crate::db::Database;
use crate::db::models::AppSettings;
use crate::ui::side_panel::SidePanel;

const SAFARI_CSS: &str = "
.tab-strip-row {
    padding: 0 6px;
    background-color: alpha(@window_fg_color, 0.05);
    border-bottom: 1px solid alpha(@window_fg_color, 0.12);
}
.browser-tab {
    padding: 2px 6px;
    border-radius: 0;
    background-color: transparent;
    border-right: 1px solid alpha(@window_fg_color, 0.08);
}
.browser-tab.active-tab {
    background-color: @window_bg_color;
    font-weight: bold;
}
.tab-title-btn,
.tab-title-btn:hover,
.tab-title-btn:active,
.tab-title-btn:focus {
    background: none;
    background-color: transparent;
    box-shadow: none;
    outline: none;
}
.side-panel {
    background-color: @window_bg_color;
}
";

type OpenUrlCallback = Rc<RefCell<Option<Rc<dyn Fn(&str)>>>>;

#[derive(Clone)]
pub struct BrowserWindow {
    window: ApplicationWindow,
    db: Database,
    app_settings: Rc<RefCell<AppSettings>>,
    webkit_settings: WebKitSettings,
    tab_strip: GtkBox,
    stack: Stack,
    side_panel: SidePanel,
    back_btn: Button,
    forward_btn: Button,
    reload_btn: Button,
    url_entry: Entry,
    progress_bar: ProgressBar,
    tabs: Rc<RefCell<Vec<BrowserTab>>>,
    active_tab_id: Rc<Cell<Option<u64>>>,
    next_tab_id: Rc<Cell<u64>>,
}

impl BrowserWindow {
    pub fn new(app: &Application, db: Database, initial_settings: AppSettings) -> Self {
        Self::install_css();

        let window = ApplicationWindow::builder()
            .application(app)
            .title("Broski")
            .default_width(1200)
            .default_height(800)
            .build();

        let webkit_settings = WebKitSettings::new();
        webkit_settings.set_enable_javascript(initial_settings.enable_javascript);
        webkit_settings.set_enable_developer_extras(initial_settings.enable_developer_extras);

        // 1. Integrated Titlebar + Top Toolbar (Safari-style)
        let header_bar = HeaderBar::new();
        header_bar.set_show_title_buttons(true);

        let back_btn = Button::from_icon_name("go-previous-symbolic");
        back_btn.set_tooltip_text(Some("Back (Alt+Left)"));
        back_btn.set_sensitive(false);

        let forward_btn = Button::from_icon_name("go-next-symbolic");
        forward_btn.set_tooltip_text(Some("Forward (Alt+Right)"));
        forward_btn.set_sensitive(false);

        let reload_btn = Button::from_icon_name("view-refresh-symbolic");
        reload_btn.set_tooltip_text(Some("Reload (Ctrl+R)"));

        let history_btn = Button::from_icon_name("document-open-recent-symbolic");
        history_btn.set_tooltip_text(Some("History Sidebar (Ctrl+H)"));

        let settings_btn = Button::from_icon_name("emblem-system-symbolic");
        settings_btn.set_tooltip_text(Some("Settings Sidebar (Ctrl+,)"));

        header_bar.pack_start(&back_btn);
        header_bar.pack_start(&forward_btn);
        header_bar.pack_start(&reload_btn);
        header_bar.pack_start(&history_btn);
        header_bar.pack_start(&settings_btn);

        // Centered, non-full-width search/URL bar
        let url_entry = Entry::new();
        url_entry.set_width_chars(44);
        url_entry.set_max_width_chars(56);
        url_entry.set_hexpand(false);
        url_entry.set_placeholder_text(Some("Search or enter website name"));
        header_bar.set_title_widget(Some(&url_entry));

        window.set_titlebar(Some(&header_bar));

        // 2. Full-width tab strip directly below the top bar
        let tab_bar_row = GtkBox::new(Orientation::Horizontal, 4);
        tab_bar_row.add_css_class("tab-strip-row");

        let tab_strip = GtkBox::new(Orientation::Horizontal, 0);
        tab_strip.set_homogeneous(true);
        tab_strip.set_hexpand(true);

        let new_tab_btn = Button::from_icon_name("list-add-symbolic");
        new_tab_btn.set_has_frame(false);
        new_tab_btn.set_tooltip_text(Some("New Tab (Ctrl+T)"));

        tab_bar_row.append(&tab_strip);
        tab_bar_row.append(&new_tab_btn);

        // 3. Thin load progress bar
        let progress_bar = ProgressBar::new();
        progress_bar.set_visible(false);

        // 4. Main content area: [ Integrated Side Panel | WebView Stack ]
        let content_row = GtkBox::new(Orientation::Horizontal, 0);
        content_row.set_hexpand(true);
        content_row.set_vexpand(true);

        let stack = Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);

        let app_settings = Rc::new(RefCell::new(initial_settings));

        // Temporary placeholder callback; replaced once BrowserWindow is constructed
        let open_url_cb: OpenUrlCallback = Rc::new(RefCell::new(None));
        let side_panel = SidePanel::new(db.clone(), app_settings.clone(), webkit_settings.clone(), {
            let open_url_cb = open_url_cb.clone();
            Rc::new(move |url| {
                if let Some(cb) = open_url_cb.borrow().as_ref() {
                    cb(url);
                }
            })
        });

        let panel_sep = Separator::new(Orientation::Vertical);
        side_panel
            .container
            .bind_property("visible", &panel_sep, "visible")
            .sync_create()
            .build();

        content_row.append(&side_panel.container);
        content_row.append(&panel_sep);
        content_row.append(&stack);

        let root = GtkBox::new(Orientation::Vertical, 0);
        root.append(&tab_bar_row);
        root.append(&progress_bar);
        root.append(&content_row);

        window.set_child(Some(&root));

        let browser = Self {
            window,
            db,
            app_settings,
            webkit_settings,
            tab_strip,
            stack,
            side_panel,
            back_btn,
            forward_btn,
            reload_btn,
            url_entry,
            progress_bar,
            tabs: Rc::new(RefCell::new(Vec::new())),
            active_tab_id: Rc::new(Cell::new(None)),
            next_tab_id: Rc::new(Cell::new(1)),
        };

        {
            let b = browser.clone();
            *open_url_cb.borrow_mut() = Some(Rc::new(move |url| b.open_tab(url)));
        }

        browser.wire_controls(new_tab_btn, history_btn, settings_btn);
        browser.register_actions();

        let homepage = browser.app_settings.borrow().homepage.clone();
        browser.open_tab(&homepage);
        browser
    }

    pub fn present(&self) {
        self.window.present();
    }

    fn install_css() {
        let provider = CssProvider::new();
        provider.load_from_data(SAFARI_CSS);
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    }

    fn wire_controls(&self, new_tab_btn: Button, history_btn: Button, settings_btn: Button) {
        {
            let b = self.clone();
            new_tab_btn.connect_clicked(move |_| {
                let home = b.app_settings.borrow().homepage.clone();
                b.open_tab(&home);
            });
        }

        {
            let b = self.clone();
            self.back_btn.connect_clicked(move |_| {
                if let Some(wv) = b.active_web_view() {
                    wv.go_back();
                }
            });
        }

        {
            let b = self.clone();
            self.forward_btn.connect_clicked(move |_| {
                if let Some(wv) = b.active_web_view() {
                    wv.go_forward();
                }
            });
        }

        {
            let b = self.clone();
            self.reload_btn.connect_clicked(move |_| {
                if let Some(wv) = b.active_web_view() {
                    if wv.is_loading() {
                        wv.stop_loading();
                    } else {
                        wv.reload();
                    }
                }
            });
        }

        {
            let b = self.clone();
            self.url_entry.connect_activate(move |entry| {
                let settings = b.app_settings.borrow().clone();
                let target = normalize_input(
                    entry.text().as_str(),
                    &settings.search_engine,
                    &settings.homepage,
                );
                if let Some(wv) = b.active_web_view() {
                    wv.load_uri(&target);
                    wv.grab_focus();
                }
            });
        }

        {
            let sp = self.side_panel.clone();
            history_btn.connect_clicked(move |_| sp.toggle_page("history"));
        }

        {
            let sp = self.side_panel.clone();
            settings_btn.connect_clicked(move |_| sp.toggle_page("settings"));
        }
    }

    fn register_actions(&self) {
        let add_action = |name: &str, handler: Rc<dyn Fn()>| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(move |_, _| handler());
            self.window.add_action(&action);
        };

        {
            let b = self.clone();
            add_action(
                "new-tab",
                Rc::new(move || {
                    let home = b.app_settings.borrow().homepage.clone();
                    b.open_tab(&home);
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "close-tab",
                Rc::new(move || {
                    if let Some(id) = b.active_tab_id.get() {
                        b.close_tab(id);
                    }
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "focus-url",
                Rc::new(move || {
                    b.url_entry.grab_focus();
                    b.url_entry.select_region(0, -1);
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "reload",
                Rc::new(move || {
                    if let Some(wv) = b.active_web_view() {
                        wv.reload();
                    }
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "back",
                Rc::new(move || {
                    if let Some(wv) = b.active_web_view() {
                        wv.go_back();
                    }
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "forward",
                Rc::new(move || {
                    if let Some(wv) = b.active_web_view() {
                        wv.go_forward();
                    }
                }),
            );
        }
        {
            let sp = self.side_panel.clone();
            add_action("history", Rc::new(move || sp.toggle_page("history")));
        }
        {
            let sp = self.side_panel.clone();
            add_action("settings", Rc::new(move || sp.toggle_page("settings")));
        }
    }

    pub fn open_tab(&self, uri: &str) {
        let id = self.next_tab_id.get();
        self.next_tab_id.set(id + 1);

        let callbacks = TabCallbacks {
            on_activate: {
                let b = self.clone();
                Rc::new(move |tab_id| b.activate_tab(tab_id))
            },
            on_close: {
                let b = self.clone();
                Rc::new(move |tab_id| b.close_tab(tab_id))
            },
            on_state_changed: {
                let b = self.clone();
                Rc::new(move |tab_id| {
                    if b.active_tab_id.get() == Some(tab_id) {
                        b.sync_chrome_to_active_tab();
                    }
                })
            },
            on_open_new_tab: {
                let b = self.clone();
                Rc::new(move |new_uri| b.open_tab(new_uri))
            },
        };

        let tab = BrowserTab::new(
            id,
            &self.webkit_settings,
            self.db.clone(),
            uri,
            callbacks,
        );

        self.tab_strip.append(&tab.tab_widget);
        self.stack.add_named(&tab.web_view, Some(&tab.stack_name));
        self.tabs.borrow_mut().push(tab);

        self.activate_tab(id);
    }

    fn activate_tab(&self, id: u64) {
        self.active_tab_id.set(Some(id));
        let tabs = self.tabs.borrow();
        for tab in tabs.iter() {
            let is_active = tab.id == id;
            tab.set_active_style(is_active);
            if is_active {
                self.stack.set_visible_child_name(&tab.stack_name);
            }
        }
        drop(tabs);
        self.sync_chrome_to_active_tab();
    }

    fn close_tab(&self, id: u64) {
        let mut tabs = self.tabs.borrow_mut();
        let Some(idx) = tabs.iter().position(|t| t.id == id) else {
            return;
        };

        let removed = tabs.remove(idx);
        self.tab_strip.remove(&removed.tab_widget);
        self.stack.remove(&removed.web_view);

        if tabs.is_empty() {
            drop(tabs);
            self.window.close();
            return;
        }

        let next_id = if self.active_tab_id.get() == Some(id) {
            let next_idx = idx.min(tabs.len() - 1);
            Some(tabs[next_idx].id)
        } else {
            None
        };
        drop(tabs);

        if let Some(target_id) = next_id {
            self.activate_tab(target_id);
        }
    }

    fn active_web_view(&self) -> Option<webkit6::WebView> {
        let active_id = self.active_tab_id.get()?;
        self.tabs
            .borrow()
            .iter()
            .find(|t| t.id == active_id)
            .map(|t| t.web_view.clone())
    }

    fn sync_chrome_to_active_tab(&self) {
        let Some(active_id) = self.active_tab_id.get() else {
            return;
        };
        let tabs = self.tabs.borrow();
        let Some(tab) = tabs.iter().find(|t| t.id == active_id) else {
            return;
        };

        let wv = &tab.web_view;
        self.back_btn.set_sensitive(wv.can_go_back());
        self.forward_btn.set_sensitive(wv.can_go_forward());

        if wv.is_loading() {
            self.reload_btn.set_icon_name("process-stop-symbolic");
            self.reload_btn.set_tooltip_text(Some("Stop"));
        } else {
            self.reload_btn.set_icon_name("view-refresh-symbolic");
            self.reload_btn.set_tooltip_text(Some("Reload (Ctrl+R)"));
        }

        let progress = wv.estimated_load_progress();
        if wv.is_loading() && progress > 0.0 && progress < 1.0 {
            self.progress_bar.set_fraction(progress);
            self.progress_bar.set_visible(true);
        } else {
            self.progress_bar.set_visible(false);
        }

        if !self.url_entry.has_focus()
            && let Some(uri) = wv.uri()
        {
            self.url_entry.set_text(uri.as_str());
        }

        let title = tab.display_title();
        self.window.set_title(Some(&format!("{title} — Broski")));
    }
}
