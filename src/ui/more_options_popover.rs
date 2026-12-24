use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DropDown, GestureClick, Image, Label, Orientation, PolicyType,
    Popover, PositionType, ScrolledWindow, Separator, Stack, StackTransitionType, Switch, Widget,
    pango,
};

use crate::browser::permissions::{PermissionDecision, PermissionKind, display_origin};
use crate::browser::tab::PageSecurity;
use crate::ui::popover_anim::PopoverAnimator;

const POPOVER_WIDTH: i32 = 276;
const PERMISSIONS_MAX_HEIGHT: i32 = 290;

pub type SetPermissionCallback = Rc<dyn Fn(&str, PermissionKind, PermissionDecision)>;
pub type ToggleSiteAdblockCallback = Rc<dyn Fn(&str, bool)>;

/// Arc-inspired page options popover anchored to the address bar.
#[derive(Clone)]
pub struct MoreOptionsPopover {
    popover: Popover,
    animator: PopoverAnimator,
    stack: Stack,
    bookmark_btn: Button,
    permissions_row_btn: Button,
    permissions_row_subtitle: Label,
    permissions_site_label: Label,
    permission_dropdowns: Rc<Vec<(PermissionKind, DropDown)>>,
    current_origin: Rc<RefCell<Option<String>>>,
    suppress_updates: Rc<Cell<bool>>,
    settings_section: GtkBox,
    dev_mode_btn: Button,
    adblock_row: GtkBox,
    adblock_icon: Image,
    adblock_subtitle: Label,
    adblock_switch: Switch,
    current_adblock_host: Rc<RefCell<Option<String>>>,
    security_pill: GtkBox,
    security_icon: Image,
    security_label: Label,
}

