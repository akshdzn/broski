use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    NoReleases,
    UpdateAvailable(ReleaseInfo),
    Error(String),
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

    pub fn open_release_page(&self, url: &str) {
        if let Err(err) = gio::AppInfo::launch_default_for_uri(url, None::<&gio::AppLaunchContext>) {
            eprintln!("Failed to open release page: {err}");
        }
    }
}

pub fn send_update_notification(app: &Application, version: &str) {
    let has_desktop_entry = std::env::var_os("FLATPAK_ID").is_some()
        || gio::AppInfo::all()
            .into_iter()
            .any(|info| info.id().is_some_and(|id| id == format!("{APP_ID}.desktop")));

    let body = format!("Version {version} is available on GitHub.");

    if has_desktop_entry {
        let notification = gio::Notification::new("Broski Update Available");
        notification.set_body(Some(&body));
        notification.set_icon(&gio::ThemedIcon::new(APP_ID));
        app.send_notification(Some("broski-update"), &notification);
        return;
    }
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

    match parse_release_json(&json, current_version) {
        Ok(Some(info)) => CheckOutcome::UpdateAvailable(info),
        Ok(None) => CheckOutcome::UpToDate,
        Err(err) => CheckOutcome::Error(err),
    }
}

fn parse_release_json(
    json: &serde_json::Value,
    current_version: &str,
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

    Ok(Some(ReleaseInfo {
        version: remote_ver.display_core(),
        tag_name: tag_name.to_string(),
        html_url,
    }))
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
    fn parses_release_info() {
        let json: serde_json::Value = serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/akshdzn/broski/releases/tag/v0.2.0"
        });

        let info = parse_release_json(&json, "0.1.0").unwrap().unwrap();
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.tag_name, "v0.2.0");
        assert_eq!(
            info.html_url,
            "https://github.com/akshdzn/broski/releases/tag/v0.2.0"
        );
    }

    #[test]
    fn skips_older_or_equal_releases() {
        let json: serde_json::Value = serde_json::json!({
            "tag_name": "v0.1.0",
            "html_url": "https://github.com/akshdzn/broski/releases/tag/v0.1.0"
        });
        assert_eq!(parse_release_json(&json, "0.1.0").unwrap(), None);
        assert_eq!(parse_release_json(&json, "0.2.0").unwrap(), None);
    }
}
