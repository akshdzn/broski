#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod db;

use db::{HistoryEntry, TabDb, WindowState};
use std::time::{Duration, Instant};
use tao::{
    dpi::{LogicalPosition, LogicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::WindowBuilder,
};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

const TOOLBAR_HEIGHT: f64 = 82.0;
const HISTORY_PANEL_WIDTH: f64 = 320.0;
const HISTORY_LIMIT: usize = 200;
const AUTOCOMPLETE_LIMIT: usize = 8;
const AUTOCOMPLETE_ITEM_HEIGHT: f64 = 40.0;
const AUTOCOMPLETE_PADDING: f64 = 9.0;
const HOME_URL: &str = "https://example.com";
const DEFAULT_SEARCH_ENGINE: &str = "duckduckgo";

enum UserEvent {
    ToolbarReady,
    Navigate(String),
    Back,
    Forward,
    Reload,
    NewTab(Option<String>),
    SelectTab(i64),
    CloseTab(i64),
    CloseActiveTab,
    NextTab,
    PrevTab,
    SelectTabSlot(u8),
    FocusUrl,
    UrlChanged(i64, String, bool),
    TitleChanged(i64, String),
    ToggleHistory,
    ToggleSidebar,
    CloseHistory,
    HistorySearch(String),
    HistoryOpenUrl(String),
    HistoryDelete(i64),
    HistoryClear,
    AcOpen {
        left: f64,
        top: f64,
        width: f64,
        height: f64,
    },
    AcQuery(String),
    AcSearchResults {
        seq: u64,
        suggestions: Vec<String>,
    },
    AcSelect(String),
    AcBlur,
    AcClose,
    SetTheme(bool),
    SetSearchEngine(String),
    SetSearchAutocomplete(bool),
    SetStartpage(String),
    SetBackdrop(String),
    WinDrag,
    WinMinimize,
    WinMaximize,
    WinClose,
}

struct TabState {
    id: i64,
    url: String,
    title: String,
    webview: Option<WebView>,
}

const TOOLBAR_HTML: &str = include_str!("../frontend/toolbar.html");
const AUTOCOMPLETE_HTML: &str = include_str!("../frontend/autocomplete.html");

/// Shared Chrome-like keyboard shortcut handler injected into both the UI
/// WebView and tab WebViews so shortcuts work regardless of which WebView has focus.
const KEYBIND_SCRIPT: &str = r#"
(() => {
  if (window.__broskiKeybinds) return;
  window.__broskiKeybinds = true;
  window.addEventListener("keydown", (e) => {
    const mod = e.ctrlKey || e.metaKey;
    const key = (e.key || "").toLowerCase();
    let msg = null;

    if (e.ctrlKey && !e.altKey && !e.metaKey && e.key === "Tab") {
      msg = e.shiftKey ? "tab:prev" : "tab:next";
    } else if (mod && !e.altKey && !e.shiftKey) {
      if (key === "t") msg = "tab:new";
      else if (key === "w") msg = "tab:close:active";
      else if (key === "l") msg = "focus:url";
      else if (key === "r") msg = "reload";
      else if (key === "h") msg = "history:toggle";
      else if (key >= "1" && key <= "9") msg = "tab:slot:" + key;
    } else if (e.altKey && !mod && !e.shiftKey) {
      if (e.key === "ArrowLeft") msg = "back";
      else if (e.key === "ArrowRight") msg = "forward";
      else if (key === "d") msg = "focus:url";
    } else if (!mod && !e.altKey && !e.shiftKey) {
      if (e.key === "F5") msg = "reload";
      else if (e.key === "F6") msg = "focus:url";
    }

    if (msg && window.ipc) {
      e.preventDefault();
      e.stopPropagation();
      window.ipc.postMessage(msg);
    }
  }, true);
})();
"#;

fn parse_shared_ipc(msg: &str) -> Option<UserEvent> {
    if let Some(slot_str) = msg.strip_prefix("tab:slot:") {
        let slot = slot_str.parse::<u8>().ok()?;
        return (1..=9).contains(&slot).then_some(UserEvent::SelectTabSlot(slot));
    }
    match msg {
        "tab:new" => Some(UserEvent::NewTab(None)),
        "tab:close:active" => Some(UserEvent::CloseActiveTab),
        "tab:next" => Some(UserEvent::NextTab),
        "tab:prev" => Some(UserEvent::PrevTab),
        "focus:url" => Some(UserEvent::FocusUrl),
        "back" => Some(UserEvent::Back),
        "forward" => Some(UserEvent::Forward),
        "reload" => Some(UserEvent::Reload),
        "history:toggle" => Some(UserEvent::ToggleHistory),
        _ => None,
    }
}

fn resolve_tab_slot(tabs: &[TabState], slot: u8) -> Option<i64> {
    if slot == 9 {
        tabs.last().map(|t| t.id)
    } else if (1..=8).contains(&slot) {
        tabs.get((slot - 1) as usize).map(|t| t.id)
    } else {
        None
    }
}

fn cycle_tab_id(tabs: &[TabState], active_id: i64, delta: isize) -> Option<i64> {
    if tabs.len() < 2 {
        return None;
    }
    let idx = tabs.iter().position(|t| t.id == active_id)?;
    let len = tabs.len() as isize;
    let next = (idx as isize + delta).rem_euclid(len) as usize;
    Some(tabs[next].id)
}

fn parse_ac_open(msg: &str) -> Option<(f64, f64, f64, f64)> {
    let geom = msg.strip_prefix("ac:open:")?;
    let mut parts = geom.split(',');
    let left = parts.next()?.parse::<f64>().ok()?;
    let top = parts.next()?.parse::<f64>().ok()?;
    let width = parts.next()?.parse::<f64>().ok()?;
    let height = parts.next()?.parse::<f64>().ok()?;
    if parts.next().is_some()
        || !left.is_finite()
        || !top.is_finite()
        || !width.is_finite()
        || !height.is_finite()
    {
        return None;
    }
    Some((left, top, width.max(120.0), height.max(24.0)))
}

fn omnibox_height(url_height: f64, count: usize) -> f64 {
    if count == 0 {
        url_height
    } else {
        url_height + (count.min(AUTOCOMPLETE_LIMIT) as f64) * AUTOCOMPLETE_ITEM_HEIGHT + AUTOCOMPLETE_PADDING
    }
}

fn history_panel_width(window_width: f64) -> f64 {
    HISTORY_PANEL_WIDTH
        .min((window_width * 0.5).max(200.0))
        .min(window_width.max(1.0))
}

fn toolbar_bounds(width: f64, height: f64, history_open: bool) -> Rect {
    let h = if history_open {
        height.max(TOOLBAR_HEIGHT)
    } else {
        TOOLBAR_HEIGHT
    };
    Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(width.max(1.0), h).into(),
    }
}

struct SidebarAnim {
    start: Instant,
    duration: Duration,
    from: f64,
    to: f64,
}

fn ease_out_expo(t: f64) -> f64 {
    if t <= 0.0 {
        0.0
    } else if t >= 1.0 {
        1.0
    } else {
        1.0 - 2.0_f64.powf(-10.0 * t)
    }
}

fn content_bounds_progress(width: f64, height: f64, progress: f64) -> Rect {
    let panel_w = history_panel_width(width) * progress.clamp(0.0, 1.0);
    let content_width = (width - panel_w).max(1.0);
    Rect {
        position: LogicalPosition::new(0.0, TOOLBAR_HEIGHT).into(),
        size: LogicalSize::new(content_width, (height - TOOLBAR_HEIGHT).max(1.0)).into(),
    }
}