impl MoreOptionsPopover {
    pub fn new(
        on_open_inspector: Rc<dyn Fn()>,
        on_find_in_page: Rc<dyn Fn()>,
        on_toggle_bookmark: Rc<dyn Fn()>,
        on_screenshot: Rc<dyn Fn()>,
        on_print: Rc<dyn Fn()>,
        on_set_permission: SetPermissionCallback,
        on_toggle_site_adblock: ToggleSiteAdblockCallback,
    ) -> Self {
        let popover = Popover::new();
        popover.set_has_arrow(true);
        popover.set_autohide(true);
        popover.add_css_class("more-options-popover");

        let stack = Stack::new();
        stack.set_transition_type(StackTransitionType::SlideLeftRight);
        stack.set_transition_duration(180);
        stack.set_vhomogeneous(false);
        stack.set_hhomogeneous(true);
        stack.set_interpolate_size(true);
        popover.set_child(Some(&stack));

        let animator = PopoverAnimator::new(&popover);

        let main_page = GtkBox::new(Orientation::Vertical, 10);
        main_page.set_size_request(POPOVER_WIDTH, -1);
        main_page.add_css_class("more-options-popover-body");

        // Top row of 4 quick-action buttons.
        let quick_row = GtkBox::new(Orientation::Horizontal, 6);
        quick_row.set_homogeneous(true);
        quick_row.add_css_class("more-options-quick-row");

        let quick_actions = [
            ("edit-find-symbolic", "Find in Page"),
            ("non-starred-symbolic", "Bookmark"),
            ("camera-photo-symbolic", "Screenshot"),
            ("document-print-symbolic", "Print"),
        ];
        let mut bookmark_btn_opt = None;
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
            } else if icon_name == "non-starred-symbolic" {
                let on_toggle_bookmark = on_toggle_bookmark.clone();
                btn.connect_clicked(move |_| {
                    let on_toggle_bookmark = on_toggle_bookmark.clone();
                    animator.popdown_then(move || on_toggle_bookmark());
                });
                bookmark_btn_opt = Some(btn.clone());
            } else if icon_name == "camera-photo-symbolic" {
                let on_screenshot = on_screenshot.clone();
                btn.connect_clicked(move |_| {
                    let on_screenshot = on_screenshot.clone();
                    animator.popdown_then(move || on_screenshot());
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
        main_page.append(&quick_row);

        // Settings section: Permissions (always shown) + Developer Mode (when enabled).
        let settings_section = GtkBox::new(Orientation::Vertical, 4);

        let settings_title = Label::new(Some("Settings"));
        settings_title.set_xalign(0.0);
        settings_title.add_css_class("more-options-section-title");

        let current_origin: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let suppress_updates = Rc::new(Cell::new(false));

        let perm_icon = Image::from_icon_name("security-high-symbolic");
        perm_icon.set_pixel_size(16);
        perm_icon.set_margin_start(8);
        perm_icon.set_margin_end(8);
        perm_icon.set_valign(Align::Center);
        perm_icon.set_halign(Align::Center);

        let perm_icon_badge = GtkBox::new(Orientation::Horizontal, 0);
        perm_icon_badge.set_size_request(32, 32);
        perm_icon_badge.set_halign(Align::Start);
        perm_icon_badge.set_valign(Align::Center);
        perm_icon_badge.set_hexpand(false);
        perm_icon_badge.add_css_class("more-options-row-icon");
        perm_icon_badge.append(&perm_icon);

        let perm_title = Label::new(Some("Permissions"));
        perm_title.set_xalign(0.0);
        perm_title.add_css_class("more-options-row-title");

        let permissions_row_subtitle = Label::new(Some("Ask when requested"));
        permissions_row_subtitle.set_xalign(0.0);
        permissions_row_subtitle.set_ellipsize(pango::EllipsizeMode::End);
        permissions_row_subtitle.add_css_class("more-options-row-subtitle");

        let perm_text = GtkBox::new(Orientation::Vertical, 1);
        perm_text.set_hexpand(true);
        perm_text.set_halign(Align::Fill);
        perm_text.set_valign(Align::Center);
        perm_text.append(&perm_title);
        perm_text.append(&permissions_row_subtitle);

        let chevron = Image::from_icon_name("go-next-symbolic");
        chevron.set_pixel_size(14);
        chevron.set_halign(Align::End);
        chevron.set_valign(Align::Center);
        chevron.add_css_class("more-options-chevron");

        let perm_row_content = GtkBox::new(Orientation::Horizontal, 10);
        perm_row_content.set_halign(Align::Fill);
        perm_row_content.set_hexpand(true);
        perm_row_content.set_valign(Align::Center);
        perm_row_content.append(&perm_icon_badge);
        perm_row_content.append(&perm_text);
        perm_row_content.append(&chevron);

        let permissions_row_btn = Button::new();
        permissions_row_btn.set_has_frame(false);
        permissions_row_btn.set_hexpand(true);
        permissions_row_btn.set_child(Some(&perm_row_content));
        permissions_row_btn.set_tooltip_text(Some("Manage site permissions"));
        permissions_row_btn.add_css_class("more-options-row");

        {
            let stack = stack.clone();
            permissions_row_btn.connect_clicked(move |_| {
                stack.set_visible_child_name("permissions");
            });
        }

        let dev_icon = Image::from_icon_name("utilities-terminal-symbolic");
        dev_icon.set_pixel_size(16);
        dev_icon.set_margin_start(8);
        dev_icon.set_margin_end(8);
        dev_icon.set_valign(Align::Center);
        dev_icon.set_halign(Align::Center);

        let dev_icon_badge = GtkBox::new(Orientation::Horizontal, 0);
        dev_icon_badge.set_size_request(32, 32);
        dev_icon_badge.set_halign(Align::Start);
        dev_icon_badge.set_valign(Align::Center);
        dev_icon_badge.set_hexpand(false);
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
        dev_text.set_halign(Align::Fill);
        dev_text.set_valign(Align::Center);
        dev_text.append(&dev_title);
        dev_text.append(&dev_subtitle);

        let dev_row_content = GtkBox::new(Orientation::Horizontal, 10);
        dev_row_content.set_halign(Align::Fill);
        dev_row_content.set_hexpand(true);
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

        let adblock_icon = Image::from_icon_name("security-high-symbolic");
        adblock_icon.set_pixel_size(16);
        adblock_icon.set_margin_start(8);
        adblock_icon.set_margin_end(8);
        adblock_icon.set_valign(Align::Center);
        adblock_icon.set_halign(Align::Center);

        let adblock_icon_badge = GtkBox::new(Orientation::Horizontal, 0);
        adblock_icon_badge.set_size_request(32, 32);
        adblock_icon_badge.set_halign(Align::Start);
        adblock_icon_badge.set_valign(Align::Center);
        adblock_icon_badge.set_hexpand(false);
        adblock_icon_badge.add_css_class("more-options-row-icon");
        adblock_icon_badge.append(&adblock_icon);

        let adblock_title = Label::new(Some("Ad Blocking"));
        adblock_title.set_xalign(0.0);
        adblock_title.add_css_class("more-options-row-title");

        let adblock_subtitle = Label::new(Some("Unavailable on this page"));
        adblock_subtitle.set_xalign(0.0);
        adblock_subtitle.set_ellipsize(pango::EllipsizeMode::End);
        adblock_subtitle.add_css_class("more-options-row-subtitle");

        let adblock_text = GtkBox::new(Orientation::Vertical, 1);
        adblock_text.set_hexpand(true);
        adblock_text.set_halign(Align::Fill);
        adblock_text.set_valign(Align::Center);
        adblock_text.append(&adblock_title);
        adblock_text.append(&adblock_subtitle);

        let adblock_switch = Switch::new();
        adblock_switch.set_valign(Align::Center);
        adblock_switch.set_halign(Align::End);

        let adblock_row = GtkBox::new(Orientation::Horizontal, 10);
        adblock_row.set_halign(Align::Fill);
        adblock_row.set_hexpand(true);
        adblock_row.set_valign(Align::Center);
        adblock_row.add_css_class("more-options-row");
        adblock_row.set_tooltip_text(Some("Pause or resume ad blocking for this site"));
        adblock_row.append(&adblock_icon_badge);
        adblock_row.append(&adblock_text);
        adblock_row.append(&adblock_switch);

        let current_adblock_host: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        {
            let sw = adblock_switch.clone();
            let click = GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                if sw.is_sensitive() {
                    sw.set_active(!sw.is_active());
                }
            });
            adblock_text.add_controller(click);
        }
        {
            let suppress_updates = suppress_updates.clone();
            let current_adblock_host = current_adblock_host.clone();
            let adblock_icon = adblock_icon.clone();
            let adblock_subtitle = adblock_subtitle.clone();
            adblock_switch.connect_active_notify(move |sw| {
                if suppress_updates.get() {
                    return;
                }
                let Some(host) = current_adblock_host.borrow().clone() else {
                    return;
                };
                let blocking_on = sw.is_active();
                if blocking_on {
                    adblock_icon.set_icon_name(Some("security-high-symbolic"));
                    adblock_subtitle.set_text(&format!("On for {host}"));
                } else {
                    adblock_icon.set_icon_name(Some("security-low-symbolic"));
                    adblock_subtitle.set_text(&format!("Paused on {host}"));
                }
                on_toggle_site_adblock(&host, blocking_on);
            });
        }

        settings_section.append(&settings_title);
        settings_section.append(&dev_mode_btn);
        settings_section.append(&adblock_row);
        settings_section.append(&permissions_row_btn);
        main_page.append(&settings_section);

        let separator = Separator::new(Orientation::Horizontal);
        separator.add_css_class("more-options-sep");
        main_page.append(&separator);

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
        main_page.append(&footer_row);

        // Permissions submenu page.
        let permissions_page = GtkBox::new(Orientation::Vertical, 6);
        permissions_page.set_size_request(POPOVER_WIDTH, -1);
        permissions_page.add_css_class("more-options-popover-body");

        let back_btn = Button::from_icon_name("go-previous-symbolic");
        back_btn.set_has_frame(false);
        back_btn.set_valign(Align::Center);
        back_btn.set_tooltip_text(Some("Back"));
        back_btn.add_css_class("more-options-back-btn");
        {
            let stack = stack.clone();
            back_btn.connect_clicked(move |_| {
                stack.set_visible_child_name("main");
            });
        }

        let submenu_title = Label::new(Some("Permissions"));
        submenu_title.set_xalign(0.0);
        submenu_title.add_css_class("more-options-submenu-title");

        let permissions_site_label = Label::new(None);
        permissions_site_label.set_xalign(0.0);
        permissions_site_label.set_ellipsize(pango::EllipsizeMode::End);
        permissions_site_label.add_css_class("more-options-row-subtitle");

        let header_text = GtkBox::new(Orientation::Vertical, 0);
        header_text.set_hexpand(true);
        header_text.set_valign(Align::Center);
        header_text.append(&submenu_title);
        header_text.append(&permissions_site_label);

        let submenu_header = GtkBox::new(Orientation::Horizontal, 6);
        submenu_header.set_valign(Align::Center);
        submenu_header.append(&back_btn);
        submenu_header.append(&header_text);
        permissions_page.append(&submenu_header);

        let sub_sep = Separator::new(Orientation::Horizontal);
        sub_sep.add_css_class("more-options-sep");
        permissions_page.append(&sub_sep);

        let list_box = GtkBox::new(Orientation::Vertical, 2);
        list_box.add_css_class("more-options-perm-list");

        let mut dropdowns = Vec::with_capacity(PermissionKind::ALL.len());
        for &kind in PermissionKind::ALL {
            let row = GtkBox::new(Orientation::Horizontal, 8);
            row.set_valign(Align::Center);
            row.add_css_class("more-options-perm-row");

            let icon = Image::from_icon_name(kind.icon_name());
            icon.set_pixel_size(15);
            icon.set_valign(Align::Center);
            icon.add_css_class("more-options-perm-icon");

            let label = Label::new(Some(kind.label()));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.add_css_class("more-options-perm-label");

            let dropdown = DropDown::from_strings(&["Ask", "Allow", "Block"]);
            dropdown.set_valign(Align::Center);
            dropdown.add_css_class("more-options-perm-dropdown");

            {
                let current_origin = current_origin.clone();
                let suppress_updates = suppress_updates.clone();
                let on_set_permission = on_set_permission.clone();
                dropdown.connect_selected_notify(move |dd| {
                    if suppress_updates.get() {
                        return;
                    }
                    let Some(origin) = current_origin.borrow().clone() else {
                        return;
                    };
                    let decision = PermissionDecision::from_dropdown_index(dd.selected());
                    on_set_permission(&origin, kind, decision);
                });
            }

            row.append(&icon);
            row.append(&label);
            row.append(&dropdown);
            list_box.append(&row);
            dropdowns.push((kind, dropdown));
        }

        let scrolled = ScrolledWindow::new();
        scrolled.set_policy(PolicyType::Never, PolicyType::Automatic);
        scrolled.set_propagate_natural_height(true);
        scrolled.set_max_content_height(PERMISSIONS_MAX_HEIGHT);
        scrolled.set_child(Some(&list_box));
        permissions_page.append(&scrolled);

        let permission_dropdowns = Rc::new(dropdowns);
        // Update the main-page summary whenever any dropdown changes.
        for (_, dropdown) in permission_dropdowns.iter() {
            let dropdowns_weak = Rc::downgrade(&permission_dropdowns);
            let subtitle = permissions_row_subtitle.clone();
            let suppress_updates = suppress_updates.clone();
            dropdown.connect_selected_notify(move |_| {
                if suppress_updates.get() {
                    return;
                }
                if let Some(dds) = dropdowns_weak.upgrade() {
                    subtitle.set_text(&summarize_dropdowns(&dds));
                }
            });
        }

        stack.add_named(&main_page, Some("main"));
        stack.add_named(&permissions_page, Some("permissions"));
        stack.set_visible_child_name("main");

        let bookmark_btn = bookmark_btn_opt.expect("bookmark quick action button");

        Self {
            popover,
            animator,
            stack,
            bookmark_btn,
            permissions_row_btn,
            permissions_row_subtitle,
            permissions_site_label,
            permission_dropdowns,
            current_origin,
            suppress_updates,
            settings_section,
            dev_mode_btn,
            adblock_row,
            adblock_icon,
            adblock_subtitle,
            adblock_switch,
            current_adblock_host,
            security_pill,
            security_icon,
            security_label,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_for(
        &self,
        anchor: &impl IsA<Widget>,
        position: PositionType,
        security: &PageSecurity,
        show_dev_mode: bool,
        is_bookmarked: bool,
        origin: Option<&str>,
        saved_permissions: &HashMap<PermissionKind, PermissionDecision>,
        adblock_host: Option<&str>,
        adblock_global_enabled: bool,
        adblock_site_enabled: bool,
    ) {
        let anchor_widget = anchor.as_ref();
        if self.popover.parent().as_ref() != Some(anchor_widget) {
            if self.popover.parent().is_some() {
                self.popover.unparent();
            }
            self.popover.set_parent(anchor_widget);
        }
        self.popover.set_position(position);
        self.stack.set_visible_child_name("main");
        self.settings_section.set_visible(true);
        self.dev_mode_btn.set_visible(show_dev_mode);
        self.bookmark_btn.set_sensitive(true);
        if is_bookmarked {
            self.bookmark_btn.set_icon_name("starred-symbolic");
            self.bookmark_btn.set_tooltip_text(Some("Remove Bookmark"));
        } else {
            self.bookmark_btn.set_icon_name("non-starred-symbolic");
            self.bookmark_btn.set_tooltip_text(Some("Bookmark"));
        }
        self.update_security(security);
        self.update_permissions(origin, saved_permissions);
        self.update_adblock(adblock_host, adblock_global_enabled, adblock_site_enabled);
        self.animator.popup();
    }

    fn update_adblock(&self, host: Option<&str>, global_enabled: bool, site_enabled: bool) {
        *self.current_adblock_host.borrow_mut() = host.map(|h| h.to_string());
        self.suppress_updates.set(true);
        match (host, global_enabled) {
            (Some(h), true) => {
                self.adblock_row.set_sensitive(true);
                self.adblock_switch.set_sensitive(true);
                self.adblock_switch.set_active(site_enabled);
                if site_enabled {
                    self.adblock_icon
                        .set_icon_name(Some("security-high-symbolic"));
                    self.adblock_subtitle.set_text(&format!("On for {h}"));
                } else {
                    self.adblock_icon
                        .set_icon_name(Some("security-low-symbolic"));
                    self.adblock_subtitle.set_text(&format!("Paused on {h}"));
                }
            }
            (Some(_), false) => {
                self.adblock_row.set_sensitive(false);
                self.adblock_switch.set_sensitive(false);
                self.adblock_switch.set_active(false);
                self.adblock_icon
                    .set_icon_name(Some("security-low-symbolic"));
                self.adblock_subtitle.set_text("Disabled globally");
            }
            (None, _) => {
                self.adblock_row.set_sensitive(false);
                self.adblock_switch.set_sensitive(false);
                self.adblock_switch.set_active(false);
                self.adblock_icon
                    .set_icon_name(Some("security-low-symbolic"));
                self.adblock_subtitle.set_text("Unavailable on this page");
            }
        }
        self.suppress_updates.set(false);
    }

    pub fn unparent(&self) {
        if self.popover.parent().is_some() {
            self.popover.unparent();
        }
    }

    fn update_permissions(
        &self,
        origin: Option<&str>,
        saved_permissions: &HashMap<PermissionKind, PermissionDecision>,
    ) {
        *self.current_origin.borrow_mut() = origin.map(|s| s.to_string());
        self.suppress_updates.set(true);

        if let Some(orig) = origin {
            self.permissions_row_btn.set_sensitive(true);
            self.permissions_site_label.set_text(display_origin(orig));
            for (kind, dropdown) in self.permission_dropdowns.iter() {
                let decision = saved_permissions
                    .get(kind)
                    .copied()
                    .unwrap_or(PermissionDecision::Ask);
                dropdown.set_selected(decision.to_dropdown_index());
            }
            self.permissions_row_subtitle
                .set_text(&summarize_permissions(saved_permissions));
        } else {
            self.permissions_row_btn.set_sensitive(false);
            self.permissions_site_label.set_text("");
            for (_, dropdown) in self.permission_dropdowns.iter() {
                dropdown.set_selected(PermissionDecision::Ask.to_dropdown_index());
            }
            self.permissions_row_subtitle
                .set_text("Not available for this page");
        }

        self.suppress_updates.set(false);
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

fn summarize_permissions(saved: &HashMap<PermissionKind, PermissionDecision>) -> String {
    let mut allowed = 0usize;
    let mut denied = 0usize;
    for decision in saved.values() {
        match decision {
            PermissionDecision::Allow => allowed += 1,
            PermissionDecision::Deny => denied += 1,
            PermissionDecision::Ask => {}
        }
    }
    format_permission_summary(allowed, denied)
}

fn summarize_dropdowns(dropdowns: &[(PermissionKind, DropDown)]) -> String {
    let mut allowed = 0usize;
    let mut denied = 0usize;
    for (_, dd) in dropdowns {
        match PermissionDecision::from_dropdown_index(dd.selected()) {
            PermissionDecision::Allow => allowed += 1,
            PermissionDecision::Deny => denied += 1,
            PermissionDecision::Ask => {}
        }
    }
    format_permission_summary(allowed, denied)
}

fn format_permission_summary(allowed: usize, denied: usize) -> String {
    match (allowed, denied) {
        (0, 0) => "Ask when requested".to_string(),
        (a, 0) => format!("{a} allowed"),
        (0, d) => format!("{d} blocked"),
        (a, d) => format!("{a} allowed, {d} blocked"),
    }
}
