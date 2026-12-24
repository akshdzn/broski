mod browser;
mod db;
mod ui;

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;

use db::Database;
use db::models::AppSettings;
use ui::window::BrowserWindow;

const APP_ID: &str = "io.github.akshdzn.broski";

fn main() -> glib::ExitCode {
    // Ignore host GTK_THEME overrides so libadwaita always renders identically
    // across desktop environments (including KDE Plasma).
    // SAFETY: called at the very start of main before any threads are spawned.
    unsafe {
        std::env::remove_var("GTK_THEME");
    }

    let app = adw::Application::builder().application_id(APP_ID).build();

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

        // Encourage WebKit WebProcesses to prune caches and run GC earlier instead of
        // growing unboundedly. Must be configured before creating WebViews.
        let mut mem_pressure = webkit6::MemoryPressureSettings::new();
        mem_pressure.set_memory_limit(2048);
        mem_pressure.set_conservative_threshold(0.4);
        mem_pressure.set_strict_threshold(0.65);
        mem_pressure.set_kill_threshold(0.95);
        mem_pressure.set_poll_interval(15.0);
        webkit6::NetworkSession::set_memory_pressure_settings(&mut mem_pressure);

        gtk4::Window::set_default_icon_name(APP_ID);
        if let Some(display) = gtk4::gdk::Display::default() {
            let icon_theme = gtk4::IconTheme::for_display(&display);
            let local_icons = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/icons");
            if local_icons.is_dir() {
                icon_theme.add_search_path(&local_icons);
            }
            ui::icons::install_material_icon_theme(&display);
        }

        let browser = BrowserWindow::new(app.upcast_ref::<gtk4::Application>(), db, settings);
        browser.present();
        browser.open_initial_tabs();
    });

    app.run()
}