fn content_bounds(width: f64, height: f64, history_open: bool) -> Rect {
    content_bounds_progress(width, height, if history_open { 1.0 } else { 0.0 })
}

fn is_recordable_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !lower.starts_with("about:") && !lower.starts_with("data:")
}

fn normalize_search_engine(engine: &str) -> &'static str {
    match engine {
        "google" => "google",
        "bing" => "bing",
        "brave" => "brave",
        "kagi" => "kagi",
        "startpage" => "startpage",
        "ecosia" => "ecosia",
        _ => DEFAULT_SEARCH_ENGINE,
    }
}

fn normalize_startpage(url: &str) -> &'static str {
    match url {
        "https://duckduckgo.com" => "https://duckduckgo.com",
        "https://www.google.com" => "https://www.google.com",
        "https://www.bing.com" => "https://www.bing.com",
        "https://search.brave.com" => "https://search.brave.com",
        "https://www.startpage.com" => "https://www.startpage.com",
        "about:blank" => "about:blank",
        _ => HOME_URL,
    }
}

fn normalize_backdrop(val: &str) -> &'static str {
    match val {
        "mica" => "mica",
        "acrylic" => "acrylic",
        "tabbed" => "tabbed",
        _ => "none",
    }
}

fn search_url(engine: &str, encoded_query: &str) -> String {
    match normalize_search_engine(engine) {
        "google" => format!("https://www.google.com/search?q={encoded_query}"),
        "bing" => format!("https://www.bing.com/search?q={encoded_query}"),
        "brave" => format!("https://search.brave.com/search?q={encoded_query}"),
        "kagi" => format!("https://kagi.com/search?q={encoded_query}"),
        "startpage" => format!("https://www.startpage.com/do/search?q={encoded_query}"),
        "ecosia" => format!("https://www.ecosia.org/search?q={encoded_query}"),
        _ => format!("https://duckduckgo.com/?q={encoded_query}"),
    }
}

fn suggest_url(engine: &str, encoded_query: &str) -> String {
    match normalize_search_engine(engine) {
        "google" => format!("https://suggestqueries.google.com/complete/search?client=firefox&q={encoded_query}"),
        "bing" => format!("https://api.bing.com/osjson.aspx?query={encoded_query}"),
        "brave" => format!("https://search.brave.com/api/suggest?q={encoded_query}"),
        "kagi" => format!("https://kagi.com/api/autosuggest?q={encoded_query}"),
        "startpage" => format!("https://www.startpage.com/osuggestions?q={encoded_query}"),
        "ecosia" => format!("https://ac.ecosia.org/autocomplete?q={encoded_query}&type=list"),
        _ => format!("https://duckduckgo.com/ac/?q={encoded_query}&type=list"),
    }
}

fn should_fetch_suggestions(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !lower.starts_with("http://")
        && !lower.starts_with("https://")
        && !lower.starts_with("about:")
        && !lower.starts_with("file://")
        && !lower.starts_with("data:")
}

fn parse_json_string_at(bytes: &[u8], mut i: usize) -> Option<(String, usize)> {
    if bytes.get(i).copied() != Some(b'"') {
        return None;
    }
    i += 1;
    let mut out = String::new();
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Some((out, i + 1)),
            b'\\' => {
                i += 1;
                let esc = *bytes.get(i)?;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex = std::str::from_utf8(bytes.get(i + 1..i + 5)?).ok()?;
                        let code = u32::from_str_radix(hex, 16).ok()?;
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                        i += 4;
                    }
                    other => out.push(other as char),
                }
                i += 1;
            }
            _ => {
                let s = std::str::from_utf8(&bytes[i..]).ok()?;
                let ch = s.chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    None
}

fn parse_opensearch_suggestions(json: &str) -> Vec<String> {
    let bytes = json.as_bytes();
    let skip_ws = |mut i: usize| {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        i
    };
    let mut i = skip_ws(0);
    if bytes.get(i).copied() != Some(b'[') {
        return Vec::new();
    }
    i = skip_ws(i + 1);
    let Some((_, next_i)) = parse_json_string_at(bytes, i) else {
        return Vec::new();
    };
    i = skip_ws(next_i);
    if bytes.get(i).copied() != Some(b',') {
        return Vec::new();
    }
    i = skip_ws(i + 1);
    if bytes.get(i).copied() != Some(b'[') {
        return Vec::new();
    }
    i = skip_ws(i + 1);

    let mut out = Vec::new();
    while i < bytes.len() && bytes[i] != b']' {
        let Some((val, next_i)) = parse_json_string_at(bytes, i) else {
            break;
        };
        let trimmed = val.trim();
        if !trimmed.is_empty() && !out.iter().any(|s: &String| s.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
        }
        i = skip_ws(next_i);
        if bytes.get(i).copied() == Some(b',') {
            i = skip_ws(i + 1);
        } else {
            break;
        }
    }
    out
}

fn fetch_search_suggestions(engine: &str, query: &str) -> Vec<String> {
    let url = suggest_url(engine, &encode_query(query.trim()));
    let mut cmd = std::process::Command::new("curl");
    cmd.args(["-sS", "--max-time", "2", &url]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let Ok(output) = cmd.output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let Ok(body) = String::from_utf8(output.stdout) else {
        return Vec::new();
    };
    parse_opensearch_suggestions(&body)
}

fn ac_items_count(history_len: usize, suggestions_len: usize) -> usize {
    if suggestions_len == 0 {
        history_len.min(AUTOCOMPLETE_LIMIT)
    } else {
        let hist_take = history_len.min(4);
        (hist_take + suggestions_len).min(AUTOCOMPLETE_LIMIT)
    }
}

fn ac_results_json(history: &[HistoryEntry], suggestions: &[String]) -> String {
    let hist_take = if suggestions.is_empty() {
        history.len().min(AUTOCOMPLETE_LIMIT)
    } else {
        history.len().min(4)
    };
    let sug_take = AUTOCOMPLETE_LIMIT.saturating_sub(hist_take);
    let mut out = String::from("[");
    let mut first = true;
    for entry in history.iter().take(hist_take) {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&format!(
            "{{\"kind\":\"history\",\"url\":{},\"title\":{}}}",
            json_string(&entry.url),
            json_string(&entry.title),
        ));
    }
    for sug in suggestions.iter().take(sug_take) {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&format!(
            "{{\"kind\":\"search\",\"url\":{},\"title\":{}}}",
            json_string(sug),
            json_string(sug),
        ));
    }
    out.push(']');
    out
}

#[cfg_attr(not(test), allow(dead_code))]
fn normalize_url(input: &str) -> String {
    normalize_url_with(input, DEFAULT_SEARCH_ENGINE, HOME_URL)
}

/// Normalizes user input from the URL bar into a navigable URL.
fn normalize_url_with(input: &str, search_engine: &str, startpage: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return normalize_startpage(startpage).to_string();
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("about:")
        || lower.starts_with("file://")
        || lower.starts_with("data:")
    {
        return trimmed.to_string();
    }

    if !trimmed.contains(' ') {
        let host = trimmed.split('/').next().unwrap_or("");
        if host == "localhost"
            || host.starts_with("localhost:")
            || host.starts_with("127.0.0.1")
        {
            return format!("http://{trimmed}");
        }
        if host.contains('.') {
            return format!("https://{trimmed}");
        }
    }

    search_url(search_engine, &encode_query(trimmed))
}

