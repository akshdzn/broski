use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, EventControllerMotion, EventControllerScroll,
    EventControllerScrollFlags, Image, Label, Orientation, PropagationPhase, Stack, gdk, gio, glib,
    pango,
};
use webkit6::prelude::*;
use webkit6::{
    LoadEvent, NavigationAction, NavigationPolicyDecision, NavigationType, PolicyDecisionType,
    Settings as WebKitSettings, WebView,
};

use crate::browser::downloads::DownloadManager;
use crate::browser::favicon;
use crate::db::Database;
use crate::ui::downloads_page::{DOWNLOADS_PAGE_URL, DownloadsPage};

pub type CreateWebViewCallback =
    Rc<dyn Fn(&WebView, &NavigationAction) -> Option<gtk4::Widget>>;

pub const DEFAULT_ZOOM_LEVEL: f64 = 1.0;

const ZOOM_LEVELS: &[f64] = &[
    0.25, 0.33, 0.50, 0.67, 0.75, 0.80, 0.90, 1.00, 1.10, 1.25, 1.50, 1.75, 2.00, 2.50, 3.00,
    4.00, 5.00,
];

/// Returns the next zoom step above `current`, clamped to the maximum zoom level.
pub fn next_zoom_in(current: f64) -> f64 {
    ZOOM_LEVELS
        .iter()
        .copied()
        .find(|&level| level > current + 0.001)
        .unwrap_or(*ZOOM_LEVELS.last().unwrap())
}

/// Returns the next zoom step below `current`, clamped to the minimum zoom level.
pub fn next_zoom_out(current: f64) -> f64 {
    ZOOM_LEVELS
        .iter()
        .copied()
        .rev()
        .find(|&level| level < current - 0.001)
        .unwrap_or(*ZOOM_LEVELS.first().unwrap())
}

/// Returns `true` when `zoom` is effectively 100%.
pub fn is_default_zoom(zoom: f64) -> bool {
    (zoom - DEFAULT_ZOOM_LEVEL).abs() < 0.005
}

/// Formats a WebKit zoom factor as a percentage string (e.g. `"125%"`).
pub fn format_zoom_percent(zoom: f64) -> String {
    format!("{}%", (zoom * 100.0).round() as i32)
}

/// Represents the TLS/connection security state of a browser tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageSecurity {
    Secure,
    Insecure,
    CertificateError(String),
    Internal,
    Local,
    Unknown,
}

impl PageSecurity {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Secure => "Secure",
            Self::Insecure => "Not Secure",
            Self::CertificateError(_) => "Certificate Error",
            Self::Internal => "Internal Page",
            Self::Local => "Local Page",
            Self::Unknown => "Unknown",
        }
    }

    pub fn icon_name(&self) -> &'static str {
        match self {
            Self::Secure => "channel-secure-symbolic",
            Self::Insecure | Self::CertificateError(_) => "channel-insecure-symbolic",
            Self::Internal | Self::Local => "dialog-information-symbolic",
            Self::Unknown => "dialog-question-symbolic",
        }
    }

    pub fn css_class(&self) -> &'static str {
        match self {
            Self::Secure => "security-secure",
            Self::Insecure | Self::CertificateError(_) => "security-insecure",
            Self::Internal | Self::Local | Self::Unknown => "security-neutral",
        }
    }

    pub fn tooltip(&self) -> String {
        match self {
            Self::Secure => "Connection is encrypted with a valid TLS certificate".to_string(),
            Self::Insecure => "Connection is not encrypted (HTTP)".to_string(),
            Self::CertificateError(details) => {
                format!("TLS certificate problem: {details}")
            }
            Self::Internal => "Built-in Broski page".to_string(),
            Self::Local => "Local or browser-internal resource".to_string(),
            Self::Unknown => "Connection security status unavailable".to_string(),
        }
    }
}

