use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, GestureClick, Label, Orientation, PolicyType, Popover,
    PositionType, ProgressBar, ScrolledWindow, Separator, Widget, glib, pango,
};

use crate::browser::downloads::{
    DownloadManager, OpenFileOutcome, format_bytes, format_progress_subtitle,
};
use crate::db::models::{DownloadEntry, DownloadStatus};
use crate::ui::popover_anim::PopoverAnimator;

const POPOVER_WIDTH: i32 = 340;
const MAX_LIST_HEIGHT: i32 = 340;
const MAX_POPOVER_ITEMS: usize = 30;

#[derive(Clone)]
struct RenderedCard {
    status: DownloadStatus,
    had_total: bool,
    subtitle: Label,
    progress_bar: Option<ProgressBar>,
}

#[derive(Clone)]
pub struct DownloadsPopover {
    popover: Popover,
    animator: PopoverAnimator,
    list_box: GtkBox,
    download_manager: DownloadManager,
    pulse_bars: Rc<RefCell<Vec<ProgressBar>>>,
    pulse_timer_active: Rc<Cell<bool>>,
    rendered_order: Rc<RefCell<Vec<i64>>>,
    rendered_cards: Rc<RefCell<HashMap<i64, RenderedCard>>>,
    on_show_all: Rc<dyn Fn()>,
}

impl DownloadsPopover {
    pub fn new(download_manager: DownloadManager, on_show_all: Rc<dyn Fn()>) -> Self {
        let root = GtkBox::new(Orientation::Vertical, 6);
        root.set_size_request(POPOVER_WIDTH, -1);
        root.add_css_class("downloads-popover-body");

        let list_box = GtkBox::new(Orientation::Vertical, 4);
        list_box.add_css_class("downloads-popover-list");

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(MAX_LIST_HEIGHT)
            .child(&list_box)
            .build();

        let separator = Separator::new(Orientation::Horizontal);
        separator.add_css_class("downloads-popover-sep");

        let show_all_btn = Button::with_label("Show All Downloads");
        show_all_btn.set_has_frame(false);
        show_all_btn.set_hexpand(true);
        show_all_btn.add_css_class("show-all-downloads-btn");

        root.append(&scrolled);
        root.append(&separator);
        root.append(&show_all_btn);

        let popover = Popover::new();
        popover.set_has_arrow(true);
        popover.set_autohide(true);
        popover.add_css_class("downloads-popover");
        popover.set_child(Some(&root));
        let animator = PopoverAnimator::new(&popover);

        let pulse_bars: Rc<RefCell<Vec<ProgressBar>>> = Rc::new(RefCell::new(Vec::new()));
        let pulse_timer_active = Rc::new(Cell::new(false));
        let rendered_order: Rc<RefCell<Vec<i64>>> = Rc::new(RefCell::new(Vec::new()));
        let rendered_cards: Rc<RefCell<HashMap<i64, RenderedCard>>> =
            Rc::new(RefCell::new(HashMap::new()));

        {
            let animator = animator.clone();
            let on_show_all = on_show_all.clone();
            show_all_btn.connect_clicked(move |_| {
                let on_show_all = on_show_all.clone();
                animator.popdown_then(move || on_show_all());
            });
        }

        let instance = Self {
            popover,
            animator,
            list_box,
            download_manager: download_manager.clone(),
            pulse_bars,
            pulse_timer_active,
            rendered_order,
            rendered_cards,
            on_show_all,
        };

        {
            let this = instance.clone();
            download_manager.subscribe(Rc::new(move || {
                if this.popover.is_visible() {
                    this.sync_or_rebuild();
                }
            }));
        }

        instance
    }

    pub fn open_for(&self, anchor: &impl IsA<Widget>, position: PositionType) {
        let anchor_widget = anchor.as_ref();
        if self.popover.parent().as_ref() != Some(anchor_widget) {
            if self.popover.parent().is_some() {
                self.popover.unparent();
            }
            self.popover.set_parent(anchor_widget);
        }
        self.popover.set_position(position);
        self.rebuild();
        self.animator.popup();
        self.ensure_pulse_timer();
    }

    fn ensure_pulse_timer(&self) {
        if self.pulse_timer_active.get() || self.pulse_bars.borrow().is_empty() {
            return;
        }
        self.pulse_timer_active.set(true);
        let popover_weak = self.popover.downgrade();
        let pulse_bars = self.pulse_bars.clone();
        let active = self.pulse_timer_active.clone();
        glib::timeout_add_local(Duration::from_millis(80), move || {
            let Some(pop) = popover_weak.upgrade() else {
                active.set(false);
                return glib::ControlFlow::Break;
            };
            if !pop.is_visible() || pulse_bars.borrow().is_empty() {
                active.set(false);
                return glib::ControlFlow::Break;
            }
            for bar in pulse_bars.borrow().iter() {
                bar.pulse();
            }
            glib::ControlFlow::Continue
        });
    }

