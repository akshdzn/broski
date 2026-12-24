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

/// Returns `true` if Broski is registered as the default handler for both HTTP and HTTPS.
pub fn is_default_browser() -> bool {
    let gio_http = is_gio_default_for("x-scheme-handler/http");
    let gio_https = is_gio_default_for("x-scheme-handler/https");
    if gio_http && gio_https {
        return true;
    }

    if let Some(browser) = query_xdg_default_browser() {
        return browser == DESKTOP_ID;
    }
    false
}

fn is_gio_default_for(mime_type: &str) -> bool {
    gio::AppInfo::default_for_type(mime_type, false)
        .and_then(|info| info.id())
        .is_some_and(|id| id == DESKTOP_ID)
}

fn query_xdg_default_browser() -> Option<String> {
    let mut cmd = if std::env::var_os("FLATPAK_ID").is_some() {
        let mut c = Command::new("flatpak-spawn");
        c.args(["--host", "xdg-settings", "get", "default-web-browser"]);
        c
    } else {
        let mut c = Command::new("xdg-settings");
        c.args(["get", "default-web-browser"]);
        c
    };

    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if val.is_empty() { None } else { Some(val) }
}

/// Attempts to register Broski as the system default web browser on Linux.
pub fn set_as_default_browser() -> Result<(), String> {
    let in_flatpak = std::env::var_os("FLATPAK_ID").is_some();

    // Prefer xdg-settings so desktop environments (GNOME/KDE/etc.) stay consistent.
    let xdg_result = {
        let mut cmd = if in_flatpak {
            let mut c = Command::new("flatpak-spawn");
            c.args(["--host", "xdg-settings", "set", "default-web-browser", DESKTOP_ID]);
            c
        } else {
            let mut c = Command::new("xdg-settings");
            c.args(["set", "default-web-browser", DESKTOP_ID]);
            c
        };
        cmd.output()
    };

    if let Ok(output) = xdg_result
        && output.status.success()
    {
        return Ok(());
    }

    // Fallback to GIO's registered app info.
    let Some(app_info) = gio::AppInfo::all()
        .into_iter()
        .find(|info| info.id().is_some_and(|id| id == DESKTOP_ID))
    else {
        return Err(
            "Could not find Broski desktop entry. Install Broski to set it as default."
                .to_string(),
        );
    };

    for mime in BROWSER_MIME_TYPES {
        app_info
            .set_as_default_for_type(mime)
            .map_err(|err| format!("Failed to set default for {mime}: {err}"))?;
    }

    Ok(())
}

fn has_desktop_entry() -> bool {
    std::env::var_os("FLATPAK_ID").is_some()
        || gio::AppInfo::all()
            .into_iter()
            .any(|info| info.id().is_some_and(|id| id == DESKTOP_ID))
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
}