/// Formats `gio::TlsCertificateFlags` into a concise human-readable list.
pub fn format_tls_flags(flags: gio::TlsCertificateFlags) -> String {
    let mut reasons = Vec::new();
    if flags.contains(gio::TlsCertificateFlags::UNKNOWN_CA) {
        reasons.push("untrusted issuer");
    }
    if flags.contains(gio::TlsCertificateFlags::BAD_IDENTITY) {
        reasons.push("hostname mismatch");
    }
    if flags.contains(gio::TlsCertificateFlags::NOT_ACTIVATED) {
        reasons.push("not yet valid");
    }
    if flags.contains(gio::TlsCertificateFlags::EXPIRED) {
        reasons.push("expired");
    }
    if flags.contains(gio::TlsCertificateFlags::REVOKED) {
        reasons.push("revoked");
    }
    if flags.contains(gio::TlsCertificateFlags::INSECURE) {
        reasons.push("weak algorithm");
    }
    if flags.contains(gio::TlsCertificateFlags::GENERIC_ERROR) {
        reasons.push("validation failed");
    }
    if reasons.is_empty() {
        "invalid certificate".to_string()
    } else {
        reasons.join(", ")
    }
}

/// Classifies page security from URI, internal-page flag, and optional WebKit TLS flags.
pub fn classify_page_security(
    uri: Option<&str>,
    is_internal: bool,
    tls_flags: Option<gio::TlsCertificateFlags>,
) -> PageSecurity {
    if is_internal {
        return PageSecurity::Internal;
    }
    let Some(uri) = uri.filter(|u| !u.is_empty()) else {
        return PageSecurity::Unknown;
    };
    let lower = uri.to_ascii_lowercase();
    if lower.starts_with("broski://") {
        PageSecurity::Internal
    } else if lower.starts_with("file://")
        || lower.starts_with("about:")
        || lower.starts_with("data:")
    {
        PageSecurity::Local
    } else if lower.starts_with("http://") {
        PageSecurity::Insecure
    } else if lower.starts_with("https://") {
        match tls_flags {
            Some(flags) if flags.is_empty() => PageSecurity::Secure,
            Some(flags) => PageSecurity::CertificateError(format_tls_flags(flags)),
            None => PageSecurity::Unknown,
        }
    } else {
        PageSecurity::Unknown
    }
}

/// Returns `true` when a navigation action is a middle-click on a link.
pub fn is_middle_click_link(nav_type: NavigationType, mouse_button: u32) -> bool {
    nav_type == NavigationType::LinkClicked && mouse_button == gdk::BUTTON_MIDDLE
}

/// Opens middle-clicked links in a new tab instead of navigating the current `WebView`.
pub fn connect_middle_click_new_tab(web_view: &WebView, on_open_new_tab: Rc<dyn Fn(&str)>) {
    web_view.connect_decide_policy(move |_, decision, decision_type| {
        if !matches!(
            decision_type,
            PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction
        ) {
            return false;
        }
        let Some(nav_decision) = decision.downcast_ref::<NavigationPolicyDecision>() else {
            return false;
        };
        let Some(nav_action) = nav_decision.navigation_action() else {
            return false;
        };
        if is_middle_click_link(nav_action.navigation_type(), nav_action.mouse_button())
            && let Some(req) = nav_action.request()
            && let Some(uri) = req.uri()
            && !uri.is_empty()
        {
            decision.ignore();
            on_open_new_tab(uri.as_str());
            return true;
        }
        false
    });
}

/// Callbacks from a `BrowserTab` to the owning `BrowserWindow`.
pub struct TabCallbacks {
    pub on_activate: Rc<dyn Fn(u64)>,
    pub on_close: Rc<dyn Fn(u64)>,
    pub on_state_changed: Rc<dyn Fn(u64)>,
    pub on_open_new_tab: Rc<dyn Fn(&str)>,
    pub on_create_web_view: CreateWebViewCallback,
    pub on_fullscreen_changed: Rc<dyn Fn(u64, bool)>,
}

/// Represents one browser tab: its `content_stack` (`WebView` + native `broski://` pages),
/// tab-strip widget, and visit tracking.
pub struct BrowserTab {
    pub id: u64,
    pub stack_name: String,
    pub content_stack: Stack,
    pub web_view: WebView,
    pub tab_widget: GtkBox,
    select_content: GtkBox,
    icon_image: Image,
    title_label: Label,
    close_btn: Button,
    download_manager: DownloadManager,
    internal_url: Rc<RefCell<Option<String>>>,
    downloads_page: Rc<RefCell<Option<DownloadsPage>>>,
    on_state_changed: Rc<dyn Fn(u64)>,
}

