use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, EventControllerMotion, EventControllerScroll,
    EventControllerScrollFlags, Image, Label, Orientation, PropagationPhase, Settings, Stack, gdk,
    gio, glib, pango,
};
use webkit6::prelude::*;
use webkit6::{
    ContextMenuAction, ContextMenuItem, FindOptions, LoadEvent, NavigationAction,
    NavigationPolicyDecision, NavigationType, PermissionRequest, PolicyDecisionType,
    PrintOperation, Settings as WebKitSettings, WebView,
};

use crate::browser::adblock::AdblockManager;
use crate::browser::downloads::{
    DownloadManager, default_downloads_dir, suggested_filename_from_url,
};
use crate::browser::favicon;
use crate::browser::permissions::{
    PermissionDecision, PermissionKind, classify_permission_request, normalize_origin,
    normalize_security_origin, permission_request_detail,
};
use crate::db::Database;

pub type CreateWebViewCallback =
    Rc<dyn Fn(&WebView, &NavigationAction) -> Option<gtk4::Widget>>;

pub const DEFAULT_ZOOM_LEVEL: f64 = 1.0;
pub const MAX_FIND_MATCHES: u32 = 1000;
const TAB_SLIDE_ANIM_MS: u32 = 220;

const FIND_HIGHLIGHT_SCRIPT: &str = r#"
(() => {
    if (window.__broskiFind) return true;

    const OVERLAY_ID = '__broski-find-overlay';
    const MAX_MATCHES = 1000;
    const SKIP_TAGS = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'SVG', 'TITLE']);

    let overlay = null;
    let ranges = [];
    let activeIndex = -1;
    let capped = false;
    let rafId = 0;
    let listenersAttached = false;

    function ensureOverlay() {
        if (!overlay || !overlay.isConnected) {
            overlay = document.getElementById(OVERLAY_ID);
            if (!overlay) {
                overlay = document.createElement('div');
                overlay.id = OVERLAY_ID;
                overlay.setAttribute('aria-hidden', 'true');
                overlay.style.cssText = [
                    'position: fixed',
                    'inset: 0',
                    'width: 100%',
                    'height: 100%',
                    'pointer-events: none',
                    'z-index: 2147483647',
                    'overflow: hidden',
                ].join(';');
                document.documentElement.appendChild(overlay);
            }
        }
        return overlay;
    }

    function scheduleRender() {
        if (rafId || ranges.length === 0) return;
        rafId = requestAnimationFrame(() => {
            rafId = 0;
            render();
        });
    }

    function attachListeners() {
        if (listenersAttached) return;
        window.addEventListener('scroll', scheduleRender, { capture: true, passive: true });
        window.addEventListener('resize', scheduleRender, { passive: true });
        listenersAttached = true;
    }

    function detachListeners() {
        if (!listenersAttached) return;
        window.removeEventListener('scroll', scheduleRender, { capture: true });
        window.removeEventListener('resize', scheduleRender);
        listenersAttached = false;
    }

    function render() {
        if (!ranges.length) {
            if (overlay) overlay.textContent = '';
            return;
        }
        const host = ensureOverlay();
        const frag = document.createDocumentFragment();
        const vh = window.innerHeight || document.documentElement.clientHeight;
        const vw = window.innerWidth || document.documentElement.clientWidth;
        const margin = 120;

        for (let i = 0; i < ranges.length; i++) {
            const isActive = i === activeIndex;
            let clientRects;
            try {
                clientRects = ranges[i].getClientRects();
            } catch (_) {
                continue;
            }
            for (let j = 0; j < clientRects.length; j++) {
                const r = clientRects[j];
                if (r.width === 0 || r.height === 0) continue;
                if (
                    r.bottom < -margin ||
                    r.top > vh + margin ||
                    r.right < -margin ||
                    r.left > vw + margin
                ) {
                    continue;
                }
                const box = document.createElement('div');
                if (isActive) {
                    const padX = 4;
                    const padY = 2;
                    box.style.cssText = [
                        'position: fixed',
                        `left: ${r.left - padX}px`,
                        `top: ${r.top - padY}px`,
                        `width: ${r.width + padX * 2}px`,
                        `height: ${r.height + padY * 2}px`,
                        'border-radius: 4px',
                        'background: rgba(255, 149, 0, 0.36)',
                        'box-shadow: 0 0 0 2px rgba(255, 149, 0, 0.92), 0 2px 8px rgba(0, 0, 0, 0.22)',
                        'pointer-events: none',
                        'box-sizing: border-box',
                    ].join(';');
                } else {
                    const padX = 1;
                    const padY = 0;
                    box.style.cssText = [
                        'position: fixed',
                        `left: ${r.left - padX}px`,
                        `top: ${r.top - padY}px`,
                        `width: ${r.width + padX * 2}px`,
                        `height: ${r.height + padY * 2}px`,
                        'border-radius: 4px',
                        'background: rgba(255, 224, 66, 0.34)',
                        'pointer-events: none',
                        'box-sizing: border-box',
                    ].join(';');
                }
                frag.appendChild(box);
            }
        }
        host.textContent = '';
        host.appendChild(frag);
    }

    function scrollToActive() {
        if (activeIndex < 0 || activeIndex >= ranges.length) return;
        const range = ranges[activeIndex];
        const rect = range.getBoundingClientRect();
        const vh = window.innerHeight || document.documentElement.clientHeight;
        const comfortTop = vh * 0.12;
        const comfortBottom = vh * 0.88;
        if (rect.top < comfortTop || rect.bottom > comfortBottom) {
            const container = range.startContainer;
            const el = container.nodeType === Node.ELEMENT_NODE ? container : container.parentElement;
            if (el && el.scrollIntoView) {
                el.scrollIntoView({ block: 'center', inline: 'nearest' });
            }
        }
    }

    function isNodeVisible(node) {
        const el = node.parentElement;
        if (!el) return false;
        if (overlay && overlay.contains(el)) return false;
        let cur = el;
        while (cur && cur.nodeType === Node.ELEMENT_NODE) {
            if (SKIP_TAGS.has(cur.tagName)) return false;
            const style = window.getComputedStyle(cur);
            if (style.display === 'none' || style.visibility === 'hidden') return false;
            cur = cur.parentElement;
        }
        return true;
    }

    function stateJson() {
        return JSON.stringify({
            current: ranges.length === 0 ? 0 : activeIndex + 1,
            total: ranges.length,
            capped,
        });
    }

    function clear() {
        if (rafId) {
            cancelAnimationFrame(rafId);
            rafId = 0;
        }
        ranges = [];
        activeIndex = -1;
        capped = false;
        detachListeners();
        if (overlay && overlay.parentNode) {
            overlay.parentNode.removeChild(overlay);
        }
        overlay = null;
        return stateJson();
    }

    function search(query) {
        clear();
        if (!query || !document.body) return stateJson();

        const lowerQuery = query.toLowerCase();
        const qLen = lowerQuery.length;
        const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);

        let node;
        while ((node = walker.nextNode())) {
            const raw = node.nodeValue;
            if (!raw || raw.length < qLen) continue;
            const lower = raw.toLowerCase();
            let pos = lower.indexOf(lowerQuery);
            if (pos === -1) continue;
            if (!isNodeVisible(node)) continue;

            while (pos !== -1) {
                if (ranges.length >= MAX_MATCHES) {
                    capped = true;
                    break;
                }
                const range = document.createRange();
                range.setStart(node, pos);
                range.setEnd(node, pos + qLen);
                const rects = range.getClientRects();
                let hasVisibleRect = false;
                for (let k = 0; k < rects.length; k++) {
                    if (rects[k].width > 0 && rects[k].height > 0) {
                        hasVisibleRect = true;
                        break;
                    }
                }
                if (hasVisibleRect) {
                    ranges.push(range);
                }
                pos = lower.indexOf(lowerQuery, pos + qLen);
            }
            if (capped) break;
        }

        if (ranges.length > 0) {
            activeIndex = 0;
            attachListeners();
            scrollToActive();
            render();
            scheduleRender();
        }
        return stateJson();
    }

    function step(delta) {
        if (ranges.length === 0) return stateJson();
        activeIndex = (activeIndex + delta + ranges.length) % ranges.length;
        scrollToActive();
        render();
        scheduleRender();
        return stateJson();
    }

    window.__broskiFind = { search, step, clear };
    return true;
})();
"#;

