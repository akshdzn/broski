use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, GestureClick, GestureDrag, Image, Label, Orientation, Overflow,
    PolicyType, Popover, PositionType, ScrolledWindow, Stack, WindowHandle, gdk, glib,
};

const DEFAULT_SIDEBAR_WIDTH: i32 = 240;
const MIN_SIDEBAR_WIDTH: i32 = 180;
const MAX_SIDEBAR_WIDTH: i32 = 420;
const COMPACT_SIDEBAR_WIDTH: i32 = 56;
const ANIM_DURATION_MS: f64 = 220.0;

/// Attaches a right-click context menu with "New Tab" and "New Private Tab" to a button.
pub fn attach_new_tab_context_menu(
    button: &Button,
    on_new_tab: Rc<dyn Fn()>,
    on_new_private_tab: Rc<dyn Fn()>,
) {
    let menu_box = GtkBox::new(Orientation::Vertical, 2);

    let new_tab_item = Button::with_label("New Tab");
    new_tab_item.set_has_frame(false);
    new_tab_item.add_css_class("history-context-btn");
    if let Some(child) = new_tab_item.child().and_downcast::<Label>() {
        child.set_xalign(0.0);
    }

    let private_tab_item = Button::with_label("New Private Tab");
    private_tab_item.set_has_frame(false);
    private_tab_item.add_css_class("history-context-btn");
    if let Some(child) = private_tab_item.child().and_downcast::<Label>() {
        child.set_xalign(0.0);
    }

    menu_box.append(&new_tab_item);
    menu_box.append(&private_tab_item);

    let popover = Popover::new();
    popover.set_has_arrow(true);
    popover.set_autohide(true);
    popover.set_position(PositionType::Bottom);
    popover.add_css_class("history-context-popover");
    popover.set_child(Some(&menu_box));
    popover.set_parent(button);

    {
        let popover = popover.clone();
        new_tab_item.connect_clicked(move |_| {
            popover.popdown();
            on_new_tab();
        });
    }
    {
        let popover = popover.clone();
        private_tab_item.connect_clicked(move |_| {
            popover.popdown();
            on_new_private_tab();
        });
    }

    let right_click = GestureClick::new();
    right_click.set_button(gdk::BUTTON_SECONDARY);
    right_click.connect_pressed(move |_, _, _, _| {
        popover.popup();
    });
    button.add_controller(right_click);
}

/// Zen-style left vertical tab sidebar with integrated window controls, URL bar,
/// scrollable tab list, compact icon-only mode, and right-edge resize handle.
#[derive(Clone)]
pub struct TabSidebar {
    pub root: GtkBox,
    container: GtkBox,
    resize_handle: GtkBox,
    nav_slot: GtkBox,
    spacer: GtkBox,
    url_slot: GtkBox,
    tab_strip_slot: GtkBox,
    content_stack: Stack,
    library_slot: GtkBox,
    bottom_bar: GtkBox,
    sidebar_slot: GtkBox,
    bottom_spacer: GtkBox,
    downloads_slot: GtkBox,
    collapse_btn: Button,
    new_tab_inner: GtkBox,
    new_tab_label: Label,
    compact: Rc<Cell<bool>>,
    expanded_width: Rc<Cell<i32>>,
    anim_gen: Rc<Cell<u64>>,
}

