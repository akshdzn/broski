use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, CheckButton, Image, Label, Orientation, Popover, PositionType,
    Widget, glib, pango,
};
use webkit6::PermissionRequest;
use webkit6::prelude::*;

use crate::browser::permissions::{
    PermissionDecision, PermissionKind, display_origin, format_permission_prompt_text,
};
use crate::ui::popover_anim::PopoverAnimator;

const PROMPT_WIDTH: i32 = 300;

pub type PermissionDecisionCallback =
    Rc<dyn Fn(&str, &[PermissionKind], PermissionDecision, bool)>;

struct PendingRequest {
    tab_id: u64,
    origin: String,
    kinds: Vec<PermissionKind>,
    detail: Option<String>,
    request: PermissionRequest,
    handled: bool,
}

impl PendingRequest {
    fn resolve(&mut self, allow: bool) {
        if self.handled {
            return;
        }
        self.handled = true;
        if allow {
            self.request.allow();
        } else {
            self.request.deny();
        }
    }
}

/// Animated popover anchored to the address bar that prompts the user
/// to allow or block site permission requests.
#[derive(Clone)]
pub struct PermissionPromptPopover {
    popover: Popover,
    animator: PopoverAnimator,
    icon_image: Image,
    origin_label: Label,
    message_label: Label,
    detail_label: Label,
    remember_check: CheckButton,
    active: Rc<RefCell<Option<PendingRequest>>>,
    queue: Rc<RefCell<VecDeque<PendingRequest>>>,
    is_private: bool,
    on_decision: PermissionDecisionCallback,
    anchor: Rc<RefCell<Option<glib::WeakRef<Widget>>>>,
    suppress_closed_deny: Rc<Cell<bool>>,
}

impl PermissionPromptPopover {
    pub fn new(is_private: bool, on_decision: PermissionDecisionCallback) -> Self {
        let root = GtkBox::new(Orientation::Vertical, 10);
        root.set_size_request(PROMPT_WIDTH, -1);
        root.add_css_class("permission-prompt-body");

        let popover = Popover::new();
        popover.set_has_arrow(true);
        popover.set_autohide(false);
        popover.add_css_class("permission-prompt-popover");
        let animator = PopoverAnimator::new(&popover);

        let icon_image = Image::from_icon_name("dialog-question-symbolic");
        icon_image.set_pixel_size(18);
        icon_image.set_margin_start(9);
        icon_image.set_margin_end(9);
        icon_image.set_valign(Align::Center);
        icon_image.set_halign(Align::Center);

        let icon_badge = GtkBox::new(Orientation::Horizontal, 0);
        icon_badge.set_size_request(36, 36);
        icon_badge.set_halign(Align::Start);
        icon_badge.set_valign(Align::Center);
        icon_badge.set_hexpand(false);
        icon_badge.add_css_class("permission-prompt-icon");
        icon_badge.append(&icon_image);

        let origin_label = Label::new(None);
        origin_label.set_xalign(0.0);
        origin_label.set_ellipsize(pango::EllipsizeMode::End);
        origin_label.add_css_class("permission-prompt-origin");

        let message_label = Label::new(None);
        message_label.set_xalign(0.0);
        message_label.set_wrap(true);
        message_label.set_max_width_chars(34);
        message_label.add_css_class("permission-prompt-message");

        let header_text = GtkBox::new(Orientation::Vertical, 2);
        header_text.set_hexpand(true);
        header_text.set_valign(Align::Center);
        header_text.append(&origin_label);
        header_text.append(&message_label);

        let header_row = GtkBox::new(Orientation::Horizontal, 10);
        header_row.append(&icon_badge);
        header_row.append(&header_text);
        root.append(&header_row);

        let detail_label = Label::new(None);
        detail_label.set_xalign(0.0);
        detail_label.set_wrap(true);
        detail_label.set_max_width_chars(38);
        detail_label.set_visible(false);
        detail_label.add_css_class("permission-prompt-detail");
        root.append(&detail_label);

        let remember_check = CheckButton::with_label("Remember this decision");
        remember_check.set_active(!is_private);
        remember_check.add_css_class("permission-prompt-remember");
        if is_private {
            remember_check.set_tooltip_text(Some("Private window decisions are cleared when closed"));
        }
        root.append(&remember_check);

        let actions_row = GtkBox::new(Orientation::Horizontal, 8);
        actions_row.set_halign(Align::End);
        actions_row.set_margin_top(2);

        let deny_btn = Button::with_label("Block");
        deny_btn.add_css_class("permission-btn-deny");

        let allow_btn = Button::with_label("Allow");
        allow_btn.add_css_class("suggested-action");
        allow_btn.add_css_class("permission-btn-allow");

        actions_row.append(&deny_btn);
        actions_row.append(&allow_btn);
        root.append(&actions_row);

        popover.set_child(Some(&root));

        let prompt = Self {
            popover,
            animator,
            icon_image,
            origin_label,
            message_label,
            detail_label,
            remember_check,
            active: Rc::new(RefCell::new(None)),
            queue: Rc::new(RefCell::new(VecDeque::new())),
            is_private,
            on_decision,
            anchor: Rc::new(RefCell::new(None)),
            suppress_closed_deny: Rc::new(Cell::new(false)),
        };

        {
            let p = prompt.clone();
            allow_btn.connect_clicked(move |_| {
                p.finish_active(PermissionDecision::Allow);
            });
        }
        {
            let p = prompt.clone();
            deny_btn.connect_clicked(move |_| {
                p.finish_active(PermissionDecision::Deny);
            });
        }
        {
            let p = prompt.clone();
            prompt.popover.connect_closed(move |_| {
                if p.suppress_closed_deny.take() {
                    return;
                }
                if let Some(mut req) = p.active.borrow_mut().take() {
                    req.resolve(false);
                    (p.on_decision)(&req.origin, &req.kinds, PermissionDecision::Deny, false);
                }
                p.show_next_if_idle();
            });
        }

        prompt
    }

