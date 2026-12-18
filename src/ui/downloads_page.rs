use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, GestureClick, Label, Orientation, PolicyType, ProgressBar,
    Revealer, RevealerTransitionType, ScrolledWindow, SearchEntry, glib, pango,
};

use crate::browser::downloads::{DownloadManager, OpenFileOutcome, format_bytes};
use crate::db::models::{DownloadEntry, DownloadStatus};

pub const DOWNLOADS_PAGE_URL: &str = "broski://downloads";

#[derive(Clone)]
struct RenderedPageCard {
    status: DownloadStatus,
    had_total: bool,
    subtitle: Label,
    progress_bar: Option<ProgressBar>,
}

#[derive(Clone)]
pub struct DownloadsPage {
    pub root: GtkBox,
    list_box: GtkBox,
    search_entry: SearchEntry,
    toast_revealer: Revealer,
    toast_label: Label,
    download_manager: DownloadManager,
    pulse_bars: Rc<RefCell<Vec<ProgressBar>>>,
    rendered_order: Rc<RefCell<Vec<i64>>>,
    rendered_cards: Rc<RefCell<HashMap<i64, RenderedPageCard>>>,
    toast_gen: Rc<RefCell<u64>>,
}

impl DownloadsPage {
    pub fn new(download_manager: DownloadManager) -> Self {
        let root = GtkBox::new(Orientation::Vertical, 0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.add_css_class("downloads-page");

        let container = GtkBox::new(Orientation::Vertical, 16);
        container.set_halign(Align::Center);
        container.set_size_request(680, -1);
        container.set_hexpand(false);
        container.set_vexpand(true);
        container.set_margin_top(28);
        container.set_margin_bottom(24);
        container.set_margin_start(24);
        container.set_margin_end(24);

        // Header row: Title + SearchEntry + Clear button
        let header = GtkBox::new(Orientation::Horizontal, 10);
        header.set_valign(Align::Center);

        let title = Label::new(Some("Downloads"));
        title.set_xalign(0.0);
        title.set_hexpand(true);
        title.add_css_class("downloads-page-title");

        let search_entry = SearchEntry::new();
        search_entry.set_placeholder_text(Some("Search downloads"));
        search_entry.set_width_chars(24);
        search_entry.add_css_class("downloads-page-search");

        let clear_btn = Button::with_label("Clear");
        clear_btn.set_has_frame(false);
        clear_btn.add_css_class("downloads-page-clear");

        header.append(&title);
        header.append(&search_entry);
        header.append(&clear_btn);
        container.append(&header);

        // Toast banner for "Will be opened after download finishes"
        let toast_label = Label::new(None);
        toast_label.add_css_class("downloads-page-toast");
        toast_label.set_halign(Align::Center);

        let toast_revealer = Revealer::new();
        toast_revealer.set_transition_type(RevealerTransitionType::Crossfade);
        toast_revealer.set_transition_duration(180);
        toast_revealer.set_reveal_child(false);
        toast_revealer.set_child(Some(&toast_label));
        container.append(&toast_revealer);

        // Scrollable list of download cards
        let list_box = GtkBox::new(Orientation::Vertical, 6);
        list_box.add_css_class("downloads-page-list");

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&list_box)
            .build();
        container.append(&scrolled);

        root.append(&container);

        let pulse_bars: Rc<RefCell<Vec<ProgressBar>>> = Rc::new(RefCell::new(Vec::new()));
        let rendered_order: Rc<RefCell<Vec<i64>>> = Rc::new(RefCell::new(Vec::new()));
        let rendered_cards: Rc<RefCell<HashMap<i64, RenderedPageCard>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let toast_gen = Rc::new(RefCell::new(0u64));

        // Pulse indeterminate progress bars while the page is mapped.
        {
            let root_weak = root.downgrade();
            let pulse_bars = pulse_bars.clone();
            glib::timeout_add_local(Duration::from_millis(80), move || {
                let Some(root_w) = root_weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if root_w.is_mapped() {
                    for bar in pulse_bars.borrow().iter() {
                        bar.pulse();
                    }
                }
                glib::ControlFlow::Continue
            });
        }

        let page = Self {
            root,
            list_box,
            search_entry: search_entry.clone(),
            toast_revealer,
            toast_label,
            download_manager: download_manager.clone(),
            pulse_bars,
            rendered_order,
            rendered_cards,
            toast_gen,
        };

        {
            let p = page.clone();
            search_entry.connect_search_changed(move |_| {
                p.rebuild();
            });
        }

        {
            let dm = download_manager.clone();
            clear_btn.connect_clicked(move |_| {
                dm.clear_downloads();
            });
        }

        {
            let p = page.clone();
            let root_weak = page.root.downgrade();
            download_manager.subscribe(Rc::new(move || {
                if root_weak.upgrade().is_some() {
                    p.sync_or_rebuild();
                }
            }));
        }

        page.rebuild();
        page
    }

    pub fn refresh(&self) {
        self.rebuild();
    }

    fn show_toast(&self, text: &str) {
        self.toast_label.set_text(text);
        self.toast_revealer.set_reveal_child(true);
        let next_gen = *self.toast_gen.borrow() + 1;
        *self.toast_gen.borrow_mut() = next_gen;

        let revealer_weak = self.toast_revealer.downgrade();
        let toast_gen = self.toast_gen.clone();
        glib::timeout_add_local_once(Duration::from_millis(2600), move || {
            if *toast_gen.borrow() == next_gen
                && let Some(r) = revealer_weak.upgrade()
            {
                r.set_reveal_child(false);
            }
        });
    }

