use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use gtk4::{gio, glib};
use webkit6::prelude::*;
use webkit6::{Download, NetworkSession};

use crate::db::Database;
use crate::db::models::{DownloadEntry, DownloadStatus};

pub const DOWNLOADS_PAGE_URL: &str = "broski://downloads";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFileOutcome {
    Opened,
    QueuedUntilFinished,
    NotOpenable,
}

struct SpeedTracker {
    last_time: Instant,
    last_bytes: i64,
    bps: f64,
}

struct DownloadManagerInner {
    db: Database,
    active_webkit: HashMap<i64, Download>,
    cancelled_ids: HashSet<i64>,
    failed_or_stopped: HashSet<i64>,
    open_when_done: HashSet<i64>,
    save_as_destinations: HashMap<String, PathBuf>,
    speed_trackers: HashMap<i64, SpeedTracker>,
    listeners: Vec<Rc<dyn Fn()>>,
    started_listeners: Vec<Rc<dyn Fn()>>,
}

#[derive(Clone)]
pub struct DownloadManager {
    inner: Rc<RefCell<DownloadManagerInner>>,
}

impl DownloadManager {
    pub fn new(db: Database) -> Self {
        let _ = db.mark_interrupted_downloads_failed();
        let manager = Self {
            inner: Rc::new(RefCell::new(DownloadManagerInner {
                db,
                active_webkit: HashMap::new(),
                cancelled_ids: HashSet::new(),
                failed_or_stopped: HashSet::new(),
                open_when_done: HashSet::new(),
                save_as_destinations: HashMap::new(),
                speed_trackers: HashMap::new(),
                listeners: Vec::new(),
                started_listeners: Vec::new(),
            })),
        };
        if let Some(session) = NetworkSession::default() {
            manager.attach_to_session(&session);
        }
        manager
    }

    pub fn new_for_session(db: Database, session: &NetworkSession) -> Self {
        let manager = Self {
            inner: Rc::new(RefCell::new(DownloadManagerInner {
                db,
                active_webkit: HashMap::new(),
                cancelled_ids: HashSet::new(),
                failed_or_stopped: HashSet::new(),
                open_when_done: HashSet::new(),
                save_as_destinations: HashMap::new(),
                speed_trackers: HashMap::new(),
                listeners: Vec::new(),
                started_listeners: Vec::new(),
            })),
        };
        manager.attach_to_session(session);
        manager
    }

    pub fn subscribe(&self, listener: Rc<dyn Fn()>) {
        self.inner.borrow_mut().listeners.push(listener);
    }

    pub fn subscribe_started(&self, listener: Rc<dyn Fn()>) {
        self.inner.borrow_mut().started_listeners.push(listener);
    }

    fn notify(&self) {
        let listeners = self.inner.borrow().listeners.clone();
        for cb in listeners {
            cb();
        }
    }

    fn notify_started(&self) {
        let listeners = self.inner.borrow().started_listeners.clone();
        for cb in listeners {
            cb();
        }
    }

    pub fn has_downloads(&self) -> bool {
        self.inner.borrow().db.has_downloads().unwrap_or(false)
    }

    pub fn list_downloads(&self, query: &str, limit: usize) -> Vec<DownloadEntry> {
        self.inner
            .borrow()
            .db
            .list_downloads(query, limit)
            .unwrap_or_default()
    }

    pub fn is_open_when_done(&self, id: i64) -> bool {
        self.inner.borrow().open_when_done.contains(&id)
    }

    pub fn download_speed_bps(&self, id: i64) -> Option<f64> {
        self.inner
            .borrow()
            .speed_trackers
            .get(&id)
            .map(|t| t.bps)
            .filter(|&bps| bps > 0.0)
    }