impl TabSidebar {
    pub fn new(
        on_toggle_compact: Rc<dyn Fn()>,
        on_new_tab: Rc<dyn Fn()>,
        on_new_private_tab: Rc<dyn Fn()>,
    ) -> Self {
        let compact = Rc::new(Cell::new(false));
        let expanded_width = Rc::new(Cell::new(DEFAULT_SIDEBAR_WIDTH));
        let anim_gen = Rc::new(Cell::new(0));

        let container = GtkBox::new(Orientation::Vertical, 8);
        container.set_size_request(DEFAULT_SIDEBAR_WIDTH, -1);
        container.set_overflow(Overflow::Hidden);
        container.set_hexpand(false);
        container.set_vexpand(true);
        container.add_css_class("tab-sidebar");

        // Tabs page inside content_stack
        let tabs_page = GtkBox::new(Orientation::Vertical, 8);
        tabs_page.set_vexpand(true);
        tabs_page.set_hexpand(true);

        // Top bar inside a WindowHandle so the user can drag the window from the sidebar header.
        let top_bar_inner = GtkBox::new(Orientation::Horizontal, 4);

        let nav_slot = GtkBox::new(Orientation::Horizontal, 2);
        nav_slot.set_valign(Align::Center);

        let spacer = GtkBox::new(Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let collapse_btn = Button::from_icon_name("sidebar-show-symbolic");
        collapse_btn.set_has_frame(false);
        collapse_btn.set_valign(Align::Center);
        collapse_btn.set_tooltip_text(Some("Toggle Compact Sidebar (Ctrl+B)"));
        collapse_btn.connect_clicked(move |_| on_toggle_compact());

        top_bar_inner.append(&nav_slot);
        top_bar_inner.append(&spacer);
        top_bar_inner.append(&collapse_btn);

        let window_handle = WindowHandle::new();
        window_handle.set_child(Some(&top_bar_inner));
        tabs_page.append(&window_handle);

        // URL bar slot
        let url_slot = GtkBox::new(Orientation::Horizontal, 0);
        tabs_page.append(&url_slot);

        // "+ New Tab" button pinned above the scrollable tab list
        let new_tab_inner = GtkBox::new(Orientation::Horizontal, 8);
        new_tab_inner.set_halign(Align::Start);
        new_tab_inner.set_valign(Align::Center);

        let new_tab_icon = Image::from_icon_name("list-add-symbolic");
        new_tab_icon.set_pixel_size(16);
        let new_tab_label = Label::new(Some("New Tab"));

        new_tab_inner.append(&new_tab_icon);
        new_tab_inner.append(&new_tab_label);

        let new_tab_btn = Button::new();
        new_tab_btn.set_child(Some(&new_tab_inner));
        new_tab_btn.set_has_frame(false);
        new_tab_btn.set_hexpand(true);
        new_tab_btn.set_tooltip_text(Some("New Tab (Ctrl+T)"));
        new_tab_btn.add_css_class("new-tab-vertical-btn");
        {
            let on_new_tab = on_new_tab.clone();
            new_tab_btn.connect_clicked(move |_| on_new_tab());
        }
        attach_new_tab_context_menu(&new_tab_btn, on_new_tab, on_new_private_tab);
        tabs_page.append(&new_tab_btn);

        // Scrollable tab strip
        let tab_strip_slot = GtkBox::new(Orientation::Vertical, 0);
        tab_strip_slot.set_vexpand(true);

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .child(&tab_strip_slot)
            .build();
        tabs_page.append(&scrolled);

        // Library page inside content_stack (populated by LibrarySidebar)
        let library_slot = GtkBox::new(Orientation::Vertical, 0);
        library_slot.set_vexpand(true);
        library_slot.set_hexpand(true);

        let library_handle = WindowHandle::new();
        library_handle.set_vexpand(true);
        library_handle.set_hexpand(true);
        library_handle.set_child(Some(&library_slot));

        let content_stack = Stack::new();
        content_stack.set_hhomogeneous(false);
        content_stack.set_vexpand(true);
        content_stack.set_hexpand(true);
        content_stack.add_named(&tabs_page, Some("tabs"));
        content_stack.add_named(&library_handle, Some("library"));
        content_stack.set_visible_child_name("tabs");
        container.append(&content_stack);

        // Bottom utility bar (Library toggle on left, Downloads on right)
        let bottom_bar = GtkBox::new(Orientation::Horizontal, 4);

        let sidebar_slot = GtkBox::new(Orientation::Horizontal, 0);
        let bottom_spacer = GtkBox::new(Orientation::Horizontal, 0);
        bottom_spacer.set_hexpand(true);
        let downloads_slot = GtkBox::new(Orientation::Horizontal, 0);
        downloads_slot.set_halign(Align::End);

        bottom_bar.append(&sidebar_slot);
        bottom_bar.append(&bottom_spacer);
        bottom_bar.append(&downloads_slot);
        container.append(&bottom_bar);

        // Right-edge resize handle
        let resize_handle = GtkBox::new(Orientation::Vertical, 0);
        resize_handle.set_size_request(5, -1);
        resize_handle.set_cursor_from_name(Some("col-resize"));

        let drag = GestureDrag::new();
        let drag_start_width = Rc::new(Cell::new(DEFAULT_SIDEBAR_WIDTH));
        {
            let container = container.clone();
            let drag_start_width = drag_start_width.clone();
            drag.connect_drag_begin(move |_, _, _| {
                drag_start_width.set(container.width().max(MIN_SIDEBAR_WIDTH));
            });
        }
        {
            let container = container.clone();
            let expanded_width = expanded_width.clone();
            drag.connect_drag_update(move |_, offset_x, _| {
                let new_width =
                    (drag_start_width.get() + offset_x as i32).clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
                expanded_width.set(new_width);
                container.set_size_request(new_width, -1);
            });
        }
        resize_handle.add_controller(drag);

        let root = GtkBox::new(Orientation::Horizontal, 0);
        root.set_hexpand(false);
        root.set_vexpand(true);
        root.append(&container);
        root.append(&resize_handle);

        Self {
            root,
            container,
            resize_handle,
            nav_slot,
            spacer,
            url_slot,
            tab_strip_slot,
            content_stack,
            library_slot,
            bottom_bar,
            sidebar_slot,
            bottom_spacer,
            downloads_slot,
            collapse_btn,
            new_tab_inner,
            new_tab_label,
            compact,
            expanded_width,
            anim_gen,
        }
    }

    pub fn is_compact(&self) -> bool {
        self.compact.get()
    }

    pub fn library_slot(&self) -> &GtkBox {
        &self.library_slot
    }

    pub fn set_library_mode(&self, active: bool) {
        self.content_stack
            .set_visible_child_name(if active { "library" } else { "tabs" });
    }

    pub fn set_compact(&self, compact: bool) {
        self.compact.set(compact);
        let anim_id = self.anim_gen.get().wrapping_add(1);
        self.anim_gen.set(anim_id);

        let start_w = self.container.width().max(COMPACT_SIDEBAR_WIDTH);
        let target_w = if compact {
            COMPACT_SIDEBAR_WIDTH
        } else {
            self.expanded_width.get()
        };

        if compact {
            self.apply_compact_widgets(true);
        }

        let start_time = Instant::now();
        let sidebar = self.clone();
        glib::timeout_add_local(Duration::from_millis(16), move || {
            if sidebar.anim_gen.get() != anim_id {
                return glib::ControlFlow::Break;
            }
            let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;
            let t = (elapsed / ANIM_DURATION_MS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            let w = (start_w as f64 + (target_w - start_w) as f64 * eased).round() as i32;
            sidebar.container.set_size_request(w, -1);

            if t >= 1.0 {
                if !compact {
                    sidebar.apply_compact_widgets(false);
                }
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    fn apply_compact_widgets(&self, compact: bool) {
        if compact {
            self.container.add_css_class("compact-sidebar");
            self.nav_slot.set_visible(false);
            self.spacer.set_visible(false);
            self.url_slot.set_visible(false);
            self.new_tab_label.set_visible(false);
            self.new_tab_inner.set_hexpand(true);
            self.new_tab_inner.set_halign(Align::Center);
            self.resize_handle.set_visible(false);
            self.collapse_btn.set_hexpand(true);
            self.collapse_btn.set_halign(Align::Fill);
            self.bottom_bar.set_orientation(Orientation::Vertical);
            self.bottom_spacer.set_visible(false);
            self.sidebar_slot.set_hexpand(true);
            self.sidebar_slot.set_halign(Align::Fill);
            if let Some(sb) = self.sidebar_slot.first_child() {
                sb.set_hexpand(true);
                sb.set_halign(Align::Fill);
            }
            self.downloads_slot.set_hexpand(true);
            self.downloads_slot.set_halign(Align::Fill);
            if let Some(db) = self.downloads_slot.first_child() {
                db.set_hexpand(true);
                db.set_halign(Align::Fill);
            }
        } else {
            self.container.remove_css_class("compact-sidebar");
            self.nav_slot.set_visible(true);
            self.spacer.set_visible(true);
            self.url_slot.set_visible(true);
            self.new_tab_label.set_visible(true);
            self.new_tab_inner.set_hexpand(false);
            self.new_tab_inner.set_halign(Align::Start);
            self.resize_handle.set_visible(true);
            self.collapse_btn.set_hexpand(false);
            self.collapse_btn.set_halign(Align::End);
            self.bottom_bar.set_orientation(Orientation::Horizontal);
            self.bottom_spacer.set_visible(true);
            self.sidebar_slot.set_hexpand(false);
            self.sidebar_slot.set_halign(Align::Start);
            if let Some(sb) = self.sidebar_slot.first_child() {
                sb.set_hexpand(false);
                sb.set_halign(Align::Start);
            }
            self.downloads_slot.set_hexpand(false);
            self.downloads_slot.set_halign(Align::End);
            if let Some(db) = self.downloads_slot.first_child() {
                db.set_hexpand(false);
                db.set_halign(Align::End);
            }
        }
    }

    pub fn attach_controls(
        &self,
        back_btn: &Button,
        forward_btn: &Button,
        reload_btn: &Button,
        url_widget: &impl IsA<gtk4::Widget>,
        tab_strip: &GtkBox,
        sidebar_btn: &Button,
        downloads_btn: &Button,
    ) {
        Self::reparent_to_box(back_btn, &self.nav_slot);
        Self::reparent_to_box(forward_btn, &self.nav_slot);
        Self::reparent_to_box(reload_btn, &self.nav_slot);

        Self::reparent_to_box(url_widget, &self.url_slot);

        tab_strip.set_orientation(Orientation::Vertical);
        tab_strip.set_homogeneous(false);
        tab_strip.set_spacing(2);
        Self::reparent_to_box(tab_strip, &self.tab_strip_slot);

        Self::reparent_to_box(sidebar_btn, &self.sidebar_slot);
        Self::reparent_to_box(downloads_btn, &self.downloads_slot);
    }

    fn reparent_to_box(widget: &impl IsA<gtk4::Widget>, target: &GtkBox) {
        let w = widget.as_ref();
        if let Some(parent) = w.parent() {
            if parent == *target {
                return;
            }
            if let Ok(box_parent) = parent.clone().downcast::<GtkBox>() {
                box_parent.remove(w);
            } else if let Ok(hb_parent) = parent.downcast::<gtk4::HeaderBar>() {
                hb_parent.remove(w);
            }
        }
        target.append(w);
    }
}
