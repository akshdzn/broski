use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DropDown, GestureClick, Image, Label, ListItem, ListView,
    NoSelection, Orientation, Overflow, Overlay, PolicyType, Popover, ProgressBar, Revealer,
    RevealerTransitionType, Scale, ScrolledWindow, SearchEntry, Separator, SignalListItemFactory,
    Stack, Switch, Window, gdk, gio, glib, pango,
};
use webkit6::Settings as WebKitSettings;

use crate::browser::adblock::AdblockManager;
use crate::browser::default_browser;
use crate::browser::downloads::{
    DownloadManager, OpenFileOutcome, format_bytes, format_progress_subtitle,
};
use crate::browser::favicon;
use crate::browser::site_data;
use crate::browser::updater::{CURRENT_VERSION, UpdateManager, UpdateStatus};
use crate::db::Database;
use crate::db::models::{
    AppSettings, DownloadEntry, DownloadStatus, HistoryEntry, MEMORY_SAVER_LEVELS, TabLayoutMode,
    ThemeMode, memory_saver_label,
};
use crate::ui::clear_data_dialog;
use crate::ui::popover_anim::PopoverAnimator;
use crate::ui::theme::apply_theme;

const RAIL_WIDTH: i32 = 84;
const HORIZONTAL_CONTENT_WIDTH: i32 = 280;
const SLIDE_ANIM_MS: u32 = 220;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibrarySection {
    History,
    Bookmarks,
    Downloads,
    Settings,
}

impl LibrarySection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::History => "history",
            Self::Bookmarks => "bookmarks",
            Self::Downloads => "downloads",
            Self::Settings => "settings",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::History => "History",
            Self::Bookmarks => "Bookmarks",
            Self::Downloads => "Downloads",
            Self::Settings => "Settings",
        }
    }

    fn icon_name(self) -> &'static str {
        match self {
            Self::History => "document-open-recent-symbolic",
            Self::Bookmarks => "user-bookmarks-symbolic",
            Self::Downloads => "folder-download-symbolic",
            Self::Settings => "emblem-system-symbolic",
        }
    }

    fn all() -> [Self; 4] {
        [
            Self::History,
            Self::Bookmarks,
            Self::Downloads,
            Self::Settings,
        ]
    }
}

#[derive(Clone)]
pub struct LibrarySidebar {
    /// Sliding vertical menu rail placed to the left of the tab sidebar.
    pub rail_revealer: Revealer,
    /// Library content widget mounted inside TabSidebar (Vertical mode)
    /// or inside `horizontal_revealer` (Horizontal mode).
    pub content_root: GtkBox,
    /// Fallback slide-in container for content when TabLayoutMode is Horizontal.
    pub horizontal_revealer: Revealer,
    horizontal_slot: GtkBox,
    stack: Stack,
    header_title: Label,
    rail_buttons: Rc<RefCell<Vec<(LibrarySection, Button)>>>,
    current_section: Rc<Cell<LibrarySection>>,
    is_open: Rc<Cell<bool>>,
    is_vertical: Rc<Cell<bool>>,
    refresh_history: Rc<dyn Fn()>,
    refresh_bookmarks: Rc<dyn Fn()>,
    refresh_downloads: Rc<dyn Fn()>,
    on_open_changed: Rc<dyn Fn(bool)>,
}