    fn record_speed(&self, id: i64, received: i64, now: Instant) {
        let mut inner = self.inner.borrow_mut();
        let tracker = inner.speed_trackers.entry(id).or_insert(SpeedTracker {
            last_time: now,
            last_bytes: received,
            bps: 0.0,
        });
        let dt = now.duration_since(tracker.last_time).as_secs_f64();
        if dt >= 0.25 {
            let delta_bytes = (received - tracker.last_bytes).max(0) as f64;
            let instant_bps = delta_bytes / dt;
            tracker.bps = if tracker.bps <= 0.0 {
                instant_bps
            } else {
                tracker.bps * 0.7 + instant_bps * 0.3
            };
            tracker.last_time = now;
            tracker.last_bytes = received;
        }
    }

    pub fn queue_save_as_destination(&self, url: &str, path: PathBuf) {
        self.inner
            .borrow_mut()
            .save_as_destinations
            .insert(url.to_string(), path);
    }

    fn attach_to_session(&self, session: &NetworkSession) {
        let dm = self.clone();
        session.connect_download_started(move |_, download| {
            dm.handle_webkit_download(download);
        });
    }

    fn handle_webkit_download(&self, download: &Download) {
        let url = download
            .request()
            .and_then(|r| r.uri())
            .map(|u| u.to_string())
            .unwrap_or_default();

        let id_cell: Rc<RefCell<Option<i64>>> = Rc::new(RefCell::new(None));

        // Decide destination -> <downloads_dir>/<unique_name>.part
        {
            let dm = self.clone();
            let id_cell = id_cell.clone();
            let url_clone = url.clone();
            download.connect_decide_destination(move |dl, suggested_filename| {
                let queued_path = dm
                    .inner
                    .borrow_mut()
                    .save_as_destinations
                    .remove(&url_clone);

                let final_path = if let Some(chosen_path) = queued_path {
                    if let Some(parent) = chosen_path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    chosen_path
                } else {
                    let downloads_dir = default_downloads_dir();
                    let _ = fs::create_dir_all(&downloads_dir);
                    unique_destination_path(&downloads_dir, suggested_filename)
                };

                let filename = final_path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| suggested_filename.to_string());

                let part_path = part_path_for(&final_path);
                dl.set_allow_overwrite(true);
                dl.set_destination(&part_path.to_string_lossy());

                let total_bytes = dl
                    .response()
                    .map(|r| r.content_length() as i64)
                    .unwrap_or(0);

                let inserted = dm.inner.borrow().db.insert_download(
                    &url_clone,
                    &filename,
                    &final_path.to_string_lossy(),
                    total_bytes,
                );
                if let Ok(new_id) = inserted {
                    *id_cell.borrow_mut() = Some(new_id);
                    let mut inner = dm.inner.borrow_mut();
                    inner.active_webkit.insert(new_id, dl.clone());
                    inner.speed_trackers.insert(
                        new_id,
                        SpeedTracker {
                            last_time: Instant::now(),
                            last_bytes: 0,
                            bps: 0.0,
                        },
                    );
                }
                dm.notify();
                dm.notify_started();
                true
            });
        }

        // Response metadata (total size)
        {
            let dm = self.clone();
            let id_cell = id_cell.clone();
            download.connect_response_notify(move |dl| {
                let Some(id) = *id_cell.borrow() else {
                    return;
                };
                let total = dl
                    .response()
                    .map(|r| r.content_length() as i64)
                    .unwrap_or(0);
                let received = dl.received_data_length() as i64;
                let _ = dm
                    .inner
                    .borrow()
                    .db
                    .update_download_progress(id, received, total);
                dm.notify();
            });
        }

        // Received bytes
        {
            let dm = self.clone();
            let id_cell = id_cell.clone();
            let last_notify = Rc::new(RefCell::new(Instant::now()));
            download.connect_received_data(move |dl, _| {
                let Some(id) = *id_cell.borrow() else {
                    return;
                };
                let now = Instant::now();
                if now.duration_since(*last_notify.borrow()).as_millis() < 80 {
                    return;
                }
                *last_notify.borrow_mut() = now;

                let total = dl
                    .response()
                    .map(|r| r.content_length() as i64)
                    .unwrap_or(0);
                let received = dl.received_data_length() as i64;
                dm.record_speed(id, received, now);
                let _ = dm
                    .inner
                    .borrow()
                    .db
                    .update_download_progress(id, received, total);
                dm.notify();
            });
        }