    pub fn unparent(&self) {
        if self.popover.parent().is_some() {
            self.popover.unparent();
        }
    }

    fn sync_or_rebuild(&self) {
        let entries = self.download_manager.list_downloads("", MAX_POPOVER_ITEMS);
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
        let entries = self.download_manager.list_downloads("", MAX_POPOVER_ITEMS);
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
            let empty = Label::new(Some("No downloads"));
            empty.add_css_class("downloads-empty-label");
            empty.set_margin_top(12);
            empty.set_margin_bottom(12);
            self.list_box.append(&empty);
            return;
        }

        for entry in entries {
            let (card, rendered) = self.build_card(entry);
            self.rendered_order.borrow_mut().push(entry.id);
            self.rendered_cards.borrow_mut().insert(entry.id, rendered);
            self.list_box.append(&card);
        }
        if self.popover.is_visible() {
            self.ensure_pulse_timer();
        }
    }

    fn build_card(&self, entry: &DownloadEntry) -> (GtkBox, RenderedCard) {
        let card = GtkBox::new(Orientation::Vertical, 4);
        card.add_css_class("download-card");

        let top_row = GtkBox::new(Orientation::Horizontal, 8);
        top_row.set_valign(Align::Center);

        let text_col = GtkBox::new(Orientation::Vertical, 2);
        text_col.set_hexpand(true);

        let title = Label::new(Some(&entry.filename));
        title.set_xalign(0.0);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.add_css_class("download-card-title");

        let subtitle_text = self.format_subtitle(entry);
        let subtitle = Label::new(Some(&subtitle_text));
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
            let animator = self.animator.clone();
            let id = entry.id;
            folder_btn.connect_clicked(move |_| {
                let dm = dm.clone();
                animator.popdown_then(move || dm.open_folder(id));
            });
        }
        actions.append(&folder_btn);

        top_row.append(&actions);
        card.append(&top_row);

        // Progress bar: hidden when Completed / Cancelled / Failed; ping-ponging when total_bytes == 0.
        let progress_bar = if entry.status.is_active() {
            let bar = ProgressBar::new();
            bar.set_hexpand(true);
            bar.add_css_class("download-progress-bar");
            if entry.total_bytes > 0 {
                let frac = (entry.received_bytes as f64 / entry.total_bytes as f64).clamp(0.0, 1.0);
                bar.set_fraction(frac);
            } else {
                bar.set_pulse_step(0.08);
                if entry.status == DownloadStatus::InProgress {
                    self.pulse_bars.borrow_mut().push(bar.clone());
                }
            }
            card.append(&bar);
            Some(bar)
        } else {
            None
        };

        // Clicking the card opens the file (or queues it if still downloading).
        let click = GestureClick::new();
        {
            let dm = self.download_manager.clone();
            let animator = self.animator.clone();
            let subtitle = subtitle.clone();
            let id = entry.id;
            click.connect_released(move |_, _, _, _| {
                match dm.open_file(id) {
                    OpenFileOutcome::Opened => animator.popdown(),
                    OpenFileOutcome::QueuedUntilFinished => {
                        subtitle.set_text("Will be opened after download finishes");
                    }
                    OpenFileOutcome::NotOpenable => {}
                }
            });
        }
        text_col.add_controller(click);

        let rendered = RenderedCard {
            status: entry.status,
            had_total: entry.total_bytes > 0,
            subtitle,
            progress_bar,
        };

        let _ = &self.on_show_all;
        (card, rendered)
    }

    fn format_subtitle(&self, entry: &DownloadEntry) -> String {
        if entry.status == DownloadStatus::InProgress
            && self.download_manager.is_open_when_done(entry.id)
        {
            return "Will be opened after download finishes".to_string();
        }
        match entry.status {
            DownloadStatus::Completed => format_bytes(entry.total_bytes.max(entry.received_bytes)),
            DownloadStatus::InProgress => format_progress_subtitle(
                entry.received_bytes,
                entry.total_bytes,
                self.download_manager.download_speed_bps(entry.id),
            ),
            DownloadStatus::Cancelled => "Cancelled".to_string(),
            DownloadStatus::Failed => entry
                .error_message
                .clone()
                .unwrap_or_else(|| "Failed".to_string()),
        }
    }
}