fn encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn tabs_json(tabs: &[TabState]) -> String {
    let mut out = String::from("[");
    for (i, tab) in tabs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"id\":{},\"url\":{},\"title\":{}}}",
            tab.id,
            json_string(&tab.url),
            json_string(&tab.title),
        ));
    }
    out.push(']');
    out
}

fn history_json(entries: &[HistoryEntry]) -> String {
    let mut out = String::from("[");
    for (i, entry) in entries.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"id\":{},\"url\":{},\"title\":{},\"visitedAt\":{}}}",
            entry.id,
            json_string(&entry.url),
            json_string(&entry.title),
            entry.visited_at,
        ));
    }
    out.push(']');
    out
}

#[cfg(target_os = "linux")]
type ChildParent = gtk::Fixed;
#[cfg(not(target_os = "linux"))]
type ChildParent = tao::window::Window;

#[cfg(target_os = "linux")]
fn build_child(parent: &ChildParent, builder: WebViewBuilder<'_>) -> wry::Result<WebView> {
    use wry::WebViewBuilderExtUnix;
    builder.build_gtk(parent)
}

#[cfg(not(target_os = "linux"))]
fn build_child(parent: &ChildParent, builder: WebViewBuilder<'_>) -> wry::Result<WebView> {
    builder.build_as_child(parent)
}

fn wry_theme(dark_mode: bool) -> wry::Theme {
    if dark_mode {
        wry::Theme::Dark
    } else {
        wry::Theme::Light
    }
}

fn configure_chrome_webview(builder: WebViewBuilder<'_>, dark_mode: bool) -> WebViewBuilder<'_> {
    let builder = builder
        .with_devtools(false)
        .with_hotkeys_zoom(false)
        .with_back_forward_navigation_gestures(false)
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
    #[cfg(target_os = "windows")]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder
            .with_browser_accelerator_keys(false)
            .with_theme(wry_theme(dark_mode))
    };
    let _ = dark_mode;
    builder
}

fn build_tab_webview(
    tab_id: i64,
    url: &str,
    bounds: Rect,
    dark_mode: bool,
    proxy: &EventLoopProxy<UserEvent>,
    parent: &ChildParent,
    web_context: &mut WebContext,
) -> wry::Result<WebView> {
    let load_proxy = proxy.clone();
    let title_proxy = proxy.clone();
    let ipc_proxy = proxy.clone();
    let new_tab_proxy = proxy.clone();
    let builder = WebViewBuilder::new_with_web_context(web_context)
        .with_url(url)
        .with_bounds(bounds)
        .with_initialization_script(KEYBIND_SCRIPT)
        .with_ipc_handler(move |req| {
            if let Some(event) = parse_shared_ipc(req.body()) {
                let _ = ipc_proxy.send_event(event);
            }
        })
        .with_on_page_load_handler(move |event, loaded_url| {
            if matches!(event, PageLoadEvent::Started | PageLoadEvent::Finished) {
                let is_finished = matches!(event, PageLoadEvent::Finished);
                let _ = load_proxy.send_event(UserEvent::UrlChanged(
                    tab_id,
                    loaded_url,
                    is_finished,
                ));
            }
        })
        .with_document_title_changed_handler(move |title| {
            let _ = title_proxy.send_event(UserEvent::TitleChanged(tab_id, title));
        })
        .with_new_window_req_handler(move |req_url, _| {
            if !req_url.trim().is_empty() {
                let _ = new_tab_proxy.send_event(UserEvent::NewTab(Some(req_url)));
            }
            NewWindowResponse::Deny
        });
    #[cfg(target_os = "windows")]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_theme(wry_theme(dark_mode))
    };
    let _ = dark_mode;
    build_child(parent, builder)
}

fn sync_toolbar(toolbar: &WebView, tabs: &[TabState], active_id: i64, window: &tao::window::Window) {
    let script = format!("window.setTabs({}, {active_id})", tabs_json(tabs));
    let _ = toolbar.evaluate_script(&script);

    if let Some(active) = tabs.iter().find(|t| t.id == active_id) {
        let _ = toolbar.evaluate_script(&format!("window.setUrl({})", json_string(&active.url)));
        let label = if active.title.trim().is_empty() {
            "broski".to_string()
        } else {
            format!("{} - broski", active.title)
        };
        window.set_title(&label);
    }
}