        // Finished
        {
            let dm = self.clone();
            let id_cell = id_cell.clone();
            download.connect_finished(move |dl| {
                let Some(id) = *id_cell.borrow() else {
                    return;
                };
                let was_stopped_or_failed = {
                    let mut inner = dm.inner.borrow_mut();
                    inner.failed_or_stopped.remove(&id) || inner.cancelled_ids.contains(&id)
                };
                if was_stopped_or_failed {
                    return;
                }

                let final_path = dm
                    .inner
                    .borrow()
                    .db
                    .get_download(id)
                    .ok()
                    .flatten()
                    .map(|e| PathBuf::from(e.destination_path));

                if let Some(final_path) = final_path {
                    let part_path = part_path_for(&final_path);
                    if part_path.exists() {
                        let _ = fs::rename(&part_path, &final_path);
                    }
                    let final_size = fs::metadata(&final_path)
                        .map(|m| m.len() as i64)
                        .unwrap_or_else(|_| dl.received_data_length() as i64);
                    let _ = dm
                        .inner
                        .borrow()
                        .db
                        .update_download_progress(id, final_size, final_size);
                }

                let should_open = {
                    let mut inner = dm.inner.borrow_mut();
                    inner.active_webkit.remove(&id);
                    inner.speed_trackers.remove(&id);
                    let _ = inner
                        .db
                        .update_download_status(id, DownloadStatus::Completed, None);
                    inner.open_when_done.remove(&id)
                };
                dm.notify();

                if should_open {
                    let _ = dm.open_file(id);
                }
            });
        }

        // Failed / Cancelled
        {
            let dm = self.clone();
            let id_cell = id_cell.clone();
            download.connect_failed(move |_, err| {
                let Some(id) = *id_cell.borrow() else {
                    return;
                };

                let was_cancelled = {
                    let mut inner = dm.inner.borrow_mut();
                    inner.active_webkit.remove(&id);
                    inner.speed_trackers.remove(&id);
                    inner.failed_or_stopped.insert(id);
                    inner.open_when_done.remove(&id);
                    inner.cancelled_ids.remove(&id)
                };

                if let Ok(Some(entry)) = dm.inner.borrow().db.get_download(id) {
                    let _ = fs::remove_file(part_path_for(Path::new(&entry.destination_path)));
                }

                if was_cancelled {
                    let _ = dm.inner.borrow().db.update_download_status(
                        id,
                        DownloadStatus::Cancelled,
                        None,
                    );
                } else {
                    let msg = err.message().to_string();
                    let _ = dm.inner.borrow().db.update_download_status(
                        id,
                        DownloadStatus::Failed,
                        Some(&msg),
                    );
                }
                dm.notify();
            });
        }
    }

    pub fn cancel_download(&self, id: i64) {
        let webkit_dl = {
            let mut inner = self.inner.borrow_mut();
            inner.cancelled_ids.insert(id);
            inner.open_when_done.remove(&id);
            inner.speed_trackers.remove(&id);
            inner.active_webkit.get(&id).cloned()
        };

        if let Some(dl) = webkit_dl {
            dl.cancel();
        }
    }

    pub fn open_file(&self, id: i64) -> OpenFileOutcome {
        let entry = self.inner.borrow().db.get_download(id).ok().flatten();
        let Some(entry) = entry else {
            return OpenFileOutcome::NotOpenable;
        };

        match entry.status {
            DownloadStatus::Completed => {
                let path = Path::new(&entry.destination_path);
                if path.exists() {
                    launch_path(path);
                    OpenFileOutcome::Opened
                } else {
                    OpenFileOutcome::NotOpenable
                }
            }
            DownloadStatus::InProgress => {
                self.inner.borrow_mut().open_when_done.insert(id);
                self.notify();
                OpenFileOutcome::QueuedUntilFinished
            }
            _ => OpenFileOutcome::NotOpenable,
        }
    }

    pub fn open_folder(&self, id: i64) {
        let entry = self.inner.borrow().db.get_download(id).ok().flatten();
        let Some(entry) = entry else {
            return;
        };
        let path = Path::new(&entry.destination_path);
        if let Some(parent) = path.parent()
            && parent.exists()
        {
            launch_path(parent);
        }
    }

    pub fn clear_downloads(&self) {
        let _ = self.inner.borrow().db.clear_inactive_downloads();
        self.notify();
    }
}

