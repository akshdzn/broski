use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use gtk4::{Image, gdk, gio, glib};
use webkit6::prelude::*;
use webkit6::{NetworkSession, WebView};

const MAX_FAVICON_BYTES: usize = 512 * 1024;
const MAX_FAVICON_CACHE_ENTRIES: usize = 200;

struct LruCache<V> {
    capacity: usize,
    entries: HashMap<String, V>,
    order: VecDeque<String>,
}

impl<V: Clone> LruCache<V> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&mut self, key: &str) -> Option<V> {
        let val = self.entries.get(key)?.clone();
        self.touch(key);
        Some(val)
    }

    fn insert(&mut self, key: String, value: V) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.contains_key(&key) {
            self.entries.insert(key.clone(), value);
            self.touch(&key);
            return;
        }
        while self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
    }

    fn remove(&mut self, key: &str) {
        if self.entries.remove(key).is_some() {
            self.order.retain(|k| k != key);
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    fn touch(&mut self, key: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(key.to_string());
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

thread_local! {
    static FAVICON_CACHE: RefCell<LruCache<gdk::Texture>> =
        RefCell::new(LruCache::new(MAX_FAVICON_CACHE_ENTRIES));
}

/// Extracts `scheme://host[:port]` for `http://` and `https://` URLs.
pub fn origin_of(url: &str) -> Option<String> {
    let scheme_end = url.find("://")?;
    let scheme = &url[..scheme_end];
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return None;
    }
    Some(format!("{}://{}", scheme.to_ascii_lowercase(), authority))
}

pub fn cached_favicon(url: &str) -> Option<gdk::Texture> {
    let origin = origin_of(url)?;
    FAVICON_CACHE.with(|cache| cache.borrow_mut().get(&origin))
}

pub fn cache_favicon(url: &str, texture: &gdk::Texture) {
    if let Some(origin) = origin_of(url) {
        FAVICON_CACHE.with(|cache| {
            cache.borrow_mut().insert(origin, texture.clone());
        });
    }
}

pub fn clear_favicon_cache() {
    FAVICON_CACHE.with(|cache| cache.borrow_mut().clear());
}

pub fn remove_cached_favicon(url: &str) {
    if let Some(origin) = origin_of(url) {
        FAVICON_CACHE.with(|cache| {
            cache.borrow_mut().remove(&origin);
        });
    }
}

/// Resolves a favicon for `web_view` after load completion when `WebView::favicon()`
/// is missing or WebKit's `FaviconDatabase` fails (common on SPAs / multi-icon sites like YouTube).
pub fn resolve_tab_favicon(web_view: &WebView, icon_image: &Image) {
    let Some(page_uri) = web_view.uri().map(|u| u.to_string()) else {
        return;
    };
    let Some(origin) = origin_of(&page_uri) else {
        return;
    };

    if let Some(texture) = web_view.favicon() {
        cache_favicon(&page_uri, &texture);
        icon_image.set_paintable(Some(&texture));
        return;
    }

    if let Some(favicon_db) = NetworkSession::default()
        .and_then(|s| s.website_data_manager())
        .and_then(|dm| dm.favicon_database())
    {
        let wv_ref = web_view.clone();
        let img_ref = icon_image.clone();
        let page_uri_clone = page_uri.clone();
        let origin_clone = origin.clone();

        let favicon_db_inner = favicon_db.clone();
        favicon_db.favicon(&page_uri, gio::Cancellable::NONE, move |res| {
            if let Ok(texture) = res {
                cache_favicon(&page_uri_clone, &texture);
                if wv_ref
                    .uri()
                    .and_then(|u| origin_of(u.as_str()))
                    .as_deref()
                    == Some(origin_clone.as_str())
                {
                    img_ref.set_paintable(Some(&texture));
                }
                return;
            }

            // Try origin root in FaviconDatabase, then fall back to DOM <link rel="icon"> + HTTP fetch.
            let origin_root = format!("{origin_clone}/");
            let wv_ref2 = wv_ref.clone();
            let img_ref2 = img_ref.clone();
            let origin_clone2 = origin_clone.clone();
            favicon_db_inner.favicon(&origin_root, gio::Cancellable::NONE, move |res2| {
                if let Ok(texture) = res2 {
                    cache_favicon(&origin_clone2, &texture);
                    if wv_ref2
                        .uri()
                        .and_then(|u| origin_of(u.as_str()))
                        .as_deref()
                        == Some(origin_clone2.as_str())
                    {
                        img_ref2.set_paintable(Some(&texture));
                    }
                    return;
                }

                fetch_from_dom_or_origin(&wv_ref2, &img_ref2, &origin_clone2);
            });
        });
    } else {
        fetch_from_dom_or_origin(web_view, icon_image, &origin);
    }
}

fn fetch_from_dom_or_origin(web_view: &WebView, icon_image: &Image, origin: &str) {
    let script = r#"
        (() => {
            const links = Array.from(document.querySelectorAll('link[rel]'))
                .filter(el => {
                    const rel = (el.getAttribute('rel') || '').toLowerCase().split(/\s+/);
                    return rel.includes('icon') || rel.includes('shortcut');
                })
                .map(el => ({
                    href: el.href || '',
                    sizes: el.getAttribute('sizes') || '',
                    type: (el.getAttribute('type') || '').toLowerCase()
                }))
                .filter(item => item.href.startsWith('http://') || item.href.startsWith('https://'));

            const score = (item) => {
                let s = 0;
                if (item.href.includes('.png') || item.type.includes('png')) s += 30;
                else if (item.href.includes('.svg') || item.type.includes('svg')) s += 20;
                else if (item.href.includes('.webp') || item.type.includes('webp')) s += 15;
                const m = item.sizes.match(/(\d+)x(\d+)/);
                if (m) {
                    const sz = parseInt(m[1], 10);
                    if (sz >= 32 && sz <= 64) s += 20;
                    else if (sz > 64) s += 10;
                    else s += 5;
                }
                return s;
            };

            links.sort((a, b) => score(b) - score(a));
            return JSON.stringify(links.map(l => l.href));
        })()
    "#;

    let wv_ref = web_view.clone();
    let img_ref = icon_image.clone();
    let origin_owned = origin.to_string();

    web_view.evaluate_javascript(
        script,
        None,
        None,
        gio::Cancellable::NONE,
        move |eval_res| {
            let mut candidates: Vec<String> = eval_res
                .ok()
                .and_then(|val| serde_json::from_str::<Vec<String>>(&val.to_str()).ok())
                .unwrap_or_default();

            let default_ico = format!("{origin_owned}/favicon.ico");
            if !candidates.iter().any(|c| c == &default_ico) {
                candidates.push(default_ico);
            }
            candidates.truncate(4);

            glib::MainContext::default().spawn_local(async move {
                let fetch_result = gio::spawn_blocking(move || {
                    for url in candidates {
                        if let Some(bytes) = download_favicon_bytes(&url) {
                            return Some(bytes);
                        }
                    }
                    None
                })
                .await;

                if let Ok(Some(bytes)) = fetch_result
                    && let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes))
                {
                    cache_favicon(&origin_owned, &texture);
                    if wv_ref
                        .uri()
                        .and_then(|u| origin_of(u.as_str()))
                        .as_deref()
                        == Some(origin_owned.as_str())
                    {
                        img_ref.set_paintable(Some(&texture));
                    }
                }
            });
        },
    );
}

