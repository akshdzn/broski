use tao::{
    dpi::{LogicalPosition, LogicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use wry::{PageLoadEvent, Rect, WebViewBuilder};

const TOOLBAR_HEIGHT: f64 = 46.0;
const HOME_URL: &str = "https://example.com";

enum UserEvent {
    Navigate(String),
    Back,
    Forward,
    Reload,
    UrlChanged(String),
    TitleChanged(String),
}

const TOOLBAR_HTML: &str = r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<style>
  * { box-sizing: border-box; margin: 0; padding: 0; }
  html, body {
    height: 100%;
    overflow: hidden;
    background: #f3f4f6;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 100%;
    padding: 6px 10px;
    border-bottom: 1px solid #d1d5db;
  }
  button {
    height: 30px;
    min-width: 30px;
    padding: 0 8px;
    border: 1px solid #d1d5db;
    border-radius: 6px;
    background: #ffffff;
    color: #111827;
    font-size: 14px;
    cursor: pointer;
  }
  button:hover { background: #e5e7eb; }
  button:active { background: #d1d5db; }
  #url {
    flex: 1;
    height: 30px;
    padding: 0 10px;
    border: 1px solid #d1d5db;
    border-radius: 6px;
    background: #ffffff;
    color: #111827;
    font-size: 13px;
    outline: none;
  }
  #url:focus {
    border-color: #2563eb;
    box-shadow: 0 0 0 2px rgba(37, 99, 235, 0.2);
  }
</style>
</head>
<body>
  <form class="bar" id="nav-form">
    <button type="button" id="back" title="Back">&#8592;</button>
    <button type="button" id="forward" title="Forward">&#8594;</button>
    <button type="button" id="reload" title="Reload">&#8635;</button>
    <input id="url" type="text" spellcheck="false" autocomplete="off" placeholder="Enter URL or search..." />
    <button type="submit">Go</button>
  </form>
  <script>
    const input = document.getElementById("url");
    document.getElementById("nav-form").addEventListener("submit", (e) => {
      e.preventDefault();
      const value = input.value.trim();
      if (value) window.ipc.postMessage("nav:" + value);
    });
    document.getElementById("back").addEventListener("click", () => window.ipc.postMessage("back"));
    document.getElementById("forward").addEventListener("click", () => window.ipc.postMessage("forward"));
    document.getElementById("reload").addEventListener("click", () => window.ipc.postMessage("reload"));
    input.addEventListener("focus", () => input.select());
    window.setUrl = (url) => {
      if (document.activeElement !== input) input.value = url;
    };
  </script>
</body>
</html>"#;

fn toolbar_bounds(width: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(width.max(1.0), TOOLBAR_HEIGHT).into(),
    }
}

fn content_bounds(width: f64, height: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(0.0, TOOLBAR_HEIGHT).into(),
        size: LogicalSize::new(width.max(1.0), (height - TOOLBAR_HEIGHT).max(1.0)).into(),
    }
}

/// Normalizes user input from the URL bar into a navigable URL.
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

fn main() -> wry::Result<()> {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Mini Browser")
        .with_inner_size(LogicalSize::new(1200.0, 800.0))
        .build(&event_loop)
        .expect("failed to create window");

    let initial_size: LogicalSize<f64> = window.inner_size().to_logical(window.scale_factor());

    let ipc_proxy = proxy.clone();
    let toolbar = WebViewBuilder::new()
        .with_html(TOOLBAR_HTML)
        .with_bounds(toolbar_bounds(initial_size.width))
        .with_ipc_handler(move |req| {
            let msg = req.body();
            let event = if let Some(target) = msg.strip_prefix("nav:") {
                UserEvent::Navigate(target.to_string())
            } else {
                match msg.as_str() {
                    "back" => UserEvent::Back,
                    "forward" => UserEvent::Forward,
                    "reload" => UserEvent::Reload,
                    _ => return,
                }
            };
            let _ = ipc_proxy.send_event(event);
        })
        .build_as_child(&window)?;

    let load_proxy = proxy.clone();
    let title_proxy = proxy.clone();
    let content = WebViewBuilder::new()
        .with_url(HOME_URL)
        .with_bounds(content_bounds(initial_size.width, initial_size.height))
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, PageLoadEvent::Started | PageLoadEvent::Finished) {
                let _ = load_proxy.send_event(UserEvent::UrlChanged(url));
            }
        })
        .with_document_title_changed_handler(move |title| {
            let _ = title_proxy.send_event(UserEvent::TitleChanged(title));
        })
        .build_as_child(&window)?;

    // Ensure the initial URL is shown immediately in the URL bar.
    let _ = toolbar.evaluate_script(&format!("window.setUrl({HOME_URL:?})"));

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                ..
            } => {
                let logical: LogicalSize<f64> = size.to_logical(window.scale_factor());
                let _ = toolbar.set_bounds(toolbar_bounds(logical.width));
                let _ = content.set_bounds(content_bounds(logical.width, logical.height));
            }
            Event::UserEvent(user_event) => match user_event {
                UserEvent::Navigate(raw) => {
                    let url = normalize_url(&raw);
                    let _ = toolbar.evaluate_script(&format!("window.setUrl({url:?})"));
                    let _ = content.load_url(&url);
                }
                UserEvent::Back => {
                    let _ = content.evaluate_script("history.back()");
                }
                UserEvent::Forward => {
                    let _ = content.evaluate_script("history.forward()");
                }
                UserEvent::Reload => {
                    let _ = content.evaluate_script("location.reload()");
                }
                UserEvent::UrlChanged(url) => {
                    let _ = toolbar.evaluate_script(&format!("window.setUrl({url:?})"));
                }
                UserEvent::TitleChanged(title) => {
                    let label = if title.trim().is_empty() {
                        "Mini Browser".to_string()
                    } else {
                        format!("{title} - Mini Browser")
                    };
                    window.set_title(&label);
                }
            },
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::normalize_url;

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
}
