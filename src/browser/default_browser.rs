use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gtk4::prelude::*;
use gtk4::{Application, gio};

pub const DESKTOP_ID: &str = "io.github.akshdzn.broski.desktop";
const APP_ID: &str = "io.github.akshdzn.broski";
const NOTIFICATION_ID: &str = "broski-default-browser";
const BROWSER_MIME_TYPES: &[&str] = &[
    "x-scheme-handler/http",
    "x-scheme-handler/https",
    "text/html",
    "application/xhtml+xml",
];

fn in_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some_and(|id| !id.is_empty())
}

fn desktop_id() -> String {
    if let Some(id) = std::env::var_os("FLATPAK_ID") {
        let id = id.to_string_lossy().trim().to_string();
        if !id.is_empty() {
            return format!("{id}.desktop");
        }
    }
    DESKTOP_ID.to_string()
}

fn command_for(program: &str, args: &[&str], use_flatpak_host: bool) -> Command {
    if use_flatpak_host {
        let mut cmd = Command::new("flatpak-spawn");
        cmd.arg("--host").arg(program).args(args);
        cmd
    } else {
        let mut cmd = Command::new(program);
        cmd.args(args);
        cmd
    }
}

fn matches_desktop_id(raw: &str, expected: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    // mimeapps.list allows semicolon-separated lists; the highest-priority entry is first.
    let first = trimmed.split(';').next().unwrap_or(trimmed).trim();
    if first.is_empty() {
        return false;
    }
    first == expected
        || Path::new(first)
            .file_name()
            .is_some_and(|name| name == OsStr::new(expected))
}

fn xdg_desktop_names() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_kde_desktop() -> bool {
    xdg_desktop_names()
        .iter()
        .any(|d| d == "kde" || d.contains("plasma"))
}

fn xdg_config_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".config"))
}

fn xdg_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME")
        && !data_home.is_empty()
    {
        dirs.push(PathBuf::from(data_home));
    } else if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        dirs.push(PathBuf::from(home).join(".local/share"));
    }

    if let Some(raw_dirs) = std::env::var_os("XDG_DATA_DIRS")
        && !raw_dirs.is_empty()
    {
        dirs.extend(std::env::split_paths(&raw_dirs));
    } else {
        dirs.push(PathBuf::from("/usr/local/share"));
        dirs.push(PathBuf::from("/usr/share"));
    }
    dirs
}

fn desktop_entry_exists_on_disk(expected_id: &str) -> bool {
    xdg_data_dirs()
        .into_iter()
        .any(|dir| dir.join("applications").join(expected_id).is_file())
}

fn has_desktop_entry() -> bool {
    if in_flatpak() {
        return true;
    }
    let expected = desktop_id();
    desktop_entry_exists_on_disk(&expected)
        || gio::AppInfo::all()
            .into_iter()
            .any(|info| info.id().is_some_and(|id| id == expected))
}

fn mimeapps_lookup_paths() -> Vec<PathBuf> {
    let Some(config_home) = xdg_config_home() else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for desktop in xdg_desktop_names() {
        paths.push(config_home.join(format!("{desktop}-mimeapps.list")));
    }
    paths.push(config_home.join("mimeapps.list"));
    paths
}

fn parse_mimeapps_defaults(content: &str) -> HashMap<String, String> {
    let mut defaults = HashMap::new();
    let mut in_default_section = false;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_default_section = line == "[Default Applications]";
            continue;
        }
        if in_default_section
            && let Some((key, value)) = line.split_once('=')
        {
            let key = key.trim();
            if !key.is_empty() {
                defaults.insert(key.to_string(), value.trim().to_string());
            }
        }
    }

    defaults
}

fn query_mimeapps_default_for(mime_type: &str) -> Option<String> {
    for path in mimeapps_lookup_paths() {
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        if let Some(val) = parse_mimeapps_defaults(&content).remove(mime_type)
            && !val.trim().is_empty()
        {
            return Some(val);
        }
    }
    None
}

