use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use gtk4::{gio, glib};
use webkit6::{UserContentFilter, UserContentFilterStore, UserContentManager};

/// Pre-converted WebKit Content Blocker JSON lists (same default source as GNOME Web / Epiphany).
pub const FILTER_LISTS: &[(&str, &str)] = &[
    (
        "broski-combined-1",
        "https://github.com/bnema/ublock-webkit-filters/releases/latest/download/combined-part1.json",
    ),
    (
        "broski-combined-2",
        "https://github.com/bnema/ublock-webkit-filters/releases/latest/download/combined-part2.json",
    ),
];

const REFRESH_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_FILTER_BYTES: usize = 32 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RECV_RESPONSE_TIMEOUT: Duration = Duration::from_secs(20);
const RECV_BODY_TIMEOUT: Duration = Duration::from_secs(30);

/// Live status of the adblock filter store and background updater.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdblockStatus {
    Disabled,
    Idle { loaded_count: usize },
    Updating(String),
    Error(String),
}

impl AdblockStatus {
    pub fn is_updating(&self) -> bool {
        matches!(self, Self::Updating(_))
    }

    pub fn label(&self) -> String {
        match self {
            Self::Disabled => "Ad blocking is turned off".to_string(),
            Self::Idle { loaded_count: 0 } => "No filters loaded yet".to_string(),
            Self::Idle { loaded_count: 1 } => "Filters ready (1 list)".to_string(),
            Self::Idle { loaded_count } => format!("Filters ready ({loaded_count} lists)"),
            Self::Updating(detail) => detail.clone(),
            Self::Error(msg) => format!("Update failed: {msg}"),
        }
    }
}

enum UpdateEvent {
    Progress(String),
    Finished {
        downloaded: Vec<(String, PathBuf)>,
        first_error: Option<String>,
    },
}

type FiltersChangedCallback = Rc<dyn Fn()>;
type StatusChangedCallback = Rc<dyn Fn(&AdblockStatus)>;

struct Inner {
    raw_dir: PathBuf,
    store: UserContentFilterStore,
    compiled_filters: RefCell<Vec<(String, UserContentFilter)>>,
    generation: Cell<u64>,
    enabled: Cell<bool>,
    allowlist: RefCell<HashSet<String>>,
    updating: Cell<bool>,
    status: RefCell<AdblockStatus>,
    filters_listeners: RefCell<Vec<FiltersChangedCallback>>,
    status_listeners: RefCell<Vec<StatusChangedCallback>>,
}

/// Manages WebKit content blocker filter lists (compiled via `UserContentFilterStore`)
/// and per-site allowlist state shared across all tabs and windows.
#[derive(Clone)]
pub struct AdblockManager {
    inner: Rc<Inner>,
}

impl AdblockManager {
    pub fn new(initial_enabled: bool, initial_allowlist: Vec<String>) -> Self {
        let base_dir = glib::user_cache_dir().join("broski").join("adblock");
        let raw_dir = base_dir.join("raw");
        let compiled_dir = base_dir.join("compiled");

        if let Err(err) = fs::create_dir_all(&raw_dir) {
            eprintln!("Failed to create adblock raw dir {}: {err}", raw_dir.display());
        }
        if let Err(err) = fs::create_dir_all(&compiled_dir) {
            eprintln!(
                "Failed to create adblock compiled dir {}: {err}",
                compiled_dir.display()
            );
        }

        let store = UserContentFilterStore::new(compiled_dir.to_string_lossy().as_ref());
        let initial_status = if initial_enabled {
            AdblockStatus::Idle { loaded_count: 0 }
        } else {
            AdblockStatus::Disabled
        };

        let manager = Self {
            inner: Rc::new(Inner {
                raw_dir,
                store,
                compiled_filters: RefCell::new(Vec::new()),
                generation: Cell::new(0),
                enabled: Cell::new(initial_enabled),
                allowlist: RefCell::new(initial_allowlist.into_iter().collect()),
                updating: Cell::new(false),
                status: RefCell::new(initial_status),
                filters_listeners: RefCell::new(Vec::new()),
                status_listeners: RefCell::new(Vec::new()),
            }),
        };

        if initial_enabled {
            manager.load_cached_filters(true);
        }

        manager
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.enabled.get()
    }