/// Current match position and total count for find-in-page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FindState {
    pub current: u32,
    pub total: u32,
    pub capped: bool,
}

fn parse_find_state_json(raw: &str) -> Option<FindState> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    Some(FindState {
        current: val.get("current")?.as_u64()? as u32,
        total: val.get("total")?.as_u64()? as u32,
        capped: val.get("capped").and_then(|v| v.as_bool()).unwrap_or(false),
    })
}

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

/// Customizes the WebKit context menu with "Open Link in New Tab", "Copy Link Address",
/// "Open Image in New Tab", and "Save Image As...", while keeping native items
/// (including "Inspect Element").
pub fn connect_context_menu(
    web_view: &WebView,
    download_manager: DownloadManager,
    on_open_new_tab: Rc<dyn Fn(&str)>,
) {
    web_view.connect_context_menu(move |wv, context_menu, hit_test_result| {
        // Remove built-in equivalents for the actions we replace.
        let to_remove: Vec<ContextMenuItem> = context_menu
            .items()
            .into_iter()
            .filter(|item| {
                matches!(
                    item.stock_action(),
                    ContextMenuAction::OpenLinkInNewWindow
                        | ContextMenuAction::CopyLinkToClipboard
                        | ContextMenuAction::OpenImageInNewWindow
                        | ContextMenuAction::DownloadImageToDisk
                )
            })
            .collect();
        for item in to_remove {
            context_menu.remove(&item);
        }

        let mut custom_items: Vec<ContextMenuItem> = Vec::new();

        if hit_test_result.context_is_link()
            && let Some(link_uri) = hit_test_result.link_uri().filter(|u| !u.is_empty())
        {
            let link_str = link_uri.to_string();

            let open_action = gio::SimpleAction::new("open-link-new-tab", None);
            {
                let on_open_new_tab = on_open_new_tab.clone();
                let url = link_str.clone();
                open_action.connect_activate(move |_, _| {
                    on_open_new_tab(&url);
                });
            }
            custom_items.push(ContextMenuItem::from_gaction(
                &open_action,
                "Open Link in New Tab",
                None,
            ));

            let copy_action = gio::SimpleAction::new("copy-link-address", None);
            {
                let wv_weak = wv.downgrade();
                let url = link_str;
                copy_action.connect_activate(move |_, _| {
                    if let Some(view) = wv_weak.upgrade() {
                        view.display().clipboard().set_text(&url);
                    }
                });
            }
            custom_items.push(ContextMenuItem::from_gaction(
                &copy_action,
                "Copy Link Address",
                None,
            ));
        }

        if hit_test_result.context_is_image()
            && let Some(image_uri) = hit_test_result.image_uri().filter(|u| !u.is_empty())
        {
            let img_str = image_uri.to_string();

            let open_img_action = gio::SimpleAction::new("open-image-new-tab", None);
            {
                let on_open_new_tab = on_open_new_tab.clone();
                let url = img_str.clone();
                open_img_action.connect_activate(move |_, _| {
                    on_open_new_tab(&url);
                });
            }
            custom_items.push(ContextMenuItem::from_gaction(
                &open_img_action,
                "Open Image in New Tab",
                None,
            ));

            let save_action = gio::SimpleAction::new("save-image-as", None);
            {
                let wv_weak = wv.downgrade();
                let dm = download_manager.clone();
                let url = img_str;
                save_action.connect_activate(move |_, _| {
                    let Some(view) = wv_weak.upgrade() else {
                        return;
                    };
                    let parent = view.root().and_downcast::<gtk4::Window>();
                    let initial_name = suggested_filename_from_url(&url);
                    let dialog = gtk4::FileDialog::builder()
                        .title("Save Image As...")
                        .initial_name(&initial_name)
                        .initial_folder(&gio::File::for_path(default_downloads_dir()))
                        .build();

                    let wv_weak_cb = view.downgrade();
                    let dm_cb = dm.clone();
                    let url_cb = url.clone();
                    dialog.save(parent.as_ref(), gio::Cancellable::NONE, move |res| {
                        let Ok(file) = res else {
                            return;
                        };
                        let Some(path) = file.path() else {
                            return;
                        };
                        dm_cb.queue_save_as_destination(&url_cb, path);
                        if let Some(v) = wv_weak_cb.upgrade() {
                            let _ = v.download_uri(&url_cb);
                        }
                    });
                });
            }
            custom_items.push(ContextMenuItem::from_gaction(
                &save_action,
                "Save Image As...",
                None,
            ));
        }

        if !custom_items.is_empty() {
            let had_existing = !context_menu.items().is_empty();
            let custom_count = custom_items.len() as i32;
            for (idx, item) in custom_items.into_iter().enumerate() {
                context_menu.insert(&item, idx as i32);
            }
            if had_existing {
                context_menu.insert(&ContextMenuItem::new_separator(), custom_count);
            }
        }

        false
    });
}