    pub fn enqueue(
        &self,
        anchor: &impl IsA<Widget>,
        tab_id: u64,
        origin: String,
        kinds: Vec<PermissionKind>,
        detail: Option<String>,
        request: PermissionRequest,
    ) {
        *self.anchor.borrow_mut() = Some(anchor.as_ref().downgrade());
        let pending = PendingRequest {
            tab_id,
            origin,
            kinds,
            detail,
            request,
            handled: false,
        };
        if self.active.borrow().is_some() {
            self.queue.borrow_mut().push_back(pending);
            return;
        }
        self.present_request(pending);
    }

    /// Cancels and denies any pending permission prompts belonging to `tab_id`.
    pub fn cancel_for_tab(&self, tab_id: u64) {
        {
            let mut queue = self.queue.borrow_mut();
            let mut remaining = VecDeque::with_capacity(queue.len());
            while let Some(mut item) = queue.pop_front() {
                if item.tab_id == tab_id {
                    item.resolve(false);
                } else {
                    remaining.push_back(item);
                }
            }
            *queue = remaining;
        }

        let is_active_for_tab = self
            .active
            .borrow()
            .as_ref()
            .is_some_and(|r| r.tab_id == tab_id);
        if is_active_for_tab {
            if let Some(mut req) = self.active.borrow_mut().take() {
                req.resolve(false);
            }
            self.suppress_closed_deny.set(true);
            let p = self.clone();
            self.animator.popdown_then(move || {
                p.show_next_if_idle();
            });
        }
    }

    /// Denies all pending requests and detaches the popover from its parent widget.
    pub fn unparent(&self) {
        if let Some(mut req) = self.active.borrow_mut().take() {
            req.resolve(false);
        }
        for mut req in self.queue.borrow_mut().drain(..) {
            req.resolve(false);
        }
        self.suppress_closed_deny.set(true);
        if self.popover.parent().is_some() {
            self.popover.unparent();
        }
    }

    fn finish_active(&self, decision: PermissionDecision) {
        let Some(mut req) = self.active.borrow_mut().take() else {
            return;
        };
        let remember = self.remember_check.is_active();
        req.resolve(decision == PermissionDecision::Allow);
        (self.on_decision)(&req.origin, &req.kinds, decision, remember);

        self.suppress_closed_deny.set(true);
        let p = self.clone();
        self.animator.popdown_then(move || {
            p.show_next_if_idle();
        });
    }

    fn show_next_if_idle(&self) {
        if self.active.borrow().is_some() {
            return;
        }
        let next = self.queue.borrow_mut().pop_front();
        if let Some(pending) = next {
            self.present_request(pending);
        }
    }

    fn present_request(&self, pending: PendingRequest) {
        let anchor_opt = self
            .anchor
            .borrow()
            .as_ref()
            .and_then(|weak| weak.upgrade());
        let Some(anchor_widget) = anchor_opt else {
            let mut p = pending;
            p.resolve(false);
            return;
        };

        if self.popover.parent().as_ref() != Some(&anchor_widget) {
            if self.popover.parent().is_some() {
                self.suppress_closed_deny.set(true);
                self.popover.unparent();
            }
            self.popover.set_parent(&anchor_widget);
        }
        self.popover.set_position(PositionType::Bottom);

        let icon = pending
            .kinds
            .first()
            .map(|k| k.icon_name())
            .unwrap_or("dialog-question-symbolic");
        self.icon_image.set_icon_name(Some(icon));

        let host = display_origin(&pending.origin);
        self.origin_label.set_text(&format!("{host} wants to"));

        let phrase = format_permission_prompt_text(&pending.kinds);
        self.message_label.set_text(&format!("{phrase}."));

        if let Some(detail) = pending.detail.as_deref() {
            self.detail_label.set_text(detail);
            self.detail_label.set_visible(true);
        } else {
            self.detail_label.set_visible(false);
        }

        self.remember_check.set_active(!self.is_private);
        *self.active.borrow_mut() = Some(pending);
        self.suppress_closed_deny.set(false);
        self.animator.popup();
    }
}