    pub fn status(&self) -> AdblockStatus {
        self.inner.status.borrow().clone()
    }

    pub fn is_site_allowed(&self, uri: Option<&str>) -> bool {
        let Some(host) = normalize_site_host(uri) else {
            return false;
        };
        self.inner.allowlist.borrow().contains(&host)
    }

    /// Returns `true` when blocking should be active for the given main-frame URI.
    pub fn should_block_url(&self, uri: Option<&str>) -> bool {
        if !self.inner.enabled.get() {
            return false;
        }
        let Some(host) = normalize_site_host(uri) else {
            return false;
        };
        !self.inner.allowlist.borrow().contains(&host)
    }

    pub fn set_enabled(&self, enabled: bool) {
        if self.inner.enabled.replace(enabled) == enabled {
            return;
        }
        if enabled {
            if self.inner.compiled_filters.borrow().is_empty() {
                self.load_cached_filters(true);
            } else {
                let count = self.inner.compiled_filters.borrow().len();
                self.set_status(AdblockStatus::Idle {
                    loaded_count: count,
                });
                self.refresh_if_stale();
            }
        } else {
            self.set_status(AdblockStatus::Disabled);
        }
        self.notify_filters_changed();
    }

    pub fn set_site_allowed(&self, host: &str, allowed: bool) {
        let normalized = host.trim().to_ascii_lowercase();
        let normalized = normalized
            .strip_prefix("www.")
            .unwrap_or(&normalized)
            .to_string();
        if normalized.is_empty() {
            return;
        }
        let changed = {
            let mut set = self.inner.allowlist.borrow_mut();
            if allowed {
                set.insert(normalized)
            } else {
                set.remove(&normalized)
            }
        };
        if changed {
            self.notify_filters_changed();
        }
    }

    /// Applies the appropriate compiled filters (or clears them) on a tab's `UserContentManager`.
    /// Uses `applied_gen` to avoid tearing down and re-adding large compiled rule lists on every
    /// navigation event when the desired state is already attached.
    /// Returns whether filters are now attached to `manager`.
    pub fn apply_to_manager(
        &self,
        manager: &UserContentManager,
        uri: Option<&str>,
        applied_gen: &Cell<Option<u64>>,
    ) -> bool {
        let should_block = self.should_block_url(uri);
        if !should_block {
            if applied_gen.get().is_some() {
                manager.remove_all_filters();
                applied_gen.set(None);
            }
            return false;
        }
        let filters = self.inner.compiled_filters.borrow();
        if filters.is_empty() {
            if applied_gen.get().is_some() {
                manager.remove_all_filters();
                applied_gen.set(None);
            }
            return false;
        }
        let current_gen = self.inner.generation.get();
        if applied_gen.get() == Some(current_gen) {
            return true;
        }
        manager.remove_all_filters();
        for (_, filter) in filters.iter() {
            manager.add_filter(filter);
        }
        applied_gen.set(Some(current_gen));
        true
    }

