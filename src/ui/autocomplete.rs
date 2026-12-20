use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Entry, Image, Label, ListBox, ListBoxRow, Orientation, PolicyType,
    Popover, PositionType, ScrolledWindow, SelectionMode, Widget, pango,
};

use crate::browser::autocomplete::{Suggestion, SuggestionKind};
use crate::db::models::TabLayoutMode;
use crate::ui::popover_anim::PopoverAnimator;

const VERTICAL_POPUP_WIDTH: i32 = 380;
const MIN_HORIZONTAL_POPUP_WIDTH: i32 = 320;
const MAX_POPUP_HEIGHT: i32 = 360;

#[derive(Clone)]
pub struct AutocompletePopup {
    popover: Popover,
    animator: PopoverAnimator,
    list_box: ListBox,
    anchor: Entry,
    suggestions: Rc<RefCell<Vec<Suggestion>>>,
}

impl AutocompletePopup {
    pub fn new(
        parent: &impl IsA<Widget>,
        anchor: &Entry,
        on_activate: Rc<dyn Fn(&Suggestion)>,
    ) -> Self {
        let list_box = ListBox::new();
        list_box.set_selection_mode(SelectionMode::Single);
        list_box.set_activate_on_single_click(true);
        list_box.add_css_class("autocomplete-list");

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(MAX_POPUP_HEIGHT)
            .child(&list_box)
            .build();

        let popover = Popover::new();
        popover.set_parent(parent);
        popover.set_has_arrow(false);
        popover.set_autohide(false);
        popover.set_position(PositionType::Bottom);
        popover.add_css_class("autocomplete-popover");
        popover.set_child(Some(&scrolled));
        let animator = PopoverAnimator::new(&popover);

        let suggestions: Rc<RefCell<Vec<Suggestion>>> = Rc::new(RefCell::new(Vec::new()));

        {
            let suggestions = suggestions.clone();
            let animator = animator.clone();
            list_box.connect_row_activated(move |_, row| {
                let idx = row.index();
                if idx >= 0
                    && let Some(item) = suggestions.borrow().get(idx as usize).cloned()
                {
                    let on_activate = on_activate.clone();
                    animator.popdown_then(move || on_activate(&item));
                }
            });
        }

        Self {
            popover,
            animator,
            list_box,
            anchor: anchor.clone(),
            suggestions,
        }
    }

    pub fn set_suggestions(&self, items: Vec<Suggestion>, layout: TabLayoutMode) {
        while let Some(child) = self.list_box.first_child() {
            self.list_box.remove(&child);
        }

        if items.is_empty() {
            self.suggestions.borrow_mut().clear();
            self.popover.popdown();
            return;
        }

        for item in &items {
            let row = Self::build_row(item);
            self.list_box.append(&row);
        }
        *self.suggestions.borrow_mut() = items;

        match layout {
            TabLayoutMode::Horizontal => {
                let width = self.anchor.width().max(MIN_HORIZONTAL_POPUP_WIDTH);
                self.popover.set_size_request(width, -1);
                self.popover.set_halign(Align::Center);
            }
            TabLayoutMode::Vertical => {
                self.popover.set_size_request(VERTICAL_POPUP_WIDTH, -1);
                self.popover.set_halign(Align::Start);
            }
        }

        if !self.popover.is_visible() {
            self.animator.popup_with_duration(110.0);
        }
    }

    pub fn hide(&self) {
        self.list_box.unselect_all();
        if self.popover.is_visible() {
            self.animator.popdown();
        }
    }

    pub fn is_visible(&self) -> bool {
        self.popover.is_visible()
    }

    pub fn move_selection(&self, delta: i32) -> bool {
        if !self.is_visible() {
            return false;
        }
        let len = self.suggestions.borrow().len() as i32;
        if len == 0 {
            return false;
        }

        let current = self.list_box.selected_row().map(|r| r.index());
        let next = match current {
            None if delta >= 0 => 0,
            None => len - 1,
            Some(idx) => (idx + delta).rem_euclid(len),
        };

        if let Some(row) = self.list_box.row_at_index(next) {
            self.list_box.select_row(Some(&row));
        }
        true
    }

    pub fn selected_suggestion(&self) -> Option<Suggestion> {
        if !self.is_visible() {
            return None;
        }
        let idx = self.list_box.selected_row()?.index();
        if idx < 0 {
            return None;
        }
        self.suggestions.borrow().get(idx as usize).cloned()
    }

    fn build_row(item: &Suggestion) -> ListBoxRow {
        let (icon_name, badge_text) = match item.kind {
            SuggestionKind::OpenTab { .. } => ("tab-new-symbolic", "Tab"),
            SuggestionKind::History => ("document-open-recent-symbolic", "History"),
            SuggestionKind::SearchQuery => ("system-search-symbolic", "Search"),
        };

        let container = GtkBox::new(Orientation::Horizontal, 10);
        container.set_margin_top(6);
        container.set_margin_bottom(6);
        container.set_margin_start(8);
        container.set_margin_end(8);

        let icon = Image::from_icon_name(icon_name);
        icon.set_pixel_size(16);
        icon.set_valign(Align::Center);
        icon.add_css_class("autocomplete-icon");

        let text_col = GtkBox::new(Orientation::Vertical, 1);
        text_col.set_hexpand(true);

        let title_label = Label::new(Some(&item.title));
        title_label.set_xalign(0.0);
        title_label.set_ellipsize(pango::EllipsizeMode::End);
        title_label.add_css_class("autocomplete-title");

        let subtitle_label = Label::new(Some(&item.subtitle));
        subtitle_label.set_xalign(0.0);
        subtitle_label.set_ellipsize(pango::EllipsizeMode::End);
        subtitle_label.add_css_class("autocomplete-subtitle");

        text_col.append(&title_label);
        text_col.append(&subtitle_label);

        let badge = Label::new(Some(badge_text));
        badge.set_valign(Align::Center);
        badge.add_css_class("autocomplete-badge");

        container.append(&icon);
        container.append(&text_col);
        container.append(&badge);

        let row = ListBoxRow::new();
        row.set_focusable(false);
        row.add_css_class("autocomplete-row");
        row.set_child(Some(&container));
        row
    }
}
