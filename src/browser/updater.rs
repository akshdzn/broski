use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{Application, gio, glib};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_API_URL: &str = "https://api.github.com/repos/akshdzn/broski/releases/latest";
const APP_ID: &str = "io.github.akshdzn.broski";
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_BUNDLE_BYTES: u64 = 256 * 1024 * 1024;
const DOWNLOAD_CHUNK_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub asset_size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    NoReleases,
    UpdateAvailable(ReleaseInfo),
    Downloading {
        version: String,
        received: u64,
        total: u64,
    },
    Installing {
        version: String,
    },
    Installed {
        version: String,
        bundle_path: PathBuf,
    },
    Error(String),
}

impl UpdateStatus {
    pub fn label(&self) -> Option<String> {
        match self {
            Self::Idle => None,
            Self::Checking => Some("Checking for updates...".to_string()),
            Self::UpToDate => Some("You're up to date".to_string()),
            Self::NoReleases => Some("No releases published yet".to_string()),
            Self::UpdateAvailable(info) => Some(format!("Version {} is available", info.version)),
            Self::Downloading {
                received, total, ..
            } => {
                if *total > 0 {
                    let pct = ((*received as f64 / *total as f64) * 100.0).clamp(0.0, 100.0);
                    Some(format!("Downloading... {pct:.0}%"))
                } else {
                    let mb = *received as f64 / (1024.0 * 1024.0);
                    Some(format!("Downloading... {mb:.1} MB"))
                }
            }
            Self::Installing { version } => Some(format!("Installing v {version}...")),
            Self::Installed { version, .. } => {
                Some(format!("Installed v {version} — restart to apply"))
            }
            Self::Error(msg) => Some(msg.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        // Strip build metadata (+...)
        let without_build = without_v.split('+').next().unwrap_or(without_v);
        let (core, prerelease) = match without_build.split_once('-') {
            Some((c, pre)) if !pre.is_empty() => (c, Some(pre.to_string())),
            _ => (without_build, None),
        };

        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = match parts.next() {
            Some(s) => s.parse::<u64>().ok()?,
            None => 0,
        };
        let patch = match parts.next() {
            Some(s) => s.parse::<u64>().ok()?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }

        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }

    pub fn display_core(&self) -> String {
        match &self.prerelease {
            Some(pre) => format!("{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => format!("{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(pa), Some(pb)) => {
                let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => pa.cmp(pb),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

enum WorkerEvent {
    Progress { received: u64, total: u64 },
    Installing,
    Installed(PathBuf),
    Failed(String),
}

type StatusChangedCallback = Rc<dyn Fn(&UpdateStatus)>;

struct Inner {
    status: RefCell<UpdateStatus>,
    busy: Cell<bool>,
    notified_tag: RefCell<Option<String>>,
    listeners: RefCell<Vec<StatusChangedCallback>>,
}

#[derive(Clone)]
pub struct UpdateManager {
    inner: Rc<Inner>,
}

impl Default for UpdateManager {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateManager {
    pub fn new() -> Self {
        Self {
            inner: Rc::new(Inner {
                status: RefCell::new(UpdateStatus::Idle),
                busy: Cell::new(false),
                notified_tag: RefCell::new(None),
                listeners: RefCell::new(Vec::new()),
            }),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        self.inner.status.borrow().clone()
    }

    pub fn connect_status_changed<F: Fn(&UpdateStatus) + 'static>(&self, cb: F) {
        self.inner.listeners.borrow_mut().push(Rc::new(cb));
    }

    fn set_status(&self, status: UpdateStatus) {
        *self.inner.status.borrow_mut() = status.clone();
        let listeners = self.inner.listeners.borrow().clone();
        for cb in listeners {
            cb(&status);
        }
    }

    pub fn check_for_updates(&self, app: Option<Application>) {
        if self.inner.busy.get() {
            return;
        }
        self.inner.busy.set(true);
        self.set_status(UpdateStatus::Checking);

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = fetch_latest_release_sync(RELEASES_API_URL, CURRENT_VERSION);
            let _ = tx.send(result);
        });

        let mgr = self.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || match rx.try_recv() {
            Ok(result) => {
                mgr.inner.busy.set(false);
                match result {
                    CheckOutcome::UpToDate => mgr.set_status(UpdateStatus::UpToDate),
                    CheckOutcome::NoReleases => mgr.set_status(UpdateStatus::NoReleases),
                    CheckOutcome::UpdateAvailable(info) => {
                        let should_notify =
                            mgr.inner.notified_tag.borrow().as_deref() != Some(&info.tag_name);
                        if should_notify {
                            *mgr.inner.notified_tag.borrow_mut() = Some(info.tag_name.clone());
                            if let Some(app_ref) = app.as_ref() {
                                send_update_notification(app_ref, &info.version);
                            }
                        }
                        mgr.set_status(UpdateStatus::UpdateAvailable(info));
                    }
                    CheckOutcome::Error(err) => mgr.set_status(UpdateStatus::Error(err)),
                }
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => {
                mgr.inner.busy.set(false);
                mgr.set_status(UpdateStatus::Error("Update check interrupted".to_string()));
                glib::ControlFlow::Break
            }
        });
    }

    pub fn download_and_install(&self, info: ReleaseInfo) {
        if self.inner.busy.get() {
            return;
        }

        let (Some(asset_name), Some(asset_url)) = (info.asset_name.clone(), info.asset_url.clone())
        else {
            if let Err(err) = gio::AppInfo::launch_default_for_uri(&info.html_url, None::<&gio::AppLaunchContext>) {
                self.set_status(UpdateStatus::Error(format!(
                    "No installable package found ({err})"
                )));
            }
            return;
        };

        self.inner.busy.set(true);
        let version = info.version.clone();
        let expected_size = info.asset_size.unwrap_or(0);
        self.set_status(UpdateStatus::Downloading {
            version: version.clone(),
            received: 0,
            total: expected_size,
        });

        let cache_dir = glib::user_cache_dir().join("broski").join("updates");
        let dest_path = cache_dir.join(&asset_name);
        let (tx, rx) = mpsc::channel();

        std::thread::spawn(move || {
            if let Err(err) = fs::create_dir_all(&cache_dir) {
                let _ = tx.send(WorkerEvent::Failed(format!(
                    "Failed to create update directory: {err}"
                )));
                return;
            }

            if let Err(err) = download_bundle_sync(&asset_url, &dest_path, expected_size, &tx) {
                let _ = tx.send(WorkerEvent::Failed(err));
                return;
            }

            let _ = tx.send(WorkerEvent::Installing);
            match install_flatpak_bundle(&dest_path) {
                Ok(()) => {
                    let _ = tx.send(WorkerEvent::Installed(dest_path));
                }
                Err(err) => {
                    let _ = tx.send(WorkerEvent::Failed(err));
                }
            }
        });

        let mgr = self.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || {
            let mut finished = false;
            while let Ok(event) = rx.try_recv() {
                match event {
                    WorkerEvent::Progress { received, total } => {
                        mgr.set_status(UpdateStatus::Downloading {
                            version: version.clone(),
                            received,
                            total,
                        });
                    }
                    WorkerEvent::Installing => {
                        mgr.set_status(UpdateStatus::Installing {
                            version: version.clone(),
                        });
                    }
                    WorkerEvent::Installed(bundle_path) => {
                        mgr.inner.busy.set(false);
                        mgr.set_status(UpdateStatus::Installed {
                            version: version.clone(),
                            bundle_path,
                        });
                        finished = true;
                        break;
                    }
                    WorkerEvent::Failed(err) => {
                        mgr.inner.busy.set(false);
                        mgr.set_status(UpdateStatus::Error(err));
                        finished = true;
                        break;
                    }
                }
            }
            if finished {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
}

pub fn send_update_notification(app: &Application, version: &str) {
    let has_desktop_entry = std::env::var_os("FLATPAK_ID").is_some()
        || gio::AppInfo::all()
            .into_iter()
            .any(|info| info.id().is_some_and(|id| id == format!("{APP_ID}.desktop")));

    if has_desktop_entry {
        let notification = gio::Notification::new("Broski Update Available");
        notification.set_body(Some(&format!(
            "Version {version} is available to download and install."
        )));
        notification.set_icon(&gio::ThemedIcon::new(APP_ID));
        app.send_notification(Some("broski-update"), &notification);
        return;
    }

    let body = format!("Version {version} is available to download and install.");
    let icon_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/icons/hicolor/256x256/apps/io.github.akshdzn.broski.png");
    let icon_arg = if icon_path.exists() {
        icon_path.to_string_lossy().to_string()
    } else {
        "web-browser-symbolic".to_string()
    };

    std::thread::spawn(move || {
        let _ = Command::new("notify-send")
            .args([
                "--app-name=Broski",
                &format!("--icon={icon_arg}"),
                "Broski Update Available",
                &body,
            ])
            .status();
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CheckOutcome {
    UpToDate,
    NoReleases,
    UpdateAvailable(ReleaseInfo),
    Error(String),
}

fn fetch_latest_release_sync(api_url: &str, current_version: &str) -> CheckOutcome {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(CHECK_TIMEOUT))
        .http_status_as_error(false)
        .build();
    let agent = config.new_agent();

    let mut response = match agent
        .get(api_url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", &format!("Broski/{current_version}"))
        .call()
    {
        Ok(resp) => resp,
        Err(err) => return CheckOutcome::Error(format!("Check failed: {err}")),
    };

    let status = response.status().as_u16();
    if status == 404 {
        return CheckOutcome::NoReleases;
    }
    if status == 403 {
        return CheckOutcome::Error("GitHub rate limit reached. Try again later.".to_string());
    }
    if !(200..300).contains(&status) {
        return CheckOutcome::Error(format!("GitHub API returned HTTP {status}"));
    }

    let bytes = match response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_vec()
    {
        Ok(b) => b,
        Err(err) => return CheckOutcome::Error(format!("Failed to read response: {err}")),
    };

    let json: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(err) => return CheckOutcome::Error(format!("Invalid release data: {err}")),
    };

    match parse_release_json(&json, current_version, std::env::consts::ARCH) {
        Ok(Some(info)) => CheckOutcome::UpdateAvailable(info),
        Ok(None) => CheckOutcome::UpToDate,
        Err(err) => CheckOutcome::Error(err),
    }
}

fn parse_release_json(
    json: &serde_json::Value,
    current_version: &str,
    arch: &str,
) -> Result<Option<ReleaseInfo>, String> {
    let tag_name = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Release is missing tag_name".to_string())?;
    let html_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/akshdzn/broski/releases")
        .to_string();

    let remote_ver =
        SemVer::parse(tag_name).ok_or_else(|| format!("Invalid version tag: {tag_name}"))?;
    let local_ver = SemVer::parse(current_version)
        .ok_or_else(|| format!("Invalid local version: {current_version}"))?;

    if remote_ver <= local_ver {
        return Ok(None);
    }

    let (asset_name, asset_url, asset_size) = json
        .get("assets")
        .and_then(|v| v.as_array())
        .map(|assets| select_flatpak_asset(assets, arch))
        .unwrap_or((None, None, None));

    Ok(Some(ReleaseInfo {
        version: remote_ver.display_core(),
        tag_name: tag_name.to_string(),
        html_url,
        asset_name,
        asset_url,
        asset_size,
    }))
}

fn select_flatpak_asset(
    assets: &[serde_json::Value],
    arch: &str,
) -> (Option<String>, Option<String>, Option<u64>) {
    let mut fallback: Option<(String, String, Option<u64>)> = None;

    for asset in assets {
        let Some(name) = asset.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(url) = asset
            .get("browser_download_url")
            .and_then(|v| v.as_str())
        else {
            continue;
        };
        if !name.ends_with(".flatpak") {
            continue;
        }
        let size = asset.get("size").and_then(|v| v.as_u64());
        if name.contains(arch) {
            return (Some(name.to_string()), Some(url.to_string()), size);
        }
        if fallback.is_none() {
            fallback = Some((name.to_string(), url.to_string(), size));
        }
    }

    match fallback {
        Some((name, url, size)) => (Some(name), Some(url), size),
        None => (None, None, None),
    }
}

fn download_bundle_sync(
    url: &str,
    dest_path: &Path,
    expected_size: u64,
    tx: &mpsc::Sender<WorkerEvent>,
) -> Result<(), String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(DOWNLOAD_TIMEOUT))
        .build();
    let agent = config.new_agent();

    let mut response = agent
        .get(url)
        .header("User-Agent", &format!("Broski/{CURRENT_VERSION}"))
        .call()
        .map_err(|err| format!("Download failed: {err}"))?;

    let content_len = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(expected_size);

    if content_len > MAX_BUNDLE_BYTES {
        return Err("Update package exceeds maximum allowed size".to_string());
    }

    let tmp_path = dest_path.with_extension("flatpak.tmp");
    let mut file =
        fs::File::create(&tmp_path).map_err(|err| format!("Failed to create file: {err}"))?;

    let mut reader = response.body_mut().as_reader();
    let mut buf = [0u8; DOWNLOAD_CHUNK_SIZE];
    let mut received: u64 = 0;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|err| format!("Download interrupted: {err}"))?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > MAX_BUNDLE_BYTES {
            let _ = fs::remove_file(&tmp_path);
            return Err("Update package exceeds maximum allowed size".to_string());
        }
        file.write_all(&buf[..n])
            .map_err(|err| format!("Failed to write update file: {err}"))?;
        let _ = tx.send(WorkerEvent::Progress {
            received,
            total: content_len,
        });
    }

    file.flush()
        .map_err(|err| format!("Failed to flush update file: {err}"))?;
    drop(file);

    fs::rename(&tmp_path, dest_path).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        format!("Failed to finalize update file: {err}")
    })?;

    Ok(())
}

fn install_flatpak_bundle(bundle_path: &Path) -> Result<(), String> {
    let path_str = bundle_path
        .to_str()
        .ok_or_else(|| "Invalid update file path".to_string())?;

    let in_flatpak = std::env::var_os("FLATPAK_ID").is_some();
    let mut cmd = if in_flatpak {
        let mut c = Command::new("flatpak-spawn");
        c.args(["--host", "flatpak"]);
        c
    } else {
        Command::new("flatpak")
    };

    cmd.args(["install", "--user", "--noninteractive", "--reinstall", "-y", path_str]);

    let output = cmd.output().map_err(|err| {
        if in_flatpak {
            format!("Could not invoke host Flatpak installer: {err}")
        } else {
            format!("Flatpak not available to install update: {err}")
        }
    })?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        if detail.is_empty() {
            Err("Flatpak installation failed".to_string())
        } else {
            Err(format!("Install failed: {detail}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_comparison() {
        assert_eq!(
            SemVer::parse("0.1.0"),
            Some(SemVer {
                major: 0,
                minor: 1,
                patch: 0,
                prerelease: None,
            })
        );
        assert_eq!(SemVer::parse("v0.2.0"), SemVer::parse("0.2.0"));
        assert!(SemVer::parse("v0.2.0").unwrap() > SemVer::parse("0.1.9").unwrap());
        assert!(SemVer::parse("1.0.0").unwrap() > SemVer::parse("1.0.0-beta.1").unwrap());
        assert!(SemVer::parse("1.0.0-beta.2").unwrap() > SemVer::parse("1.0.0-beta.1").unwrap());
        assert_eq!(
            SemVer::parse("v1.2.3+build.4").unwrap(),
            SemVer::parse("1.2.3").unwrap()
        );
        assert_eq!(SemVer::parse("not-a-version"), None);
    }

    #[test]
    fn parses_release_with_matching_flatpak_asset() {
        let json: serde_json::Value = serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/akshdzn/broski/releases/tag/v0.2.0",
            "assets": [
                {
                    "name": "broski-linux-aarch64.flatpak",
                    "browser_download_url": "https://example.com/aarch64.flatpak",
                    "size": 1000
                },
                {
                    "name": "broski-linux-x86_64.flatpak",
                    "browser_download_url": "https://example.com/x86_64.flatpak",
                    "size": 2000
                }
            ]
        });

        let info = parse_release_json(&json, "0.1.0", "x86_64")
            .unwrap()
            .unwrap();
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.tag_name, "v0.2.0");
        assert_eq!(info.asset_name.as_deref(), Some("broski-linux-x86_64.flatpak"));
        assert_eq!(info.asset_url.as_deref(), Some("https://example.com/x86_64.flatpak"));
        assert_eq!(info.asset_size, Some(2000));
    }

    #[test]
    fn skips_older_or_equal_releases() {
        let json: serde_json::Value = serde_json::json!({
            "tag_name": "v0.1.0",
            "html_url": "https://github.com/akshdzn/broski/releases/tag/v0.1.0",
            "assets": []
        });
        assert_eq!(parse_release_json(&json, "0.1.0", "x86_64").unwrap(), None);
        assert_eq!(parse_release_json(&json, "0.2.0", "x86_64").unwrap(), None);
    }
}
