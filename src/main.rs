use tao::{
    dpi::{LogicalPosition, LogicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::WindowBuilder,
};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

const HOME_URL: &str = "https://example.com";
const DEFAULT_WIDTH: f64 = 1200.0;
const DEFAULT_HEIGHT: f64 = 800.0;

enum UserEvent {
    Navigate(String),
    Back,
    Forward,
    Reload,
    NewTab(Option<String>),
    CloseActiveTab,
    NextTab,
    PrevTab,
    SelectTabSlot(u8),
    FocusUrl,
    UrlChanged(i64, String, bool),
    TitleChanged(i64, String),
    WinDrag,
}

struct TabState {
    id: i64,
    url: String,
    title: String,
    focus_url_on_load: bool,
    webview: Option<WebView>,
}

/// Shared keyboard shortcut, top-edge window drag, and ephemeral URL prompt
/// injected into every tab WebView.
const INIT_SCRIPT: &str = r#"
(() => {
  if (window.__broskiInit) return;
  window.__broskiInit = true;

  window.addEventListener("mousedown", (e) => {
    if (e.button !== 0 || e.clientY > 36) return;
    if (e.target && e.target.closest && e.target.closest('a,button,input,textarea,select,label,[role="button"],[contenteditable]')) return;
    if (window.ipc) {
      e.preventDefault();
      window.ipc.postMessage("win:drag");
    }
  }, true);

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

  window.__broskiFocusUrl = (cur) => {
    const mount = document.body || document.documentElement;
    if (!mount) {
      window.addEventListener("DOMContentLoaded", () => window.__broskiFocusUrl(cur), { once: true });
      return;
    }
    let el = document.getElementById("__broski_url");
    if (el) { el.focus(); el.select(); return; }
    el = document.createElement("input");
    el.id = "__broski_url";
    el.type = "text";
    el.value = cur || "";
    el.placeholder = "Enter URL or search...";
    el.style.cssText = "position:fixed;top:10px;left:50%;transform:translateX(-50%);width:min(520px,80vw);padding:8px 12px;font:14px/1.2 system-ui,sans-serif;background:#111;color:#fff;border:1px solid #444;border-radius:8px;z-index:2147483647;outline:none;box-shadow:0 8px 24px rgba(0,0,0,.45)";
    let closed = false;
    const close = () => {
      if (closed) return;
      closed = true;
      el.remove();
    };
    el.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        const v = el.value.trim();
        close();
        if (v && window.ipc) window.ipc.postMessage("nav:" + v);
      } else if (e.key === "Escape") {
        e.preventDefault();
        close();
      }
      e.stopPropagation();
    });
    el.addEventListener("blur", close);
    mount.appendChild(el);
    el.focus();
    el.select();
  };
})();
"#;

fn parse_ipc(msg: &str) -> Option<UserEvent> {
    if let Some(target) = msg.strip_prefix("nav:") {
        return Some(UserEvent::Navigate(target.to_string()));
    }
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
        "win:drag" => Some(UserEvent::WinDrag),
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

fn content_bounds(width: f64, height: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(width.max(1.0), height.max(1.0)).into(),
    }
}