    pub fn connect_filters_changed<F: Fn() + 'static>(&self, cb: F) {
        self.inner.filters_listeners.borrow_mut().push(Rc::new(cb));
    }

    pub fn connect_status_changed<F: Fn(&AdblockStatus) + 'static>(&self, cb: F) {
        self.inner.status_listeners.borrow_mut().push(Rc::new(cb));
    }

    pub fn force_update(&self) {
        self.start_update(true);
    }

    fn refresh_if_stale(&self) {
        self.start_update(false);
    }

    fn set_status(&self, status: AdblockStatus) {
        *self.inner.status.borrow_mut() = status.clone();
        let listeners = self.inner.status_listeners.borrow().clone();
        for listener in listeners {
            listener(&status);
        }
    }

    fn notify_filters_changed(&self) {
        let listeners = self.inner.filters_listeners.borrow().clone();
        for listener in listeners {
            listener();
        }
    }

    fn load_cached_filters(&self, refresh_after: bool) {
        let remaining = Rc::new(Cell::new(FILTER_LISTS.len()));
        for &(id, _) in FILTER_LISTS {
            let mgr = self.clone();
            let id_owned = id.to_string();
            let remaining = remaining.clone();
            self.inner
                .store
                .load(id, gio::Cancellable::NONE, move |res| {
                    match res {
                        Ok(filter) => {
                            mgr.upsert_compiled_filter(id_owned, filter);
                            if mgr.inner.enabled.get() {
                                let count = mgr.inner.compiled_filters.borrow().len();
                                if !mgr.inner.updating.get() {
                                    mgr.set_status(AdblockStatus::Idle {
                                        loaded_count: count,
                                    });
                                }
                                mgr.notify_filters_changed();
                            }
                        }
                        Err(err) => {
                            eprintln!("Failed to load cached adblock filter {id_owned}: {err}");
                        }
                    }
                    let left = remaining.get().saturating_sub(1);
                    remaining.set(left);
                    if left == 0 && refresh_after && mgr.inner.enabled.get() {
                        mgr.refresh_if_stale();
                    }
                });
        }
    }

    fn upsert_compiled_filter(&self, id: String, filter: UserContentFilter) {
        let mut filters = self.inner.compiled_filters.borrow_mut();
        if let Some((_, existing)) = filters.iter_mut().find(|(eid, _)| eid == &id) {
            *existing = filter;
        } else {
            filters.push((id, filter));
        }
        self.inner
            .generation
            .set(self.inner.generation.get().wrapping_add(1).max(1));
    }

    fn start_update(&self, force: bool) {
        if self.inner.updating.get() {
            return;
        }

        let now = SystemTime::now();
        let to_fetch: Vec<(String, String, PathBuf)> = FILTER_LISTS
            .iter()
            .filter_map(|&(id, url)| {
                let raw_path = self.inner.raw_dir.join(format!("{id}.json"));
                let needs_download = force
                    || match fs::metadata(&raw_path).and_then(|m| m.modified()) {
                        Ok(modified) => is_file_stale(modified, now, REFRESH_INTERVAL),
                        Err(_) => true,
                    };
                needs_download.then(|| (id.to_string(), url.to_string(), raw_path))
            })
            .collect();

        if to_fetch.is_empty() {
            // Raw files are fresh, but ensure compiled filters exist if none were loaded.
            if self.inner.compiled_filters.borrow().is_empty() {
                let existing_raw: Vec<(String, PathBuf)> = FILTER_LISTS
                    .iter()
                    .filter_map(|&(id, _)| {
                        let p = self.inner.raw_dir.join(format!("{id}.json"));
                        p.is_file().then(|| (id.to_string(), p))
                    })
                    .collect();
                if !existing_raw.is_empty() {
                    self.compile_raw_files(existing_raw);
                    return;
                }
            }
            if self.inner.enabled.get() {
                let count = self.inner.compiled_filters.borrow().len();
                self.set_status(AdblockStatus::Idle {
                    loaded_count: count,
                });
            }
            return;
        }

        self.inner.updating.set(true);
        let total = to_fetch.len();
        self.set_status(AdblockStatus::Updating(format!(
            "Downloading filter list 1/{total}..."
        )));

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut downloaded: Vec<(String, PathBuf)> = Vec::new();
            let mut first_error: Option<String> = None;

            for (idx, (id, url, dest_path)) in to_fetch.into_iter().enumerate() {
                let _ = tx.send(UpdateEvent::Progress(format!(
                    "Downloading filter list {}/{total}...",
                    idx + 1
                )));
                match download_and_store_json(&url, &dest_path) {
                    Ok(_rule_count) => {
                        downloaded.push((id, dest_path));
                    }
                    Err(err) => {
                        eprintln!("Adblock download failed for {id} ({url}): {err}");
                        if first_error.is_none() {
                            first_error = Some(err);
                        }
                    }
                }
            }
            let _ = tx.send(UpdateEvent::Finished {
                downloaded,
                first_error,
            });
        });

        let mgr = self.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || loop {
            match rx.try_recv() {
                Ok(UpdateEvent::Progress(msg)) => {
                    if mgr.inner.enabled.get() && mgr.inner.updating.get() {
                        mgr.set_status(AdblockStatus::Updating(msg));
                    }
                }
                Ok(UpdateEvent::Finished {
                    downloaded,
                    first_error,
                }) => {
                    if downloaded.is_empty() {
                        mgr.inner.updating.set(false);
                        if let Some(err) = first_error {
                            mgr.set_status(AdblockStatus::Error(err));
                        } else {
                            let count = mgr.inner.compiled_filters.borrow().len();
                            mgr.set_status(if mgr.inner.enabled.get() {
                                AdblockStatus::Idle {
                                    loaded_count: count,
                                }
                            } else {
                                AdblockStatus::Disabled
                            });
                        }
                    } else {
                        mgr.compile_raw_files_with_error(downloaded, first_error);
                    }
                    return glib::ControlFlow::Break;
                }
                Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    mgr.inner.updating.set(false);
                    if mgr.inner.enabled.get() {
                        mgr.set_status(AdblockStatus::Error(
                            "Filter update interrupted".to_string(),
                        ));
                    } else {
                        mgr.set_status(AdblockStatus::Disabled);
                    }
                    return glib::ControlFlow::Break;
                }
            }
        });
    }

    fn compile_raw_files(&self, files: Vec<(String, PathBuf)>) {
        self.compile_raw_files_with_error(files, None);
    }

    fn compile_raw_files_with_error(
        &self,
        files: Vec<(String, PathBuf)>,
        prior_error: Option<String>,
    ) {
        self.inner.updating.set(true);
        let total = files.len();
        self.set_status(AdblockStatus::Updating(format!(
            "Compiling filter lists (0/{total})..."
        )));

        let remaining = Rc::new(Cell::new(total));
        let completed = Rc::new(Cell::new(0usize));
        let first_error: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(prior_error));

        for (id, path) in files {
            let gfile = gio::File::for_path(&path);
            let mgr = self.clone();
            let id_owned = id.clone();
            let remaining = remaining.clone();
            let completed = completed.clone();
            let first_error = first_error.clone();

            self.inner
                .store
                .save_from_file(&id, &gfile, gio::Cancellable::NONE, move |res| {
                    match res {
                        Ok(filter) => {
                            mgr.upsert_compiled_filter(id_owned, filter);
                        }
                        Err(err) => {
                            eprintln!("Failed to compile adblock filter {id_owned}: {err}");
                            let mut slot = first_error.borrow_mut();
                            if slot.is_none() {
                                *slot = Some(err.message().to_string());
                            }
                        }
                    }

                    let done = completed.get() + 1;
                    completed.set(done);
                    let left = remaining.get().saturating_sub(1);
                    remaining.set(left);
                    if left > 0 {
                        if mgr.inner.enabled.get() {
                            mgr.set_status(AdblockStatus::Updating(format!(
                                "Compiling filter lists ({done}/{total})..."
                            )));
                        }
                        return;
                    }

                    mgr.inner.updating.set(false);
                    let count = mgr.inner.compiled_filters.borrow().len();
                    if mgr.inner.enabled.get() {
                        mgr.notify_filters_changed();
                        if let Some(err) = first_error.borrow().clone() {
                            let msg = if count > 0 {
                                format!("{err} ({count} active)")
                            } else {
                                err
                            };
                            mgr.set_status(AdblockStatus::Error(msg));
                        } else {
                            mgr.set_status(AdblockStatus::Idle {
                                loaded_count: count,
                            });
                        }
                    } else {
                        mgr.set_status(AdblockStatus::Disabled);
                    }
                });
        }
    }
}