fn launch_path(path: &Path) {
    let file = gio::File::for_path(path);
    let uri = file.uri();
    if gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>).is_err() {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

/// Extracts a reasonable default filename from a URL for "Save As" dialogs.
pub fn suggested_filename_from_url(url: &str) -> String {
    let without_frag = url.split('#').next().unwrap_or(url);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    let segment = without_query.rsplit('/').next().unwrap_or("").trim();
    if segment.is_empty() || segment.starts_with("data:") {
        "image".to_string()
    } else {
        segment.replace("%20", " ")
    }
}

pub fn default_downloads_dir() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| {
        let mut home = glib::home_dir();
        home.push("Downloads");
        home
    })
}

pub fn part_path_for(final_path: &Path) -> PathBuf {
    let mut os = final_path.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

pub fn unique_destination_path(dir: &Path, suggested_filename: &str) -> PathBuf {
    let sanitized = Path::new(suggested_filename)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "download".to_string());

    let candidate = dir.join(&sanitized);
    if !candidate.exists() && !part_path_for(&candidate).exists() {
        return candidate;
    }

    let path = Path::new(&sanitized);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| sanitized.clone());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();

    for idx in 1..10_000 {
        let next = dir.join(format!("{stem} ({idx}){ext}"));
        if !next.exists() && !part_path_for(&next).exists() {
            return next;
        }
    }
    dir.join(format!("{stem}_{}{ext}", glib::uuid_string_random()))
}

pub fn format_bytes(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_speed(bps: f64) -> String {
    format!("{}/s", format_bytes(bps.max(0.0).round() as i64))
}

pub fn format_progress_subtitle(received: i64, total: i64, speed_bps: Option<f64>) -> String {
    let base = if total > 0 {
        format!("{} / {}", format_bytes(received), format_bytes(total))
    } else {
        format!("Downloading ({})", format_bytes(received))
    };
    match speed_bps.filter(|&bps| bps > 0.0) {
        Some(bps) => format!("{base} · {}", format_speed(bps)),
        None => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_filenames_and_formats_sizes() {
        let temp_dir =
            std::env::temp_dir().join(format!("broski_dl_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let p1 = unique_destination_path(&temp_dir, "report.pdf");
        assert_eq!(p1.file_name().unwrap().to_string_lossy(), "report.pdf");
        fs::write(&p1, b"hello").unwrap();

        let p2 = unique_destination_path(&temp_dir, "report.pdf");
        assert_eq!(p2.file_name().unwrap().to_string_lossy(), "report (1).pdf");

        let _ = fs::remove_dir_all(&temp_dir);

        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_speed(2.5 * 1024.0 * 1024.0), "2.5 MB/s");
        assert_eq!(
            format_progress_subtitle(2048, 4096, Some(1024.0)),
            "2 KB / 4 KB · 1 KB/s"
        );
        assert_eq!(
            format_progress_subtitle(2048, 0, Some(512.0)),
            "Downloading (2 KB) · 512 B/s"
        );
        assert_eq!(format_progress_subtitle(2048, 4096, None), "2 KB / 4 KB");
    }
}