fn download_favicon_bytes(url: &str) -> Option<Vec<u8>> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(4)))
        .build();
    let agent = config.new_agent();

    let mut response = agent
        .get(url)
        .header(
            "User-Agent",
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15",
        )
        .call()
        .ok()?;

    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_FAVICON_BYTES as u64)
        .read_to_vec()
        .ok()?;

    if bytes.is_empty() {
        None
    } else {
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::{LruCache, origin_of};

    #[test]
    fn extracts_http_and_https_origins() {
        assert_eq!(
            origin_of("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            Some("https://www.youtube.com".to_string())
        );
        assert_eq!(
            origin_of("http://localhost:8080/app#section"),
            Some("http://localhost:8080".to_string())
        );
        assert_eq!(origin_of("about:blank"), None);
        assert_eq!(origin_of("file:///tmp/test.html"), None);
    }

    #[test]
    fn lru_cache_evicts_least_recently_used() {
        let mut cache = LruCache::new(2);
        cache.insert("a".to_string(), 1);
        cache.insert("b".to_string(), 2);
        // Access "a" so "b" becomes least recently used.
        assert_eq!(cache.get("a"), Some(1));
        cache.insert("c".to_string(), 3);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get("b"), None);
        assert_eq!(cache.get("a"), Some(1));
        assert_eq!(cache.get("c"), Some(3));
        cache.remove("a");
        assert_eq!(cache.len(), 1);
        cache.clear();
        assert_eq!(cache.len(), 0);
    }
}
