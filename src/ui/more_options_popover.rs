use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Image, Label, Orientation, Popover, PositionType, Separator,
    Widget,
};

use crate::browser::tab::PageSecurity;
use crate::ui::popover_anim::PopoverAnimator;

const POPOVER_WIDTH: i32 = 264;

/// Arc-inspired page options popover anchored to the address bar.
#[derive(Clone)]
pub struct MoreOptionsPopover {
    popover: Popover,
    animator: PopoverAnimator,
    settings_section: GtkBox,
    dev_mode_btn: Button,
    security_pill: GtkBox,
    security_icon: Image,
    security_label: Label,
}

impl MoreOptionsPopover {
    pub fn new(
        on_open_inspector: Rc<dyn Fn()>,
        on_find_in_page: Rc<dyn Fn()>,
        on_print: Rc<dyn Fn()>,
    ) -> Self {
        let root = GtkBox::new(Orientation::Vertical, 10);
        root.set_size_request(POPOVER_WIDTH, -1);
        root.add_css_class("more-options-popover-body");

        // Top row of 4 quick-action placeholder buttons.
        let quick_row = GtkBox::new(Orientation::Horizontal, 6);
        quick_row.set_homogeneous(true);
        quick_row.add_css_class("more-options-quick-row");

        let popover = Popover::new();
        popover.set_has_arrow(true);
        popover.set_autohide(true);
        popover.add_css_class("more-options-popover");
        let animator = PopoverAnimator::new(&popover);

        let quick_actions = [
            ("edit-find-symbolic", "Find in Page"),
            ("non-starred-symbolic", "Bookmark"),
            ("camera-photo-symbolic", "Screenshot"),
            ("document-print-symbolic", "Print"),
        ];
        for (icon_name, tooltip) in quick_actions {
            let btn = Button::from_icon_name(icon_name);
            btn.set_hexpand(true);
            btn.set_tooltip_text(Some(tooltip));
            btn.add_css_class("more-options-quick-btn");
            let animator = animator.clone();
            if icon_name == "edit-find-symbolic" {
                let on_find_in_page = on_find_in_page.clone();
                btn.connect_clicked(move |_| {
                    let on_find_in_page = on_find_in_page.clone();
                    animator.popdown_then(move || on_find_in_page());
                });
            } else if icon_name == "document-print-symbolic" {
                let on_print = on_print.clone();
                btn.connect_clicked(move |_| {
                    let on_print = on_print.clone();
                    animator.popdown_then(move || on_print());
                });
            } else {
                btn.connect_clicked(move |_| {
                    animator.popdown();
                });
            }
            quick_row.append(&btn);
        }
        root.append(&quick_row);

        // Settings section (hidden when global developer extras setting is off).
        let settings_section = GtkBox::new(Orientation::Vertical, 6);

        let settings_title = Label::new(Some("Settings"));
        settings_title.set_xalign(0.0);
        settings_title.add_css_class("more-options-section-title");

        let dev_icon = Image::from_icon_name("utilities-terminal-symbolic");
        dev_icon.set_pixel_size(16);
        dev_icon.set_hexpand(true);
        dev_icon.set_vexpand(true);
        dev_icon.set_valign(Align::Center);
        dev_icon.set_halign(Align::Center);

        let dev_icon_badge = GtkBox::new(Orientation::Horizontal, 0);
        dev_icon_badge.set_size_request(32, 32);
        dev_icon_badge.set_halign(Align::Center);
        dev_icon_badge.set_valign(Align::Center);
        dev_icon_badge.add_css_class("more-options-row-icon");
        dev_icon_badge.append(&dev_icon);

        let dev_title = Label::new(Some("Developer Mode"));
        dev_title.set_xalign(0.0);
        dev_title.add_css_class("more-options-row-title");

        let dev_subtitle = Label::new(Some("Open Web Inspector"));
        dev_subtitle.set_xalign(0.0);
        dev_subtitle.add_css_class("more-options-row-subtitle");

        let dev_text = GtkBox::new(Orientation::Vertical, 1);
        dev_text.set_hexpand(true);
        dev_text.set_valign(Align::Center);
        dev_text.append(&dev_title);
        dev_text.append(&dev_subtitle);

        let dev_row_content = GtkBox::new(Orientation::Horizontal, 10);
        dev_row_content.set_halign(Align::Start);
        dev_row_content.set_valign(Align::Center);
        dev_row_content.append(&dev_icon_badge);
        dev_row_content.append(&dev_text);

        let dev_mode_btn = Button::new();
        dev_mode_btn.set_has_frame(false);
        dev_mode_btn.set_hexpand(true);
        dev_mode_btn.set_child(Some(&dev_row_content));
        dev_mode_btn.set_tooltip_text(Some("Open Web Inspector"));
        dev_mode_btn.add_css_class("more-options-row");

        {
            let animator = animator.clone();
            let on_open_inspector = on_open_inspector.clone();
            dev_mode_btn.connect_clicked(move |_| {
                let on_open_inspector = on_open_inspector.clone();
                animator.popdown_then(move || on_open_inspector());
            });
        }

        settings_section.append(&settings_title);
        settings_section.append(&dev_mode_btn);
        root.append(&settings_section);

        let separator = Separator::new(Orientation::Horizontal);
        separator.add_css_class("more-options-sep");
        root.append(&separator);

        // Footer row: HTTPS / TLS certificate status pill.
        let footer_row = GtkBox::new(Orientation::Horizontal, 8);
        footer_row.set_valign(Align::Center);

        let security_icon = Image::from_icon_name("channel-secure-symbolic");
        security_icon.set_pixel_size(14);
        security_icon.set_valign(Align::Center);

        let security_label = Label::new(Some("Unknown"));
        security_label.set_valign(Align::Center);
        security_label.add_css_class("more-options-security-label");

        let security_pill = GtkBox::new(Orientation::Horizontal, 6);
        security_pill.set_valign(Align::Center);
        security_pill.set_halign(Align::Start);
        security_pill.add_css_class("more-options-security-pill");
        security_pill.append(&security_icon);
        security_pill.append(&security_label);

        footer_row.append(&security_pill);
        root.append(&footer_row);

        popover.set_child(Some(&root));

        Self {
            popover,
            animator,
            settings_section,
            dev_mode_btn,
            security_pill,
            security_icon,
            security_label,
        }
    }

    pub fn open_for(
        &self,
        anchor: &impl IsA<Widget>,
        position: PositionType,
        security: &PageSecurity,
        show_dev_mode: bool,
    ) {
        let anchor_widget = anchor.as_ref();
        if self.popover.parent().as_ref() != Some(anchor_widget) {
            if self.popover.parent().is_some() {
                self.popover.unparent();
            }
            self.popover.set_parent(anchor_widget);
        }
        self.popover.set_position(position);
        self.settings_section.set_visible(show_dev_mode);
        self.dev_mode_btn.set_visible(show_dev_mode);
        self.update_security(security);
        self.animator.popup();
    }

    pub fn unparent(&self) {
        if self.popover.parent().is_some() {
            self.popover.unparent();
        }
    }

    fn update_security(&self, security: &PageSecurity) {
        self.security_pill.remove_css_class("security-secure");
        self.security_pill.remove_css_class("security-insecure");
        self.security_pill.remove_css_class("security-neutral");
        self.security_pill.add_css_class(security.css_class());

        self.security_icon.set_icon_name(Some(security.icon_name()));
        self.security_label.set_text(security.label());
        self.security_pill
            .set_tooltip_text(Some(&security.tooltip()));
    }
}
