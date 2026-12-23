mod browser;
mod db;
mod ui;

use gtk4::Application;
use gtk4::glib;
use gtk4::prelude::*;

use db::Database;
use db::models::AppSettings;
use ui::window::BrowserWindow;

const APP_ID: &str = "org.broski.Browser";

fn main() -> glib::ExitCode {
    let app = Application::builder().application_id(APP_ID).build();

    app.set_accels_for_action("win.new-tab", &["<Ctrl>t"]);
    app.set_accels_for_action("win.new-private-tab", &["<Ctrl><Shift>n"]);
    app.set_accels_for_action("win.reopen-closed-tab", &["<Ctrl><Shift>t"]);
    app.set_accels_for_action("win.close-tab", &["<Ctrl>w"]);
    app.set_accels_for_action("win.focus-url", &["<Ctrl>l"]);
    app.set_accels_for_action("win.find", &["<Ctrl>f"]);
    app.set_accels_for_action("win.print", &["<Ctrl>p"]);
    app.set_accels_for_action("win.reload", &["<Ctrl>r", "F5"]);
    app.set_accels_for_action("win.back", &["<Alt>Left"]);
    app.set_accels_for_action("win.forward", &["<Alt>Right"]);
    app.set_accels_for_action("win.history", &["<Ctrl>h"]);
    app.set_accels_for_action("win.settings", &["<Ctrl>comma"]);
    app.set_accels_for_action("win.toggle-tab-sidebar", &["<Ctrl>b"]);
    app.set_accels_for_action("win.fullscreen", &["F11"]);
    app.set_accels_for_action(
        "win.zoom-in",
        &["<Ctrl>plus", "<Ctrl>equal", "<Ctrl>KP_Add"],
    );
    app.set_accels_for_action("win.zoom-out", &["<Ctrl>minus", "<Ctrl>KP_Subtract"]);
    app.set_accels_for_action("win.zoom-reset", &["<Ctrl>0", "<Ctrl>KP_0"]);

    app.connect_activate(|app| {
        let db = Database::open_default().expect("Failed to open SQLite database");
        if let Err(err) = db.seed_dummy_history_if_empty() {
            eprintln!("Failed to seed dummy history: {err}");
        }
        let settings = db.load_settings().unwrap_or_else(|err| {
            eprintln!("Failed to load settings, using defaults: {err}");
            AppSettings::default()
        });

        // Expose the PipeWire socket to WebKit's WebProcess sandbox so GStreamer
        // can access camera/audio devices without disabling the sandbox.
        if let Some(ctx) = webkit6::WebContext::default() {
            let pipewire_sock = glib::user_runtime_dir().join("pipewire-0");
            if pipewire_sock.exists() {
                ctx.add_path_to_sandbox(&pipewire_sock, false);
            }
        }

        gtk4::Window::set_default_icon_name(APP_ID);
        if let Some(display) = gtk4::gdk::Display::default() {
            let icon_theme = gtk4::IconTheme::for_display(&display);
            let local_icons = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/icons");
            if local_icons.is_dir() {
                icon_theme.add_search_path(&local_icons);
            }
        }

        let browser = BrowserWindow::new(app, db, settings);
        browser.present();
        browser.open_initial_tabs();
    });

    app.run()
}