/// Normalizes an `http`/`https` URL into a lowercase host with any leading `www.` stripped.
/// Returns `None` for non-HTTP(S) schemes (`broski://`, `about:`, `file://`, etc.).
pub fn normalize_site_host(uri: Option<&str>) -> Option<String> {
    let raw = uri?.trim();
    if raw.is_empty() {
        return None;
    }
    let scheme_end = raw.find("://")?;
    let scheme = &raw[..scheme_end];
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let rest = &raw[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return None;
    }
    // Strip optional userinfo (`user:pass@host`)
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        // IPv6 literal like `[::1]:8080`
        let end = host_port.find(']')?;
        &host_port[..=end]
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    let lower = host.to_ascii_lowercase();
    let stripped = lower.strip_prefix("www.").unwrap_or(&lower);
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

/// Returns `true` if a cached filter file is older than `max_age`.
pub fn is_file_stale(modified: SystemTime, now: SystemTime, max_age: Duration) -> bool {
    match now.duration_since(modified) {
        Ok(age) => age >= max_age,
        Err(_) => false,
    }
}

/// Validates that `bytes` is a non-empty JSON array of rule objects and returns the rule count.
pub fn validate_filter_json(bytes: &[u8]) -> Result<usize, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|err| format!("Invalid JSON: {err}"))?;
    let arr = value
        .as_array()
        .ok_or_else(|| "Filter list is not a JSON array".to_string())?;
    if arr.is_empty() {
        return Err("Filter list is empty".to_string());
    }
    if !arr[0].is_object() {
        return Err("Filter list entries are not JSON objects".to_string());
    }
    Ok(arr.len())
}