/// Patches the `[Default Applications]` section of a `mimeapps.list` file.
/// If `only_existing_keys` is `true`, only updates keys that already exist in the file
/// (used for desktop-specific `*-mimeapps.list` files to avoid adding unwanted overrides).
fn patch_mimeapps_content<'a>(
    content: &str,
    updates: &[(&'a str, &str)],
    only_existing_keys: bool,
) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_default_section = false;
    let mut saw_default_section = false;
    let mut written_keys: Vec<&'a str> = Vec::new();

    let flush_missing = |out: &mut Vec<String>, written_keys: &mut Vec<&'a str>| {
        if only_existing_keys {
            return;
        }
        let mut insert_at = out.len();
        while insert_at > 0 && out[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        for &(key, value) in updates {
            if !written_keys.contains(&key) {
                out.insert(insert_at, format!("{key}={value}"));
                insert_at += 1;
                written_keys.push(key);
            }
        }
    };

    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_default_section {
                flush_missing(&mut out, &mut written_keys);
            }
            in_default_section = trimmed == "[Default Applications]";
            if in_default_section {
                saw_default_section = true;
            }
            out.push(raw_line.to_string());
            continue;
        }

        if in_default_section
            && !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with(';')
            && let Some((key, _)) = trimmed.split_once('=')
        {
            let key = key.trim();
            if let Some(&(matched_key, new_value)) = updates.iter().find(|&&(k, _)| k == key) {
                if !written_keys.contains(&matched_key) {
                    out.push(format!("{matched_key}={new_value}"));
                    written_keys.push(matched_key);
                }
                // Duplicate occurrence of the same key is dropped.
                continue;
            }
        }

        out.push(raw_line.to_string());
    }

    if in_default_section {
        flush_missing(&mut out, &mut written_keys);
    } else if !saw_default_section && !only_existing_keys {
        if !out.is_empty() && !out.last().is_some_and(|l| l.is_empty()) {
            out.push(String::new());
        }
        out.push("[Default Applications]".to_string());
        for &(key, value) in updates {
            out.push(format!("{key}={value}"));
        }
    }

    let mut result = out.join("\n");
    if !result.is_empty() {
        result.push('\n');
    }
    result
}

fn write_file_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("Failed to create {}: {err}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.broski-{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("mimeapps.list"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, content)
        .map_err(|err| format!("Failed to write {}: {err}", tmp_path.display()))?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to replace {}: {err}", path.display()));
    }
    Ok(())
}

fn update_mimeapps_files(expected_id: &str) -> Result<(), String> {
    let Some(config_home) = xdg_config_home() else {
        return Err("Could not determine XDG_CONFIG_HOME or HOME.".to_string());
    };
    let updates: Vec<(&str, &str)> = BROWSER_MIME_TYPES
        .iter()
        .map(|&mime| (mime, expected_id))
        .collect();

    // Update any existing desktop-specific mimeapps.list entries that would shadow mimeapps.list.
    for desktop in xdg_desktop_names() {
        let desktop_path = config_home.join(format!("{desktop}-mimeapps.list"));
        if !desktop_path.is_file() {
            continue;
        }
        let existing = fs::read_to_string(&desktop_path)
            .map_err(|err| format!("Failed to read {}: {err}", desktop_path.display()))?;
        let patched = patch_mimeapps_content(&existing, &updates, true);
        if patched != existing {
            write_file_atomic(&desktop_path, &patched)?;
        }
    }

    let main_path = config_home.join("mimeapps.list");
    let existing = fs::read_to_string(&main_path).unwrap_or_default();
    let patched = patch_mimeapps_content(&existing, &updates, false);
    write_file_atomic(&main_path, &patched)?;
    Ok(())
}

fn is_gio_default_for(mime_type: &str, expected_id: &str) -> Option<bool> {
    let info = gio::AppInfo::default_for_type(mime_type, false)?;
    let id = info.id()?;
    Some(matches_desktop_id(&id, expected_id))
}

fn query_xdg_mime_default(mime_type: &str, use_flatpak_host: bool) -> Option<String> {
    let output = command_for("xdg-mime", &["query", "default", mime_type], use_flatpak_host)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if val.is_empty() { None } else { Some(val) }
}

fn query_xdg_default_browser(use_flatpak_host: bool) -> Option<String> {
    let output = command_for(
        "xdg-settings",
        &["get", "default-web-browser"],
        use_flatpak_host,
    )
    .output()
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if val.is_empty() { None } else { Some(val) }
}

/// Returns `true` if Broski is registered as the default handler for both HTTP and HTTPS.
pub fn is_default_browser() -> bool {
    let flatpak = in_flatpak();
    let expected = desktop_id();

    if !flatpak {
        if let (Some(http), Some(https)) = (
            is_gio_default_for("x-scheme-handler/http", &expected),
            is_gio_default_for("x-scheme-handler/https", &expected),
        ) {
            return http && https;
        }
    }

    if let (Some(http), Some(https)) = (
        query_xdg_mime_default("x-scheme-handler/http", flatpak),
        query_xdg_mime_default("x-scheme-handler/https", flatpak),
    ) {
        return matches_desktop_id(&http, &expected) && matches_desktop_id(&https, &expected);
    }

    if !flatpak
        && let (Some(http), Some(https)) = (
            query_mimeapps_default_for("x-scheme-handler/http"),
            query_mimeapps_default_for("x-scheme-handler/https"),
        )
    {
        return matches_desktop_id(&http, &expected) && matches_desktop_id(&https, &expected);
    }

    if let Some(browser) = query_xdg_default_browser(flatpak) {
        return matches_desktop_id(&browser, &expected);
    }

    false
}