pub type PermissionRequestCallback =
    Rc<dyn Fn(u64, String, Vec<PermissionKind>, Option<String>, PermissionRequest)>;

/// Callbacks from a `BrowserTab` to the owning `BrowserWindow`.
pub struct TabCallbacks {
    pub adblock: AdblockManager,
    pub on_activate: Rc<dyn Fn(u64)>,
    pub on_close: Rc<dyn Fn(u64)>,
    pub on_state_changed: Rc<dyn Fn(u64)>,
    pub on_open_new_tab: Rc<dyn Fn(&str)>,
    pub on_create_web_view: CreateWebViewCallback,
    pub on_fullscreen_changed: Rc<dyn Fn(u64, bool)>,
    pub on_find_state_changed: Rc<dyn Fn(u64, FindState)>,
    pub on_permission_request: PermissionRequestCallback,
}

/// Represents one browser tab: its `content_stack` (`WebView` + native `broski://` pages),
/// tab-strip widget, and visit tracking.
pub struct BrowserTab {
    pub id: u64,
    pub stack_name: String,
    pub content_stack: Stack,
    web_view: Option<WebView>,
    unloaded_url: Option<String>,
    unloaded_title: Option<String>,
    last_active_at: Instant,
    pub tab_widget: GtkBox,
    select_content: GtkBox,
    icon_image: Image,
    title_label: Label,
    close_btn: Button,
    is_private: bool,
    find_state: Rc<Cell<FindState>>,
    find_query: Rc<RefCell<String>>,
    scroll_x: Rc<Cell<f64>>,
    scroll_y: Rc<Cell<f64>>,
    pending_scroll: Rc<Cell<Option<(f64, f64)>>>,
    scroll_handler_id: Option<glib::SignalHandlerId>,
    adblock: AdblockManager,
    adblock_applied: Rc<Cell<Option<u64>>>,
    on_state_changed: Rc<dyn Fn(u64)>,
    on_find_state_changed: Rc<dyn Fn(u64, FindState)>,
}

impl BrowserTab {
    pub fn new(
        id: u64,
        webkit_settings: &WebKitSettings,
        network_session: Option<&webkit6::NetworkSession>,
        db: Database,
        download_manager: &DownloadManager,
        initial_uri: &str,
        is_private: bool,
        callbacks: TabCallbacks,
    ) -> Self {
        let mut tab = Self::build_shell(id, is_private, &callbacks);
        let web_view = Self::build_web_view(webkit_settings, network_session);
        tab.attach_web_view(web_view, db, download_manager, callbacks);
        tab.load_uri(initial_uri);
        tab
    }