fn download_and_store_json(url: &str, dest_path: &Path) -> Result<usize, String> {
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RECV_RESPONSE_TIMEOUT))
        .timeout_recv_body(Some(RECV_BODY_TIMEOUT))
        .build();
    let agent = config.new_agent();

    let mut response = agent
        .get(url)
        .header("User-Agent", "Broski/0.1 (WebKitGTK Adblock)")
        .call()
        .map_err(|err| err.to_string())?;

    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_FILTER_BYTES as u64)
        .read_to_vec()
        .map_err(|err| err.to_string())?;

    let rule_count = validate_filter_json(&bytes)?;

    let tmp_path = dest_path.with_extension("json.tmp");
    fs::write(&tmp_path, &bytes).map_err(|err| err.to_string())?;
    fs::rename(&tmp_path, dest_path).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        err.to_string()
    })?;

    Ok(rule_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_http_and_https_hosts() {
        assert_eq!(
            normalize_site_host(Some("https://www.Example.COM:8443/path?a=1")),
            Some("example.com".to_string())
        );
        assert_eq!(
            normalize_site_host(Some("http://sub.domain.org/foo")),
            Some("sub.domain.org".to_string())
        );
        assert_eq!(normalize_site_host(Some("broski://downloads")), None);
        assert_eq!(normalize_site_host(Some("about:blank")), None);
        assert_eq!(normalize_site_host(Some("file:///tmp/test.html")), None);
        assert_eq!(normalize_site_host(None), None);
    }

    #[test]
    fn detects_stale_files() {
        let now = SystemTime::now();
        let max_age = Duration::from_secs(3600);
        assert!(is_file_stale(now - Duration::from_secs(3600), now, max_age));
        assert!(is_file_stale(now - Duration::from_secs(7200), now, max_age));
        assert!(!is_file_stale(now - Duration::from_secs(60), now, max_age));
        assert!(!is_file_stale(now + Duration::from_secs(60), now, max_age));
    }

    #[test]
    fn validates_filter_json_payloads() {
        let ok = br#"[{"trigger":{"url-filter":".*"},"action":{"type":"block"}}]"#;
        assert_eq!(validate_filter_json(ok), Ok(1));

        assert!(validate_filter_json(b"not json").is_err());
        assert!(validate_filter_json(b"{}").is_err());
        assert!(validate_filter_json(b"[]").is_err());
        assert!(validate_filter_json(b"[1, 2, 3]").is_err());
    }
}
