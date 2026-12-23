use std::fs;

use gtk4::{IconTheme, Settings, gdk, glib};

const THEME_NAME: &str = "BroskiMaterial";
const THEME_VERSION: &str = "3";

const INDEX_THEME: &str = include_str!("../../data/icons/BroskiMaterial/index.theme");

const ICONS: &[(&str, &str)] = &[
    (
        "applications-games-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/applications-games-symbolic.svg"
        ),
    ),
    (
        "audio-input-microphone-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/audio-input-microphone-symbolic.svg"
        ),
    ),
    (
        "camera-photo-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/camera-photo-symbolic.svg"
        ),
    ),
    (
        "camera-video-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/camera-video-symbolic.svg"
        ),
    ),
    (
        "changes-prevent-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/changes-prevent-symbolic.svg"
        ),
    ),
    (
        "channel-insecure-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/channel-insecure-symbolic.svg"
        ),
    ),
    (
        "channel-secure-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/channel-secure-symbolic.svg"
        ),
    ),
    (
        "dialog-information-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/dialog-information-symbolic.svg"
        ),
    ),
    (
        "dialog-question-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/dialog-question-symbolic.svg"
        ),
    ),
    (
        "document-open-recent-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/document-open-recent-symbolic.svg"
        ),
    ),
    (
        "document-print-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/document-print-symbolic.svg"
        ),
    ),
    (
        "edit-find-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/edit-find-symbolic.svg"),
    ),
    (
        "edit-paste-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/edit-paste-symbolic.svg"),
    ),
    (
        "emblem-system-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/emblem-system-symbolic.svg"
        ),
    ),
    (
        "find-location-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/find-location-symbolic.svg"
        ),
    ),
    (
        "folder-download-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/folder-download-symbolic.svg"
        ),
    ),
    (
        "folder-open-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/folder-open-symbolic.svg"
        ),
    ),
    (
        "folder-remote-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/folder-remote-symbolic.svg"
        ),
    ),
    (
        "go-down-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/go-down-symbolic.svg"),
    ),
    (
        "go-next-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/go-next-symbolic.svg"),
    ),
    (
        "go-previous-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/go-previous-symbolic.svg"
        ),
    ),
    (
        "go-up-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/go-up-symbolic.svg"),
    ),
    (
        "input-mouse-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/input-mouse-symbolic.svg"
        ),
    ),
    (
        "list-add-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/list-add-symbolic.svg"),
    ),
    (
        "multimedia-volume-control-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/multimedia-volume-control-symbolic.svg"
        ),
    ),
    (
        "non-starred-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/non-starred-symbolic.svg"
        ),
    ),
    (
        "preferences-other-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/preferences-other-symbolic.svg"
        ),
    ),
    (
        "preferences-system-notifications-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/preferences-system-notifications-symbolic.svg"
        ),
    ),
    (
        "process-stop-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/process-stop-symbolic.svg"
        ),
    ),
    (
        "security-high-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/security-high-symbolic.svg"
        ),
    ),
    (
        "sidebar-show-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/sidebar-show-symbolic.svg"
        ),
    ),
    (
        "starred-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/starred-symbolic.svg"),
    ),
    (
        "system-search-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/system-search-symbolic.svg"
        ),
    ),
    (
        "tab-new-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/tab-new-symbolic.svg"),
    ),
    (
        "user-bookmarks-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/user-bookmarks-symbolic.svg"
        ),
    ),
    (
        "user-trash-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/user-trash-symbolic.svg"),
    ),
    (
        "utilities-terminal-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/utilities-terminal-symbolic.svg"
        ),
    ),
    (
        "video-display-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/video-display-symbolic.svg"
        ),
    ),
    (
        "view-more-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/view-more-symbolic.svg"),
    ),
    (
        "view-paged-symbolic.svg",
        include_str!("../../data/icons/BroskiMaterial/scalable/actions/view-paged-symbolic.svg"),
    ),
    (
        "view-refresh-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/view-refresh-symbolic.svg"
        ),
    ),
    (
        "web-browser-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/web-browser-symbolic.svg"
        ),
    ),
    (
        "window-close-symbolic.svg",
        include_str!(
            "../../data/icons/BroskiMaterial/scalable/actions/window-close-symbolic.svg"
        ),
    ),
];

/// Materializes the embedded Material Symbols Rounded icon theme into the user cache
/// directory and activates it as the app's icon theme (inheriting from `Adwaita` for any
/// unbundled GTK/libadwaita internal icons).
pub fn install_material_icon_theme(display: &gdk::Display) {
    let icon_theme = IconTheme::for_display(display);
    let cache_root = glib::user_cache_dir().join("broski").join("icons");
    let theme_dir = cache_root.join(THEME_NAME);
    let actions_dir = theme_dir.join("scalable").join("actions");
    let stamp_path = theme_dir.join(".version");

    let up_to_date = fs::read_to_string(&stamp_path).is_ok_and(|s| s.trim() == THEME_VERSION);
    let materialized = if up_to_date {
        true
    } else {
        fs::create_dir_all(&actions_dir)
            .and_then(|_| fs::write(theme_dir.join("index.theme"), INDEX_THEME))
            .and_then(|_| {
                for (filename, content) in ICONS {
                    fs::write(actions_dir.join(filename), content)?;
                }
                fs::write(&stamp_path, THEME_VERSION)
            })
            .map_err(|err| eprintln!("Failed to materialize Material icon theme: {err}"))
            .is_ok()
    };

    if materialized {
        icon_theme.add_search_path(&cache_root);
        if let Some(settings) = Settings::default() {
            settings.set_gtk_icon_theme_name(Some(THEME_NAME));
        }
    } else if let Some(settings) = Settings::default() {
        settings.set_gtk_icon_theme_name(Some("Adwaita"));
    }
}