    pub fn from_web_view(
        id: u64,
        web_view: WebView,
        db: Database,
        download_manager: &DownloadManager,
        is_private: bool,
        callbacks: TabCallbacks,
    ) -> Self {
        web_view.set_hexpand(true);
        web_view.set_vexpand(true);
        let mut tab = Self::build_shell(id, is_private, &callbacks);
        tab.attach_web_view(web_view, db, download_manager, callbacks);
        tab
    }

    /// Creates a lightweight tab shell with no `WebView` or `WebProcess` yet.
    /// Used for lazy session restore; materialized on first activation.
    pub fn new_unloaded(
        id: u64,
        url: &str,
        title: &str,
        scroll_x: f64,
        scroll_y: f64,
        is_private: bool,
        callbacks: TabCallbacks,
    ) -> Self {
        let mut tab = Self::build_shell(id, is_private, &callbacks);
        let display_title = if !title.trim().is_empty() {
            title.to_string()
        } else {
            url.to_string()
        };
        tab.title_label.set_text(&display_title);
        tab.tab_widget.set_tooltip_text(Some(&display_title));
        tab.tab_widget.add_css_class("sleeping-tab");
        if !is_private && let Some(cached) = favicon::cached_favicon(url) {
            tab.icon_image.set_paintable(Some(&cached));
        }
        tab.unloaded_url = Some(url.to_string());
        tab.unloaded_title = Some(display_title);
        if scroll_x > 0.0 || scroll_y > 0.0 {
            tab.set_pending_scroll(scroll_x, scroll_y);
        }
        tab
    }

    fn build_web_view(
        webkit_settings: &WebKitSettings,
        network_session: Option<&webkit6::NetworkSession>,
    ) -> WebView {
        let mut builder = WebView::builder()
            .settings(webkit_settings)
            .hexpand(true)
            .vexpand(true);
        if let Some(session) = network_session {
            builder = builder.network_session(session);
        }
        builder.build()
    }