    fn sync_or_rebuild(&self) {
        let query = self.search_entry.text();
        let entries = self.download_manager.list_downloads(query.as_str(), 500);
        let new_order: Vec<i64> = entries.iter().map(|e| e.id).collect();
        let structure_matches = *self.rendered_order.borrow() == new_order
            && entries.iter().all(|e| {
                self.rendered_cards.borrow().get(&e.id).is_some_and(|c| {
                    c.status == e.status && c.had_total == (e.total_bytes > 0)
                })
            });

        if !structure_matches {
            self.rebuild_with_entries(&entries);
            return;
        }

        let cards = self.rendered_cards.borrow();
        for entry in &entries {
            if let Some(card) = cards.get(&entry.id) {
                card.subtitle.set_text(&self.format_subtitle(entry));
                if let Some(bar) = &card.progress_bar
                    && entry.total_bytes > 0
                {
                    let frac =
                        (entry.received_bytes as f64 / entry.total_bytes as f64).clamp(0.0, 1.0);
                    bar.set_fraction(frac);
                }
            }
        }
    }

    fn rebuild(&self) {
        let query = self.search_entry.text();
        let entries = self.download_manager.list_downloads(query.as_str(), 500);
        self.rebuild_with_entries(&entries);
    }

    fn rebuild_with_entries(&self, entries: &[DownloadEntry]) {
        while let Some(child) = self.list_box.first_child() {
            self.list_box.remove(&child);
        }
        self.pulse_bars.borrow_mut().clear();
        self.rendered_order.borrow_mut().clear();
        self.rendered_cards.borrow_mut().clear();

        if entries.is_empty() {
            let empty = Label::new(Some("No downloads found."));
            empty.add_css_class("downloads-empty-label");
            empty.set_margin_top(40);
            self.list_box.append(&empty);
            return;
        }

        for entry in entries {
            let (card, rendered) = self.build_card(entry);
            self.rendered_order.borrow_mut().push(entry.id);
            self.rendered_cards.borrow_mut().insert(entry.id, rendered);
            self.list_box.append(&card);
        }
    }

    fn build_card(&self, entry: &DownloadEntry) -> (GtkBox, RenderedPageCard) {
        let card = GtkBox::new(Orientation::Vertical, 6);
        card.add_css_class("downloads-page-card");

        let top_row = GtkBox::new(Orientation::Horizontal, 10);
        top_row.set_valign(Align::Center);

        let text_col = GtkBox::new(Orientation::Vertical, 2);
        text_col.set_hexpand(true);

        let title = Label::new(Some(&entry.filename));
        title.set_xalign(0.0);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.add_css_class("download-card-title");

        let subtitle = Label::new(Some(&self.format_subtitle(entry)));
        subtitle.set_xalign(0.0);
        subtitle.set_ellipsize(pango::EllipsizeMode::End);
        subtitle.add_css_class("download-card-subtitle");

        text_col.append(&title);
        text_col.append(&subtitle);
        top_row.append(&text_col);

        let actions = GtkBox::new(Orientation::Horizontal, 4);
        actions.set_valign(Align::Center);

        if entry.status.is_active() {
            let cancel_btn = Button::from_icon_name("process-stop-symbolic");
            cancel_btn.set_has_frame(false);
            cancel_btn.set_tooltip_text(Some("Cancel"));
            cancel_btn.add_css_class("download-action-btn");
            let dm = self.download_manager.clone();
            let id = entry.id;
            cancel_btn.connect_clicked(move |_| dm.cancel_download(id));
            actions.append(&cancel_btn);
        }

        let folder_btn = Button::from_icon_name("folder-open-symbolic");
        folder_btn.set_has_frame(false);
        folder_btn.set_tooltip_text(Some("Open File Location"));
        folder_btn.add_css_class("download-action-btn");
        {
            let dm = self.download_manager.clone();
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
                let frac = (entry.received_bytes as f64 / entry.total_bytes as f64).clamp(0.0, 1.0);
                bar.set_fraction(frac);
            } else {
                bar.set_pulse_step(0.08);
                self.pulse_bars.borrow_mut().push(bar.clone());
            }
            card.append(&bar);
            Some(bar)
        } else {
            None
        };

        let click = GestureClick::new();
        {
            let dm = self.download_manager.clone();
            let page = self.clone();
            let subtitle = subtitle.clone();
            let id = entry.id;
            click.connect_released(move |_, _, _, _| {
                if dm.open_file(id) == OpenFileOutcome::QueuedUntilFinished {
                    subtitle.set_text("Will be opened after download finishes");
                    page.show_toast("Will be opened after download finishes");
                }
            });
        }
        text_col.add_controller(click);

        let rendered = RenderedPageCard {
            status: entry.status,
            had_total: entry.total_bytes > 0,
            subtitle,
            progress_bar,
        };

        (card, rendered)
    }

    fn format_subtitle(&self, entry: &DownloadEntry) -> String {
        if entry.status == DownloadStatus::InProgress
            && self.download_manager.is_open_when_done(entry.id)
        {
            return format!("Will be opened after download finishes — {}", entry.url);
        }
        let size_or_status = match entry.status {
            DownloadStatus::Completed => format_bytes(entry.total_bytes.max(entry.received_bytes)),
            DownloadStatus::InProgress => {
                if entry.total_bytes > 0 {
                    format!(
                        "{} / {}",
                        format_bytes(entry.received_bytes),
                        format_bytes(entry.total_bytes)
                    )
                } else {
                    format!("Downloading ({})", format_bytes(entry.received_bytes))
                }
            }
            DownloadStatus::Cancelled => "Cancelled".to_string(),
            DownloadStatus::Failed => entry
                .error_message
                .clone()
                .unwrap_or_else(|| "Failed".to_string()),
        };
        format!("{size_or_status} — {}", entry.url)
    }
}