fn apply_theme(
    dark_mode: bool,
    toolbar: &WebView,
    ac_webview: &WebView,
    tabs: &[TabState],
    window: &tao::window::Window,
) {
    let theme_str = if dark_mode { "dark" } else { "light" };
    let script = format!("window.setTheme(\"{theme_str}\")");
    let _ = toolbar.evaluate_script(&script);
    let _ = ac_webview.evaluate_script(&script);
    window.set_theme(Some(if dark_mode {
        tao::window::Theme::Dark
    } else {
        tao::window::Theme::Light
    }));
    #[cfg(target_os = "windows")]
    {
        use wry::WebViewExtWindows;
        let theme = wry_theme(dark_mode);
        let _ = toolbar.set_theme(theme);
        let _ = ac_webview.set_theme(theme);
        for tab in tabs {
            if let Some(wv) = &tab.webview {
                let _ = wv.set_theme(theme);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = tabs;
}

fn close_autocomplete(
    ac_window: &tao::window::Window,
    ac_anchor: &mut Option<(f64, f64, f64, f64)>,
) {
    if ac_anchor.take().is_some() {
        ac_window.set_visible(false);
    }
}

#[cfg(target_os = "windows")]
mod dwm {
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            dw_attribute: u32,
            pv_attribute: *const i32,
            cb_attribute: u32,
        ) -> i32;
    }

    pub fn disable_transitions(window: &tao::window::Window) {
        use tao::platform::windows::WindowExtWindows;
        const DWMWA_TRANSITIONS_FORCEDISABLED: u32 = 3;
        let val: i32 = 1;
        unsafe {
            DwmSetWindowAttribute(
                window.hwnd(),
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &val,
                std::mem::size_of::<i32>() as u32,
            );
        }
    }

    pub fn apply_backdrop(window: &tao::window::Window, backdrop: &str, dark_mode: bool) {
        let _ = window_vibrancy::clear_mica(window);
        let _ = window_vibrancy::clear_acrylic(window);
        let _ = window_vibrancy::clear_tabbed(window);
        match backdrop {
            "mica" => {
                let _ = window_vibrancy::apply_mica(window, Some(dark_mode));
            }
            "acrylic" => {
                let tint = if dark_mode {
                    Some((18, 18, 22, 125))
                } else {
                    Some((245, 245, 248, 125))
                };
                let _ = window_vibrancy::apply_acrylic(window, tint);
            }
            "tabbed" => {
                let _ = window_vibrancy::apply_tabbed(window, Some(dark_mode));
            }
            _ => {}
        }
    }
}

fn sync_history(
    toolbar: &WebView,
    db: &TabDb,
    query: &str,
    history_open: bool,
    window_width: f64,
) {
    let panel_w = history_panel_width(window_width);
    let _ = toolbar.evaluate_script(&format!("window.setHistoryOpen({history_open}, {panel_w})"));
    if history_open {
        if let Ok(entries) = db.search_history(query, HISTORY_LIMIT) {
            let _ = toolbar.evaluate_script(&format!("window.setHistory({})", history_json(&entries)));
        }
    }
}

/// Pauses rendering on all inactive tabs via `set_visible(false)` and ensures
/// the selected tab's WebView is created, sized, and visible.
fn sync_tab_visibility(
    tabs: &mut [TabState],
    active_id: i64,
    bounds: Rect,
    dark_mode: bool,
    proxy: &EventLoopProxy<UserEvent>,
    parent: &ChildParent,
    web_context: &mut WebContext,
) {
    for tab in tabs.iter_mut() {
        if tab.id == active_id {
            if tab.webview.is_none() {
                if let Ok(wv) =
                    build_tab_webview(tab.id, &tab.url, bounds, dark_mode, proxy, parent, web_context)
                {
                    tab.webview = Some(wv);
                }
            }
            if let Some(wv) = &tab.webview {
                let _ = wv.set_bounds(bounds);
                let _ = wv.set_visible(true);
            }
        } else if let Some(wv) = &tab.webview {
            let _ = wv.set_visible(false);
        }
    }
}

fn persist_window_state(db: &TabDb, window: &tao::window::Window, normal_size: LogicalSize<f64>) {
    let _ = db.save_window_state(&WindowState {
        width: normal_size.width,
        height: normal_size.height,
        maximized: window.is_maximized(),
        minimized: window.is_minimized(),
    });
}

fn active_webview(tabs: &[TabState], active_id: i64) -> Option<&WebView> {
    tabs.iter()
        .find(|t| t.id == active_id)
        .and_then(|t| t.webview.as_ref())
}

fn main() -> wry::Result<()> {
    let mut db = TabDb::open_default().expect("failed to open tab database");
    let mut search_engine = db
        .get_setting("search_engine")
        .ok()
        .flatten()
        .map(|v| normalize_search_engine(&v).to_string())
        .unwrap_or_else(|| DEFAULT_SEARCH_ENGINE.to_string());
    let mut search_autocomplete = db
        .get_setting("search_autocomplete")
        .ok()
        .flatten()
        .is_none_or(|v| v != "false");
    let mut startpage = db
        .get_setting("startpage")
        .ok()
        .flatten()
        .map(|v| normalize_startpage(&v).to_string())
        .unwrap_or_else(|| HOME_URL.to_string());
    let mut records = db.load_tabs().expect("failed to load tabs");
    if records.is_empty() {
        records.push(
            db.create_tab(&startpage, "", true)
                .expect("failed to create initial tab"),
        );
    }

    let mut active_id = records
        .iter()
        .find(|r| r.is_active)
        .map(|r| r.id)
        .unwrap_or_else(|| {
            let first_id = records[0].id;
            let _ = db.set_active_tab(first_id);
            first_id
        });

    let mut tabs: Vec<TabState> = records
        .into_iter()
        .map(|r| TabState {
            id: r.id,
            url: r.url,
            title: r.title,
            webview: None,
        })
        .collect();

    let mut dark_mode = db
        .get_setting("theme")
        .ok()
        .flatten()
        .is_some_and(|v| v == "dark");
    let mut backdrop = db
        .get_setting("backdrop")
        .ok()
        .flatten()
        .map(|v| normalize_backdrop(&v).to_string())
        .unwrap_or_else(|| "none".to_string());
    let saved_window = db.load_window_state().ok().flatten().unwrap_or(WindowState {
        width: 1200.0,
        height: 800.0,
        maximized: false,
        minimized: false,
    });
    let mut normal_size = LogicalSize::new(
        saved_window.width.max(320.0),
        saved_window.height.max(240.0),
    );

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window_builder = WindowBuilder::new()
        .with_title("broski")
        .with_decorations(false)
        .with_inner_size(normal_size)
        .with_maximized(saved_window.maximized)
        .with_theme(Some(if dark_mode {
            tao::window::Theme::Dark
        } else {
            tao::window::Theme::Light
        }));
    #[cfg(target_os = "windows")]
    let window_builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        window_builder
            .with_transparent(true)
            .with_no_redirection_bitmap(true)
    };
    let window = window_builder
        .build(&event_loop)
        .expect("failed to create window");
    if saved_window.minimized {
        window.set_minimized(true);
    }
    #[cfg(target_os = "windows")]
    dwm::apply_backdrop(&window, &backdrop, dark_mode);

    let initial_size: LogicalSize<f64> = window.inner_size().to_logical(window.scale_factor());

    // On Linux (especially Wayland), `build_as_child` fails with `UnsupportedWindowHandle`.
    // `gtk::Fixed` inside tao's default vbox supports child webviews on both X11 and Wayland.
    #[cfg(target_os = "linux")]
    let parent = {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        let vbox = window.default_vbox().expect("missing default gtk vbox");
        let fixed = gtk::Fixed::new();
        fixed.show_all();
        vbox.pack_start(&fixed, true, true, 0);
        fixed
    };
    #[cfg(not(target_os = "linux"))]
    let parent = &window;

    let profile_dir = db::app_data_dir().join("profile");
    let _ = std::fs::create_dir_all(&profile_dir);
    let mut web_context = WebContext::new(Some(profile_dir));

    let mut history_open = false;
    let mut sidebar_progress = 0.0_f64;
    let mut sidebar_anim: Option<SidebarAnim> = None;
    let mut history_query = String::new();

    let ipc_proxy = proxy.clone();
    let ready_proxy = proxy.clone();
    let toolbar_builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_html(TOOLBAR_HTML);
    #[cfg(target_os = "windows")]
    let toolbar_builder = toolbar_builder.with_transparent(true);

    let toolbar = build_child(
        &parent,
        configure_chrome_webview(
            toolbar_builder
                .with_bounds(toolbar_bounds(initial_size.width, initial_size.height, history_open))
                .with_initialization_script(KEYBIND_SCRIPT)
                .with_on_page_load_handler(move |event, _| {
                    if matches!(event, PageLoadEvent::Finished) {
                        let _ = ready_proxy.send_event(UserEvent::ToolbarReady);
                    }
                })
                .with_ipc_handler(move |req| {
                    let msg = req.body();
                    let event = if let Some(ev) = parse_shared_ipc(msg) {
                        ev
                    } else if let Some(target) = msg.strip_prefix("nav:") {
                        UserEvent::Navigate(target.to_string())
                    } else if let Some(id_str) = msg.strip_prefix("tab:select:") {
                        let Ok(id) = id_str.parse::<i64>() else { return };
                        UserEvent::SelectTab(id)
                    } else if let Some(id_str) = msg.strip_prefix("tab:close:") {
                        let Ok(id) = id_str.parse::<i64>() else { return };
                        UserEvent::CloseTab(id)
                    } else if let Some(query) = msg.strip_prefix("history:search:") {
                        UserEvent::HistorySearch(query.to_string())
                    } else if let Some(url) = msg.strip_prefix("history:open:") {
                        UserEvent::HistoryOpenUrl(url.to_string())
                    } else if let Some(id_str) = msg.strip_prefix("history:delete:") {
                        let Ok(id) = id_str.parse::<i64>() else { return };
                        UserEvent::HistoryDelete(id)
                    } else if let Some((left, top, width, height)) = parse_ac_open(msg) {
                        UserEvent::AcOpen {
                            left,
                            top,
                            width,
                            height,
                        }
                    } else if let Some(engine) = msg.strip_prefix("setting:search_engine:") {
                        UserEvent::SetSearchEngine(engine.to_string())
                    } else if let Some(enabled) = msg.strip_prefix("setting:search_autocomplete:") {
                        UserEvent::SetSearchAutocomplete(enabled != "false")
                    } else if let Some(sp) = msg.strip_prefix("setting:startpage:") {
                        UserEvent::SetStartpage(sp.to_string())
                    } else if let Some(bd) = msg.strip_prefix("setting:backdrop:") {
                        UserEvent::SetBackdrop(bd.to_string())
                    } else {
                        match msg.as_str() {
                            "sidebar:toggle" => UserEvent::ToggleSidebar,
                            "history:close" => UserEvent::CloseHistory,
                            "history:clear" => UserEvent::HistoryClear,
                            "ac:close" => UserEvent::AcClose,
                            "theme:dark" => UserEvent::SetTheme(true),
                            "theme:light" => UserEvent::SetTheme(false),
                            "win:drag" => UserEvent::WinDrag,
                            "win:minimize" => UserEvent::WinMinimize,
                            "win:maximize" => UserEvent::WinMaximize,
                            "win:close" => UserEvent::WinClose,
                            _ => return,
                        }
                    };
                    let _ = ipc_proxy.send_event(event);
                }),
            dark_mode,
        ),
    )?;

    let ac_builder = WindowBuilder::new()
        .with_decorations(false)
        .with_transparent(true)
        .with_visible(false)
        .with_resizable(false)
        .with_inner_size(LogicalSize::new(400.0, 30.0));
    #[cfg(target_os = "windows")]
    let ac_builder = {
        use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
        ac_builder
            .with_undecorated_shadow(false)
            .with_skip_taskbar(true)
            .with_owner_window(window.hwnd())
    };
    #[cfg(not(target_os = "windows"))]
    let ac_builder = ac_builder.with_always_on_top(true);
    let ac_window = ac_builder
        .build(&event_loop)
        .expect("failed to create autocomplete window");
    #[cfg(target_os = "windows")]
    dwm::disable_transitions(&ac_window);

    let ac_ipc_proxy = proxy.clone();
    let ac_wv_builder = configure_chrome_webview(
        WebViewBuilder::new_with_web_context(&mut web_context)
            .with_transparent(true)
            .with_html(AUTOCOMPLETE_HTML)
            .with_initialization_script(KEYBIND_SCRIPT)
            .with_ipc_handler(move |req| {
                let msg = req.body();
                let event = if let Some(ev) = parse_shared_ipc(msg) {
                    ev
                } else if let Some(target) = msg.strip_prefix("nav:") {
                    UserEvent::Navigate(target.to_string())
                } else if let Some(query) = msg.strip_prefix("ac:query:") {
                    UserEvent::AcQuery(query.to_string())
                } else if let Some(url) = msg.strip_prefix("ac:select:") {
                    UserEvent::AcSelect(url.to_string())
                } else if msg == "ac:blur" {
                    UserEvent::AcBlur
                } else if msg == "ac:close" {
                    UserEvent::AcClose
                } else {
                    return;
                };
                let _ = ac_ipc_proxy.send_event(event);
            }),
        dark_mode,
    );
    #[cfg(target_os = "linux")]
    let ac_webview = {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = ac_window.default_vbox().expect("missing default gtk vbox");
        let fixed = gtk::Fixed::new();
        fixed.show_all();
        vbox.pack_start(&fixed, true, true, 0);
        ac_wv_builder.build_gtk(&fixed)?
    };
    #[cfg(not(target_os = "linux"))]
    let ac_webview = ac_wv_builder.build(&ac_window)?;

    let mut ac_anchor: Option<(f64, f64, f64, f64)> = None;
    let mut ac_opened_at: Option<Instant> = None;
    let mut ac_history_results: Vec<HistoryEntry> = Vec::new();
    let mut ac_query_seq: u64 = 0;

    sync_tab_visibility(
        &mut tabs,
        active_id,
        content_bounds(initial_size.width, initial_size.height, history_open),
        dark_mode,
        &proxy,
        &parent,
        &mut web_context,
    );
    sync_toolbar(&toolbar, &tabs, active_id, &window);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } if window_id == window.id() => {
                persist_window_state(&db, &window, normal_size);
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Moved(_),
                ..
            } if window_id == window.id() => {
                close_autocomplete(&ac_window, &mut ac_anchor);
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Resized(size),
                ..
            } if window_id == window.id() => {
                close_autocomplete(&ac_window, &mut ac_anchor);
                let logical: LogicalSize<f64> = size.to_logical(window.scale_factor());
                if !window.is_maximized()
                    && !window.is_minimized()
                    && logical.width >= 320.0
                    && logical.height >= 240.0
                {
                    normal_size = logical;
                }
                persist_window_state(&db, &window, normal_size);
                let sidebar_visible = history_open || sidebar_progress > 0.0;
                let _ = toolbar.set_bounds(toolbar_bounds(logical.width, logical.height, sidebar_visible));
                if let Some(wv) = active_webview(&tabs, active_id) {
                    let _ = wv.set_bounds(content_bounds_progress(
                        logical.width,
                        logical.height,
                        sidebar_progress,
                    ));
                }
                if history_open {
                    sync_history(&toolbar, &db, &history_query, history_open, logical.width);
                }
            }
            Event::UserEvent(user_event) => match user_event {
                UserEvent::ToolbarReady => {
                    sync_toolbar(&toolbar, &tabs, active_id, &window);
                    apply_theme(dark_mode, &toolbar, &ac_webview, &tabs, &window);
                    let _ = toolbar.evaluate_script(&format!(
                        "window.setPrefs({},{},{search_autocomplete},{},{})",
                        json_string(&search_engine),
                        json_string(&startpage),
                        json_string(&backdrop),
                        cfg!(target_os = "windows"),
                    ));
                    let size: LogicalSize<f64> =
                        window.inner_size().to_logical(window.scale_factor());
                    sync_history(&toolbar, &db, &history_query, history_open, size.width);
                }
                UserEvent::Navigate(raw) => {
                    close_autocomplete(&ac_window, &mut ac_anchor);
                    if raw.trim().is_empty() {
                        return;
                    }
                    let url = normalize_url_with(&raw, &search_engine, &startpage);
                    if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id) {
                        tab.url = url.clone();
                        let _ = db.update_tab_url(active_id, &url);
                        if let Some(wv) = &tab.webview {
                            let _ = wv.load_url(&url);
                            let _ = wv.focus();
                        }
                    }
                    sync_toolbar(&toolbar, &tabs, active_id, &window);
                }
                UserEvent::Back => {
                    if let Some(wv) = active_webview(&tabs, active_id) {
                        let _ = wv.evaluate_script("history.back()");
                    }
                }
                UserEvent::Forward => {
                    if let Some(wv) = active_webview(&tabs, active_id) {
                        let _ = wv.evaluate_script("history.forward()");
                    }
                }
                UserEvent::Reload => {
                    if let Some(wv) = active_webview(&tabs, active_id) {
                        let _ = wv.evaluate_script("location.reload()");
                    }
                }
                UserEvent::NewTab(url_opt) => {
                    close_autocomplete(&ac_window, &mut ac_anchor);
                    let focus_url = url_opt.is_none();
                    let target_url = url_opt.as_deref().unwrap_or(&startpage);
                    if let Ok(rec) = db.create_tab(target_url, "", true) {
                        active_id = rec.id;
                        tabs.push(TabState {
                            id: rec.id,
                            url: rec.url,
                            title: rec.title,
                            webview: None,
                        });
                        let size: LogicalSize<f64> =
                            window.inner_size().to_logical(window.scale_factor());
                        #[cfg(target_os = "linux")]
                        let tab_parent = &parent;
                        #[cfg(not(target_os = "linux"))]
                        let tab_parent = &window;
                        sync_tab_visibility(
                            &mut tabs,
                            active_id,
                            content_bounds_progress(size.width, size.height, sidebar_progress),
                            dark_mode,
                            &proxy,
                            tab_parent,
                            &mut web_context,
                        );
                        sync_toolbar(&toolbar, &tabs, active_id, &window);
                        if focus_url {
                            let _ = toolbar.evaluate_script("window.focusUrl()");
                        }
                    }
                }
                UserEvent::SelectTab(id) => {
                    close_autocomplete(&ac_window, &mut ac_anchor);
                    if id != active_id && tabs.iter().any(|t| t.id == id) {
                        active_id = id;
                        let _ = db.set_active_tab(id);
                        let size: LogicalSize<f64> =
                            window.inner_size().to_logical(window.scale_factor());
                        #[cfg(target_os = "linux")]
                        let tab_parent = &parent;
                        #[cfg(not(target_os = "linux"))]
                        let tab_parent = &window;
                        sync_tab_visibility(
                            &mut tabs,
                            active_id,
                            content_bounds_progress(size.width, size.height, sidebar_progress),
                            dark_mode,
                            &proxy,
                            tab_parent,
                            &mut web_context,
                        );
                        sync_toolbar(&toolbar, &tabs, active_id, &window);
                    }
                }
                UserEvent::NextTab | UserEvent::PrevTab | UserEvent::SelectTabSlot(_) => {
                    let target_id = match user_event {
                        UserEvent::NextTab => cycle_tab_id(&tabs, active_id, 1),
                        UserEvent::PrevTab => cycle_tab_id(&tabs, active_id, -1),
                        UserEvent::SelectTabSlot(slot) => resolve_tab_slot(&tabs, slot),
                        _ => None,
                    };
                    if let Some(id) = target_id.filter(|&id| id != active_id) {
                        active_id = id;
                        let _ = db.set_active_tab(id);
                        let size: LogicalSize<f64> =
                            window.inner_size().to_logical(window.scale_factor());
                        #[cfg(target_os = "linux")]
                        let tab_parent = &parent;
                        #[cfg(not(target_os = "linux"))]
                        let tab_parent = &window;
                        sync_tab_visibility(
                            &mut tabs,
                            active_id,
                            content_bounds_progress(size.width, size.height, sidebar_progress),
                            dark_mode,
                            &proxy,
                            tab_parent,
                            &mut web_context,
                        );
                        sync_toolbar(&toolbar, &tabs, active_id, &window);
                    }
                }
                UserEvent::FocusUrl => {
                    let _ = toolbar.evaluate_script("window.focusUrl()");
                }
                UserEvent::CloseTab(_) | UserEvent::CloseActiveTab => {
                    let id = match user_event {
                        UserEvent::CloseTab(id) => id,
                        UserEvent::CloseActiveTab => active_id,
                        _ => unreachable!(),
                    };
                    if let Some(idx) = tabs.iter().position(|t| t.id == id) {
                        tabs.remove(idx);
                        let _ = db.delete_tab(id);
                        if tabs.is_empty() {
                            if let Ok(rec) = db.create_tab(&startpage, "", true) {
                                active_id = rec.id;
                                tabs.push(TabState {
                                    id: rec.id,
                                    url: rec.url,
                                    title: rec.title,
                                    webview: None,
                                });
                            }
                        } else if active_id == id {
                            active_id = tabs[idx.min(tabs.len() - 1)].id;
                            let _ = db.set_active_tab(active_id);
                        }
                        let size: LogicalSize<f64> =
                            window.inner_size().to_logical(window.scale_factor());
                        #[cfg(target_os = "linux")]
                        let tab_parent = &parent;
                        #[cfg(not(target_os = "linux"))]
                        let tab_parent = &window;
                        sync_tab_visibility(
                            &mut tabs,
                            active_id,
                            content_bounds_progress(size.width, size.height, sidebar_progress),
                            dark_mode,
                            &proxy,
                            tab_parent,
                            &mut web_context,
                        );
                        sync_toolbar(&toolbar, &tabs, active_id, &window);
                    }
                }
                UserEvent::UrlChanged(tab_id, url, is_finished) => {
                    if let Some(tab) = tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.url = url.clone();
                        let _ = db.update_tab_url(tab_id, &url);
                        if is_finished && is_recordable_url(&url) {
                            let _ = db.record_visit(&url, &tab.title);
                            if history_open {
                                let size: LogicalSize<f64> =
                                    window.inner_size().to_logical(window.scale_factor());
                                sync_history(&toolbar, &db, &history_query, history_open, size.width);
                            }
                        }
                    }
                    sync_toolbar(&toolbar, &tabs, active_id, &window);
                }
                UserEvent::TitleChanged(tab_id, title) => {
                    if let Some(tab) = tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.title = title.clone();
                        let _ = db.update_tab_title(tab_id, &title);
                        if is_recordable_url(&tab.url) {
                            let _ = db.update_history_title(&tab.url, &title);
                            if history_open {
                                let size: LogicalSize<f64> =
                                    window.inner_size().to_logical(window.scale_factor());
                                sync_history(&toolbar, &db, &history_query, history_open, size.width);
                            }
                        }
                    }
                    sync_toolbar(&toolbar, &tabs, active_id, &window);
                }
                UserEvent::ToggleHistory | UserEvent::ToggleSidebar | UserEvent::CloseHistory => {
                    close_autocomplete(&ac_window, &mut ac_anchor);
                    let was_open = history_open;
                    let open_history_tab = matches!(user_event, UserEvent::ToggleHistory) && !was_open;
                    history_open = match user_event {
                        UserEvent::ToggleHistory | UserEvent::ToggleSidebar => !history_open,
                        UserEvent::CloseHistory => false,
                        _ => history_open,
                    };
                    if history_open != was_open {
                        sidebar_anim = Some(SidebarAnim {
                            start: Instant::now(),
                            duration: Duration::from_millis(if history_open { 200 } else { 100 }),
                            from: sidebar_progress,
                            to: if history_open { 1.0 } else { 0.0 },
                        });
                    }
                    let size: LogicalSize<f64> =
                        window.inner_size().to_logical(window.scale_factor());
                    let sidebar_visible = history_open || sidebar_progress > 0.0;
                    let _ = toolbar.set_bounds(toolbar_bounds(size.width, size.height, sidebar_visible));
                    if open_history_tab {
                        let _ = toolbar.evaluate_script("window.setSidebarTab(\"history\")");
                    }
                    sync_history(&toolbar, &db, &history_query, history_open, size.width);
                }
                UserEvent::SetTheme(is_dark) => {
                    let changed = dark_mode != is_dark;
                    dark_mode = is_dark;
                    let _ = db.set_setting("theme", if dark_mode { "dark" } else { "light" });
                    apply_theme(dark_mode, &toolbar, &ac_webview, &tabs, &window);
                    #[cfg(target_os = "windows")]
                    dwm::apply_backdrop(&window, &backdrop, dark_mode);
                    if changed {
                        for tab in &tabs {
                            if let Some(wv) = &tab.webview {
                                let _ = wv.evaluate_script("location.reload()");
                            }
                        }
                    }
                }
                UserEvent::SetSearchEngine(engine) => {
                    search_engine = normalize_search_engine(&engine).to_string();
                    let _ = db.set_setting("search_engine", &search_engine);
                }
                UserEvent::SetSearchAutocomplete(enabled) => {
                    search_autocomplete = enabled;
                    let _ = db.set_setting(
                        "search_autocomplete",
                        if search_autocomplete { "true" } else { "false" },
                    );
                }
                UserEvent::SetStartpage(sp) => {
                    startpage = normalize_startpage(&sp).to_string();
                    let _ = db.set_setting("startpage", &startpage);
                }
                UserEvent::SetBackdrop(bd) => {
                    backdrop = normalize_backdrop(&bd).to_string();
                    let _ = db.set_setting("backdrop", &backdrop);
                    #[cfg(target_os = "windows")]
                    dwm::apply_backdrop(&window, &backdrop, dark_mode);
                }
                UserEvent::HistorySearch(query) => {
                    history_query = query;
                    if history_open {
                        let size: LogicalSize<f64> =
                            window.inner_size().to_logical(window.scale_factor());
                        sync_history(&toolbar, &db, &history_query, history_open, size.width);
                    }
                }
                UserEvent::HistoryOpenUrl(url) => {
                    if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id) {
                        tab.url = url.clone();
                        let _ = db.update_tab_url(active_id, &url);
                        if let Some(wv) = &tab.webview {
                            let _ = wv.load_url(&url);
                        }
                    }
                    sync_toolbar(&toolbar, &tabs, active_id, &window);
                }
                UserEvent::HistoryDelete(id) => {
                    let _ = db.delete_history_entry(id);
                    if history_open {
                        let size: LogicalSize<f64> =
                            window.inner_size().to_logical(window.scale_factor());
                        sync_history(&toolbar, &db, &history_query, history_open, size.width);
                    }
                }
                UserEvent::HistoryClear => {
                    let _ = db.clear_history();
                    if history_open {
                        let size: LogicalSize<f64> =
                            window.inner_size().to_logical(window.scale_factor());
                        sync_history(&toolbar, &db, &history_query, history_open, size.width);
                    }
                }
                UserEvent::AcOpen {
                    left,
                    top,
                    width,
                    height,
                } => {
                    if let Ok(inner_pos) = window.inner_position() {
                        let origin = inner_pos.to_logical::<f64>(window.scale_factor());
                        let entries = db
                            .search_history_unique("", AUTOCOMPLETE_LIMIT)
                            .unwrap_or_default();
                        ac_query_seq = ac_query_seq.wrapping_add(1);
                        let total_h = omnibox_height(height, entries.len());
                        ac_anchor = Some((left, top, width, height));
                        ac_opened_at = Some(Instant::now());
                        ac_window.set_outer_position(LogicalPosition::new(
                            origin.x + left,
                            origin.y + top,
                        ));
                        ac_window.set_inner_size(LogicalSize::new(width, total_h));
                        let current_url = tabs
                            .iter()
                            .find(|t| t.id == active_id)
                            .map(|t| t.url.as_str())
                            .unwrap_or("");
                        ac_window.set_visible(true);
                        ac_window.set_focus();
                        let _ = ac_webview.focus();
                        let _ = ac_webview.evaluate_script(&format!(
                            "window.openOmnibox({}, {}, {})",
                            json_string(current_url),
                            height,
                            ac_results_json(&entries, &[])
                        ));
                        ac_history_results = entries;
                    }
                }
                UserEvent::AcQuery(query) => {
                    if let Some((_, _, width, height)) = ac_anchor {
                        ac_query_seq = ac_query_seq.wrapping_add(1);
                        let seq = ac_query_seq;
                        ac_history_results = db
                            .search_history_unique(&query, AUTOCOMPLETE_LIMIT)
                            .unwrap_or_default();
                        ac_window.set_inner_size(LogicalSize::new(
                            width,
                            omnibox_height(height, ac_history_results.len()),
                        ));
                        let _ = ac_webview.evaluate_script(&format!(
                            "window.setResults({})",
                            ac_results_json(&ac_history_results, &[])
                        ));
                        if search_autocomplete && should_fetch_suggestions(&query) {
                            let engine = search_engine.clone();
                            let q = query.clone();
                            let sug_proxy = proxy.clone();
                            std::thread::spawn(move || {
                                let suggestions = fetch_search_suggestions(&engine, &q);
                                let _ = sug_proxy.send_event(UserEvent::AcSearchResults {
                                    seq,
                                    suggestions,
                                });
                            });
                        }
                    }
                }
                UserEvent::AcSearchResults { seq, suggestions } => {
                    if search_autocomplete && seq == ac_query_seq {
                        if let Some((_, _, width, height)) = ac_anchor {
                            let count = ac_items_count(ac_history_results.len(), suggestions.len());
                            ac_window.set_inner_size(LogicalSize::new(
                                width,
                                omnibox_height(height, count),
                            ));
                            let _ = ac_webview.evaluate_script(&format!(
                                "window.setResults({})",
                                ac_results_json(&ac_history_results, &suggestions)
                            ));
                        }
                    }
                }
                UserEvent::AcSelect(url) => {
                    close_autocomplete(&ac_window, &mut ac_anchor);
                    if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id) {
                        tab.url = url.clone();
                        let _ = db.update_tab_url(active_id, &url);
                        if let Some(wv) = &tab.webview {
                            let _ = wv.load_url(&url);
                            let _ = wv.focus();
                        }
                    }
                    sync_toolbar(&toolbar, &tabs, active_id, &window);
                }
                UserEvent::AcBlur => {
                    if ac_opened_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(300)) {
                        close_autocomplete(&ac_window, &mut ac_anchor);
                    }
                }
                UserEvent::AcClose => {
                    close_autocomplete(&ac_window, &mut ac_anchor);
                }
                UserEvent::WinDrag => {
                    close_autocomplete(&ac_window, &mut ac_anchor);
                    let _ = window.drag_window();
                }
                UserEvent::WinMinimize => {
                    close_autocomplete(&ac_window, &mut ac_anchor);
                    window.set_minimized(true);
                    persist_window_state(&db, &window, normal_size);
                }
                UserEvent::WinMaximize => {
                    window.set_maximized(!window.is_maximized());
                    persist_window_state(&db, &window, normal_size);
                }
                UserEvent::WinClose => {
                    persist_window_state(&db, &window, normal_size);
                    *control_flow = ControlFlow::Exit;
                }
            },
            Event::MainEventsCleared => {
                if let Some(anim) = &sidebar_anim {
                    let raw = (anim.start.elapsed().as_secs_f64() / anim.duration.as_secs_f64())
                        .clamp(0.0, 1.0);
                    let eased = ease_out_expo(raw);
                    sidebar_progress = anim.from + (anim.to - anim.from) * eased;
                    let done = raw >= 1.0;
                    if done {
                        sidebar_progress = anim.to;
                        sidebar_anim = None;
                    }
                    let size: LogicalSize<f64> =
                        window.inner_size().to_logical(window.scale_factor());
                    let sidebar_visible = history_open || sidebar_progress > 0.0;
                    let _ = toolbar.set_bounds(toolbar_bounds(size.width, size.height, sidebar_visible));
                    if let Some(wv) = active_webview(&tabs, active_id) {
                        let _ = wv.set_bounds(content_bounds_progress(
                            size.width,
                            size.height,
                            sidebar_progress,
                        ));
                    }
                    let _ = toolbar.evaluate_script(&format!(
                        "window.setSidebarProgress({sidebar_progress:.4})"
                    ));
                }
            }
            _ => {}
        }
        if sidebar_anim.is_some() {
            *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(8));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        TabState, ac_results_json, content_bounds, cycle_tab_id, history_json,
        history_panel_width, is_recordable_url, json_string, normalize_url, omnibox_height,
        parse_ac_open, parse_opensearch_suggestions, parse_shared_ipc, resolve_tab_slot,
        should_fetch_suggestions, toolbar_bounds, UserEvent,
    };
    use crate::db::HistoryEntry;
    use tao::dpi::LogicalSize;

    #[test]
    fn normalizes_urls_and_queries() {
        assert_eq!(normalize_url(""), "https://example.com");
        assert_eq!(super::normalize_backdrop("mica"), "mica");
        assert_eq!(super::normalize_backdrop("acrylic"), "acrylic");
        assert_eq!(super::normalize_backdrop("tabbed"), "tabbed");
        assert_eq!(super::normalize_backdrop("unknown"), "none");
        assert_eq!(normalize_url("https://rust-lang.org"), "https://rust-lang.org");
        assert_eq!(normalize_url("http://localhost:3000"), "http://localhost:3000");
        assert_eq!(normalize_url("localhost:8080/test"), "http://localhost:8080/test");
        assert_eq!(normalize_url("127.0.0.1:8000"), "http://127.0.0.1:8000");
        assert_eq!(normalize_url("example.com/docs"), "https://example.com/docs");
        assert_eq!(
            normalize_url("rust wry crate"),
            "https://duckduckgo.com/?q=rust+wry+crate"
        );
        assert_eq!(
            super::normalize_url_with("rust wry crate", "google", "about:blank"),
            "https://www.google.com/search?q=rust+wry+crate"
        );
        assert_eq!(
            super::normalize_url_with("", "google", "about:blank"),
            "about:blank"
        );
    }

    #[test]
    fn escapes_json_strings() {
        assert_eq!(json_string("a\"b\\c'd\n"), "\"a\\\"b\\\\c'd\\n\"");
    }

    #[test]
    fn filters_recordable_urls() {
        assert!(is_recordable_url("https://example.com"));
        assert!(is_recordable_url("http://localhost:3000"));
        assert!(!is_recordable_url(""));
        assert!(!is_recordable_url("about:blank"));
        assert!(!is_recordable_url("data:text/html,hi"));
    }

    #[test]
    fn formats_history_json() {
        let json = history_json(&[HistoryEntry {
            id: 7,
            url: "https://example.com".into(),
            title: "Ex \"1\"".into(),
            visited_at: 1700000000,
        }]);
        assert_eq!(
            json,
            "[{\"id\":7,\"url\":\"https://example.com\",\"title\":\"Ex \\\"1\\\"\",\"visitedAt\":1700000000}]"
        );
    }

    #[test]
    fn computes_layout_bounds_with_history_panel() {
        let closed_tb = toolbar_bounds(1200.0, 800.0, false);
        let closed_ct = content_bounds(1200.0, 800.0, false);
        assert_eq!(closed_tb.size.to_logical::<f64>(1.0), LogicalSize::new(1200.0, 82.0));
        assert_eq!(closed_ct.size.to_logical::<f64>(1.0), LogicalSize::new(1200.0, 718.0));

        let open_tb = toolbar_bounds(1200.0, 800.0, true);
        let open_ct = content_bounds(1200.0, 800.0, true);
        assert_eq!(open_tb.size.to_logical::<f64>(1.0), LogicalSize::new(1200.0, 800.0));
        assert_eq!(
            open_ct.size.to_logical::<f64>(1.0),
            LogicalSize::new(1200.0 - history_panel_width(1200.0), 718.0)
        );
    }

    #[test]
    fn parses_shared_keybind_ipc_and_tab_navigation() {
        assert!(matches!(parse_shared_ipc("tab:new"), Some(UserEvent::NewTab(None))));
        assert!(matches!(
            parse_shared_ipc("tab:close:active"),
            Some(UserEvent::CloseActiveTab)
        ));
        assert!(matches!(parse_shared_ipc("tab:next"), Some(UserEvent::NextTab)));
        assert!(matches!(parse_shared_ipc("tab:prev"), Some(UserEvent::PrevTab)));
        assert!(matches!(parse_shared_ipc("focus:url"), Some(UserEvent::FocusUrl)));
        assert!(matches!(
            parse_shared_ipc("tab:slot:3"),
            Some(UserEvent::SelectTabSlot(3))
        ));
        assert!(parse_shared_ipc("tab:slot:0").is_none());
        assert!(parse_shared_ipc("nav:https://example.com").is_none());

        let tabs = vec![
            TabState { id: 10, url: "".into(), title: "".into(), webview: None },
            TabState { id: 20, url: "".into(), title: "".into(), webview: None },
            TabState { id: 30, url: "".into(), title: "".into(), webview: None },
        ];
        assert_eq!(cycle_tab_id(&tabs, 30, 1), Some(10));
        assert_eq!(cycle_tab_id(&tabs, 10, -1), Some(30));
        assert_eq!(resolve_tab_slot(&tabs, 2), Some(20));
        assert_eq!(resolve_tab_slot(&tabs, 9), Some(30));
        assert_eq!(resolve_tab_slot(&tabs, 5), None);
    }

    #[test]
    fn parses_autocomplete_open_and_omnibox_height() {
        assert_eq!(
            parse_ac_open("ac:open:120.5,42.0,640.25,30.0"),
            Some((120.5, 42.0, 640.25, 30.0))
        );
        assert_eq!(
            parse_ac_open("ac:open:10,20,50,12"),
            Some((10.0, 20.0, 120.0, 24.0))
        );
        assert_eq!(parse_ac_open("ac:open:bad"), None);

        assert_eq!(omnibox_height(30.0, 0), 30.0);
        assert_eq!(omnibox_height(30.0, 3), 159.0);
        assert_eq!(omnibox_height(30.0, 20), 359.0);
    }

    #[test]
    fn parses_opensearch_suggestions_and_merges_results() {
        let raw = r#"["rust \"q\"",["rust lang","rust\\book","rust lang","rust \u003c3"]] "#;
        assert_eq!(
            parse_opensearch_suggestions(raw),
            vec![
                "rust lang".to_string(),
                "rust\\book".to_string(),
                "rust <3".to_string(),
            ]
        );
        assert!(parse_opensearch_suggestions("not json").is_empty());
        assert!(!should_fetch_suggestions(""));
        assert!(!should_fetch_suggestions("https://example.com"));
        assert!(should_fetch_suggestions("rust wry"));

        let hist = vec![HistoryEntry {
            id: 1,
            url: "https://rust-lang.org".into(),
            title: "Rust".into(),
            visited_at: 100,
        }];
        let merged = ac_results_json(&hist, &["rust lang".into()]);
        assert_eq!(
            merged,
            "[{\"kind\":\"history\",\"url\":\"https://rust-lang.org\",\"title\":\"Rust\"},{\"kind\":\"search\",\"url\":\"rust lang\",\"title\":\"rust lang\"}]"
        );
    }
}