impl LibrarySidebar {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Database,
        download_manager: DownloadManager,
        current_settings: Rc<RefCell<AppSettings>>,
        webkit_settings: WebKitSettings,
        adblock: AdblockManager,
        updater: UpdateManager,
        app: gtk4::Application,
        is_private: bool,
        on_open_url: Rc<dyn Fn(&str)>,
        on_layout_changed: Rc<dyn Fn(TabLayoutMode)>,
        on_blur_changed: Rc<dyn Fn(bool)>,
        on_itp_changed: Rc<dyn Fn(bool)>,
        on_open_changed: Rc<dyn Fn(bool)>,
    ) -> Self {
        let current_section = Rc::new(Cell::new(LibrarySection::History));
        let is_open = Rc::new(Cell::new(false));
        let is_vertical = Rc::new(Cell::new(true));
        let rail_buttons: Rc<RefCell<Vec<(LibrarySection, Button)>>> =
            Rc::new(RefCell::new(Vec::new()));

        // --- Left Library Rail ---
        let rail_box = GtkBox::new(Orientation::Vertical, 6);
        rail_box.set_size_request(RAIL_WIDTH, -1);
        rail_box.set_vexpand(true);
        rail_box.set_hexpand(false);
        rail_box.set_valign(Align::Fill);
        rail_box.add_css_class("library-rail");

        let rail_items_box = GtkBox::new(Orientation::Vertical, 6);
        rail_items_box.set_valign(Align::Center);
        rail_items_box.set_vexpand(true);
        rail_items_box.set_halign(Align::Fill);
        rail_box.append(&rail_items_box);

        let back_btn = Button::from_icon_name("go-previous-symbolic");
        back_btn.set_has_frame(false);
        back_btn.set_halign(Align::Center);
        back_btn.set_valign(Align::End);
        back_btn.set_tooltip_text(Some("Back to Tabs"));
        back_btn.add_css_class("library-back-btn");
        rail_box.append(&back_btn);

        let rail_revealer = Revealer::new();
        rail_revealer.set_transition_type(RevealerTransitionType::SlideRight);
        rail_revealer.set_transition_duration(SLIDE_ANIM_MS);
        rail_revealer.set_hexpand(false);
        rail_revealer.set_reveal_child(false);
        rail_revealer.set_visible(false);
        rail_revealer.set_overflow(Overflow::Hidden);
        rail_revealer.set_child(Some(&rail_box));

        rail_revealer.connect_child_revealed_notify(|r| {
            if !r.reveals_child() && !r.is_child_revealed() {
                r.set_visible(false);
            }
        });

        // --- Content Panel ---
        let content_root = GtkBox::new(Orientation::Vertical, 8);
        content_root.set_vexpand(true);
        content_root.set_hexpand(true);
        content_root.add_css_class("library-content");

        let header = GtkBox::new(Orientation::Horizontal, 6);
        header.set_valign(Align::Center);
        header.add_css_class("library-header");

        let header_title = Label::new(Some(LibrarySection::History.title()));
        header_title.set_xalign(0.0);
        header_title.set_hexpand(true);
        header_title.add_css_class("library-header-title");

        let close_btn = Button::from_icon_name("window-close-symbolic");
        close_btn.set_has_frame(false);
        close_btn.set_tooltip_text(Some("Close Library"));
        close_btn.add_css_class("library-close-btn");

        header.append(&header_title);
        header.append(&close_btn);
        content_root.append(&header);

        let stack = Stack::new();
        stack.set_vexpand(true);
        stack.set_hexpand(true);
        content_root.append(&stack);

        // Horizontal-mode fallback revealer
        let horizontal_slot = GtkBox::new(Orientation::Vertical, 0);
        horizontal_slot.set_size_request(HORIZONTAL_CONTENT_WIDTH, -1);
        horizontal_slot.set_vexpand(true);
        horizontal_slot.set_hexpand(false);
        horizontal_slot.add_css_class("library-horizontal-panel");

        let horizontal_revealer = Revealer::new();
        horizontal_revealer.set_transition_type(RevealerTransitionType::SlideRight);
        horizontal_revealer.set_transition_duration(SLIDE_ANIM_MS);
        horizontal_revealer.set_hexpand(false);
        horizontal_revealer.set_reveal_child(false);
        horizontal_revealer.set_visible(false);
        horizontal_revealer.set_overflow(Overflow::Hidden);
        horizontal_revealer.set_child(Some(&horizontal_slot));

        horizontal_revealer.connect_child_revealed_notify(|r| {
            if !r.reveals_child() && !r.is_child_revealed() {
                r.set_visible(false);
            }
        });

        // --- Pages ---
        let (history_page, refresh_history): (GtkBox, Rc<dyn Fn()>) = if is_private {
            (Self::build_private_history_page(), Rc::new(|| {}))
        } else {
            Self::build_history_page(db.clone(), on_open_url.clone())
        };
        stack.add_named(&history_page, Some(LibrarySection::History.as_str()));

        let (bookmarks_page, refresh_bookmarks) =
            Self::build_bookmarks_page(db.clone(), on_open_url);
        stack.add_named(&bookmarks_page, Some(LibrarySection::Bookmarks.as_str()));

        let (downloads_page, refresh_downloads) = Self::build_downloads_page(download_manager);
        stack.add_named(&downloads_page, Some(LibrarySection::Downloads.as_str()));

        let settings_page = Self::build_settings_page(
            db,
            current_settings,
            webkit_settings,
            adblock,
            updater,
            app,
            on_layout_changed,
            on_blur_changed,
            on_itp_changed,
        );
        stack.add_named(&settings_page, Some(LibrarySection::Settings.as_str()));

        stack.set_visible_child_name(LibrarySection::History.as_str());

        let sidebar = Self {
            rail_revealer,
            content_root,
            horizontal_revealer,
            horizontal_slot,
            stack,
            header_title,
            rail_buttons: rail_buttons.clone(),
            current_section,
            is_open,
            is_vertical,
            refresh_history,
            refresh_bookmarks,
            refresh_downloads,
            on_open_changed,
        };

        // Build vertical rail buttons (icon over label, Arc-style)
        for section in LibrarySection::all() {
            let inner = GtkBox::new(Orientation::Vertical, 4);
            inner.set_halign(Align::Center);
            inner.set_valign(Align::Center);

            let icon = Image::from_icon_name(section.icon_name());
            icon.set_pixel_size(18);
            icon.set_halign(Align::Center);

            let label = Label::new(Some(section.title()));
            label.set_halign(Align::Center);
            label.add_css_class("library-rail-label");

            inner.append(&icon);
            inner.append(&label);

            let btn = Button::new();
            btn.set_has_frame(false);
            btn.set_halign(Align::Fill);
            btn.set_tooltip_text(Some(section.title()));
            btn.add_css_class("library-rail-btn");
            if section == LibrarySection::History {
                btn.add_css_class("active");
            }
            btn.set_child(Some(&inner));

            let sb = sidebar.clone();
            btn.connect_clicked(move |_| {
                if sb.is_open() && sb.current_section() == section {
                    sb.close();
                } else {
                    sb.open_section(section);
                }
            });

            rail_buttons.borrow_mut().push((section, btn.clone()));
            rail_items_box.append(&btn);
        }

        {
            let sb = sidebar.clone();
            close_btn.connect_clicked(move |_| sb.close());
        }
        {
            let sb = sidebar.clone();
            back_btn.connect_clicked(move |_| sb.close());
        }

        sidebar
    }

    pub fn is_open(&self) -> bool {
        self.is_open.get()
    }

    pub fn current_section(&self) -> LibrarySection {
        self.current_section.get()
    }

    pub fn toggle(&self) {
        if self.is_open.get() {
            self.close();
        } else {
            self.open_section(self.current_section.get());
        }
    }

    pub fn toggle_section(&self, section: LibrarySection) {
        if self.is_open.get() && self.current_section.get() == section {
            self.close();
        } else {
            self.open_section(section);
        }
    }

    pub fn open_section(&self, section: LibrarySection) {
        self.select_section(section);
        let was_open = self.is_open.get();
        self.is_open.set(true);
        self.rail_revealer.set_visible(true);
        self.rail_revealer.set_reveal_child(true);
        if !self.is_vertical.get() {
            self.horizontal_revealer.set_visible(true);
            self.horizontal_revealer.set_reveal_child(true);
        }
        if !was_open {
            (self.on_open_changed)(true);
        }
    }

    pub fn close(&self) {
        if !self.is_open.get() {
            return;
        }
        self.is_open.set(false);
        self.rail_revealer.set_reveal_child(false);
        self.horizontal_revealer.set_reveal_child(false);
        (self.on_open_changed)(false);
    }

    pub fn set_layout_mode(&self, is_vertical: bool, vertical_slot: &GtkBox) {
        self.is_vertical.set(is_vertical);
        let target = if is_vertical {
            vertical_slot
        } else {
            &self.horizontal_slot
        };
        if let Some(parent) = self.content_root.parent()
            && parent != *target
            && let Ok(box_parent) = parent.downcast::<GtkBox>()
        {
            box_parent.remove(&self.content_root);
        }
        if self.content_root.parent().is_none() {
            target.append(&self.content_root);
        }

        if is_vertical {
            self.horizontal_revealer.set_reveal_child(false);
            self.horizontal_revealer.set_visible(false);
        } else if self.is_open.get() {
            self.horizontal_revealer.set_visible(true);
            self.horizontal_revealer.set_reveal_child(true);
        }
    }

    pub fn set_fullscreen_hidden(&self, hidden: bool) {
        if hidden {
            self.rail_revealer.set_visible(false);
            self.horizontal_revealer.set_visible(false);
        } else if self.is_open.get() {
            self.rail_revealer.set_visible(true);
            self.rail_revealer.set_reveal_child(true);
            if !self.is_vertical.get() {
                self.horizontal_revealer.set_visible(true);
                self.horizontal_revealer.set_reveal_child(true);
            }
        }
    }

    fn select_section(&self, section: LibrarySection) {
        self.current_section.set(section);
        self.header_title.set_text(section.title());
        self.stack.set_visible_child_name(section.as_str());

        for (s, btn) in self.rail_buttons.borrow().iter() {
            if *s == section {
                btn.add_css_class("active");
            } else {
                btn.remove_css_class("active");
            }
        }

        match section {
            LibrarySection::History => (self.refresh_history)(),
            LibrarySection::Bookmarks => (self.refresh_bookmarks)(),
            LibrarySection::Downloads => (self.refresh_downloads)(),
            LibrarySection::Settings => {}
        }
    }

    pub fn refresh_bookmarks(&self) {
        (self.refresh_bookmarks)();
    }

    fn build_bookmarks_page(
        db: Database,
        on_open_url: Rc<dyn Fn(&str)>,
    ) -> (GtkBox, Rc<dyn Fn()>) {
        let root = GtkBox::new(Orientation::Vertical, 8);
        root.set_vexpand(true);

        let search_entry = SearchEntry::new();
        search_entry.set_placeholder_text(Some("Search bookmarks..."));
        search_entry.set_width_chars(8);
        search_entry.set_hexpand(true);
        search_entry.add_css_class("history-search");
        root.append(&search_entry);

        let list_box = GtkBox::new(Orientation::Vertical, 6);
        list_box.add_css_class("library-bookmarks-list");

        let empty_box = GtkBox::new(Orientation::Vertical, 10);
        empty_box.set_halign(Align::Center);
        empty_box.set_valign(Align::Center);
        empty_box.set_vexpand(true);
        empty_box.set_margin_start(16);
        empty_box.set_margin_end(16);
        empty_box.add_css_class("library-bookmarks-empty");

        let empty_icon = Image::from_icon_name("user-bookmarks-symbolic");
        empty_icon.set_pixel_size(36);
        empty_icon.set_halign(Align::Center);
        empty_icon.add_css_class("dim-label");

        let empty_title = Label::new(Some("No bookmarks yet"));
        empty_title.set_halign(Align::Center);
        empty_title.add_css_class("library-empty-title");

        let empty_subtitle = Label::new(Some("Click the star icon in the address bar menu to save a page."));
        empty_subtitle.set_wrap(true);
        empty_subtitle.set_justify(gtk4::Justification::Center);
        empty_subtitle.set_halign(Align::Center);
        empty_subtitle.add_css_class("dim-label");

        empty_box.append(&empty_icon);
        empty_box.append(&empty_title);
        empty_box.append(&empty_subtitle);

        let list_stack = Stack::new();
        list_stack.set_vexpand(true);
        list_stack.set_hexpand(true);

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&list_box)
            .build();

        list_stack.add_named(&scrolled, Some("list"));
        list_stack.add_named(&empty_box, Some("empty"));
        list_stack.set_visible_child_name("empty");
        root.append(&list_stack);

        let refresh_cb: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let refresh: Rc<dyn Fn()> = {
            let db = db.clone();
            let search_entry = search_entry.clone();
            let list_box = list_box.clone();
            let list_stack = list_stack.clone();
            let empty_title = empty_title.clone();
            let empty_subtitle = empty_subtitle.clone();
            let on_open_url = on_open_url.clone();
            let refresh_cb = refresh_cb.clone();
            Rc::new(move || {
                while let Some(child) = list_box.first_child() {
                    list_box.remove(&child);
                }
                let query = search_entry.text().to_string();
                let entries = db.list_bookmarks(&query, 500).unwrap_or_default();

                if entries.is_empty() {
                    if query.trim().is_empty() {
                        empty_title.set_text("No bookmarks yet");
                        empty_subtitle.set_text(
                            "Click the star icon in the address bar menu to save a page.",
                        );
                    } else {
                        empty_title.set_text("No matching bookmarks");
                        empty_subtitle.set_text("Try a different search term.");
                    }
                    list_stack.set_visible_child_name("empty");
                    return;
                }

                list_stack.set_visible_child_name("list");
                let favicon_db = webkit6::NetworkSession::default()
                    .and_then(|s| s.website_data_manager())
                    .and_then(|dm| dm.favicon_database());

                for entry in entries {
                    let card_box = GtkBox::new(Orientation::Horizontal, 8);
                    card_box.set_valign(Align::Center);
                    card_box.add_css_class("history-card");

                    let favicon_img = Image::from_icon_name("web-browser-symbolic");
                    favicon_img.set_pixel_size(16);
                    favicon_img.set_valign(Align::Center);
                    favicon_img.add_css_class("history-card-favicon");

                    if let Some(cached) = favicon::cached_favicon(&entry.url) {
                        favicon_img.set_paintable(Some(&cached));
                    } else if let Some(ref fdb) = favicon_db {
                        let img_ref = favicon_img.clone();
                        let url_copy = entry.url.clone();
                        fdb.favicon(&entry.url, gio::Cancellable::NONE, move |res| {
                            if let Ok(tex) = res {
                                favicon::cache_favicon(&url_copy, &tex);
                                img_ref.set_paintable(Some(&tex));
                            }
                        });
                    }

                    let text_box = GtkBox::new(Orientation::Vertical, 2);
                    text_box.set_hexpand(true);
                    text_box.set_valign(Align::Center);

                    let display_title = if entry.title.trim().is_empty() {
                        entry.url.as_str()
                    } else {
                        entry.title.as_str()
                    };
                    let title_lbl = Label::new(Some(display_title));
                    title_lbl.set_xalign(0.0);
                    title_lbl.set_hexpand(true);
                    title_lbl.set_ellipsize(pango::EllipsizeMode::End);
                    title_lbl.add_css_class("history-card-title");

                    let url_lbl = Label::new(Some(&entry.url));
                    url_lbl.set_xalign(0.0);
                    url_lbl.set_hexpand(true);
                    url_lbl.set_ellipsize(pango::EllipsizeMode::End);
                    url_lbl.add_css_class("dim-label");
                    url_lbl.add_css_class("history-card-url");

                    text_box.append(&title_lbl);
                    text_box.append(&url_lbl);

                    let visit_area = GtkBox::new(Orientation::Horizontal, 8);
                    visit_area.set_hexpand(true);
                    visit_area.set_valign(Align::Center);
                    visit_area.set_cursor_from_name(Some("pointer"));
                    visit_area.append(&favicon_img);
                    visit_area.append(&text_box);

                    {
                        let on_open_url = on_open_url.clone();
                        let url = entry.url.clone();
                        let click = GestureClick::new();
                        click.set_button(gdk::BUTTON_PRIMARY);
                        click.connect_released(move |_, _, _, _| {
                            on_open_url(&url);
                        });
                        visit_area.add_controller(click);
                    }

                    let remove_btn = Button::from_icon_name("user-trash-symbolic");
                    remove_btn.set_has_frame(false);
                    remove_btn.set_valign(Align::Center);
                    remove_btn.set_tooltip_text(Some("Remove bookmark"));
                    remove_btn.add_css_class("flat");
                    remove_btn.add_css_class("history-card-delete-btn");
                    {
                        let db = db.clone();
                        let refresh_cb = refresh_cb.clone();
                        let entry_id = entry.id;
                        remove_btn.connect_clicked(move |_| {
                            if let Err(err) = db.delete_bookmark(entry_id) {
                                eprintln!("Failed to remove bookmark: {err}");
                            }
                            if let Some(cb) = refresh_cb.borrow().as_ref() {
                                cb();
                            }
                        });
                    }

                    // Right-click context menu to remove bookmark
                    let right_click = GestureClick::new();
                    right_click.set_button(gdk::BUTTON_SECONDARY);
                    {
                        let card_weak = card_box.downgrade();
                        let db = db.clone();
                        let refresh_cb = refresh_cb.clone();
                        let entry_id = entry.id;
                        right_click.connect_pressed(move |gesture, _, x, y| {
                            let Some(card) = card_weak.upgrade() else {
                                return;
                            };
                            gesture.set_state(gtk4::EventSequenceState::Claimed);

                            let popover = Popover::new();
                            popover.set_has_arrow(false);
                            popover.add_css_class("history-context-popover");
                            popover.set_parent(&card);
                            popover.set_pointing_to(Some(&gdk::Rectangle::new(
                                x as i32, y as i32, 1, 1,
                            )));

                            let menu_box = GtkBox::new(Orientation::Vertical, 2);
                            let remove_item = Button::with_label("Remove bookmark");
                            remove_item.add_css_class("flat");
                            remove_item.add_css_class("history-context-btn");
                            remove_item.add_css_class("destructive-action");
                            menu_box.append(&remove_item);
                            popover.set_child(Some(&menu_box));

                            let pop_close = popover.clone();
                            popover.connect_closed(move |_| {
                                pop_close.unparent();
                            });
                            let animator = PopoverAnimator::new(&popover);

                            {
                                let animator = animator.clone();
                                let db = db.clone();
                                let refresh_cb = refresh_cb.clone();
                                remove_item.connect_clicked(move |_| {
                                    if let Err(err) = db.delete_bookmark(entry_id) {
                                        eprintln!("Failed to remove bookmark: {err}");
                                    }
                                    let refresh_cb = refresh_cb.clone();
                                    animator.popdown_then(move || {
                                        if let Some(cb) = refresh_cb.borrow().as_ref() {
                                            cb();
                                        }
                                    });
                                });
                            }

                            animator.popup();
                        });
                    }
                    card_box.add_controller(right_click);

                    card_box.append(&visit_area);
                    card_box.append(&remove_btn);
                    list_box.append(&card_box);
                }
            })
        };
        *refresh_cb.borrow_mut() = Some(refresh.clone());

        {
            let refresh = refresh.clone();
            search_entry.connect_search_changed(move |_| {
                refresh();
            });
        }

        (root, refresh)
    }

    fn build_downloads_page(download_manager: DownloadManager) -> (GtkBox, Rc<dyn Fn()>) {
        let root = GtkBox::new(Orientation::Vertical, 8);
        root.set_vexpand(true);

        let top_bar = GtkBox::new(Orientation::Horizontal, 6);
        let search_entry = SearchEntry::new();
        search_entry.set_placeholder_text(Some("Search..."));
        search_entry.set_width_chars(8);
        search_entry.set_hexpand(true);
        search_entry.add_css_class("history-search");

        let clear_btn = Button::with_label("Clear");
        clear_btn.add_css_class("destructive-action");
        clear_btn.add_css_class("history-clear-btn");
        clear_btn.set_tooltip_text(Some("Clear Downloads"));

        top_bar.append(&search_entry);
        top_bar.append(&clear_btn);
        root.append(&top_bar);

        // Toast banner for "Will be opened after download finishes"
        let toast_label = Label::new(None);
        toast_label.add_css_class("library-download-toast");
        toast_label.set_halign(Align::Center);
        toast_label.set_wrap(true);
        toast_label.set_justify(gtk4::Justification::Center);

        let toast_revealer = Revealer::new();
        toast_revealer.set_transition_type(RevealerTransitionType::Crossfade);
        toast_revealer.set_transition_duration(180);
        toast_revealer.set_reveal_child(false);
        toast_revealer.set_child(Some(&toast_label));
        root.append(&toast_revealer);

        let list_box = GtkBox::new(Orientation::Vertical, 6);
        list_box.add_css_class("library-downloads-list");

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&list_box)
            .build();
        root.append(&scrolled);

        let pulse_bars: Rc<RefCell<Vec<ProgressBar>>> = Rc::new(RefCell::new(Vec::new()));
        let pulse_timer_active = Rc::new(Cell::new(false));
        let rendered_order: Rc<RefCell<Vec<i64>>> = Rc::new(RefCell::new(Vec::new()));
        let rendered_cards: Rc<RefCell<HashMap<i64, RenderedDownloadCard>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let toast_gen = Rc::new(RefCell::new(0u64));

        // On-demand timer: only runs while downloads view is mapped and has indeterminate bars.
        let ensure_pulse_timer: Rc<dyn Fn()> = {
            let root_weak = root.downgrade();
            let pulse_bars = pulse_bars.clone();
            let pulse_timer_active = pulse_timer_active.clone();
            Rc::new(move || {
                if pulse_timer_active.get() || pulse_bars.borrow().is_empty() {
                    return;
                }
                pulse_timer_active.set(true);
                let root_weak = root_weak.clone();
                let pulse_bars = pulse_bars.clone();
                let active = pulse_timer_active.clone();
                glib::timeout_add_local(Duration::from_millis(80), move || {
                    let Some(root_w) = root_weak.upgrade() else {
                        active.set(false);
                        return glib::ControlFlow::Break;
                    };
                    if !root_w.is_mapped() || pulse_bars.borrow().is_empty() {
                        active.set(false);
                        return glib::ControlFlow::Break;
                    }
                    for bar in pulse_bars.borrow().iter() {
                        bar.pulse();
                    }
                    glib::ControlFlow::Continue
                });
            })
        };
        {
            let ensure_pulse_timer = ensure_pulse_timer.clone();
            root.connect_map(move |_| {
                ensure_pulse_timer();
            });
        }

        let show_toast: Rc<dyn Fn(&str)> = {
            let toast_label = toast_label.clone();
            let toast_revealer = toast_revealer.clone();
            let toast_gen = toast_gen.clone();
            Rc::new(move |text: &str| {
                toast_label.set_text(text);
                toast_revealer.set_reveal_child(true);
                let next_gen = *toast_gen.borrow() + 1;
                *toast_gen.borrow_mut() = next_gen;

                let revealer_weak = toast_revealer.downgrade();
                let toast_gen = toast_gen.clone();
                glib::timeout_add_local_once(Duration::from_millis(2600), move || {
                    if *toast_gen.borrow() == next_gen
                        && let Some(r) = revealer_weak.upgrade()
                    {
                        r.set_reveal_child(false);
                    }
                });
            })
        };

        let format_subtitle = {
            let dm = download_manager.clone();
            Rc::new(move |entry: &DownloadEntry| -> String {
                if entry.status == DownloadStatus::InProgress && dm.is_open_when_done(entry.id) {
                    return "Will be opened after download finishes".to_string();
                }
                match entry.status {
                    DownloadStatus::Completed => {
                        format_bytes(entry.total_bytes.max(entry.received_bytes))
                    }
                    DownloadStatus::InProgress => format_progress_subtitle(
                        entry.received_bytes,
                        entry.total_bytes,
                        dm.download_speed_bps(entry.id),
                    ),
                    DownloadStatus::Cancelled => "Cancelled".to_string(),
                    DownloadStatus::Failed => entry
                        .error_message
                        .clone()
                        .unwrap_or_else(|| "Failed".to_string()),
                }
            })
        };

        let rebuild_with_entries = {
            let list_box = list_box.clone();
            let pulse_bars = pulse_bars.clone();
            let rendered_order = rendered_order.clone();
            let rendered_cards = rendered_cards.clone();
            let dm = download_manager.clone();
            let format_subtitle = format_subtitle.clone();
            let show_toast = show_toast.clone();
            let ensure_pulse_timer = ensure_pulse_timer.clone();
            let root_weak = root.downgrade();
            Rc::new(move |entries: &[DownloadEntry]| {
                while let Some(child) = list_box.first_child() {
                    list_box.remove(&child);
                }
                pulse_bars.borrow_mut().clear();
                rendered_order.borrow_mut().clear();
                rendered_cards.borrow_mut().clear();

                if entries.is_empty() {
                    let empty = Label::new(Some("No downloads"));
                    empty.add_css_class("downloads-empty-label");
                    empty.set_halign(Align::Center);
                    empty.set_margin_top(28);
                    list_box.append(&empty);
                    return;
                }

                for entry in entries {
                    let card = GtkBox::new(Orientation::Vertical, 5);
                    card.add_css_class("library-download-card");

                    let top_row = GtkBox::new(Orientation::Horizontal, 6);
                    top_row.set_valign(Align::Center);

                    let text_col = GtkBox::new(Orientation::Vertical, 2);
                    text_col.set_hexpand(true);

                    let title = Label::new(Some(&entry.filename));
                    title.set_xalign(0.0);
                    title.set_ellipsize(pango::EllipsizeMode::End);
                    title.add_css_class("download-card-title");

                    let subtitle = Label::new(Some(&format_subtitle(entry)));
                    subtitle.set_xalign(0.0);
                    subtitle.set_ellipsize(pango::EllipsizeMode::End);
                    subtitle.add_css_class("download-card-subtitle");

                    text_col.append(&title);
                    text_col.append(&subtitle);
                    top_row.append(&text_col);

                    let actions = GtkBox::new(Orientation::Horizontal, 2);
                    actions.set_valign(Align::Center);

                    if entry.status.is_active() {
                        let cancel_btn = Button::from_icon_name("process-stop-symbolic");
                        cancel_btn.set_has_frame(false);
                        cancel_btn.set_tooltip_text(Some("Cancel"));
                        cancel_btn.add_css_class("download-action-btn");
                        let dm = dm.clone();
                        let id = entry.id;
                        cancel_btn.connect_clicked(move |_| dm.cancel_download(id));
                        actions.append(&cancel_btn);
                    }

                    let folder_btn = Button::from_icon_name("folder-open-symbolic");
                    folder_btn.set_has_frame(false);
                    folder_btn.set_tooltip_text(Some("Open File Location"));
                    folder_btn.add_css_class("download-action-btn");
                    {
                        let dm = dm.clone();
                        let id = entry.id;
                        folder_btn.connect_clicked(move |_| dm.open_folder(id));
                    }
                    actions.append(&folder_btn);

                    top_row.append(&actions);
                    card.append(&top_row);

                    let progress_bar = if entry.status.is_active() {
                        let bar = ProgressBar::new();
                        bar.set_hexpand(true);
                        bar.add_css_class("download-progress-bar");
                        if entry.total_bytes > 0 {
                            let frac = (entry.received_bytes as f64 / entry.total_bytes as f64)
                                .clamp(0.0, 1.0);
                            bar.set_fraction(frac);
                        } else {
                            bar.set_pulse_step(0.08);
                            pulse_bars.borrow_mut().push(bar.clone());
                        }
                        card.append(&bar);
                        Some(bar)
                    } else {
                        None
                    };

                    let click = GestureClick::new();
                    {
                        let dm = dm.clone();
                        let show_toast = show_toast.clone();
                        let subtitle = subtitle.clone();
                        let id = entry.id;
                        click.connect_released(move |_, _, _, _| {
                            if dm.open_file(id) == OpenFileOutcome::QueuedUntilFinished {
                                subtitle.set_text("Will be opened after download finishes");
                                show_toast("Will be opened after download finishes");
                            }
                        });
                    }
                    text_col.add_controller(click);

                    rendered_order.borrow_mut().push(entry.id);
                    rendered_cards.borrow_mut().insert(
                        entry.id,
                        RenderedDownloadCard {
                            status: entry.status,
                            had_total: entry.total_bytes > 0,
                            subtitle,
                            progress_bar,
                        },
                    );
                    list_box.append(&card);
                }
                if root_weak.upgrade().is_some_and(|r| r.is_mapped()) {
                    ensure_pulse_timer();
                }
            })
        };

        let rebuild: Rc<dyn Fn()> = {
            let dm = download_manager.clone();
            let search_entry = search_entry.clone();
            let rebuild_with_entries = rebuild_with_entries.clone();
            Rc::new(move || {
                let query = search_entry.text();
                let entries = dm.list_downloads(query.as_str(), 500);
                rebuild_with_entries(&entries);
            })
        };

        let sync_or_rebuild: Rc<dyn Fn()> = {
            let dm = download_manager.clone();
            let search_entry = search_entry.clone();
            let rendered_order = rendered_order.clone();
            let rendered_cards = rendered_cards.clone();
            let rebuild_with_entries = rebuild_with_entries.clone();
            let format_subtitle = format_subtitle.clone();
            Rc::new(move || {
                let query = search_entry.text();
                let entries = dm.list_downloads(query.as_str(), 500);
                let new_order: Vec<i64> = entries.iter().map(|e| e.id).collect();
                let structure_matches = *rendered_order.borrow() == new_order
                    && entries.iter().all(|e| {
                        rendered_cards.borrow().get(&e.id).is_some_and(|c| {
                            c.status == e.status && c.had_total == (e.total_bytes > 0)
                        })
                    });

                if !structure_matches {
                    rebuild_with_entries(&entries);
                    return;
                }

                let cards = rendered_cards.borrow();
                for entry in &entries {
                    if let Some(card) = cards.get(&entry.id) {
                        card.subtitle.set_text(&format_subtitle(entry));
                        if let Some(bar) = &card.progress_bar
                            && entry.total_bytes > 0
                        {
                            let frac = (entry.received_bytes as f64 / entry.total_bytes as f64)
                                .clamp(0.0, 1.0);
                            bar.set_fraction(frac);
                        }
                    }
                }
            })
        };

        {
            let rebuild = rebuild.clone();
            search_entry.connect_search_changed(move |_| {
                rebuild();
            });
        }

        {
            let dm = download_manager.clone();
            clear_btn.connect_clicked(move |_| {
                dm.clear_downloads();
            });
        }

        {
            let root_weak = root.downgrade();
            let sync_or_rebuild = sync_or_rebuild.clone();
            download_manager.subscribe(Rc::new(move || {
                if root_weak.upgrade().is_some() {
                    sync_or_rebuild();
                }
            }));
        }

        rebuild();
        (root, rebuild)
    }

    fn build_private_history_page() -> GtkBox {
        let root = GtkBox::new(Orientation::Vertical, 12);
        root.set_halign(Align::Center);
        root.set_valign(Align::Center);
        root.set_vexpand(true);
        root.set_margin_start(16);
        root.set_margin_end(16);

        let icon = Image::from_icon_name("document-open-recent-symbolic");
        icon.set_pixel_size(40);
        icon.set_halign(Align::Center);
        icon.add_css_class("private-history-empty-icon");

        let label = Label::new(Some("History isn't recorded in private tabs"));
        label.set_wrap(true);
        label.set_justify(gtk4::Justification::Center);
        label.set_halign(Align::Center);
        label.add_css_class("private-history-empty-label");

        root.append(&icon);
        root.append(&label);
        root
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
        search_entry.add_css_class("history-search");

        let clear_btn = Button::with_label("Clear");
        clear_btn.add_css_class("destructive-action");
        clear_btn.add_css_class("history-clear-btn");
        clear_btn.set_tooltip_text(Some("Clear History"));

        top_bar.append(&search_entry);
        top_bar.append(&clear_btn);
        root.append(&top_bar);

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = NoSelection::new(Some(store.clone()));
        let factory = SignalListItemFactory::new();
        let next_row_id = Rc::new(Cell::new(0u64));
        let cancellables: Rc<RefCell<HashMap<String, gio::Cancellable>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let row_entries: Rc<RefCell<HashMap<String, HistoryEntry>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let refresh_cb: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));

        {
            let next_row_id = next_row_id.clone();
            let row_entries = row_entries.clone();
            let db = db.clone();
            let refresh_cb = refresh_cb.clone();
            factory.connect_setup(move |_, obj| {
                let Some(list_item) = obj.downcast_ref::<ListItem>() else {
                    return;
                };

                let wrapper = GtkBox::new(Orientation::Vertical, 0);

                // 1. Date header
                let date_lbl = Label::new(None);
                date_lbl.set_halign(Align::Center);
                date_lbl.set_xalign(0.5);
                date_lbl.add_css_class("history-date-header");
                date_lbl.set_visible(false);

                // 2. Vertical time-gap line (> 1h apart)
                let gap_box = GtkBox::new(Orientation::Vertical, 0);
                gap_box.set_halign(Align::Center);
                gap_box.add_css_class("history-time-gap");
                let gap_line = GtkBox::new(Orientation::Vertical, 0);
                gap_line.set_size_request(2, 16);
                gap_line.set_halign(Align::Center);
                gap_line.add_css_class("history-time-gap-line");
                gap_box.append(&gap_line);
                gap_box.set_visible(false);

                // 3. History card
                let card_box = GtkBox::new(Orientation::Vertical, 4);
                let row_id = next_row_id.get();
                next_row_id.set(row_id + 1);
                card_box.set_widget_name(&row_id.to_string());
                card_box.add_css_class("history-card");

                let header_row = GtkBox::new(Orientation::Horizontal, 6);
                let favicon_img = Image::from_icon_name("web-browser-symbolic");
                favicon_img.set_pixel_size(16);
                favicon_img.set_valign(Align::Center);
                favicon_img.add_css_class("history-card-favicon");

                let title_lbl = Label::new(None);
                title_lbl.set_xalign(0.0);
                title_lbl.set_hexpand(true);
                title_lbl.set_ellipsize(pango::EllipsizeMode::End);
                title_lbl.add_css_class("history-card-title");

                header_row.append(&favicon_img);
                header_row.append(&title_lbl);

                let meta_box = GtkBox::new(Orientation::Horizontal, 8);
                let url_lbl = Label::new(None);
                url_lbl.set_xalign(0.0);
                url_lbl.set_hexpand(true);
                url_lbl.set_ellipsize(pango::EllipsizeMode::End);
                url_lbl.add_css_class("dim-label");
                url_lbl.add_css_class("history-card-url");

                let time_lbl = Label::new(None);
                time_lbl.add_css_class("dim-label");
                time_lbl.add_css_class("history-card-time");

                meta_box.append(&url_lbl);
                meta_box.append(&time_lbl);
                card_box.append(&header_row);
                card_box.append(&meta_box);
                card_box.set_visible(false);

                // Right-click context menu on history card
                let right_click = GestureClick::new();
                right_click.set_button(gdk::BUTTON_SECONDARY);
                {
                    let card_weak = card_box.downgrade();
                    let row_entries = row_entries.clone();
                    let db = db.clone();
                    let refresh_cb = refresh_cb.clone();
                    right_click.connect_pressed(move |gesture, _, x, y| {
                        let Some(card) = card_weak.upgrade() else {
                            return;
                        };
                        let key = card.widget_name().to_string();
                        let Some(entry) = row_entries.borrow().get(&key).cloned() else {
                            return;
                        };
                        gesture.set_state(gtk4::EventSequenceState::Claimed);

                        let popover = Popover::new();
                        popover.set_has_arrow(false);
                        popover.add_css_class("history-context-popover");
                        popover.set_parent(&card);
                        popover.set_pointing_to(Some(&gdk::Rectangle::new(
                            x as i32, y as i32, 1, 1,
                        )));

                        let menu_box = GtkBox::new(Orientation::Vertical, 2);
                        let delete_entry_btn = Button::with_label("Delete entry");
                        delete_entry_btn.add_css_class("flat");
                        delete_entry_btn.add_css_class("history-context-btn");

                        let delete_site_btn = Button::with_label("Delete all site data");
                        delete_site_btn.add_css_class("flat");
                        delete_site_btn.add_css_class("history-context-btn");
                        delete_site_btn.add_css_class("destructive-action");

                        menu_box.append(&delete_entry_btn);
                        menu_box.append(&delete_site_btn);
                        popover.set_child(Some(&menu_box));

                        let pop_close = popover.clone();
                        popover.connect_closed(move |_| {
                            pop_close.unparent();
                        });
                        let animator = PopoverAnimator::new(&popover);

                        {
                            let animator = animator.clone();
                            let db = db.clone();
                            let refresh_cb = refresh_cb.clone();
                            let entry_id = entry.id;
                            delete_entry_btn.connect_clicked(move |_| {
                                if let Err(err) = db.delete_history_entry(entry_id) {
                                    eprintln!("Failed to delete history entry: {err}");
                                }
                                let refresh_cb = refresh_cb.clone();
                                animator.popdown_then(move || {
                                    if let Some(cb) = refresh_cb.borrow().as_ref() {
                                        cb();
                                    }
                                });
                            });
                        }

                        {
                            let animator = animator.clone();
                            let entry_url = entry.url.clone();
                            delete_site_btn.connect_clicked(move |_| {
                                site_data::remove_site_data_for_url(&entry_url);
                                favicon::remove_cached_favicon(&entry_url);
                                animator.popdown();
                            });
                        }

                        animator.popup();
                    });
                }
                card_box.add_controller(right_click);

                // 4. Empty state label
                let empty_lbl = Label::new(Some("No history entries"));
                empty_lbl.set_halign(Align::Center);
                empty_lbl.set_margin_top(24);
                empty_lbl.set_margin_bottom(24);
                empty_lbl.add_css_class("dim-label");
                empty_lbl.set_visible(false);

                wrapper.append(&date_lbl);
                wrapper.append(&gap_box);
                wrapper.append(&card_box);
                wrapper.append(&empty_lbl);
                list_item.set_child(Some(&wrapper));
            });
        }

        {
            let cancellables = cancellables.clone();
            let row_entries = row_entries.clone();
            factory.connect_bind(move |_, obj| {
                let Some(list_item) = obj.downcast_ref::<ListItem>() else {
                    return;
                };
                let Some(boxed) = list_item
                    .item()
                    .and_then(|i| i.downcast::<glib::BoxedAnyObject>().ok())
                else {
                    return;
                };
                let Some(wrapper) = list_item.child().and_then(|c| c.downcast::<GtkBox>().ok())
                else {
                    return;
                };

                let date_lbl = wrapper.first_child().and_downcast::<Label>().unwrap();
                let gap_box = date_lbl.next_sibling().and_downcast::<GtkBox>().unwrap();
                let card_box = gap_box.next_sibling().and_downcast::<GtkBox>().unwrap();
                let empty_lbl = card_box.next_sibling().and_downcast::<Label>().unwrap();

                date_lbl.set_visible(false);
                gap_box.set_visible(false);
                card_box.set_visible(false);
                empty_lbl.set_visible(false);

                let row_key = card_box.widget_name().to_string();
                row_entries.borrow_mut().remove(&row_key);
                if let Some(prev) = cancellables.borrow_mut().remove(&row_key) {
                    prev.cancel();
                }

                let item = boxed.borrow::<HistoryTimelineItem>();
                match &*item {
                    HistoryTimelineItem::DateHeader(label) => {
                        date_lbl.set_text(label);
                        date_lbl.set_visible(true);
                        list_item.set_activatable(false);
                        list_item.set_selectable(false);
                    }
                    HistoryTimelineItem::TimeGap => {
                        gap_box.set_visible(true);
                        list_item.set_activatable(false);
                        list_item.set_selectable(false);
                    }
                    HistoryTimelineItem::Entry(entry) => {
                        row_entries
                            .borrow_mut()
                            .insert(row_key.clone(), entry.clone());
                        let header_row = card_box.first_child().and_downcast::<GtkBox>().unwrap();
                        let favicon_img = header_row.first_child().and_downcast::<Image>().unwrap();
                        let title_lbl = favicon_img.next_sibling().and_downcast::<Label>().unwrap();
                        let meta_box = header_row.next_sibling().and_downcast::<GtkBox>().unwrap();
                        let url_lbl = meta_box.first_child().and_downcast::<Label>().unwrap();
                        let time_lbl = url_lbl.next_sibling().and_downcast::<Label>().unwrap();

                        if let Some(cached) = favicon::cached_favicon(&entry.url) {
                            favicon_img.set_paintable(Some(&cached));
                        } else {
                            favicon_img.set_icon_name(Some("web-browser-symbolic"));
                            if let Some(favicon_db) = webkit6::NetworkSession::default()
                                .and_then(|s| s.website_data_manager())
                                .and_then(|dm| dm.favicon_database())
                            {
                                let cancellable = gio::Cancellable::new();
                                cancellables
                                    .borrow_mut()
                                    .insert(row_key, cancellable.clone());
                                let cancellable_check = cancellable.clone();
                                let favicon_img_ref = favicon_img.clone();
                                let entry_url = entry.url.clone();
                                favicon_db.favicon(&entry.url, Some(&cancellable), move |res| {
                                    if cancellable_check.is_cancelled() {
                                        return;
                                    }
                                    if let Ok(texture) = res {
                                        favicon::cache_favicon(&entry_url, &texture);
                                        favicon_img_ref.set_paintable(Some(&texture));
                                    }
                                });
                            }
                        }

                        let display_title = if entry.title.is_empty() {
                            entry.url.as_str()
                        } else {
                            entry.title.as_str()
                        };
                        title_lbl.set_text(display_title);
                        url_lbl.set_text(&entry.url);

                        let time_str = glib::DateTime::from_unix_local(entry.visited_at)
                            .and_then(|dt| dt.format("%H:%M"))
                            .map(|s| s.to_string())
                            .unwrap_or_default();
                        time_lbl.set_text(&time_str);

                        card_box.set_visible(true);
                        list_item.set_activatable(true);
                        list_item.set_selectable(false);
                    }
                    HistoryTimelineItem::Empty => {
                        empty_lbl.set_visible(true);
                        list_item.set_activatable(false);
                        list_item.set_selectable(false);
                    }
                }
            });
        }

        {
            let cancellables = cancellables.clone();
            let row_entries = row_entries.clone();
            factory.connect_unbind(move |_, obj| {
                let Some(list_item) = obj.downcast_ref::<ListItem>() else {
                    return;
                };
                let Some(wrapper) = list_item.child().and_then(|c| c.downcast::<GtkBox>().ok())
                else {
                    return;
                };
                if let Some(card_box) = wrapper
                    .first_child()
                    .and_then(|w| w.next_sibling())
                    .and_then(|w| w.next_sibling())
                    .and_then(|w| w.downcast::<GtkBox>().ok())
                {
                    let row_key = card_box.widget_name().to_string();
                    row_entries.borrow_mut().remove(&row_key);
                    if let Some(prev) = cancellables.borrow_mut().remove(&row_key) {
                        prev.cancel();
                    }
                }
            });
        }

        let list_view = ListView::new(Some(selection), Some(factory));
        list_view.set_single_click_activate(true);
        list_view.add_css_class("history-list");

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vexpand(true)
            .child(&list_view)
            .build();

        let fade = GtkBox::new(Orientation::Vertical, 0);
        fade.set_valign(Align::End);
        fade.set_halign(Align::Fill);
        fade.set_height_request(67);
        fade.set_can_target(false);
        fade.add_css_class("history-list-fade");

        let list_overlay = Overlay::new();
        list_overlay.set_vexpand(true);
        list_overlay.set_child(Some(&scrolled));
        list_overlay.add_overlay(&fade);
        root.append(&list_overlay);

        {
            let vadj = scrolled.vadjustment();
            let update_fade = {
                let fade = fade.clone();
                move |adj: &gtk4::Adjustment| {
                    let remaining = (adj.upper() - adj.page_size() - adj.value()).max(0.0);
                    let opacity = (remaining / 48.0).clamp(0.0, 1.0);
                    fade.set_opacity(opacity);
                }
            };
            update_fade(&vadj);
            let update_val = update_fade.clone();
            vadj.connect_value_changed(move |adj| update_val(adj));
            vadj.connect_changed(move |adj| update_fade(adj));
        }

        let populate = {
            let db = db.clone();
            let store = store.clone();
            Rc::new(move |query: &str| {
                store.remove_all();
                let entries = match db.search_history(query, 500) {
                    Ok(e) => e,
                    Err(err) => {
                        eprintln!("Failed to query history: {err}");
                        return;
                    }
                };

                let items = build_history_timeline_items(entries);
                let objects: Vec<glib::BoxedAnyObject> =
                    items.into_iter().map(glib::BoxedAnyObject::new).collect();
                store.extend_from_slice(&objects);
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
            let clear_btn_ref = clear_btn.clone();
            clear_btn.connect_clicked(move |_| {
                let parent = clear_btn_ref
                    .root()
                    .and_then(|r| r.downcast::<Window>().ok());
                let on_cleared: Rc<dyn Fn()> = {
                    let populate = populate.clone();
                    let search_entry = search_entry.clone();
                    Rc::new(move || populate(search_entry.text().as_str()))
                };
                clear_data_dialog::show_clear_data_dialog(
                    parent.as_ref(),
                    db.clone(),
                    on_cleared,
                );
            });
        }

        {
            let store = store.clone();
            list_view.connect_activate(move |_, pos| {
                if let Some(obj) = store.item(pos)
                    && let Ok(boxed) = obj.downcast::<glib::BoxedAnyObject>()
                {
                    let item = boxed.borrow::<HistoryTimelineItem>();
                    if let HistoryTimelineItem::Entry(entry) = &*item {
                        on_open_url(&entry.url);
                    }
                }
            });
        }

        let refresh: Rc<dyn Fn()> = {
            let populate = populate;
            let search_entry = search_entry;
            Rc::new(move || populate(search_entry.text().as_str()))
        };
        *refresh_cb.borrow_mut() = Some(refresh.clone());

        (root, refresh)
    }

    fn build_settings_page(
        db: Database,
        current_settings: Rc<RefCell<AppSettings>>,
        webkit_settings: WebKitSettings,
        adblock: AdblockManager,
        updater: UpdateManager,
        app: gtk4::Application,
        on_layout_changed: Rc<dyn Fn(TabLayoutMode)>,
        on_blur_changed: Rc<dyn Fn(bool)>,
        on_itp_changed: Rc<dyn Fn(bool)>,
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

        let inner = GtkBox::new(Orientation::Vertical, 14);
        inner.set_margin_top(6);
        inner.set_margin_bottom(12);
        inner.set_margin_end(4);

        let snapshot = current_settings.borrow().clone();

        let make_section = |title: &str| -> (GtkBox, GtkBox) {
            let section = GtkBox::new(Orientation::Vertical, 6);
            let header = Label::new(Some(title));
            header.set_halign(Align::Start);
            header.add_css_class("settings-section-title");
            let card = GtkBox::new(Orientation::Vertical, 0);
            card.add_css_class("settings-group");
            section.append(&header);
            section.append(&card);
            (section, card)
        };

        let make_separator = || -> Separator {
            let sep = Separator::new(Orientation::Horizontal);
            sep.add_css_class("settings-separator");
            sep
        };

        let make_dropdown_row =
            |title: &str, options: &[&str], selected: usize| -> (GtkBox, DropDown) {
                let row = GtkBox::new(Orientation::Vertical, 5);
                row.add_css_class("settings-row");
                let label = Label::new(Some(title));
                label.set_halign(Align::Start);
                let dropdown = DropDown::from_strings(options);
                dropdown.set_selected(selected as u32);
                dropdown.set_hexpand(true);
                row.append(&label);
                row.append(&dropdown);
                (row, dropdown)
            };

        let make_switch_row = |title: &str,
                               subtitle: Option<&str>,
                               active: bool,
                               tooltip: Option<&str>|
         -> (GtkBox, Switch) {
            let row = GtkBox::new(Orientation::Horizontal, 10);
            row.add_css_class("settings-row");
            let label_box = GtkBox::new(Orientation::Vertical, 1);
            label_box.set_halign(Align::Start);
            label_box.set_valign(Align::Center);
            label_box.set_hexpand(true);
            let label = Label::new(Some(title));
            label.set_halign(Align::Start);
            label.set_wrap(true);
            label.set_xalign(0.0);
            label_box.append(&label);
            if let Some(sub) = subtitle {
                let sub_label = Label::new(Some(sub));
                sub_label.set_halign(Align::Start);
                sub_label.set_wrap(true);
                sub_label.set_xalign(0.0);
                sub_label.add_css_class("dim-label");
                sub_label.add_css_class("caption");
                label_box.append(&sub_label);
            }
            let switch = Switch::new();
            switch.set_active(active);
            switch.set_halign(Align::End);
            switch.set_valign(Align::Center);
            if let Some(tip) = tooltip {
                label.set_tooltip_text(Some(tip));
                switch.set_tooltip_text(Some(tip));
            }
            row.append(&label_box);
            row.append(&switch);
            (row, switch)
        };

        // --- General ---
        let (general_section, general_card) = make_section("General");

        let home_names: Vec<&str> = HOMEPAGE_OPTIONS.iter().map(|(name, _)| *name).collect();
        let home_idx = HOMEPAGE_OPTIONS
            .iter()
            .position(|(_, url)| *url == snapshot.homepage)
            .unwrap_or(0);
        let (home_row, home_dropdown) = make_dropdown_row("Homepage", &home_names, home_idx);

        let search_names: Vec<&str> = SEARCH_OPTIONS.iter().map(|(name, _)| *name).collect();
        let search_idx = SEARCH_OPTIONS
            .iter()
            .position(|(_, tmpl)| *tmpl == snapshot.search_engine)
            .unwrap_or(0);
        let (search_row, search_dropdown) =
            make_dropdown_row("Search Engine", &search_names, search_idx);

        let (suggestions_row, suggestions_switch) = make_switch_row(
            "Search Suggestions",
            None,
            snapshot.enable_search_suggestions,
            None,
        );
        let (session_row, session_switch) =
            make_switch_row("Session Restore", None, snapshot.session_restore, None);

        let default_browser_row = GtkBox::new(Orientation::Horizontal, 10);
        default_browser_row.add_css_class("settings-row");
        let db_label_box = GtkBox::new(Orientation::Vertical, 1);
        db_label_box.set_halign(Align::Start);
        db_label_box.set_valign(Align::Center);
        db_label_box.set_hexpand(true);
        let db_title = Label::new(Some("Default Browser"));
        db_title.set_halign(Align::Start);
        let db_subtitle = Label::new(None);
        db_subtitle.set_halign(Align::Start);
        db_subtitle.set_wrap(true);
        db_subtitle.set_xalign(0.0);
        db_subtitle.add_css_class("dim-label");
        db_subtitle.add_css_class("caption");
        db_label_box.append(&db_title);
        db_label_box.append(&db_subtitle);
        let db_btn = Button::with_label("Set as Default");
        db_btn.set_halign(Align::End);
        db_btn.set_valign(Align::Center);
        default_browser_row.append(&db_label_box);
        default_browser_row.append(&db_btn);

        let update_default_browser_ui = {
            let subtitle = db_subtitle.clone();
            let btn = db_btn.clone();
            Rc::new(move |is_default: bool| {
                if is_default {
                    subtitle.set_text("Broski is your default browser");
                    btn.set_label("Default");
                    btn.set_sensitive(false);
                } else {
                    subtitle.set_text("Not set as default browser");
                    btn.set_label("Set as Default");
                    btn.set_sensitive(true);
                }
            })
        };
        update_default_browser_ui(default_browser::is_default_browser());
        {
            let update_ui = update_default_browser_ui.clone();
            let subtitle = db_subtitle.clone();
            let app_for_db = app.clone();
            db_btn.connect_clicked(move |_| match default_browser::set_as_default_browser() {
                Ok(()) => {
                    default_browser::withdraw_default_browser_notification(&app_for_db);
                    update_ui(true);
                }
                Err(err) => {
                    subtitle.set_text(&err);
                }
            });
        }

        general_card.append(&home_row);
        general_card.append(&make_separator());
        general_card.append(&search_row);
        general_card.append(&make_separator());
        general_card.append(&suggestions_row);
        general_card.append(&make_separator());
        general_card.append(&session_row);
        general_card.append(&make_separator());
        general_card.append(&default_browser_row);

        // --- Appearance ---
        let (appearance_section, appearance_card) = make_section("Appearance");

        let theme_names: Vec<&str> = THEME_OPTIONS.iter().map(|(name, _)| *name).collect();
        let theme_idx = THEME_OPTIONS
            .iter()
            .position(|(_, mode)| *mode == snapshot.theme)
            .unwrap_or(0);
        let (theme_row, theme_dropdown) = make_dropdown_row("Theme", &theme_names, theme_idx);

        let layout_names: Vec<&str> = LAYOUT_OPTIONS.iter().map(|(name, _)| *name).collect();
        let layout_idx = LAYOUT_OPTIONS
            .iter()
            .position(|(_, mode)| *mode == snapshot.tab_layout)
            .unwrap_or(0);
        let (layout_row, layout_dropdown) =
            make_dropdown_row("Tab Layout", &layout_names, layout_idx);

        let (blur_row, blur_switch) = make_switch_row(
            "Window Blur",
            Some("Experimental"),
            snapshot.enable_blur,
            Some("Frosted glass chrome using compositor blur (ext-background-effect-v1)"),
        );

        appearance_card.append(&theme_row);
        appearance_card.append(&make_separator());
        appearance_card.append(&layout_row);
        appearance_card.append(&make_separator());
        appearance_card.append(&blur_row);

        // --- Privacy ---
        let (privacy_section, privacy_card) = make_section("Privacy");

        let (adblock_row, adblock_switch) = make_switch_row(
            "Ad & Tracker Blocking",
            None,
            snapshot.enable_adblock,
            None,
        );

        let adblock_box = GtkBox::new(Orientation::Horizontal, 8);
        adblock_box.add_css_class("settings-subrow");
        let adblock_status_label = Label::new(Some(&adblock.status().label()));
        adblock_status_label.set_halign(Align::Start);
        adblock_status_label.set_hexpand(true);
        adblock_status_label.set_ellipsize(pango::EllipsizeMode::End);
        adblock_status_label.add_css_class("dim-label");
        adblock_status_label.add_css_class("caption");
        let adblock_update_btn = Button::with_label("Update Lists");
        adblock_update_btn.set_valign(Align::Center);
        adblock_update_btn.set_halign(Align::End);
        adblock_box.append(&adblock_status_label);
        adblock_box.append(&adblock_update_btn);

        let adblock_revealer = Revealer::new();
        adblock_revealer.set_transition_type(RevealerTransitionType::SlideDown);
        adblock_revealer.set_transition_duration(180);
        adblock_revealer.set_reveal_child(snapshot.enable_adblock);
        adblock_revealer.set_child(Some(&adblock_box));

        {
            let status_lbl = adblock_status_label.clone();
            let update_btn = adblock_update_btn.clone();
            adblock.connect_status_changed(move |st| {
                status_lbl.set_text(&st.label());
                update_btn.set_sensitive(!matches!(
                    st,
                    crate::browser::adblock::AdblockStatus::Updating
                ));
            });
        }
        {
            let adblock_for_btn = adblock.clone();
            adblock_update_btn.connect_clicked(move |_| {
                adblock_for_btn.force_update();
            });
        }

        let (itp_row, itp_switch) = make_switch_row(
            "Tracking Prevention",
            Some("Intelligent Tracking Prevention (ITP)"),
            snapshot.enable_itp,
            None,
        );

        privacy_card.append(&adblock_row);
        privacy_card.append(&adblock_revealer);
        privacy_card.append(&make_separator());
        privacy_card.append(&itp_row);

        // --- Performance ---
        let (perf_section, perf_card) = make_section("Performance");

        let (memory_saver_row, memory_saver_switch) = make_switch_row(
            "Memory Saver",
            Some("Sleeps idle background tabs to free RAM"),
            snapshot.memory_saver,
            None,
        );

        let memory_saver_box = GtkBox::new(Orientation::Vertical, 4);
        memory_saver_box.add_css_class("settings-subrow");

        let slider_header = GtkBox::new(Orientation::Horizontal, 8);
        let aggression_title = Label::new(Some("Aggression"));
        aggression_title.set_halign(Align::Start);
        aggression_title.set_hexpand(true);
        aggression_title.add_css_class("dim-label");
        aggression_title.add_css_class("caption");

        let aggression_value = Label::new(Some(memory_saver_label(snapshot.memory_saver_level)));
        aggression_value.set_halign(Align::End);
        aggression_value.add_css_class("dim-label");
        aggression_value.add_css_class("caption");

        slider_header.append(&aggression_title);
        slider_header.append(&aggression_value);

        let memory_saver_scale = Scale::with_range(
            Orientation::Horizontal,
            0.0,
            (MEMORY_SAVER_LEVELS.len() - 1) as f64,
            1.0,
        );
        memory_saver_scale.set_digits(0);
        memory_saver_scale.set_round_digits(0);
        memory_saver_scale.set_draw_value(false);
        memory_saver_scale.set_hexpand(true);
        memory_saver_scale.set_value(snapshot.memory_saver_level.min(4) as f64);
        crate::ui::disable_scale_scroll(&memory_saver_scale);
        for &(step, _, _) in MEMORY_SAVER_LEVELS {
            memory_saver_scale.add_mark(step as f64, gtk4::PositionType::Bottom, None);
        }

        memory_saver_box.append(&slider_header);
        memory_saver_box.append(&memory_saver_scale);

        let memory_saver_revealer = Revealer::new();
        memory_saver_revealer.set_transition_type(RevealerTransitionType::SlideDown);
        memory_saver_revealer.set_transition_duration(180);
        memory_saver_revealer.set_reveal_child(snapshot.memory_saver);
        memory_saver_revealer.set_child(Some(&memory_saver_box));

        perf_card.append(&memory_saver_row);
        perf_card.append(&memory_saver_revealer);

        // --- Advanced ---
        let (advanced_section, advanced_card) = make_section("Advanced");

        let (js_row, js_switch) =
            make_switch_row("JavaScript", None, snapshot.enable_javascript, None);
        let (dev_row, dev_switch) = make_switch_row(
            "Developer Extras",
            None,
            snapshot.enable_developer_extras,
            None,
        );

        advanced_card.append(&js_row);
        advanced_card.append(&make_separator());
        advanced_card.append(&dev_row);

        // --- About / Updater ---
        let updater_card = GtkBox::new(Orientation::Vertical, 0);
        updater_card.add_css_class("settings-group");
        updater_card.add_css_class("updater-card");

        let updater_body = GtkBox::new(Orientation::Vertical, 6);
        updater_body.set_halign(Align::Center);
        updater_body.set_valign(Align::Center);
        updater_body.add_css_class("updater-card-body");

        let logo_img = Image::from_icon_name("io.github.akshdzn.broski");
        logo_img.set_pixel_size(56);
        logo_img.set_halign(Align::Center);
        logo_img.add_css_class("updater-logo");

        let app_name_label = Label::new(Some("Broski"));
        app_name_label.set_halign(Align::Center);
        app_name_label.add_css_class("updater-title");

        let version_label = Label::new(Some(&format!("v {CURRENT_VERSION}")));
        version_label.set_halign(Align::Center);
        version_label.add_css_class("dim-label");
        version_label.add_css_class("caption");

        let updater_status_label = Label::new(None);
        updater_status_label.set_halign(Align::Center);
        updater_status_label.set_justify(gtk4::Justification::Center);
        updater_status_label.set_wrap(true);
        updater_status_label.set_max_width_chars(28);
        updater_status_label.add_css_class("dim-label");
        updater_status_label.add_css_class("caption");
        updater_status_label.set_margin_top(2);
        updater_status_label.set_visible(false);

        let updater_btn_content = GtkBox::new(Orientation::Horizontal, 6);
        updater_btn_content.set_halign(Align::Center);
        let updater_btn_icon = Image::from_icon_name("view-refresh-symbolic");
        updater_btn_icon.set_pixel_size(14);
        let updater_btn_label = Label::new(Some("Check for Updates"));
        updater_btn_content.append(&updater_btn_icon);
        updater_btn_content.append(&updater_btn_label);

        let updater_btn = Button::new();
        updater_btn.set_child(Some(&updater_btn_content));
        updater_btn.set_halign(Align::Center);
        updater_btn.add_css_class("updater-check-btn");

        let updater_btn_progress = ProgressBar::new();
        updater_btn_progress.set_valign(Align::End);
        updater_btn_progress.set_halign(Align::Fill);
        updater_btn_progress.set_hexpand(true);
        updater_btn_progress.set_can_target(false);
        updater_btn_progress.set_visible(false);
        updater_btn_progress.add_css_class("url-progress-bar");
        updater_btn_progress.add_css_class("updater-btn-progress");

        let updater_btn_overlay = Overlay::new();
        updater_btn_overlay.set_halign(Align::Center);
        updater_btn_overlay.set_margin_top(6);
        updater_btn_overlay.set_overflow(Overflow::Hidden);
        updater_btn_overlay.add_css_class("updater-btn-overlay");
        updater_btn_overlay.set_child(Some(&updater_btn));
        updater_btn_overlay.add_overlay(&updater_btn_progress);

        updater_body.append(&logo_img);
        updater_body.append(&app_name_label);
        updater_body.append(&version_label);
        updater_body.append(&updater_status_label);
        updater_body.append(&updater_btn_overlay);

        let (check_updates_row, check_updates_switch) = make_switch_row(
            "Check for Updates",
            None,
            snapshot.check_updates_on_startup,
            Some("Check for new releases on startup and show a notification"),
        );

        updater_card.append(&updater_body);
        updater_card.append(&make_separator());
        updater_card.append(&check_updates_row);

        let render_updater_status = {
            let status_lbl = updater_status_label.clone();
            let btn = updater_btn.clone();
            let btn_icon = updater_btn_icon.clone();
            let btn_label = updater_btn_label.clone();
            let btn_progress = updater_btn_progress.clone();
            Rc::new(move |st: &UpdateStatus| {
                match st.label() {
                    Some(text) => {
                        status_lbl.set_text(&text);
                        status_lbl.set_visible(true);
                    }
                    None => {
                        status_lbl.set_visible(false);
                    }
                }

                btn.remove_css_class("updater-accent-btn");
                btn_progress.set_visible(false);

                match st {
                    UpdateStatus::Idle | UpdateStatus::UpToDate | UpdateStatus::NoReleases => {
                        btn.set_sensitive(true);
                        btn_icon.set_icon_name(Some("view-refresh-symbolic"));
                        btn_icon.set_visible(true);
                        btn_label.set_text("Check for Updates");
                    }
                    UpdateStatus::Checking => {
                        btn.set_sensitive(false);
                        btn_icon.set_icon_name(Some("view-refresh-symbolic"));
                        btn_icon.set_visible(true);
                        btn_label.set_text("Checking...");
                    }
                    UpdateStatus::UpdateAvailable(_) => {
                        btn.set_sensitive(true);
                        btn.add_css_class("updater-accent-btn");
                        btn_icon.set_icon_name(Some("folder-download-symbolic"));
                        btn_icon.set_visible(true);
                        btn_label.set_text("Download and Install Update");
                    }
                    UpdateStatus::Downloading {
                        received, total, ..
                    } => {
                        btn.set_sensitive(false);
                        btn.add_css_class("updater-accent-btn");
                        btn_icon.set_icon_name(Some("folder-download-symbolic"));
                        btn_icon.set_visible(true);
                        if *total > 0 {
                            let frac = (*received as f64 / *total as f64).clamp(0.0, 1.0);
                            btn_progress.set_fraction(frac);
                            btn_label.set_text(&format!("Downloading... {:.0}%", frac * 100.0));
                        } else {
                            btn_progress.pulse();
                            btn_label.set_text("Downloading...");
                        }
                        btn_progress.set_visible(true);
                    }
                    UpdateStatus::Installing { .. } => {
                        btn.set_sensitive(false);
                        btn.add_css_class("updater-accent-btn");
                        btn_icon.set_visible(false);
                        btn_label.set_text("Installing...");
                    }
                    UpdateStatus::Installed { .. } => {
                        btn.set_sensitive(false);
                        btn_icon.set_visible(false);
                        btn_label.set_text("Restart to Apply");
                    }
                    UpdateStatus::Error(_) => {
                        btn.set_sensitive(true);
                        btn_icon.set_icon_name(Some("view-refresh-symbolic"));
                        btn_icon.set_visible(true);
                        btn_label.set_text("Retry");
                    }
                }
            })
        };

        render_updater_status(&updater.status());
        {
            let render = render_updater_status.clone();
            updater.connect_status_changed(move |st| {
                render(st);
            });
        }
        {
            let updater_for_btn = updater.clone();
            let app_for_btn = app.clone();
            updater_btn.connect_clicked(move |_| match updater_for_btn.status() {
                UpdateStatus::UpdateAvailable(info) => {
                    updater_for_btn.download_and_install(info);
                }
                UpdateStatus::Checking
                | UpdateStatus::Downloading { .. }
                | UpdateStatus::Installing { .. }
                | UpdateStatus::Installed { .. } => {}
                _ => {
                    updater_for_btn.check_for_updates(Some(app_for_btn.clone()));
                }
            });
        }

        inner.append(&general_section);
        inner.append(&appearance_section);
        inner.append(&privacy_section);
        inner.append(&perf_section);
        inner.append(&advanced_section);
        inner.append(&updater_card);

        let apply_and_save: Rc<dyn Fn()> = {
            let home_dropdown = home_dropdown.clone();
            let search_dropdown = search_dropdown.clone();
            let theme_dropdown = theme_dropdown.clone();
            let layout_dropdown = layout_dropdown.clone();
            let js_switch = js_switch.clone();
            let dev_switch = dev_switch.clone();
            let suggestions_switch = suggestions_switch.clone();
            let session_switch = session_switch.clone();
            let memory_saver_switch = memory_saver_switch.clone();
            let memory_saver_scale = memory_saver_scale.clone();
            let blur_switch = blur_switch.clone();
            let adblock_switch = adblock_switch.clone();
            let itp_switch = itp_switch.clone();
            let check_updates_switch = check_updates_switch.clone();
            let adblock_revealer = adblock_revealer.clone();
            let adblock = adblock.clone();
            let aggression_value = aggression_value.clone();
            let memory_saver_revealer = memory_saver_revealer.clone();
            Rc::new(move || {
                let h_idx = home_dropdown.selected() as usize;
                let s_idx = search_dropdown.selected() as usize;
                let t_idx = theme_dropdown.selected() as usize;
                let l_idx = layout_dropdown.selected() as usize;
                let theme = THEME_OPTIONS.get(t_idx).unwrap_or(&THEME_OPTIONS[0]).1;
                let tab_layout = LAYOUT_OPTIONS.get(l_idx).unwrap_or(&LAYOUT_OPTIONS[0]).1;
                let memory_saver = memory_saver_switch.is_active();
                let enable_blur = blur_switch.is_active();
                let enable_adblock = adblock_switch.is_active();
                let enable_itp = itp_switch.is_active();
                let memory_saver_level = memory_saver_scale
                    .value()
                    .round()
                    .clamp(0.0, (MEMORY_SAVER_LEVELS.len() - 1) as f64)
                    as u8;
                aggression_value.set_text(memory_saver_label(memory_saver_level));
                memory_saver_revealer.set_reveal_child(memory_saver);
                adblock_revealer.set_reveal_child(enable_adblock);

                let prev = current_settings.borrow().clone();
                let prev_layout = prev.tab_layout;
                let prev_blur = prev.enable_blur;
                let prev_adblock = prev.enable_adblock;
                let prev_itp = prev.enable_itp;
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
                    enable_search_suggestions: suggestions_switch.is_active(),
                    session_restore: session_switch.is_active(),
                    memory_saver,
                    memory_saver_level,
                    enable_blur,
                    enable_adblock,
                    enable_itp,
                    check_updates_on_startup: check_updates_switch.is_active(),
                    ..prev
                };

                if let Err(err) = db.save_settings(&updated) {
                    eprintln!("Failed to save settings: {err}");
                }

                apply_theme(updated.theme);
                webkit_settings.set_enable_javascript(updated.enable_javascript);
                webkit_settings.set_enable_developer_extras(updated.enable_developer_extras);
                webkit_settings.set_enable_page_cache(!updated.memory_saver);
                *current_settings.borrow_mut() = updated;

                if tab_layout != prev_layout {
                    on_layout_changed(tab_layout);
                }
                if enable_blur != prev_blur {
                    on_blur_changed(enable_blur);
                }
                if enable_adblock != prev_adblock {
                    adblock.set_enabled(enable_adblock);
                }
                if enable_itp != prev_itp {
                    on_itp_changed(enable_itp);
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
            let apply = apply_and_save.clone();
            dev_switch.connect_active_notify(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            suggestions_switch.connect_active_notify(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            session_switch.connect_active_notify(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            memory_saver_switch.connect_active_notify(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            memory_saver_scale.connect_value_changed(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            blur_switch.connect_active_notify(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            adblock_switch.connect_active_notify(move |_| apply());
        }
        {
            let apply = apply_and_save.clone();
            itp_switch.connect_active_notify(move |_| apply());
        }
        {
            let apply = apply_and_save;
            check_updates_switch.connect_active_notify(move |_| apply());
        }

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&inner)
            .build();

        let root = GtkBox::new(Orientation::Vertical, 0);
        root.set_vexpand(true);
        root.append(&scrolled);
        root
    }
}

#[derive(Clone)]
struct RenderedDownloadCard {
    status: DownloadStatus,
    had_total: bool,
    subtitle: Label,
    progress_bar: Option<ProgressBar>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HistoryTimelineItem {
    DateHeader(String),
    TimeGap,
    Entry(HistoryEntry),
    Empty,
}

fn format_history_date(unix_secs: i64) -> (String, String) {
    let Some(dt) = glib::DateTime::from_unix_local(unix_secs).ok() else {
        return (String::new(), "Unknown Date".to_string());
    };
    let key = dt
        .format("%Y-%m-%d")
        .map(|s| s.to_string())
        .unwrap_or_default();

    if let Ok(now) = glib::DateTime::now_local() {
        let today_key = now
            .format("%Y-%m-%d")
            .map(|s| s.to_string())
            .unwrap_or_default();
        if key == today_key {
            return (key, "Today".to_string());
        }
        if let Ok(yesterday) = now.add_days(-1) {
            let yest_key = yesterday
                .format("%Y-%m-%d")
                .map(|s| s.to_string())
                .unwrap_or_default();
            if key == yest_key {
                return (key, "Yesterday".to_string());
            }
        }
    }

    let label = dt
        .format("%b %d, %Y")
        .map(|s| s.to_string())
        .unwrap_or_else(|_| key.clone());
    (key, label)
}

fn build_history_timeline_items(entries: Vec<HistoryEntry>) -> Vec<HistoryTimelineItem> {
    if entries.is_empty() {
        return vec![HistoryTimelineItem::Empty];
    }

    let mut items = Vec::with_capacity(entries.len() + 8);
    let mut prev_date_key: Option<String> = None;
    let mut prev_visited_at: Option<i64> = None;

    for entry in entries {
        let (date_key, date_label) = format_history_date(entry.visited_at);
        let date_changed = prev_date_key.as_deref() != Some(date_key.as_str());

        if date_changed {
            items.push(HistoryTimelineItem::DateHeader(date_label));
            prev_date_key = Some(date_key);
        } else if let Some(prev_ts) = prev_visited_at
            && (prev_ts - entry.visited_at).abs() > 3600
        {
            items.push(HistoryTimelineItem::TimeGap);
        }

        prev_visited_at = Some(entry.visited_at);
        items.push(HistoryTimelineItem::Entry(entry));
    }

    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_inserts_date_headers_and_hour_gaps() {
        let base = 1_766_050_000;
        let entries = vec![
            HistoryEntry {
                id: 3,
                url: "https://a.com".to_string(),
                title: "A".to_string(),
                visited_at: base,
            },
            HistoryEntry {
                id: 2,
                url: "https://b.com".to_string(),
                title: "B".to_string(),
                visited_at: base - 1800, // 30m apart: no gap
            },
            HistoryEntry {
                id: 1,
                url: "https://c.com".to_string(),
                title: "C".to_string(),
                visited_at: base - 5500, // >1h apart from B: gap
            },
        ];

        let items = build_history_timeline_items(entries);
        assert!(matches!(items[0], HistoryTimelineItem::DateHeader(_)));
        assert!(matches!(items[1], HistoryTimelineItem::Entry(_)));
        assert!(matches!(items[2], HistoryTimelineItem::Entry(_)));
        assert!(matches!(items[3], HistoryTimelineItem::TimeGap));
        assert!(matches!(items[4], HistoryTimelineItem::Entry(_)));
        assert_eq!(items.len(), 5);
    }
}