/// Normalizes user input from the URL prompt into a navigable URL.
fn normalize_url(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return HOME_URL.to_string();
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

    format!("https://duckduckgo.com/?q={}", encode_query(trimmed))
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

fn build_tab_webview(
    tab_id: i64,
    url: &str,
    bounds: Rect,
    proxy: &EventLoopProxy<UserEvent>,
    parent: &ChildParent,
    web_context: &mut WebContext,
) -> wry::Result<WebView> {
    let load_proxy = proxy.clone();
    let title_proxy = proxy.clone();
    let ipc_proxy = proxy.clone();
    let new_tab_proxy = proxy.clone();
    build_child(
        parent,
        WebViewBuilder::new_with_web_context(web_context)
            .with_url(url)
            .with_bounds(bounds)
            .with_initialization_script(INIT_SCRIPT)
            .with_ipc_handler(move |req| {
                if let Some(event) = parse_ipc(req.body()) {
                    let _ = ipc_proxy.send_event(event);
                }
            })
            .with_on_page_load_handler(move |event, loaded_url| {
                if matches!(event, PageLoadEvent::Started | PageLoadEvent::Finished) {
                    let _ = load_proxy.send_event(UserEvent::UrlChanged(
                        tab_id,
                        loaded_url,
                        matches!(event, PageLoadEvent::Finished),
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
            }),
    )
}

fn sync_window_title(window: &tao::window::Window, tabs: &[TabState], active_id: i64) {
    if let Some(active) = tabs.iter().find(|t| t.id == active_id) {
        let label = if active.title.trim().is_empty() {
            "broski".to_string()
        } else {
            format!("{} - broski", active.title)
        };
        window.set_title(&label);
    }
}

/// Pauses rendering on all inactive tabs via `set_visible(false)` and ensures
/// the selected tab's WebView is created, sized, and visible.
fn sync_tab_visibility(
    tabs: &mut [TabState],
    active_id: i64,
    bounds: Rect,
    proxy: &EventLoopProxy<UserEvent>,
    parent: &ChildParent,
    web_context: &mut WebContext,
) {
    for tab in tabs.iter_mut() {
        if tab.id == active_id {
            if tab.webview.is_none()
                && let Ok(wv) =
                    build_tab_webview(tab.id, &tab.url, bounds, proxy, parent, web_context)
            {
                tab.webview = Some(wv);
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

fn active_tab(tabs: &[TabState], active_id: i64) -> Option<&TabState> {
    tabs.iter().find(|t| t.id == active_id)
}

fn active_webview(tabs: &[TabState], active_id: i64) -> Option<&WebView> {
    active_tab(tabs, active_id).and_then(|t| t.webview.as_ref())
}

fn focus_url_prompt(tabs: &[TabState], active_id: i64) {
    if let Some(tab) = active_tab(tabs, active_id)
        && let Some(wv) = &tab.webview
    {
        let initial = if tab.url == "about:blank" { "" } else { &tab.url };
        let _ = wv.focus();
        let _ = wv.evaluate_script(&format!(
            "window.__broskiFocusUrl && window.__broskiFocusUrl({})",
            json_string(initial)
        ));
    }
}

fn main() -> wry::Result<()> {
    let mut next_tab_id: i64 = 1;
    let mut active_id = next_tab_id;
    let mut tabs = vec![TabState {
        id: next_tab_id,
        url: HOME_URL.to_string(),
        title: String::new(),
        focus_url_on_load: false,
        webview: None,
    }];
    next_tab_id += 1;

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("broski")
        .with_decorations(false)
        .with_inner_size(LogicalSize::new(DEFAULT_WIDTH, DEFAULT_HEIGHT))
        .build(&event_loop)
        .expect("failed to create window");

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
    let mut web_context = WebContext::new(None);

    #[cfg(target_os = "linux")]
    let tab_parent = &parent;
    #[cfg(not(target_os = "linux"))]
    let tab_parent = &window;

    sync_tab_visibility(
        &mut tabs,
        active_id,
        content_bounds(initial_size.width, initial_size.height),
        &proxy,
        tab_parent,
        &mut web_context,
    );
    sync_window_title(&window, &tabs, active_id);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                ..
            } => {
                let logical: LogicalSize<f64> = size.to_logical(window.scale_factor());
                if let Some(wv) = active_webview(&tabs, active_id) {
                    let _ = wv.set_bounds(content_bounds(logical.width, logical.height));
                }
            }
            Event::UserEvent(user_event) => match user_event {
                UserEvent::Navigate(raw) => {
                    let url = normalize_url(&raw);
                    if let Some(tab) = tabs.iter_mut().find(|t| t.id == active_id) {
                        tab.url = url.clone();
                        tab.focus_url_on_load = false;
                        if let Some(wv) = &tab.webview {
                            let _ = wv.load_url(&url);
                        }
                    }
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
                    let focus_url = url_opt.is_none();
                    let target_url = url_opt.unwrap_or_else(|| "about:blank".to_string());
                    let id = next_tab_id;
                    next_tab_id += 1;
                    active_id = id;
                    tabs.push(TabState {
                        id,
                        url: target_url,
                        title: String::new(),
                        focus_url_on_load: focus_url,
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
                        content_bounds(size.width, size.height),
                        &proxy,
                        tab_parent,
                        &mut web_context,
                    );
                    sync_window_title(&window, &tabs, active_id);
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
                        let size: LogicalSize<f64> =
                            window.inner_size().to_logical(window.scale_factor());
                        #[cfg(target_os = "linux")]
                        let tab_parent = &parent;
                        #[cfg(not(target_os = "linux"))]
                        let tab_parent = &window;
                        sync_tab_visibility(
                            &mut tabs,
                            active_id,
                            content_bounds(size.width, size.height),
                            &proxy,
                            tab_parent,
                            &mut web_context,
                        );
                        sync_window_title(&window, &tabs, active_id);
                    }
                }
                UserEvent::FocusUrl => {
                    focus_url_prompt(&tabs, active_id);
                }
                UserEvent::CloseActiveTab => {
                    if let Some(idx) = tabs.iter().position(|t| t.id == active_id) {
                        tabs.remove(idx);
                        if tabs.is_empty() {
                            *control_flow = ControlFlow::Exit;
                        } else {
                            active_id = tabs[idx.min(tabs.len() - 1)].id;
                            let size: LogicalSize<f64> =
                                window.inner_size().to_logical(window.scale_factor());
                            #[cfg(target_os = "linux")]
                            let tab_parent = &parent;
                            #[cfg(not(target_os = "linux"))]
                            let tab_parent = &window;
                            sync_tab_visibility(
                                &mut tabs,
                                active_id,
                                content_bounds(size.width, size.height),
                                &proxy,
                                tab_parent,
                                &mut web_context,
                            );
                            sync_window_title(&window, &tabs, active_id);
                        }
                    }
                }
                UserEvent::UrlChanged(tab_id, url, finished) => {
                    let mut should_focus = false;
                    if let Some(tab) = tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.url = url;
                        if finished && tab.focus_url_on_load {
                            tab.focus_url_on_load = false;
                            should_focus = tab_id == active_id;
                        }
                    }
                    if should_focus {
                        focus_url_prompt(&tabs, active_id);
                    }
                }
                UserEvent::TitleChanged(tab_id, title) => {
                    if let Some(tab) = tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.title = title;
                    }
                    sync_window_title(&window, &tabs, active_id);
                }
                UserEvent::WinDrag => {
                    let _ = window.drag_window();
                }
            },
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        TabState, content_bounds, cycle_tab_id, json_string, normalize_url, parse_ipc,
        resolve_tab_slot, UserEvent,
    };
    use tao::dpi::{LogicalPosition, LogicalSize};

    #[test]
    fn normalizes_urls_and_queries() {
        assert_eq!(normalize_url(""), "https://example.com");
        assert_eq!(normalize_url("https://rust-lang.org"), "https://rust-lang.org");
        assert_eq!(normalize_url("http://localhost:3000"), "http://localhost:3000");
        assert_eq!(normalize_url("localhost:8080/test"), "http://localhost:8080/test");
        assert_eq!(normalize_url("127.0.0.1:8000"), "http://127.0.0.1:8000");
        assert_eq!(normalize_url("example.com/docs"), "https://example.com/docs");
        assert_eq!(
            normalize_url("rust wry crate"),
            "https://duckduckgo.com/?q=rust+wry+crate"
        );
    }

    #[test]
    fn escapes_json_strings() {
        assert_eq!(json_string("a\"b\\c'd\n"), "\"a\\\"b\\\\c'd\\n\"");
    }

    #[test]
    fn computes_full_window_content_bounds() {
        let bounds = content_bounds(1200.0, 800.0);
        assert_eq!(bounds.position.to_logical::<f64>(1.0), LogicalPosition::new(0.0, 0.0));
        assert_eq!(bounds.size.to_logical::<f64>(1.0), LogicalSize::new(1200.0, 800.0));
    }

    #[test]
    fn parses_ipc_and_tab_navigation() {
        assert!(matches!(parse_ipc("tab:new"), Some(UserEvent::NewTab(None))));
        assert!(matches!(
            parse_ipc("tab:close:active"),
            Some(UserEvent::CloseActiveTab)
        ));
        assert!(matches!(parse_ipc("tab:next"), Some(UserEvent::NextTab)));
        assert!(matches!(parse_ipc("tab:prev"), Some(UserEvent::PrevTab)));
        assert!(matches!(parse_ipc("focus:url"), Some(UserEvent::FocusUrl)));
        assert!(matches!(parse_ipc("win:drag"), Some(UserEvent::WinDrag)));
        assert!(matches!(
            parse_ipc("nav:https://example.com"),
            Some(UserEvent::Navigate(u)) if u == "https://example.com"
        ));
        assert!(matches!(
            parse_ipc("tab:slot:3"),
            Some(UserEvent::SelectTabSlot(3))
        ));
        assert!(parse_ipc("tab:slot:0").is_none());

        let tabs = vec![
            TabState { id: 10, url: "".into(), title: "".into(), focus_url_on_load: false, webview: None },
            TabState { id: 20, url: "".into(), title: "".into(), focus_url_on_load: false, webview: None },
            TabState { id: 30, url: "".into(), title: "".into(), focus_url_on_load: false, webview: None },
        ];
        assert_eq!(cycle_tab_id(&tabs, 30, 1), Some(10));
        assert_eq!(cycle_tab_id(&tabs, 10, -1), Some(30));
        assert_eq!(resolve_tab_slot(&tabs, 2), Some(20));
        assert_eq!(resolve_tab_slot(&tabs, 9), Some(30));
        assert_eq!(resolve_tab_slot(&tabs, 5), None);
    }
}