fn run_command_checked(program: &str, args: &[&str], use_flatpak_host: bool) -> Result<(), String> {
    let output = command_for(program, args, use_flatpak_host)
        .output()
        .map_err(|err| format!("{program} failed to launch: {err}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    if detail.is_empty() {
        Err(format!("{program} exited with status {}", output.status))
    } else {
        Err(format!("{program} failed: {detail}"))
    }
}

/// Attempts to register Broski as the system default web browser across Linux desktop environments.
pub fn set_as_default_browser() -> Result<(), String> {
    let flatpak = in_flatpak();
    let expected = desktop_id();

    if !has_desktop_entry() {
        return Err(format!(
            "Could not find Broski desktop entry ({expected}). Install Broski to set it as default."
        ));
    }

    let mut errors = Vec::new();
    let mut any_succeeded = false;

    // 1. xdg-settings keeps DE-specific settings (GNOME/KDE/XFCE/etc.) consistent when available.
    match run_command_checked(
        "xdg-settings",
        &["set", "default-web-browser", &expected],
        flatpak,
    ) {
        Ok(()) => any_succeeded = true,
        Err(err) => errors.push(err),
    }

    // 2. xdg-mime ensures all browser MIME types and schemes are explicitly registered,
    // including on tiling WMs and environments where xdg-settings is unsupported or incomplete.
    for &mime in BROWSER_MIME_TYPES {
        match run_command_checked("xdg-mime", &["default", &expected, mime], flatpak) {
            Ok(()) => any_succeeded = true,
            Err(err) => errors.push(format!("{mime}: {err}")),
        }
    }

    // 3. On KDE Plasma, keep kdeglobals BrowserApplication in sync with mimeapps.list.
    if is_kde_desktop() {
        let kde_args = [
            "--file",
            "kdeglobals",
            "--group",
            "General",
            "--key",
            "BrowserApplication",
            &expected,
        ];
        if run_command_checked("kwriteconfig6", &kde_args, flatpak).is_ok()
            || run_command_checked("kwriteconfig5", &kde_args, flatpak).is_ok()
        {
            any_succeeded = true;
        }
    }

    if !flatpak {
        // 4. GIO fallback / sync for GTK and GLib applications.
        if let Some(app_info) = gio::AppInfo::all()
            .into_iter()
            .find(|info| info.id().is_some_and(|id| id == expected))
        {
            for &mime in BROWSER_MIME_TYPES {
                match app_info.set_as_default_for_type(mime) {
                    Ok(()) => any_succeeded = true,
                    Err(err) => errors.push(format!("GIO {mime}: {err}")),
                }
            }
        }

        // 5. Direct mimeapps.list update handles missing xdg-utils and desktop-specific
        // shadowing files (e.g. gnome-mimeapps.list, kde-mimeapps.list).
        match update_mimeapps_files(&expected) {
            Ok(()) => any_succeeded = true,
            Err(err) => errors.push(err),
        }
    }

    // Verify that the change actually took effect instead of trusting exit codes blindly.
    if is_default_browser() {
        return Ok(());
    }

    if !any_succeeded {
        let detail = errors
            .into_iter()
            .next()
            .unwrap_or_else(|| "No supported default-browser tool was available.".to_string());
        return Err(format!("Failed to set default browser: {detail}"));
    }

    Err(
        "Broski could not verify itself as the default browser. Try setting it in your system settings."
            .to_string(),
    )
}

/// Shows a system notification prompting the user to set Broski as their default browser.
pub fn send_default_browser_notification(app: &Application) {
    if has_desktop_entry() {
        let notification = gio::Notification::new("Make Broski Your Default Browser");
        notification.set_body(Some("Broski is not currently your default browser."));
        notification.set_icon(&gio::ThemedIcon::new(APP_ID));
        notification.add_button("Set as Default", "app.set-default-browser");
        app.send_notification(Some(NOTIFICATION_ID), &notification);
        return;
    }

    // GNOME silently drops gio::Notification when no .desktop entry is installed.
    // Fall back to notify-send (org.freedesktop.Notifications) during unpackaged runs.
    let icon_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/icons/hicolor/256x256/apps/io.github.akshdzn.broski.png");
    let icon_arg = if icon_path.exists() {
        icon_path.to_string_lossy().to_string()
    } else {
        "web-browser-symbolic".to_string()
    };

    std::thread::spawn(move || {
        let output = Command::new("notify-send")
            .args([
                "--app-name=Broski",
                &format!("--icon={icon_arg}"),
                "--action=default=Set as Default",
                "Make Broski Your Default Browser",
                "Broski is not currently your default browser.",
            ])
            .output();
        if let Ok(out) = output
            && String::from_utf8_lossy(&out.stdout).trim() == "default"
            && let Err(err) = set_as_default_browser()
        {
            eprintln!("Failed to set default browser: {err}");
        }
    });
}

pub fn withdraw_default_browser_notification(app: &Application) {
    app.withdraw_notification(NOTIFICATION_ID);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_id_matches_app_id() {
        assert_eq!(DESKTOP_ID, format!("{APP_ID}.desktop"));
    }

    #[test]
    fn matches_desktop_id_handles_bare_paths_and_lists() {
        assert!(matches_desktop_id(DESKTOP_ID, DESKTOP_ID));
        assert!(matches_desktop_id(
            &format!("  {DESKTOP_ID};  \n"),
            DESKTOP_ID
        ));
        assert!(matches_desktop_id(
            &format!("/usr/share/applications/{DESKTOP_ID}"),
            DESKTOP_ID
        ));
        assert!(matches_desktop_id(
            &format!("{DESKTOP_ID};firefox.desktop;"),
            DESKTOP_ID
        ));
        assert!(!matches_desktop_id(
            &format!("firefox.desktop;{DESKTOP_ID};"),
            DESKTOP_ID
        ));
        assert!(!matches_desktop_id("", DESKTOP_ID));
        assert!(!matches_desktop_id(";;;", DESKTOP_ID));
    }

    #[test]
    fn parse_mimeapps_defaults_reads_only_default_section() {
        let content = "\
# comment
[Added Associations]
x-scheme-handler/http=other.desktop;

[Default Applications]
x-scheme-handler/http=io.github.akshdzn.broski.desktop;
text/html=firefox.desktop

[Removed Associations]
x-scheme-handler/https=removed.desktop;
";
        let map = parse_mimeapps_defaults(content);
        assert_eq!(
            map.get("x-scheme-handler/http").map(String::as_str),
            Some("io.github.akshdzn.broski.desktop;")
        );
        assert_eq!(map.get("text/html").map(String::as_str), Some("firefox.desktop"));
        assert!(!map.contains_key("x-scheme-handler/https"));
    }

    #[test]
    fn patch_mimeapps_replaces_dedupes_and_preserves_other_sections() {
        let existing = "\
[Added Associations]
text/plain=gedit.desktop;

[Default Applications]
text/plain=gedit.desktop
x-scheme-handler/http=firefox.desktop;
x-scheme-handler/http=chrome.desktop;

[Removed Associations]
image/png=old.desktop;
";
        let updates = [
            ("x-scheme-handler/http", DESKTOP_ID),
            ("x-scheme-handler/https", DESKTOP_ID),
        ];
        let patched = patch_mimeapps_content(existing, &updates, false);
        assert_eq!(
            patched,
            "\
[Added Associations]
text/plain=gedit.desktop;

[Default Applications]
text/plain=gedit.desktop
x-scheme-handler/http=io.github.akshdzn.broski.desktop
x-scheme-handler/https=io.github.akshdzn.broski.desktop

[Removed Associations]
image/png=old.desktop;
"
        );
    }

    #[test]
    fn patch_mimeapps_creates_default_section_when_missing() {
        let updates = [
            ("x-scheme-handler/http", DESKTOP_ID),
            ("x-scheme-handler/https", DESKTOP_ID),
        ];
        assert_eq!(
            patch_mimeapps_content("", &updates, false),
            "\
[Default Applications]
x-scheme-handler/http=io.github.akshdzn.broski.desktop
x-scheme-handler/https=io.github.akshdzn.broski.desktop
"
        );
    }

    #[test]
    fn patch_mimeapps_only_existing_keys_does_not_add_overrides() {
        let existing = "\
[Default Applications]
x-scheme-handler/http=firefox.desktop
text/plain=gedit.desktop
";
        let updates = [
            ("x-scheme-handler/http", DESKTOP_ID),
            ("x-scheme-handler/https", DESKTOP_ID),
        ];
        let patched = patch_mimeapps_content(existing, &updates, true);
        assert_eq!(
            patched,
            "\
[Default Applications]
x-scheme-handler/http=io.github.akshdzn.broski.desktop
text/plain=gedit.desktop
"
        );
    }
}