    fn build_shell(id: u64, is_private: bool, callbacks: &TabCallbacks) -> Self {
        let stack_name = format!("tab-{id}");
        let content_stack = Stack::new();
        content_stack.set_hexpand(true);
        content_stack.set_vexpand(true);

        let find_state = Rc::new(Cell::new(FindState::default()));
        let find_query = Rc::new(RefCell::new(String::new()));
        let scroll_x = Rc::new(Cell::new(0.0_f64));
        let scroll_y = Rc::new(Cell::new(0.0_f64));
        let pending_scroll: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));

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

        Self {
            id,
            stack_name,
            content_stack,
            web_view: None,
            unloaded_url: None,
            unloaded_title: None,
            last_active_at: Instant::now(),
            tab_widget,
            select_content,
            icon_image,
            title_label,
            close_btn,
            is_private,
            find_state,
            find_query,
            scroll_x,
            scroll_y,
            pending_scroll,
            scroll_handler_id: None,
            adblock: callbacks.adblock.clone(),
            adblock_applied: Rc::new(Cell::new(None)),
            on_state_changed: callbacks.on_state_changed.clone(),
            on_find_state_changed: callbacks.on_find_state_changed.clone(),
        }
    }

    fn attach_web_view(
        &mut self,
        web_view: WebView,
        db: Database,
        download_manager: &DownloadManager,
        callbacks: TabCallbacks,
    ) {
        let id = self.id;
        let is_private = self.is_private;
        let content_stack = self.content_stack.clone();
        let tab_widget = self.tab_widget.clone();
        let icon_image = self.icon_image.clone();
        let title_label = self.title_label.clone();
        let find_state = self.find_state.clone();
        let scroll_x = self.scroll_x.clone();
        let scroll_y = self.scroll_y.clone();
        let pending_scroll = self.pending_scroll.clone();

        content_stack.add_named(&web_view, Some("web"));
        content_stack.set_visible_child_name("web");

        self.adblock_applied.set(None);
        let adblock_applied = self.adblock_applied.clone();

        if let Some(ucm) = web_view.user_content_manager() {
            callbacks.adblock.apply_to_manager(
                &ucm,
                web_view.uri().as_deref(),
                &adblock_applied,
            );
            let sx = scroll_x.clone();
            let sy = scroll_y.clone();
            let handler_id =
                ucm.connect_script_message_received(Some("broskiScroll"), move |_, val| {
                    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&val.to_str()) {
                        if let Some(x) = parsed.get("x").and_then(|v| v.as_f64()) {
                            sx.set(x.max(0.0));
                        }
                        if let Some(y) = parsed.get("y").and_then(|v| v.as_f64()) {
                            sy.set(y.max(0.0));
                        }
                    }
                });
            ucm.register_script_message_handler("broskiScroll", None);
            self.scroll_handler_id = Some(handler_id);
        }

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
            web_view.connect_title_notify(move |wv| {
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
                if !is_private
                    && let Some(visit_id) = last_visit_id.get()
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
            web_view.connect_favicon_notify(move |wv| {
                let current_uri = wv.uri().map(|u| u.to_string()).unwrap_or_default();
                let current_origin = favicon::origin_of(&current_uri).unwrap_or_default();

                if let Some(texture) = wv.favicon() {
                    if !is_private {
                        favicon::cache_favicon(&current_uri, &texture);
                    }
                    *last_favicon_origin.borrow_mut() = current_origin;
                    icon_image.set_paintable(Some(&texture));
                } else if current_origin.is_empty()
                    || current_origin != *last_favicon_origin.borrow()
                {
                    *last_favicon_origin.borrow_mut() = String::new();
                    if !is_private && let Some(cached) = favicon::cached_favicon(&current_uri) {
                        icon_image.set_paintable(Some(&cached));
                    } else {
                        icon_image.set_icon_name(Some("web-browser-symbolic"));
                    }
                }
            });
        }

        // URI updates: keep adblock filter state synced and notify window so address bar stays synced.
        {
            let on_state_changed = callbacks.on_state_changed.clone();
            let adblock = callbacks.adblock.clone();
            let adblock_applied = adblock_applied.clone();
            web_view.connect_uri_notify(move |wv| {
                if let Some(ucm) = wv.user_content_manager() {
                    adblock.apply_to_manager(&ucm, wv.uri().as_deref(), &adblock_applied);
                }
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
            let scroll_accum = Rc::new(Cell::new(0.0_f64));
            let scroll_ctrl = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
            scroll_ctrl.set_propagation_phase(PropagationPhase::Capture);
            scroll_ctrl.connect_scroll(move |ctrl, _dx, dy| {
                let state = ctrl.current_event_state();
                if !state.contains(gdk::ModifierType::CONTROL_MASK) {
                    scroll_accum.set(0.0);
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
            let scroll_x = scroll_x.clone();
            let scroll_y = scroll_y.clone();
            let pending_scroll = pending_scroll.clone();
            let adblock = callbacks.adblock.clone();
            let adblock_applied = adblock_applied.clone();
            web_view.connect_load_changed(move |wv, event| {
                if matches!(
                    event,
                    LoadEvent::Started | LoadEvent::Redirected | LoadEvent::Committed
                ) && let Some(ucm) = wv.user_content_manager()
                {
                    adblock.apply_to_manager(&ucm, wv.uri().as_deref(), &adblock_applied);
                }
                if event == LoadEvent::Committed && pending_scroll.get().is_none() {
                    scroll_x.set(0.0);
                    scroll_y.set(0.0);
                }
                if !is_private
                    && event == LoadEvent::Committed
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
                    if !is_private {
                        if let Some(visit_id) = last_visit_id.get()
                            && let Some(title) =
                                wv.title().map(|t| t.to_string()).filter(|t| !t.is_empty())
                            && let Err(err) = db.update_visit_title(visit_id, &title)
                        {
                            eprintln!("Failed to update history title: {err}");
                        }
                        favicon::resolve_tab_favicon(wv, &icon_image);
                    } else if let Some(texture) = wv.favicon() {
                        icon_image.set_paintable(Some(&texture));
                    }
                    if webkit6::prelude::WebViewExt::settings(wv)
                        .is_some_and(|s| s.enables_javascript())
                    {
                        let restore_js = if let Some((px, py)) = pending_scroll.take() {
                            scroll_x.set(px);
                            scroll_y.set(py);
                            if px > 0.0 || py > 0.0 {
                                format!("window.scrollTo({px}, {py});\n")
                            } else {
                                String::new()
                            }
                        } else {
                            String::new()
                        };
                        let tracker_js = format!(
                            "{restore_js}(() => {{\
                                if (window.__broskiScrollTracked) return;\
                                window.__broskiScrollTracked = true;\
                                let t = 0;\
                                const report = () => {{\
                                    try {{\
                                        window.webkit.messageHandlers.broskiScroll.postMessage(\
                                            JSON.stringify({{ x: window.scrollX || 0, y: window.scrollY || 0 }})\
                                        );\
                                    }} catch (_) {{}}\
                                }};\
                                window.addEventListener('scroll', () => {{\
                                    if (t) return;\
                                    t = setTimeout(() => {{ t = 0; report(); }}, 150);\
                                }}, {{ capture: true, passive: true }});\
                            }})();"
                        );
                        wv.evaluate_javascript(
                            &tracker_js,
                            None,
                            None,
                            gio::Cancellable::NONE,
                            |_| {},
                        );
                    }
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

        // Customize right-click context menu (Open Link/Image in New Tab, Copy Link, Save Image As...).
        connect_context_menu(
            &web_view,
            download_manager.clone(),
            callbacks.on_open_new_tab.clone(),
        );

        // Close the tab if the page requests window.close().
        {
            let on_close = callbacks.on_close.clone();
            web_view.connect_close(move |_| {
                on_close(id);
            });
        }

        // Site permission requests (microphone, camera, screen sharing, geolocation, etc.).
        {
            let db = db.clone();
            let on_permission_request = callbacks.on_permission_request.clone();
            web_view.connect_permission_request(move |wv, request| {
                let kinds = classify_permission_request(request);
                if kinds.is_empty() {
                    return false;
                }
                let origin = wv
                    .uri()
                    .and_then(|u| normalize_origin(u.as_str()))
                    .unwrap_or_else(|| "This site".to_string());

                // Check saved decisions when we have a valid normalized origin.
                if origin != "This site" {
                    let mut all_allowed = true;
                    let mut any_denied = false;
                    for kind in &kinds {
                        let decision = db
                            .get_site_permission(&origin, kind.as_str())
                            .ok()
                            .flatten()
                            .map(|s| PermissionDecision::from_str_lossy(&s))
                            .unwrap_or(PermissionDecision::Ask);
                        match decision {
                            PermissionDecision::Allow => {}
                            PermissionDecision::Deny => {
                                any_denied = true;
                                all_allowed = false;
                            }
                            PermissionDecision::Ask => {
                                all_allowed = false;
                            }
                        }
                    }
                    if any_denied {
                        request.deny();
                        return true;
                    }
                    if all_allowed {
                        request.allow();
                        return true;
                    }
                }

                let detail = permission_request_detail(request);
                on_permission_request(id, origin, kinds, detail, request.clone());
                true
            });
        }

        // Answer WebKit Permissions API queries (navigator.permissions.query).
        {
            let db = db.clone();
            web_view.connect_query_permission_state(move |_, query| {
                let Some(name) = query.name() else {
                    return false;
                };
                let Some(kind) = PermissionKind::from_webkit_query_name(name.as_str()) else {
                    return false;
                };
                let origin = query
                    .security_origin()
                    .and_then(|o| normalize_security_origin(&o));
                let decision = origin
                    .as_deref()
                    .and_then(|orig| db.get_site_permission(orig, kind.as_str()).ok().flatten())
                    .map(|s| PermissionDecision::from_str_lossy(&s))
                    .unwrap_or(PermissionDecision::Ask);
                query.finish(decision.to_webkit_state());
                true
            });
        }

        // Track find-in-page results from WebKit's FindController.
        if let Some(fc) = web_view.find_controller() {
            {
                let find_state = find_state.clone();
                let on_find_state_changed = callbacks.on_find_state_changed.clone();
                fc.connect_found_text(move |_, match_count| {
                    let capped = match_count == u32::MAX;
                    let total = if capped {
                        MAX_FIND_MATCHES
                    } else {
                        match_count
                    };
                    let mut st = find_state.get();
                    st.total = total;
                    st.capped = capped;
                    if total == 0 {
                        st.current = 0;
                    } else if st.current == 0 || st.current > total {
                        st.current = 1;
                    }
                    find_state.set(st);
                    on_find_state_changed(id, st);
                });
            }
            {
                let find_state = find_state.clone();
                let on_find_state_changed = callbacks.on_find_state_changed.clone();
                fc.connect_failed_to_find_text(move |_| {
                    let st = FindState::default();
                    find_state.set(st);
                    on_find_state_changed(id, st);
                });
            }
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

        self.web_view = Some(web_view);
        self.tab_widget.remove_css_class("sleeping-tab");
        self.last_active_at = Instant::now();
    }

    pub fn web_view(&self) -> Option<&WebView> {
        self.web_view.as_ref()
    }

    pub fn is_loaded(&self) -> bool {
        self.web_view.is_some()
    }

    pub fn last_active_at(&self) -> Instant {
        self.last_active_at
    }

    pub fn mark_active(&mut self) {
        self.last_active_at = Instant::now();
    }

    pub fn is_discardable(&self) -> bool {
        let Some(wv) = self.web_view.as_ref() else {
            return false;
        };
        if wv.is_loading() || wv.is_playing_audio() {
            return false;
        }
        let uri = wv.uri().map(|u| u.to_string()).unwrap_or_default();
        !uri.is_empty() && !uri.starts_with("broski://")
    }

    fn unregister_scroll_handler(&mut self) {
        let handler_id = self.scroll_handler_id.take();
        if let Some(wv) = self.web_view.as_ref()
            && let Some(ucm) = wv.user_content_manager()
        {
            if let Some(id) = handler_id {
                ucm.disconnect(id);
            }
            ucm.unregister_script_message_handler("broskiScroll", None);
        }
    }

    /// Discards the backing `WebView` and terminates its WebProcess to free RAM,
    /// preserving URL, title, and scroll position for reload on re-activation.
    pub fn discard(&mut self) -> bool {
        if !self.is_discardable() {
            return false;
        }
        let url = self.current_uri().unwrap_or_default();
        let title = self.display_title();
        let (sx, sy) = self.scroll_position();

        self.unregister_scroll_handler();
        if let Some(wv) = self.web_view.take() {
            self.content_stack.remove(&wv);
            wv.terminate_web_process();
        }
        self.unloaded_url = Some(url);
        self.unloaded_title = Some(title);
        if sx > 0.0 || sy > 0.0 {
            self.set_pending_scroll(sx, sy);
        }
        self.tab_widget.add_css_class("sleeping-tab");
        true
    }

    /// Materializes the `WebView` for an unloaded or discarded tab and loads its saved URL.
    pub fn materialize_web_view(
        &mut self,
        webkit_settings: &WebKitSettings,
        network_session: Option<&webkit6::NetworkSession>,
        db: Database,
        download_manager: &DownloadManager,
        callbacks: TabCallbacks,
    ) {
        if self.web_view.is_some() {
            return;
        }
        let url = self.unloaded_url.take();
        let web_view = Self::build_web_view(webkit_settings, network_session);
        self.attach_web_view(web_view, db, download_manager, callbacks);
        if let Some(target_url) = url {
            self.unloaded_title = None;
            self.load_uri(&target_url);
        }
    }

    pub fn terminate_web_process(&self) {
        if let Some(wv) = self.web_view.as_ref() {
            wv.terminate_web_process();
        }
    }

    pub fn sync_adblock(&self) {
        if let Some(wv) = self.web_view.as_ref()
            && let Some(ucm) = wv.user_content_manager()
        {
            self.adblock
                .apply_to_manager(&ucm, wv.uri().as_deref(), &self.adblock_applied);
        }
    }

    pub fn load_uri(&self, uri: &str) {
        let Some(wv) = self.web_view.as_ref() else {
            return;
        };
        if let Some(ucm) = wv.user_content_manager() {
            self.adblock
                .apply_to_manager(&ucm, Some(uri), &self.adblock_applied);
        }
        self.content_stack.set_visible_child_name("web");
        self.sync_web_header();
        wv.load_uri(uri);
        (self.on_state_changed)(self.id);
    }

    fn sync_web_header(&self) {
        let Some(wv) = self.web_view.as_ref() else {
            return;
        };
        let title = wv
            .title()
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| wv.uri().map(|u| u.to_string()))
            .unwrap_or_else(|| "New Tab".to_string());
        self.title_label.set_text(&title);
        self.tab_widget.set_tooltip_text(Some(&title));
        if let Some(texture) = wv.favicon() {
            self.icon_image.set_paintable(Some(&texture));
        } else if !self.is_private
            && let Some(uri) = wv.uri()
            && let Some(cached) = favicon::cached_favicon(uri.as_str())
        {
            self.icon_image.set_paintable(Some(&cached));
        } else {
            self.icon_image.set_icon_name(Some("web-browser-symbolic"));
        }
    }

    pub fn current_uri(&self) -> Option<String> {
        if let Some(wv) = self.web_view.as_ref() {
            wv.uri().map(|u| u.to_string())
        } else {
            self.unloaded_url.clone()
        }
    }

    pub fn can_go_back(&self) -> bool {
        self.web_view.as_ref().is_some_and(|wv| wv.can_go_back())
    }

    pub fn can_go_forward(&self) -> bool {
        self.web_view.as_ref().is_some_and(|wv| wv.can_go_forward())
    }

    pub fn go_back(&self) {
        if let Some(wv) = self.web_view.as_ref() {
            wv.go_back();
        }
    }

    pub fn go_forward(&self) {
        if let Some(wv) = self.web_view.as_ref() {
            wv.go_forward();
        }
    }

    pub fn reload(&self) {
        if let Some(wv) = self.web_view.as_ref() {
            wv.reload();
        }
    }

    pub fn stop_loading(&self) {
        if let Some(wv) = self.web_view.as_ref() {
            wv.stop_loading();
        }
    }

    pub fn is_loading(&self) -> bool {
        self.web_view.as_ref().is_some_and(|wv| wv.is_loading())
    }

    pub fn estimated_load_progress(&self) -> f64 {
        self.web_view
            .as_ref()
            .map_or(0.0, |wv| wv.estimated_load_progress())
    }

    pub fn zoom_level(&self) -> f64 {
        self.web_view
            .as_ref()
            .map_or(DEFAULT_ZOOM_LEVEL, |wv| wv.zoom_level())
    }

    pub fn zoom_in(&self) {
        if let Some(wv) = self.web_view.as_ref() {
            wv.set_zoom_level(next_zoom_in(wv.zoom_level()));
        }
    }

    pub fn zoom_out(&self) {
        if let Some(wv) = self.web_view.as_ref() {
            wv.set_zoom_level(next_zoom_out(wv.zoom_level()));
        }
    }

    pub fn reset_zoom(&self) {
        if let Some(wv) = self.web_view.as_ref() {
            wv.set_zoom_level(DEFAULT_ZOOM_LEVEL);
        }
    }

    pub fn security_status(&self) -> PageSecurity {
        if let Some(wv) = self.web_view.as_ref() {
            let uri = wv.uri();
            let tls_flags = wv.tls_info().map(|(_cert, flags)| flags);
            classify_page_security(uri.as_deref(), false, tls_flags)
        } else {
            classify_page_security(self.unloaded_url.as_deref(), false, None)
        }
    }

    pub fn open_inspector(&self) {
        if let Some(wv) = self.web_view.as_ref()
            && let Some(inspector) = wv.inspector()
        {
            inspector.show();
        }
    }

    pub fn print(&self, parent: &impl IsA<gtk4::Window>) {
        let Some(wv) = self.web_view.as_ref() else {
            return;
        };
        let op = PrintOperation::new(wv);
        op.connect_failed(|_, err| {
            eprintln!("Print failed: {err}");
        });
        op.run_dialog(Some(parent));
    }

    pub fn find_text(&self, query: &str) {
        let Some(wv) = self.web_view.as_ref() else {
            return;
        };
        *self.find_query.borrow_mut() = query.to_string();
        if query.is_empty() {
            self.clear_find_highlights();
            return;
        }
        self.find_state.set(FindState::default());

        if self.js_find_enabled() {
            let Ok(encoded_query) = serde_json::to_string(query) else {
                return;
            };
            let script = format!(
                "{FIND_HIGHLIGHT_SCRIPT}\nwindow.__broskiFind.search({encoded_query});"
            );
            self.eval_find_script(&script);
        } else if let Some(fc) = wv.find_controller() {
            let options = (FindOptions::CASE_INSENSITIVE | FindOptions::WRAP_AROUND).bits();
            fc.search(query, options, MAX_FIND_MATCHES);
        }
    }

    pub fn find_next(&self) {
        self.find_step(1);
    }

    pub fn find_previous(&self) {
        self.find_step(-1);
    }

    fn find_step(&self, delta: i32) {
        let Some(wv) = self.web_view.as_ref() else {
            return;
        };
        let query = self.find_query.borrow().clone();
        if query.is_empty() {
            return;
        }
        let mut st = self.find_state.get();
        if st.total == 0 {
            self.find_text(&query);
            return;
        }

        if self.js_find_enabled() {
            let script = format!(
                "{FIND_HIGHLIGHT_SCRIPT}\nwindow.__broskiFind.step({delta});"
            );
            self.eval_find_script(&script);
        } else {
            st.current = if delta >= 0 {
                (st.current % st.total) + 1
            } else if st.current <= 1 {
                st.total
            } else {
                st.current - 1
            };
            self.find_state.set(st);
            (self.on_find_state_changed)(self.id, st);
            if let Some(fc) = wv.find_controller() {
                if delta >= 0 {
                    fc.search_next();
                } else {
                    fc.search_previous();
                }
            }
        }
    }

    pub fn clear_find(&self) {
        self.find_query.borrow_mut().clear();
        self.clear_find_highlights();
    }

    fn clear_find_highlights(&self) {
        let st = FindState::default();
        self.find_state.set(st);
        if let Some(wv) = self.web_view.as_ref() {
            if self.js_find_enabled() {
                wv.evaluate_javascript(
                    "window.__broskiFind && window.__broskiFind.clear();",
                    None,
                    None,
                    gio::Cancellable::NONE,
                    |_| {},
                );
            }
            if let Some(fc) = wv.find_controller() {
                fc.search_finish();
            }
        }
        (self.on_find_state_changed)(self.id, st);
    }

    fn js_find_enabled(&self) -> bool {
        self.web_view.as_ref().is_some_and(|wv| {
            webkit6::prelude::WebViewExt::settings(wv).is_some_and(|s| s.enables_javascript())
        })
    }

    fn eval_find_script(&self, script: &str) {
        let Some(wv) = self.web_view.as_ref() else {
            return;
        };
        let find_state = self.find_state.clone();
        let on_find_state_changed = self.on_find_state_changed.clone();
        let id = self.id;
        wv.evaluate_javascript(
            script,
            None,
            None,
            gio::Cancellable::NONE,
            move |eval_res| {
                let st = eval_res
                    .ok()
                    .and_then(|val| parse_find_state_json(&val.to_str()))
                    .unwrap_or_default();
                find_state.set(st);
                on_find_state_changed(id, st);
            },
        );
    }

    pub fn set_active_style(&self, active: bool) {
        if active {
            self.tab_widget.add_css_class("active-tab");
        } else {
            self.tab_widget.remove_css_class("active-tab");
        }
    }

    /// Prepares and plays the slide-in animation for a newly inserted tab pill.
    pub fn play_enter_animation(&self, vertical: bool) {
        if !Settings::default().is_none_or(|s| s.is_gtk_enable_animations()) {
            return;
        }
        let enter_class = if vertical {
            "tab-enter-left"
        } else {
            "tab-enter-top"
        };
        self.tab_widget.remove_css_class("tab-enter-left");
        self.tab_widget.remove_css_class("tab-enter-top");
        self.tab_widget.remove_css_class("tab-enter-active");
        self.tab_widget.add_css_class(enter_class);

        let tab_weak = self.tab_widget.downgrade();
        glib::idle_add_local_once(move || {
            let Some(widget) = tab_weak.upgrade() else {
                return;
            };
            widget.remove_css_class(enter_class);
            widget.add_css_class("tab-enter-active");

            let cleanup_weak = widget.downgrade();
            glib::timeout_add_local_once(
                Duration::from_millis(u64::from(TAB_SLIDE_ANIM_MS) + 40),
                move || {
                    if let Some(w) = cleanup_weak.upgrade() {
                        w.remove_css_class("tab-enter-active");
                    }
                },
            );
        });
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

    pub fn set_pending_scroll(&self, x: f64, y: f64) {
        self.scroll_x.set(x.max(0.0));
        self.scroll_y.set(y.max(0.0));
        self.pending_scroll.set(Some((x.max(0.0), y.max(0.0))));
    }

    pub fn scroll_position(&self) -> (f64, f64) {
        (self.scroll_x.get(), self.scroll_y.get())
    }
}

impl Drop for BrowserTab {
    fn drop(&mut self) {
        self.unregister_scroll_handler();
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