impl BrowserTab {
    pub fn new(
        id: u64,
        webkit_settings: &WebKitSettings,
        db: Database,
        download_manager: &DownloadManager,
        initial_uri: &str,
        callbacks: TabCallbacks,
    ) -> Self {
        let web_view = WebView::builder()
            .settings(webkit_settings)
            .hexpand(true)
            .vexpand(true)
            .build();
        let tab = Self::with_web_view(id, web_view, db, download_manager, callbacks);
        tab.load_uri(initial_uri);
        tab
    }

    pub fn from_web_view(
        id: u64,
        web_view: WebView,
        db: Database,
        download_manager: &DownloadManager,
        callbacks: TabCallbacks,
    ) -> Self {
        web_view.set_hexpand(true);
        web_view.set_vexpand(true);
        Self::with_web_view(id, web_view, db, download_manager, callbacks)
    }

    fn with_web_view(
        id: u64,
        web_view: WebView,
        db: Database,
        download_manager: &DownloadManager,
        callbacks: TabCallbacks,
    ) -> Self {
        let stack_name = format!("tab-{id}");
        let content_stack = Stack::new();
        content_stack.set_hexpand(true);
        content_stack.set_vexpand(true);
        content_stack.add_named(&web_view, Some("web"));
        content_stack.set_visible_child_name("web");

        let internal_url: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let downloads_page: Rc<RefCell<Option<DownloadsPage>>> = Rc::new(RefCell::new(None));

        // Tab header widget: [ Select Button (Icon + Label) | Close Button | Separator ]
        let tab_widget = GtkBox::new(Orientation::Horizontal, 4);
        tab_widget.add_css_class("browser-tab");
        tab_widget.set_hexpand(true);

        let icon_image = Image::from_icon_name("web-browser-symbolic");
        icon_image.set_pixel_size(16);
        icon_image.set_valign(Align::Center);
        icon_image.add_css_class("tab-favicon");

        let title_label = Label::new(Some("New Tab"));
        title_label.set_ellipsize(pango::EllipsizeMode::End);
        title_label.set_xalign(0.5);
        title_label.set_hexpand(true);

        let select_content = GtkBox::new(Orientation::Horizontal, 8);
        select_content.set_valign(Align::Center);
        select_content.append(&icon_image);
        select_content.append(&title_label);

        let select_btn = Button::new();
        select_btn.set_child(Some(&select_content));
        select_btn.set_has_frame(false);
        select_btn.set_can_focus(false);
        select_btn.set_hexpand(true);
        select_btn.add_css_class("tab-title-btn");

        let close_btn = Button::from_icon_name("window-close-symbolic");
        close_btn.set_has_frame(false);
        close_btn.set_valign(Align::Center);
        close_btn.set_tooltip_text(Some("Close Tab (Ctrl+W)"));
        close_btn.set_opacity(0.0);
        close_btn.set_can_target(false);

        tab_widget.append(&select_btn);
        tab_widget.append(&close_btn);

        let motion = EventControllerMotion::new();
        {
            let close_btn = close_btn.clone();
            motion.connect_enter(move |_, _, _| {
                close_btn.set_opacity(1.0);
                close_btn.set_can_target(true);
            });
        }
        {
            let close_btn = close_btn.clone();
            motion.connect_leave(move |_| {
                close_btn.set_opacity(0.0);
                close_btn.set_can_target(false);
            });
        }
        tab_widget.add_controller(motion);

        let on_activate = callbacks.on_activate.clone();
        select_btn.connect_clicked(move |_| {
            on_activate(id);
        });

        let on_close = callbacks.on_close.clone();
        close_btn.connect_clicked(move |_| {
            on_close(id);
        });

        let last_visit_id: Rc<Cell<Option<i64>>> = Rc::new(Cell::new(None));
        let last_recorded_uri: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
        let last_favicon_origin: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));

        // Title updates: refresh tab label, tooltip & update the recorded history row's title.
        {
            let title_label = title_label.clone();
            let tab_widget = tab_widget.clone();
            let db = db.clone();
            let last_visit_id = last_visit_id.clone();
            let on_state_changed = callbacks.on_state_changed.clone();
            let internal_url = internal_url.clone();
            web_view.connect_title_notify(move |wv| {
                if internal_url.borrow().is_some() {
                    return;
                }
                let real_title = wv
                    .title()
                    .map(|s| s.to_string())
                    .filter(|s| !s.is_empty());
                let display_title = real_title.clone().unwrap_or_else(|| {
                    wv.uri()
                        .map(|u| u.to_string())
                        .unwrap_or_else(|| "New Tab".to_string())
                });
                title_label.set_text(&display_title);
                tab_widget.set_tooltip_text(Some(&display_title));
                if let Some(visit_id) = last_visit_id.get()
                    && let Some(t) = real_title
                    && let Err(err) = db.update_visit_title(visit_id, &t)
                {
                    eprintln!("Failed to update history title: {err}");
                }
                on_state_changed(id);
            });
        }

        // Favicon updates: refresh tab icon, cache by origin, and preserve across same-origin SPA navigations.
        {
            let icon_image = icon_image.clone();
            let last_favicon_origin = last_favicon_origin.clone();
            let internal_url = internal_url.clone();
            web_view.connect_favicon_notify(move |wv| {
                if internal_url.borrow().is_some() {
                    return;
                }
                let current_uri = wv.uri().map(|u| u.to_string()).unwrap_or_default();
                let current_origin = favicon::origin_of(&current_uri).unwrap_or_default();

                if let Some(texture) = wv.favicon() {
                    favicon::cache_favicon(&current_uri, &texture);
                    *last_favicon_origin.borrow_mut() = current_origin;
                    icon_image.set_paintable(Some(&texture));
                } else if current_origin.is_empty()
                    || current_origin != *last_favicon_origin.borrow()
                {
                    *last_favicon_origin.borrow_mut() = String::new();
                    if let Some(cached) = favicon::cached_favicon(&current_uri) {
                        icon_image.set_paintable(Some(&cached));
                    } else {
                        icon_image.set_icon_name(Some("web-browser-symbolic"));
                    }
                }
            });
        }

        // URI updates: notify window so address bar stays synced.
        {
            let on_state_changed = callbacks.on_state_changed.clone();
            web_view.connect_uri_notify(move |_| {
                on_state_changed(id);
            });
        }

        // Load progress updates: notify window for progress bar.
        {
            let on_state_changed = callbacks.on_state_changed.clone();
            web_view.connect_estimated_load_progress_notify(move |_| {
                on_state_changed(id);
            });
        }

        // Zoom level updates: notify window so URL bar zoom indicator stays synced.
        {
            let on_state_changed = callbacks.on_state_changed.clone();
            web_view.connect_zoom_level_notify(move |_| {
                on_state_changed(id);
            });
        }

        // Fullscreen transitions (e.g., HTML5 video fullscreen).
        {
            let on_fullscreen_changed = callbacks.on_fullscreen_changed.clone();
            web_view.connect_enter_fullscreen(move |_| {
                on_fullscreen_changed(id, true);
                false
            });
        }
        {
            let on_fullscreen_changed = callbacks.on_fullscreen_changed.clone();
            web_view.connect_leave_fullscreen(move |_| {
                on_fullscreen_changed(id, false);
                false
            });
        }

        // Ctrl+scroll wheel zooms the page instead of scrolling.
        {
            let internal_url = internal_url.clone();
            let scroll_accum = Rc::new(Cell::new(0.0_f64));
            let scroll_ctrl = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
            scroll_ctrl.set_propagation_phase(PropagationPhase::Capture);
            scroll_ctrl.connect_scroll(move |ctrl, _dx, dy| {
                let state = ctrl.current_event_state();
                if !state.contains(gdk::ModifierType::CONTROL_MASK) {
                    scroll_accum.set(0.0);
                    return glib::Propagation::Proceed;
                }
                if internal_url.borrow().is_some() {
                    return glib::Propagation::Proceed;
                }
                let Some(wv) = ctrl.widget().and_downcast::<WebView>() else {
                    return glib::Propagation::Proceed;
                };
                if dy.abs() < f64::EPSILON {
                    return glib::Propagation::Stop;
                }

                let step_dir = if ctrl.unit() == gdk::ScrollUnit::Wheel {
                    scroll_accum.set(0.0);
                    if dy < 0.0 { 1 } else { -1 }
                } else {
                    let acc = scroll_accum.get() + dy;
                    const TOUCHPAD_SCROLL_THRESHOLD: f64 = 24.0;
                    if acc <= -TOUCHPAD_SCROLL_THRESHOLD {
                        scroll_accum.set(0.0);
                        1
                    } else if acc >= TOUCHPAD_SCROLL_THRESHOLD {
                        scroll_accum.set(0.0);
                        -1
                    } else {
                        scroll_accum.set(acc);
                        0
                    }
                };

                if step_dir > 0 {
                    wv.set_zoom_level(next_zoom_in(wv.zoom_level()));
                } else if step_dir < 0 {
                    wv.set_zoom_level(next_zoom_out(wv.zoom_level()));
                }
                glib::Propagation::Stop
            });
            web_view.add_controller(scroll_ctrl);
        }

        // Load lifecycle: record chronological history on Committed and refresh nav buttons.
        {
            let db = db.clone();
            let last_visit_id = last_visit_id.clone();
            let last_recorded_uri = last_recorded_uri.clone();
            let icon_image = icon_image.clone();
            let on_state_changed = callbacks.on_state_changed.clone();
            web_view.connect_load_changed(move |wv, event| {
                if event == LoadEvent::Committed
                    && let Some(uri) = wv.uri()
                {
                    let uri_str = uri.as_str();
                    if !uri_str.is_empty()
                        && uri_str != "about:blank"
                        && !uri_str.starts_with("broski://")
                    {
                        let mut prev = last_recorded_uri.borrow_mut();
                        if *prev != uri_str {
                            *prev = uri_str.to_string();
                            match db.record_visit(uri_str, "") {
                                Ok(visit_id) => last_visit_id.set(Some(visit_id)),
                                Err(err) => eprintln!("Failed to record visit: {err}"),
                            }
                        }
                    }
                } else if event == LoadEvent::Finished {
                    if let Some(visit_id) = last_visit_id.get()
                        && let Some(title) = wv.title().map(|t| t.to_string()).filter(|t| !t.is_empty())
                        && let Err(err) = db.update_visit_title(visit_id, &title)
                    {
                        eprintln!("Failed to update history title: {err}");
                    }
                    favicon::resolve_tab_favicon(wv, &icon_image);
                }
                on_state_changed(id);
            });
        }

        // Handle target="_blank" / window.open() via related WebView creation.
        {
            let on_create_web_view = callbacks.on_create_web_view.clone();
            web_view.connect_create(move |wv, nav_action| on_create_web_view(wv, nav_action));
        }

        // Handle middle-clicking links by opening them in a new tab.
        connect_middle_click_new_tab(&web_view, callbacks.on_open_new_tab.clone());

        // Close the tab if the page requests window.close().
        {
            let on_close = callbacks.on_close.clone();
            web_view.connect_close(move |_| {
                on_close(id);
            });
        }

        // Sync initial title/favicon when adopting an already-initialized WebView.
        if let Some(title) = web_view
            .title()
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
        {
            title_label.set_text(&title);
            tab_widget.set_tooltip_text(Some(&title));
        } else if let Some(uri) = web_view
            .uri()
            .map(|u| u.to_string())
            .filter(|u| !u.is_empty())
        {
            title_label.set_text(&uri);
            tab_widget.set_tooltip_text(Some(&uri));
        }
        if let Some(texture) = web_view.favicon() {
            icon_image.set_paintable(Some(&texture));
        }

        Self {
            id,
            stack_name,
            content_stack,
            web_view,
            tab_widget,
            select_content,
            icon_image,
            title_label,
            close_btn,
            download_manager: download_manager.clone(),
            internal_url,
            downloads_page,
            on_state_changed: callbacks.on_state_changed,
        }
    }

    pub fn load_uri(&self, uri: &str) {
        if uri.starts_with(DOWNLOADS_PAGE_URL) {
            let mut dp_opt = self.downloads_page.borrow_mut();
            let page = dp_opt.get_or_insert_with(|| {
                let p = DownloadsPage::new(self.download_manager.clone());
                self.content_stack.add_named(&p.root, Some("downloads"));
                p
            });
            page.refresh();
            *self.internal_url.borrow_mut() = Some(DOWNLOADS_PAGE_URL.to_string());
            self.content_stack.set_visible_child_name("downloads");
            self.title_label.set_text("Downloads");
            self.tab_widget.set_tooltip_text(Some("Downloads"));
            self.icon_image.set_icon_name(Some("folder-download-symbolic"));
            (self.on_state_changed)(self.id);
        } else {
            *self.internal_url.borrow_mut() = None;
            self.content_stack.set_visible_child_name("web");
            self.sync_web_header();
            self.web_view.load_uri(uri);
            (self.on_state_changed)(self.id);
        }
    }

    fn sync_web_header(&self) {
        let title = self
            .web_view
            .title()
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| self.web_view.uri().map(|u| u.to_string()))
            .unwrap_or_else(|| "New Tab".to_string());
        self.title_label.set_text(&title);
        self.tab_widget.set_tooltip_text(Some(&title));
        if let Some(texture) = self.web_view.favicon() {
            self.icon_image.set_paintable(Some(&texture));
        } else if let Some(uri) = self.web_view.uri()
            && let Some(cached) = favicon::cached_favicon(uri.as_str())
        {
            self.icon_image.set_paintable(Some(&cached));
        } else {
            self.icon_image.set_icon_name(Some("web-browser-symbolic"));
        }
    }

    pub fn is_internal_page(&self) -> bool {
        self.internal_url.borrow().is_some()
    }

    pub fn current_uri(&self) -> Option<String> {
        if let Some(internal) = self.internal_url.borrow().clone() {
            return Some(internal);
        }
        self.web_view.uri().map(|u| u.to_string())
    }

    pub fn can_go_back(&self) -> bool {
        if self.is_internal_page() {
            self.web_view
                .uri()
                .is_some_and(|u| !u.is_empty())
        } else {
            self.web_view.can_go_back()
        }
    }

    pub fn can_go_forward(&self) -> bool {
        !self.is_internal_page() && self.web_view.can_go_forward()
    }

    pub fn go_back(&self) {
        if self.is_internal_page() {
            if self.web_view.uri().is_some_and(|u| !u.is_empty()) {
                *self.internal_url.borrow_mut() = None;
                self.content_stack.set_visible_child_name("web");
                self.sync_web_header();
                (self.on_state_changed)(self.id);
            }
        } else {
            self.web_view.go_back();
        }
    }

    pub fn go_forward(&self) {
        if !self.is_internal_page() {
            self.web_view.go_forward();
        }
    }

    pub fn reload(&self) {
        if self.is_internal_page() {
            if let Some(page) = self.downloads_page.borrow().as_ref() {
                page.refresh();
            }
        } else {
            self.web_view.reload();
        }
    }

    pub fn stop_loading(&self) {
        if !self.is_internal_page() {
            self.web_view.stop_loading();
        }
    }

    pub fn is_loading(&self) -> bool {
        !self.is_internal_page() && self.web_view.is_loading()
    }

    pub fn estimated_load_progress(&self) -> f64 {
        if self.is_internal_page() {
            1.0
        } else {
            self.web_view.estimated_load_progress()
        }
    }

    pub fn zoom_level(&self) -> f64 {
        if self.is_internal_page() {
            DEFAULT_ZOOM_LEVEL
        } else {
            self.web_view.zoom_level()
        }
    }

    pub fn zoom_in(&self) {
        if !self.is_internal_page() {
            self.web_view
                .set_zoom_level(next_zoom_in(self.web_view.zoom_level()));
        }
    }

    pub fn zoom_out(&self) {
        if !self.is_internal_page() {
            self.web_view
                .set_zoom_level(next_zoom_out(self.web_view.zoom_level()));
        }
    }

    pub fn reset_zoom(&self) {
        if !self.is_internal_page() {
            self.web_view.set_zoom_level(DEFAULT_ZOOM_LEVEL);
        }
    }

    pub fn security_status(&self) -> PageSecurity {
        if self.is_internal_page() {
            return PageSecurity::Internal;
        }
        let uri = self.web_view.uri();
        let tls_flags = self.web_view.tls_info().map(|(_cert, flags)| flags);
        classify_page_security(uri.as_deref(), false, tls_flags)
    }

    pub fn open_inspector(&self) {
        if self.is_internal_page() {
            return;
        }
        if let Some(inspector) = self.web_view.inspector() {
            inspector.show();
        }
    }

    pub fn set_active_style(&self, active: bool) {
        if active {
            self.tab_widget.add_css_class("active-tab");
        } else {
            self.tab_widget.remove_css_class("active-tab");
        }
    }

    /// Updates tab presentation for horizontal, vertical expanded, or vertical compact mode.
    pub fn set_layout_mode(&self, vertical: bool, compact: bool) {
        if vertical {
            self.tab_widget.add_css_class("vertical-tab");
            self.select_content.set_halign(Align::Fill);
            self.icon_image.set_visible(true);
            if compact {
                self.tab_widget.add_css_class("compact-tab");
                self.title_label.set_visible(false);
                self.title_label.set_hexpand(false);
                self.close_btn.set_visible(false);
                self.icon_image.set_halign(Align::Center);
                self.icon_image.set_hexpand(true);
            } else {
                self.tab_widget.remove_css_class("compact-tab");
                self.title_label.set_visible(true);
                self.title_label.set_hexpand(true);
                self.title_label.set_xalign(0.0);
                self.close_btn.set_visible(true);
                self.icon_image.set_halign(Align::Start);
                self.icon_image.set_hexpand(false);
            }
        } else {
            self.tab_widget.remove_css_class("vertical-tab");
            self.tab_widget.remove_css_class("compact-tab");
            self.select_content.set_halign(Align::Center);
            self.icon_image.set_visible(true);
            self.icon_image.set_halign(Align::Start);
            self.icon_image.set_hexpand(false);
            self.title_label.set_visible(true);
            self.title_label.set_hexpand(false);
            self.title_label.set_xalign(0.0);
            self.close_btn.set_visible(true);
        }
    }

    pub fn display_title(&self) -> String {
        self.title_label.text().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_ZOOM_LEVEL, PageSecurity, classify_page_security, format_zoom_percent,
        is_default_zoom, is_middle_click_link, next_zoom_in, next_zoom_out,
    };
    use gtk4::{gdk, gio};
    use webkit6::NavigationType;

    #[test]
    fn zoom_steps_advance_and_clamp() {
        assert_eq!(next_zoom_in(1.0), 1.1);
        assert_eq!(next_zoom_in(1.1), 1.25);
        assert_eq!(next_zoom_in(5.0), 5.0);

        assert_eq!(next_zoom_out(1.0), 0.9);
        assert_eq!(next_zoom_out(0.9), 0.8);
        assert_eq!(next_zoom_out(0.25), 0.25);

        assert!(is_default_zoom(DEFAULT_ZOOM_LEVEL));
        assert!(is_default_zoom(1.001));
        assert!(!is_default_zoom(1.1));
        assert_eq!(format_zoom_percent(1.0), "100%");
        assert_eq!(format_zoom_percent(1.25), "125%");
        assert_eq!(format_zoom_percent(0.67), "67%");
    }

    #[test]
    fn detects_middle_click_on_links_only() {
        assert!(is_middle_click_link(
            NavigationType::LinkClicked,
            gdk::BUTTON_MIDDLE
        ));
        assert!(!is_middle_click_link(
            NavigationType::LinkClicked,
            gdk::BUTTON_PRIMARY
        ));
        assert!(!is_middle_click_link(
            NavigationType::LinkClicked,
            gdk::BUTTON_SECONDARY
        ));
        assert!(!is_middle_click_link(
            NavigationType::Other,
            gdk::BUTTON_MIDDLE
        ));
        assert!(!is_middle_click_link(
            NavigationType::FormSubmitted,
            gdk::BUTTON_MIDDLE
        ));
    }

    #[test]
    fn classifies_page_security_states() {
        assert_eq!(
            classify_page_security(
                Some("https://example.com"),
                false,
                Some(gio::TlsCertificateFlags::empty())
            ),
            PageSecurity::Secure
        );
        assert_eq!(
            classify_page_security(
                Some("https://example.com"),
                false,
                Some(gio::TlsCertificateFlags::EXPIRED | gio::TlsCertificateFlags::BAD_IDENTITY)
            ),
            PageSecurity::CertificateError("hostname mismatch, expired".to_string())
        );
        assert_eq!(
            classify_page_security(Some("https://example.com"), false, None),
            PageSecurity::Unknown
        );
        assert_eq!(
            classify_page_security(Some("http://example.com"), false, None),
            PageSecurity::Insecure
        );
        assert_eq!(
            classify_page_security(Some("broski://downloads"), false, None),
            PageSecurity::Internal
        );
        assert_eq!(
            classify_page_security(Some("https://example.com"), true, None),
            PageSecurity::Internal
        );
        assert_eq!(
            classify_page_security(Some("about:blank"), false, None),
            PageSecurity::Local
        );
        assert_eq!(
            classify_page_security(Some("file:///tmp/index.html"), false, None),
            PageSecurity::Local
        );
        assert_eq!(
            classify_page_security(None, false, None),
            PageSecurity::Unknown
        );
        assert_eq!(
            classify_page_security(Some(""), false, None),
            PageSecurity::Unknown
        );
    }
}
