use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, CssProvider, Entry,
    EventControllerFocus, EventControllerKey, EventControllerLegacy, EventControllerMotion, Fixed,
    GestureClick, HeaderBar, Image, Orientation, Overflow, Overlay, PackType, PositionType,
    ProgressBar, PropagationPhase, Revealer, RevealerTransitionType, Settings, Stack,
    WindowControls, WindowHandle, gdk, gio, glib, graphene,
};
use webkit6::prelude::*;
use webkit6::{NavigationAction, Settings as WebKitSettings, WebView};

use crate::browser::adblock::{AdblockManager, normalize_site_host};
use crate::browser::autocomplete::{
    MAX_SEARCH_SUGGESTIONS, Suggestion, SuggestionKind, collect_local_suggestions,
    fetch_search_suggestions_sync, should_fetch_remote_suggestions,
};
use crate::browser::downloads::{DOWNLOADS_PAGE_URL, DownloadManager};
use crate::browser::permissions::{PermissionDecision, PermissionKind, normalize_origin};
use crate::browser::tab::{
    BrowserTab, FindState, PageSecurity, TabCallbacks, format_zoom_percent, is_default_zoom,
};
use crate::browser::updater::UpdateManager;
use crate::browser::url::normalize_input;
use crate::db::Database;
use crate::db::models::{AppSettings, SessionTab, TabLayoutMode, memory_saver_timeout_secs};
use crate::ui::autocomplete::AutocompletePopup;
use crate::ui::blur::BlurController;
use crate::ui::downloads_popover::DownloadsPopover;
use crate::ui::find_bar::FindBar;
use crate::ui::library_sidebar::{LibrarySection, LibrarySidebar};
use crate::ui::more_options_popover::MoreOptionsPopover;
use crate::ui::permission_prompt::PermissionPromptPopover;
use crate::ui::popup::{PopupWindow, is_popup_window};
use crate::ui::screenshot_overlay::ScreenshotOverlay;
use crate::ui::tab_sidebar::{TabSidebar, attach_new_tab_context_menu};
use crate::ui::theme::{apply_theme, ensure_private_css_installed};

const BROWSER_CSS: &str = "
window.csd {
    border-radius: 16px;
}
window.csd.fullscreen-window {
    border-radius: 0;
}
headerbar {
    border-top-left-radius: 16px;
    border-top-right-radius: 16px;
    background-color: @window_bg_color;
    background-image: none;
    box-shadow: none;
    border-bottom: none;
}
.tab-strip-row {
    padding: 0 8px;
    background-color: @window_bg_color;
    border: none;
}
.browser-tab {
    padding: 2px 6px;
    border-radius: 8px;
    background-color: transparent;
    border: none;
    opacity: 0.65;
}
.browser-tab:hover {
    background-color: alpha(white, 0.03);
    opacity: 0.85;
}
.browser-tab.active-tab {
    background-color: alpha(white, 0.05);
    font-weight: bold;
    opacity: 1.0;
}
.browser-tab.sleeping-tab {
    opacity: 0.45;
}
.browser-tab.tab-enter-left,
.browser-tab.active-tab.tab-enter-left,
.browser-tab.vertical-tab.tab-enter-left,
.browser-tab.vertical-tab.active-tab.tab-enter-left {
    transform: translateX(-36px);
    opacity: 0;
}
.browser-tab.tab-enter-top,
.browser-tab.active-tab.tab-enter-top {
    transform: translateY(-20px);
    opacity: 0;
}
.browser-tab.tab-enter-active,
.browser-tab.active-tab.tab-enter-active,
.browser-tab.vertical-tab.tab-enter-active,
.browser-tab.vertical-tab.active-tab.tab-enter-active {
    transform: translate(0, 0);
    transition: transform 220ms cubic-bezier(0.22, 1.0, 0.36, 1.0),
                opacity 180ms ease-out;
}
.tab-title-btn,
.tab-title-btn:hover,
.tab-title-btn:active,
.tab-title-btn:focus,
.tab-sidebar button.tab-title-btn,
.tab-sidebar button.tab-title-btn:hover,
.tab-sidebar button.tab-title-btn:active,
.tab-sidebar button.tab-title-btn:focus {
    background: none;
    background-color: transparent;
    box-shadow: none;
    outline: none;
    border: none;
}
.library-rail {
    background-color: @window_bg_color;
    padding: 8px 6px;
}
.library-rail-btn {
    padding: 10px 4px;
    border-radius: 10px;
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    opacity: 0.72;
}
.library-rail-btn:hover {
    background-color: alpha(@window_fg_color, 0.08);
    opacity: 0.95;
}
.library-rail-indicator {
    border-radius: 10px;
    background-color: alpha(@window_fg_color, 0.14);
}
.library-rail-btn.active {
    background-color: transparent;
    opacity: 1.0;
}
.library-rail-btn.active:hover {
    background-color: transparent;
}
.library-rail-label {
    font-size: 0.74em;
    font-weight: 600;
}
.library-back-btn {
    padding: 8px;
    min-width: 32px;
    min-height: 32px;
    border-radius: 8px;
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    opacity: 0.78;
}
.library-back-btn:hover {
    background-color: alpha(@window_fg_color, 0.08);
    opacity: 1.0;
}
.library-back-btn:active {
    background-color: alpha(@window_fg_color, 0.14);
}
.library-content {
    background-color: transparent;
}
.library-header-title {
    font-size: 1.05em;
    font-weight: 700;
}
.library-empty-title {
    font-size: 1.0em;
    font-weight: 600;
}
.library-horizontal-panel {
    background-color: @window_bg_color;
    border-right: 1px solid alpha(@window_fg_color, 0.08);
    padding: 8px;
}
.webview-stack {
    border-radius: 8px;
}
.webview-stack.fullscreen-stack {
    border-radius: 0;
}
.tab-sidebar {
    background-color: @window_bg_color;
    padding: 8px 0 8px 8px;
}
.tab-sidebar button {
    background: none;
    background-color: transparent;
    box-shadow: none;
}
.tab-sidebar button:hover {
    background-color: alpha(@window_fg_color, 0.08);
}
.tab-sidebar button:active {
    background-color: alpha(@window_fg_color, 0.14);
}
.tab-sidebar.compact-sidebar {
    padding: 8px;
}
.tab-sidebar.compact-sidebar button {
    padding: 8px 0;
    min-width: 0;
    min-height: 0;
}
.browser-tab.vertical-tab {
    padding: 5px 8px;
    margin: 0;
    min-height: 0;
    border-radius: 8px;
    background-color: transparent;
    opacity: 0.78;
}
.browser-tab.vertical-tab button {
    padding: 3px;
    min-height: 0;
    min-width: 0;
}
.browser-tab.vertical-tab .tab-title-btn {
    padding: 0;
    min-height: 0;
}
.browser-tab.vertical-tab:hover {
    background-color: alpha(@window_fg_color, 0.06);
    opacity: 0.95;
}
.browser-tab.vertical-tab.active-tab {
    background-color: alpha(@window_fg_color, 0.12);
    font-weight: bold;
    opacity: 1.0;
}
.browser-tab.compact-tab {
    padding: 8px 0;
    margin: 0;
}
.new-tab-vertical-btn {
    padding: 6px 8px;
    min-height: 0;
    border-radius: 8px;
    opacity: 0.75;
}
.new-tab-vertical-btn:hover {
    background-color: alpha(@window_fg_color, 0.06);
    opacity: 1.0;
}
.top-window-controls {
    background-color: @window_bg_color;
    border-top-left-radius: 16px;
    border-top-right-radius: 16px;
    border-bottom-left-radius: 0;
    border-bottom-right-radius: 0;
    padding: 8px 8px 0 8px;
    margin: 0;
    box-shadow: none;
}
.top-window-controls windowcontrols button,
.top-window-controls windowcontrols button:hover,
.top-window-controls windowcontrols button:active {
    background: none;
    background-color: transparent;
    box-shadow: none;
}
.url-overlay {
    border-radius: 6px;
}
.url-progress-bar {
    min-height: 2px;
    margin: 0;
}
.url-progress-bar trough {
    min-height: 2px;
    border-radius: 0;
    background-color: transparent;
}
.url-progress-bar progress {
    min-height: 2px;
    border-radius: 0;
}
.url-zoom-btn {
    font-size: 0.8em;
    font-weight: 600;
    padding: 2px 7px;
    min-height: 0;
    min-width: 0;
    border-radius: 5px;
    background-color: alpha(@window_fg_color, 0.10);
    border: none;
    box-shadow: none;
}
.url-zoom-btn:hover {
    background-color: alpha(@window_fg_color, 0.18);
}
.url-zoom-btn:active {
    background-color: alpha(@window_fg_color, 0.24);
}
.url-options-btn {
    padding: 3px;
    min-height: 22px;
    min-width: 22px;
    border-radius: 5px;
    background-color: transparent;
    border: none;
    box-shadow: none;
    opacity: 0.72;
}
.url-options-btn:hover {
    background-color: alpha(@window_fg_color, 0.12);
    opacity: 1.0;
}
.url-options-btn:active {
    background-color: alpha(@window_fg_color, 0.20);
}
.url-overlay entry {
    padding-right: 34px;
}
.url-overlay entry.has-zoom-badge {
    padding-right: 84px;
}
.more-options-popover contents {
    padding: 10px;
    border-radius: 14px;
}
.more-options-quick-btn,
button.more-options-quick-btn {
    padding: 4px 6px;
    min-height: 28px;
    border-radius: 8px;
    background-color: alpha(@window_fg_color, 0.08);
    background-image: none;
    border: none;
    box-shadow: none;
}
.more-options-quick-btn:hover,
button.more-options-quick-btn:hover {
    background-color: alpha(@window_fg_color, 0.14);
}
.more-options-quick-btn:active,
button.more-options-quick-btn:active {
    background-color: alpha(@window_fg_color, 0.20);
}
.more-options-section-title {
    font-size: 0.8em;
    font-weight: 600;
    opacity: 0.6;
    padding: 2px 2px 0 2px;
}
.more-options-row {
    padding: 6px 4px;
    border-radius: 10px;
    background-color: transparent;
    border: none;
    box-shadow: none;
}
.more-options-row:hover {
    background-color: alpha(@window_fg_color, 0.08);
}
.more-options-row:active {
    background-color: alpha(@window_fg_color, 0.14);
}
.more-options-row-icon {
    min-width: 32px;
    min-height: 32px;
    border-radius: 999px;
    background-color: alpha(@accent_bg_color, 0.20);
    color: @accent_color;
}
.more-options-row-title {
    font-weight: 600;
    font-size: 0.92em;
}
.more-options-row-subtitle {
    font-size: 0.8em;
    opacity: 0.65;
}
.more-options-sep {
    margin: 2px 0;
    opacity: 0.35;
}
.more-options-security-pill {
    padding: 5px 10px;
    border-radius: 8px;
    background-color: alpha(@window_fg_color, 0.06);
    font-size: 0.86em;
    font-weight: 600;
}
.more-options-security-pill.security-secure {
    color: @success_color;
    background-color: alpha(@success_color, 0.14);
}
.more-options-security-pill.security-insecure {
    color: @error_color;
    background-color: alpha(@error_color, 0.14);
}
.more-options-security-pill.security-neutral {
    opacity: 0.8;
}
.more-options-chevron {
    opacity: 0.55;
}
.more-options-back-btn {
    padding: 4px;
    min-width: 28px;
    min-height: 28px;
    border-radius: 999px;
}
.more-options-back-btn:hover {
    background-color: alpha(@window_fg_color, 0.10);
}
.more-options-submenu-title {
    font-weight: 700;
    font-size: 0.95em;
}
.more-options-perm-list {
    padding: 2px 0;
}
.more-options-perm-row {
    padding: 4px 4px;
    border-radius: 8px;
}
.more-options-perm-row:hover {
    background-color: alpha(@window_fg_color, 0.06);
}
.more-options-perm-icon {
    opacity: 0.8;
}
.more-options-perm-label {
    font-size: 0.88em;
    font-weight: 500;
}
.more-options-perm-dropdown button {
    padding: 2px 8px;
    min-height: 26px;
    font-size: 0.82em;
    border-radius: 7px;
}
.permission-prompt-popover contents {
    padding: 12px;
    border-radius: 14px;
}
.permission-prompt-icon {
    min-width: 36px;
    min-height: 36px;
    border-radius: 999px;
    background-color: alpha(@accent_bg_color, 0.20);
    color: @accent_color;
}
.permission-prompt-origin {
    font-weight: 700;
    font-size: 0.92em;
}
.permission-prompt-message {
    font-size: 0.88em;
    opacity: 0.88;
}
.permission-prompt-detail {
    font-size: 0.82em;
    opacity: 0.72;
}
.permission-prompt-remember {
    font-size: 0.84em;
    opacity: 0.85;
}
.permission-btn-deny,
.permission-btn-allow {
    min-height: 30px;
    padding: 2px 14px;
    border-radius: 8px;
    font-weight: 600;
}
.autocomplete-popover contents {
    padding: 4px;
    border-radius: 10px;
}
.autocomplete-list {
    background-color: transparent;
}
.autocomplete-row {
    border-radius: 6px;
    padding: 2px 4px;
}
.autocomplete-row:selected {
    background-color: alpha(@accent_bg_color, 0.22);
}
.autocomplete-title {
    font-weight: 500;
}
.autocomplete-subtitle {
    font-size: 0.85em;
    opacity: 0.65;
}
.autocomplete-badge {
    font-size: 0.75em;
    opacity: 0.6;
    padding: 2px 6px;
    border-radius: 4px;
    background-color: alpha(@window_fg_color, 0.08);
}
.downloads-popover contents {
    padding: 8px;
    border-radius: 14px;
}
.downloads-popover-list {
    background-color: transparent;
}
.download-card {
    padding: 8px 10px;
    border-radius: 10px;
    background-color: alpha(@window_fg_color, 0.05);
}
.download-card:hover {
    background-color: alpha(@window_fg_color, 0.09);
}
.download-card-title {
    font-weight: 600;
    font-size: 0.92em;
}
.download-card-subtitle {
    font-size: 0.8em;
    opacity: 0.68;
}
.download-action-btn {
    padding: 4px;
    min-width: 26px;
    min-height: 26px;
    border-radius: 6px;
}
.download-progress-bar {
    min-height: 4px;
    margin-top: 2px;
}
.download-progress-bar trough {
    min-height: 4px;
    border-radius: 999px;
}
.download-progress-bar progress {
    min-height: 4px;
    border-radius: 999px;
}
.downloads-popover-sep {
    margin: 2px 0;
    opacity: 0.4;
}
.show-all-downloads-btn {
    padding: 7px 10px;
    border-radius: 8px;
    font-weight: 500;
}
.show-all-downloads-btn:hover {
    background-color: alpha(@window_fg_color, 0.08);
}
.downloads-empty-label {
    opacity: 0.6;
    font-size: 0.9em;
}
.library-download-card {
    padding: 9px 10px;
    border-radius: 10px;
    background-color: alpha(@window_fg_color, 0.05);
}
.library-download-card:hover {
    background-color: alpha(@window_fg_color, 0.09);
}
.library-download-toast {
    padding: 5px 12px;
    border-radius: 999px;
    background-color: alpha(@window_fg_color, 0.12);
    font-size: 0.82em;
    font-weight: 500;
}
.flying-download-badge {
    min-width: 34px;
    min-height: 34px;
    border-radius: 999px;
    background-color: @accent_bg_color;
    color: @accent_fg_color;
    box-shadow: 0 6px 16px alpha(black, 0.35);
}
.history-list {
    background-color: transparent;
}
.history-list > row {
    padding: 0;
    background: none;
    background-color: transparent;
}
.history-list > row:hover,
.history-list > row:active,
.history-list > row:selected {
    background: none;
    background-color: transparent;
}
.history-date-header {
    padding: 8px 0;
    font-size: 0.85em;
    font-weight: 600;
    opacity: 0.65;
}
.history-time-gap {
    padding: 2px 0;
}
.history-time-gap-line {
    background-color: alpha(@window_fg_color, 0.2);
    border-radius: 1px;
}
.history-card {
    background-color: alpha(@window_fg_color, 0.05);
    border: none;
    border-radius: 10px;
    padding: 8px 10px;
    margin: 3px 2px;
}
.history-card:hover {
    background-color: alpha(@window_fg_color, 0.09);
}
.history-card:active {
    background-color: alpha(@window_fg_color, 0.13);
}
.history-card-title {
    font-weight: 600;
}
.history-card-url {
    font-size: 0.85em;
}
.history-card-time {
    font-size: 0.82em;
}
.history-search {
    border-radius: 20px;
}
.history-clear-btn {
    border-radius: 9999px;
}
.history-context-popover contents {
    padding: 4px;
    border-radius: 10px;
}
.history-context-btn {
    padding: 6px 10px;
    border-radius: 6px;
}
.history-context-btn label {
    font-weight: 500;
}
.clear-data-dialog {
    background-color: @window_bg_color;
}
.clear-data-range-label {
    font-weight: 600;
    color: @accent_color;
}
.clear-data-subtitle {
    font-size: 0.85em;
    opacity: 0.7;
}
.clear-data-option-row {
    padding: 10px 12px;
    border-radius: 10px;
    background-color: alpha(@window_fg_color, 0.05);
}
.settings-section-title {
    font-size: 0.78em;
    font-weight: 600;
    opacity: 0.65;
    margin-left: 4px;
    letter-spacing: 0.03em;
}
.settings-group {
    border-radius: 10px;
    background-color: alpha(@window_fg_color, 0.045);
    border: none;
}
.settings-group dropdown > button,
.settings-group dropdown > button.toggle {
    border: none;
    box-shadow: none;
    background-color: alpha(@window_fg_color, 0.06);
}
.settings-group dropdown > button:hover,
.settings-group dropdown > button.toggle:hover {
    background-color: alpha(@window_fg_color, 0.09);
}
.settings-group dropdown > button:active,
.settings-group dropdown > button:checked,
.settings-group dropdown > button.toggle:checked {
    background-color: alpha(@window_fg_color, 0.12);
}
.settings-row {
    padding: 9px 11px;
}
.settings-subrow {
    padding: 0 11px 10px 11px;
}
.settings-separator {
    background-color: alpha(@window_fg_color, 0.05);
    margin: 0 11px;
    min-height: 1px;
}
.updater-card-body {
    padding: 18px 14px 16px 14px;
}
.updater-logo {
    border-radius: 14px;
}
.updater-title {
    font-size: 1.05em;
    font-weight: 700;
    margin-top: 2px;
}
.updater-check-btn {
    border-radius: 8px;
    padding: 6px 14px;
    font-size: 0.9em;
    font-weight: 600;
    background-color: alpha(@window_fg_color, 0.08);
    background-image: none;
    border: 1px solid alpha(@window_fg_color, 0.08);
    box-shadow: none;
}
.updater-check-btn:hover {
    background-color: alpha(@window_fg_color, 0.13);
}
.updater-check-btn:active {
    background-color: alpha(@window_fg_color, 0.18);
}
.updater-check-btn.updater-accent-btn {
    background-color: @accent_bg_color;
    color: @accent_fg_color;
    border-color: transparent;
}
.updater-check-btn.updater-accent-btn:hover {
    background-color: shade(@accent_bg_color, 1.08);
}
.updater-check-btn.updater-accent-btn:active {
    background-color: shade(@accent_bg_color, 0.94);
}
.updater-check-btn.updater-accent-btn:disabled {
    opacity: 0.92;
}
switch {
    min-width: 44px;
    min-height: 22px;
    padding: 0;
    border: none;
    border-radius: 9999px;
    background-color: alpha(@window_fg_color, 0.16);
    background-image: none;
    box-shadow: inset 0 1px 2px alpha(black, 0.10);
    color: transparent;
    transition: background-color 180ms ease, box-shadow 180ms ease;
}
switch:hover {
    background-color: alpha(@window_fg_color, 0.22);
}
switch:checked {
    background-color: @accent_bg_color;
    box-shadow: inset 0 1px 2px alpha(black, 0.12);
}
switch:checked:hover {
    background-color: shade(@accent_bg_color, 1.06);
}
switch:disabled {
    opacity: 0.45;
}
switch:focus-visible {
    outline: 2px solid alpha(@accent_bg_color, 0.6);
    outline-offset: 2px;
}
switch > slider {
    min-width: 20px;
    min-height: 18px;
    margin: 2px -4px 2px 2px;
    padding: 0;
    border: none;
    border-radius: 9999px;
    background-color: #ffffff;
    background-image: none;
    box-shadow: 0 1px 3px alpha(black, 0.24), 0 0 0 0.5px alpha(black, 0.06);
    transition: all 180ms cubic-bezier(0.25, 0.8, 0.25, 1);
}
switch:checked > slider {
    margin: 2px 2px 2px -4px;
}
switch:active > slider {
    background-color: #f4f4f6;
    box-shadow: 0 1px 2px alpha(black, 0.20), 0 0 0 0.5px alpha(black, 0.06);
}
switch:disabled > slider {
    box-shadow: 0 1px 2px alpha(black, 0.14);
}
.history-list-fade {
    background-image: linear-gradient(to top, @window_bg_color 0%, alpha(@window_bg_color, 0.0) 100%);
    transition: opacity 150ms ease;
}
.popup-title {
    font-weight: 600;
    font-size: 0.92em;
}
.popup-url {
    font-size: 0.78em;
}
popover.popover-anim > contents {
    transform-origin: top center;
    transform: scale(0.92) translateY(-6px);
    transition: transform 180ms cubic-bezier(0.22, 1.2, 0.36, 1.0);
}
popover.popover-anim.popover-anim-open > contents {
    transform: scale(1) translateY(0);
}
popover.popover-anim.popover-anim-closing > contents {
    transform: scale(0.94) translateY(-4px);
    transition: transform 110ms cubic-bezier(0.4, 0.0, 1.0, 1.0);
}
.find-bar {
    background-color: @window_bg_color;
    border: 1px solid alpha(@window_fg_color, 0.16);
    border-radius: 12px;
    padding: 4px;
    box-shadow: 0 6px 20px alpha(black, 0.28), 0 1px 4px alpha(black, 0.14);
}
.find-bar-entry,
.find-bar-entry:focus-within {
    background: none;
    background-color: transparent;
    box-shadow: none;
    outline: none;
    border: none;
    border-radius: 8px;
    padding: 2px 4px;
    min-height: 26px;
}
.find-bar-count {
    font-size: 0.84em;
    font-weight: 500;
    font-variant-numeric: tabular-nums;
    opacity: 0.68;
    min-width: 32px;
}
.find-bar-count.no-matches {
    color: @error_color;
    opacity: 0.95;
}
.find-bar-sep {
    opacity: 0.3;
    margin-left: 2px;
    margin-right: 2px;
}
.find-bar-btn {
    padding: 3px;
    min-width: 26px;
    min-height: 26px;
    border-radius: 8px;
    background-color: transparent;
    border: none;
    box-shadow: none;
}
.find-bar-btn:hover {
    background-color: alpha(@window_fg_color, 0.10);
}
.find-bar-btn:active {
    background-color: alpha(@window_fg_color, 0.16);
}
.find-bar-btn:disabled {
    opacity: 0.35;
}
.screenshot-toolbar {
    background-color: @window_bg_color;
    border: 1px solid alpha(@window_fg_color, 0.06);
    border-radius: 14px;
    padding: 6px;
    box-shadow: 0 10px 28px alpha(black, 0.42), 0 2px 6px alpha(black, 0.22);
}
.screenshot-action-btn {
    padding: 7px 14px;
    border-radius: 10px;
    border: none;
    background-image: none;
    box-shadow: none;
    font-weight: 600;
    font-size: 0.92em;
    transition: background-color 140ms ease;
}
.screenshot-primary-btn {
    background-color: @accent_bg_color;
    color: @accent_fg_color;
}
.screenshot-primary-btn:hover {
    background-color: shade(@accent_bg_color, 1.12);
}
.screenshot-primary-btn:active {
    background-color: shade(@accent_bg_color, 0.92);
}
.screenshot-secondary-btn {
    background-color: alpha(@window_fg_color, 0.08);
    color: @window_fg_color;
}
.screenshot-secondary-btn:hover {
    background-color: alpha(@window_fg_color, 0.14);
}
.screenshot-secondary-btn:active {
    background-color: alpha(@window_fg_color, 0.20);
}
.screenshot-sep {
    background-color: alpha(@window_fg_color, 0.14);
    margin-left: 2px;
    margin-right: 2px;
}
.screenshot-cancel-btn {
    min-width: 30px;
    min-height: 30px;
    padding: 0 6px;
    border-radius: 9px;
    background: none;
    border: none;
    box-shadow: none;
}
.screenshot-cancel-btn:hover {
    background-color: alpha(@window_fg_color, 0.12);
}
.screenshot-cancel-btn:active {
    background-color: alpha(@window_fg_color, 0.18);
}
";

type OpenUrlCallback = Rc<RefCell<Option<Rc<dyn Fn(&str)>>>>;
type OpenLibraryCallback = Rc<RefCell<Option<Rc<dyn Fn(LibrarySection)>>>>;
type LibraryOpenChangedCallback = Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>;
type LayoutChangedCallback = Rc<RefCell<Option<Rc<dyn Fn(TabLayoutMode)>>>>;
type ToggleCompactCallback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type NewTabCallback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type NewPrivateTabCallback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type SuggestionActivateCallback = Rc<RefCell<Option<Rc<dyn Fn(&Suggestion)>>>>;
type OpenInspectorCallback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type FindInPageCallback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type ToggleBookmarkCallback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type ScreenshotCallback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type PrintCallback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type FindQueryCallback = Rc<RefCell<Option<Rc<dyn Fn(&str)>>>>;
type FindActionCallback = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// Enables or disables a named WebKitGTK runtime feature flag.
fn set_webkit_feature_enabled(settings: &WebKitSettings, identifier: &str, enabled: bool) {
    let Some(features) = WebKitSettings::all_features() else {
        return;
    };
    for idx in 0..features.length() {
        if let Some(feature) = features.get(idx)
            && feature.identifier().as_deref() == Some(identifier)
        {
            settings.set_feature_enabled(&feature, enabled);
            return;
        }
    }
}

/// Applies hardware-acceleration and 3D/WebGL performance settings to `WebKitSettings`.
pub fn apply_webkit_graphics_settings(settings: &WebKitSettings) {
    settings.set_hardware_acceleration_policy(webkit6::HardwareAccelerationPolicy::Always);
    settings.set_enable_webgl(true);
    settings.set_enable_smooth_scrolling(true);
    set_webkit_feature_enabled(settings, "ForceWebGLUsesLowPower", false);
    set_webkit_feature_enabled(settings, "AllowWebGLInWorkers", true);
    set_webkit_feature_enabled(settings, "ForceCompositingMode", true);
    set_webkit_feature_enabled(settings, "AcceleratedCompositingForFixedPosition", true);
}

#[derive(Clone)]
pub struct BrowserWindow {
    window: ApplicationWindow,
    db: Database,
    is_private: bool,
    ephemeral_session: Option<webkit6::NetworkSession>,
    adblock: AdblockManager,
    updater: UpdateManager,
    app_settings: Rc<RefCell<AppSettings>>,
    webkit_settings: WebKitSettings,
    header_bar: HeaderBar,
    tab_bar_row: GtkBox,
    tab_strip: GtkBox,
    tab_sidebar: TabSidebar,
    window_controls_revealer: Revealer,
    window_overlay: Overlay,
    download_anim_layer: Fixed,
    last_mouse_pos: Rc<Cell<Option<(f64, f64)>>>,
    stack: Stack,
    library_sidebar: LibrarySidebar,
    back_btn: Button,
    forward_btn: Button,
    reload_btn: Button,
    new_tab_btn: Button,
    sidebar_btn: Button,
    downloads_btn: Button,
    download_manager: DownloadManager,
    downloads_popover: DownloadsPopover,
    more_options_btn: Button,
    more_options_popover: MoreOptionsPopover,
    permission_prompt: PermissionPromptPopover,
    find_bar: FindBar,
    screenshot_overlay: ScreenshotOverlay,
    url_entry: Entry,
    url_overlay: Overlay,
    zoom_btn: Button,
    url_box: GtkBox,
    autocomplete: AutocompletePopup,
    suppress_autocomplete: Rc<Cell<bool>>,
    autocomplete_req_id: Rc<Cell<u64>>,
    progress_bar: ProgressBar,
    tabs: Rc<RefCell<Vec<BrowserTab>>>,
    closed_tabs: Rc<RefCell<Vec<(String, f64, f64)>>>,
    active_tab_id: Rc<Cell<Option<u64>>>,
    next_tab_id: Rc<Cell<u64>>,
    saved_window_width: Rc<Cell<i32>>,
    saved_window_height: Rc<Cell<i32>>,
    saved_window_maximized: Rc<Cell<bool>>,
}

impl BrowserWindow {
    pub fn new(
        app: &Application,
        db: Database,
        initial_settings: AppSettings,
        updater: UpdateManager,
    ) -> Self {
        let allowlist = db.load_adblock_allowlist().unwrap_or_else(|err| {
            eprintln!("Failed to load adblock allowlist: {err}");
            Vec::new()
        });
        let adblock = AdblockManager::new(initial_settings.enable_adblock, allowlist);
        Self::new_with_mode(app, db, initial_settings, adblock, updater, false)
    }

    pub fn new_private(
        app: &Application,
        initial_settings: AppSettings,
        adblock: AdblockManager,
        updater: UpdateManager,
    ) -> Self {
        let memory_db =
            Database::open_in_memory().expect("Failed to open in-memory database for private window");
        Self::new_with_mode(app, memory_db, initial_settings, adblock, updater, true)
    }

    fn new_with_mode(
        app: &Application,
        db: Database,
        initial_settings: AppSettings,
        adblock: AdblockManager,
        updater: UpdateManager,
        is_private: bool,
    ) -> Self {
        Self::install_css();
        apply_theme(initial_settings.theme);
        let ephemeral_session = if is_private {
            let session = webkit6::NetworkSession::new_ephemeral();
            session.set_itp_enabled(initial_settings.enable_itp);
            if let Some(dm) = session.website_data_manager() {
                dm.set_favicons_enabled(false);
            }
            Some(session)
        } else {
            None
        };
        let download_manager = match &ephemeral_session {
            Some(session) => DownloadManager::new_for_session(db.clone(), session),
            None => DownloadManager::new(db.clone()),
        };

        let saved_window_width = Rc::new(Cell::new(initial_settings.window_width.max(320)));
        let saved_window_height = Rc::new(Cell::new(initial_settings.window_height.max(240)));
        let saved_window_maximized = Rc::new(Cell::new(initial_settings.window_maximized));

        let window = ApplicationWindow::builder()
            .application(app)
            .title(if is_private {
                "Broski (Private)"
            } else {
                "Broski"
            })
            .default_width(saved_window_width.get())
            .default_height(saved_window_height.get())
            .build();
        if is_private {
            ensure_private_css_installed();
            window.add_css_class("private-window");
        }
        if saved_window_maximized.get() {
            window.maximize();
        }
        let blur_controller = BlurController::new(&window, initial_settings.enable_blur);

        let webkit_settings = WebKitSettings::new();
        webkit_settings.set_enable_javascript(initial_settings.enable_javascript);
        webkit_settings.set_enable_developer_extras(initial_settings.enable_developer_extras);
        webkit_settings.set_enable_media_stream(true);
        webkit_settings.set_enable_webrtc(true);
        webkit_settings.set_enable_page_cache(!initial_settings.memory_saver);
        apply_webkit_graphics_settings(&webkit_settings);

        if !is_private
            && let Some(session) = webkit6::NetworkSession::default()
        {
            session.set_itp_enabled(initial_settings.enable_itp);
            if let Some(data_manager) = session.website_data_manager() {
                data_manager.set_favicons_enabled(true);
            }
            if let Some(cookie_manager) = session.cookie_manager() {
                let data_dir = glib::user_data_dir().join("broski");
                if let Err(err) = std::fs::create_dir_all(&data_dir) {
                    eprintln!(
                        "Failed to create cookie storage directory {}: {err}",
                        data_dir.display()
                    );
                }
                let cookie_file = data_dir.join("cookies.sqlite");
                if let Some(cookie_path) = cookie_file.to_str() {
                    cookie_manager.set_persistent_storage(
                        cookie_path,
                        webkit6::CookiePersistentStorage::Sqlite,
                    );
                }
            }
        }

        // 1. Integrated Titlebar + Top Toolbar (Safari-style)
        let header_bar = HeaderBar::new();
        header_bar.set_show_title_buttons(true);
        header_bar.set_decoration_layout(Some(":minimize,maximize,close"));
        window.set_titlebar(Some(&header_bar));

        let back_btn = Button::from_icon_name("go-previous-symbolic");
        back_btn.set_tooltip_text(Some("Back (Alt+Left)"));
        back_btn.set_sensitive(false);

        let forward_btn = Button::from_icon_name("go-next-symbolic");
        forward_btn.set_tooltip_text(Some("Forward (Alt+Right)"));
        forward_btn.set_sensitive(false);

        let reload_btn = Button::from_icon_name("view-refresh-symbolic");
        reload_btn.set_tooltip_text(Some("Reload (Ctrl+R)"));

        let new_tab_btn = Button::from_icon_name("list-add-symbolic");
        new_tab_btn.set_tooltip_text(Some("New Tab (Ctrl+T)"));

        let sidebar_btn = Button::from_icon_name("preferences-other-symbolic");
        sidebar_btn.set_tooltip_text(Some("Toggle Library (History, Bookmarks, Downloads, Settings)"));

        let downloads_btn = Button::from_icon_name("folder-download-symbolic");
        downloads_btn.set_tooltip_text(Some("Downloads"));
        downloads_btn.set_visible(download_manager.has_downloads());

        // Centered, non-full-width search/URL bar
        let url_entry = Entry::new();
        url_entry.set_width_chars(44);
        url_entry.set_max_width_chars(56);
        url_entry.set_hexpand(false);
        url_entry.set_placeholder_text(Some("Search or enter website name"));

        // 2. Full-width tab strip directly below the top bar (Horizontal mode)
        let tab_bar_row = GtkBox::new(Orientation::Horizontal, 4);
        tab_bar_row.add_css_class("tab-strip-row");

        let tab_strip = GtkBox::new(Orientation::Horizontal, 0);
        tab_strip.set_homogeneous(true);
        tab_strip.set_hexpand(true);
        tab_strip.set_overflow(Overflow::Hidden);

        // 3. Thin load progress bar overlaid at the bottom of the URL bar
        let progress_bar = ProgressBar::new();
        progress_bar.set_valign(Align::End);
        progress_bar.set_halign(Align::Fill);
        progress_bar.set_hexpand(true);
        progress_bar.set_can_target(false);
        progress_bar.set_visible(false);
        progress_bar.add_css_class("url-progress-bar");

        let zoom_btn = Button::new();
        zoom_btn.set_valign(Align::Center);
        zoom_btn.set_focus_on_click(false);
        zoom_btn.set_can_focus(false);
        zoom_btn.set_visible(false);
        zoom_btn.set_tooltip_text(Some("Reset zoom to 100% (Ctrl+0)"));
        zoom_btn.add_css_class("url-zoom-btn");

        let more_options_btn = Button::from_icon_name("view-more-symbolic");
        more_options_btn.set_has_frame(false);
        more_options_btn.set_valign(Align::Center);
        more_options_btn.set_focus_on_click(false);
        more_options_btn.set_can_focus(false);
        more_options_btn.set_tooltip_text(Some("Page Options"));
        more_options_btn.add_css_class("url-options-btn");

        let url_end_box = GtkBox::new(Orientation::Horizontal, 4);
        url_end_box.set_halign(Align::End);
        url_end_box.set_valign(Align::Center);
        url_end_box.set_margin_end(5);
        url_end_box.append(&zoom_btn);
        url_end_box.append(&more_options_btn);

        let url_overlay = Overlay::new();
        url_overlay.set_overflow(Overflow::Hidden);
        url_overlay.add_css_class("url-overlay");
        url_overlay.set_child(Some(&url_entry));
        url_overlay.add_overlay(&progress_bar);
        url_overlay.add_overlay(&url_end_box);

        let url_box = GtkBox::new(Orientation::Horizontal, 0);
        url_box.append(&url_overlay);

        let suggestion_cb: SuggestionActivateCallback = Rc::new(RefCell::new(None));
        let autocomplete = AutocompletePopup::new(&url_box, &url_entry, {
            let suggestion_cb = suggestion_cb.clone();
            Rc::new(move |suggestion| {
                if let Some(cb) = suggestion_cb.borrow().as_ref() {
                    cb(suggestion);
                }
            })
        });

        // 4. Main content area: [ LibraryRail | TabSidebar (or HorizontalLibrary) | (ProgressBar + WebView Stack) ]
        let stack = Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        stack.set_overflow(Overflow::Hidden);
        stack.add_css_class("webview-stack");
        stack.set_margin_top(8);
        stack.set_margin_bottom(8);
        stack.set_margin_start(8);
        stack.set_margin_end(8);

        let initial_layout = initial_settings.tab_layout;
        let app_settings = Rc::new(RefCell::new(initial_settings));

        // Temporary placeholder callbacks; replaced once BrowserWindow is constructed
        let open_url_cb: OpenUrlCallback = Rc::new(RefCell::new(None));
        let open_library_cb: OpenLibraryCallback = Rc::new(RefCell::new(None));
        let library_open_changed_cb: LibraryOpenChangedCallback = Rc::new(RefCell::new(None));
        let layout_changed_cb: LayoutChangedCallback = Rc::new(RefCell::new(None));
        let toggle_compact_cb: ToggleCompactCallback = Rc::new(RefCell::new(None));
        let new_tab_cb: NewTabCallback = Rc::new(RefCell::new(None));
        let new_private_tab_cb: NewPrivateTabCallback = Rc::new(RefCell::new(None));
        let open_inspector_cb: OpenInspectorCallback = Rc::new(RefCell::new(None));
        let find_in_page_cb: FindInPageCallback = Rc::new(RefCell::new(None));
        let toggle_bookmark_cb: ToggleBookmarkCallback = Rc::new(RefCell::new(None));
        let screenshot_cb: ScreenshotCallback = Rc::new(RefCell::new(None));
        let print_cb: PrintCallback = Rc::new(RefCell::new(None));
        let toggle_site_adblock_cb: Rc<RefCell<Option<Rc<dyn Fn(&str, bool)>>>> =
            Rc::new(RefCell::new(None));
        let find_query_cb: FindQueryCallback = Rc::new(RefCell::new(None));
        let find_next_cb: FindActionCallback = Rc::new(RefCell::new(None));
        let find_prev_cb: FindActionCallback = Rc::new(RefCell::new(None));
        let find_close_cb: FindActionCallback = Rc::new(RefCell::new(None));

        let more_options_popover = MoreOptionsPopover::new(
            {
                let open_inspector_cb = open_inspector_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = open_inspector_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
            {
                let find_in_page_cb = find_in_page_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = find_in_page_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
            {
                let toggle_bookmark_cb = toggle_bookmark_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = toggle_bookmark_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
            {
                let screenshot_cb = screenshot_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = screenshot_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
            {
                let print_cb = print_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = print_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
            {
                let db = db.clone();
                Rc::new(move |origin, kind, decision| {
                    let res = match decision {
                        PermissionDecision::Ask => {
                            db.delete_site_permission(origin, kind.as_str())
                        }
                        PermissionDecision::Allow | PermissionDecision::Deny => {
                            db.set_site_permission(origin, kind.as_str(), decision.as_str())
                        }
                    };
                    if let Err(err) = res {
                        eprintln!("Failed to save site permission: {err}");
                    }
                })
            },
            {
                let toggle_site_adblock_cb = toggle_site_adblock_cb.clone();
                Rc::new(move |host, blocking_on| {
                    if let Some(cb) = toggle_site_adblock_cb.borrow().as_ref() {
                        cb(host, blocking_on);
                    }
                })
            },
        );

        let permission_prompt = PermissionPromptPopover::new(is_private, {
            let db = db.clone();
            Rc::new(move |origin, kinds, decision, remember| {
                if !remember || origin == "This site" {
                    return;
                }
                for kind in kinds {
                    if let Err(err) =
                        db.set_site_permission(origin, kind.as_str(), decision.as_str())
                    {
                        eprintln!("Failed to persist site permission: {err}");
                    }
                }
            })
        });

        let find_bar = FindBar::new(
            {
                let find_query_cb = find_query_cb.clone();
                Rc::new(move |query| {
                    if let Some(cb) = find_query_cb.borrow().as_ref() {
                        cb(query);
                    }
                })
            },
            {
                let find_next_cb = find_next_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = find_next_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
            {
                let find_prev_cb = find_prev_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = find_prev_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
            {
                let find_close_cb = find_close_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = find_close_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
        );

        let downloads_popover = DownloadsPopover::new(download_manager.clone(), {
            let open_library_cb = open_library_cb.clone();
            Rc::new(move || {
                if let Some(cb) = open_library_cb.borrow().as_ref() {
                    cb(LibrarySection::Downloads);
                }
            })
        });

        let library_sidebar = LibrarySidebar::new(
            db.clone(),
            download_manager.clone(),
            app_settings.clone(),
            webkit_settings.clone(),
            adblock.clone(),
            updater.clone(),
            app.clone(),
            is_private,
            {
                let open_url_cb = open_url_cb.clone();
                Rc::new(move |url| {
                    if let Some(cb) = open_url_cb.borrow().as_ref() {
                        cb(url);
                    }
                })
            },
            {
                let layout_changed_cb = layout_changed_cb.clone();
                Rc::new(move |mode| {
                    if let Some(cb) = layout_changed_cb.borrow().as_ref() {
                        cb(mode);
                    }
                })
            },
            {
                let blur_controller = blur_controller.clone();
                Rc::new(move |enabled| {
                    blur_controller.set_enabled(enabled);
                })
            },
            {
                let session_opt = ephemeral_session.clone();
                Rc::new(move |enabled| {
                    if let Some(session) = session_opt
                        .clone()
                        .or_else(webkit6::NetworkSession::default)
                    {
                        session.set_itp_enabled(enabled);
                    }
                })
            },
            {
                let library_open_changed_cb = library_open_changed_cb.clone();
                Rc::new(move |is_open| {
                    if let Some(cb) = library_open_changed_cb.borrow().as_ref() {
                        cb(is_open);
                    }
                })
            },
        );

        let tab_sidebar = TabSidebar::new(
            {
                let toggle_compact_cb = toggle_compact_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = toggle_compact_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
            {
                let new_tab_cb = new_tab_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = new_tab_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
            {
                let new_private_tab_cb = new_private_tab_cb.clone();
                Rc::new(move || {
                    if let Some(cb) = new_private_tab_cb.borrow().as_ref() {
                        cb();
                    }
                })
            },
        );

        let screenshot_overlay = ScreenshotOverlay::new();

        let content_overlay = Overlay::new();
        content_overlay.set_hexpand(true);
        content_overlay.set_vexpand(true);
        content_overlay.set_child(Some(&stack));
        content_overlay.add_overlay(&find_bar.revealer);
        content_overlay.add_overlay(&screenshot_overlay.root);

        let content_row = GtkBox::new(Orientation::Horizontal, 0);
        content_row.set_hexpand(true);
        content_row.set_vexpand(true);
        content_row.append(&library_sidebar.rail_revealer);
        content_row.append(&library_sidebar.horizontal_revealer);
        content_row.append(&tab_sidebar.root);
        content_row.append(&content_overlay);

        // Full-width top bar revealed when hovering the top 8px of the chrome;
        // expands top padding across the entire window, shows controls, and acts as a drag handle.
        let window_controls = WindowControls::new(PackType::End);
        window_controls.set_decoration_layout(Some(":minimize,maximize,close"));

        let controls_spacer = GtkBox::new(Orientation::Horizontal, 0);
        controls_spacer.set_hexpand(true);

        let controls_bar = GtkBox::new(Orientation::Horizontal, 0);
        controls_bar.set_hexpand(true);
        controls_bar.add_css_class("top-window-controls");
        controls_bar.append(&controls_spacer);
        controls_bar.append(&window_controls);

        let controls_handle = WindowHandle::new();
        controls_handle.set_hexpand(true);
        controls_handle.set_child(Some(&controls_bar));

        let window_controls_revealer = Revealer::new();
        window_controls_revealer.set_transition_type(RevealerTransitionType::SlideDown);
        window_controls_revealer.set_transition_duration(220);
        window_controls_revealer.set_halign(Align::Fill);
        window_controls_revealer.set_hexpand(true);
        window_controls_revealer.set_valign(Align::Start);
        window_controls_revealer.set_reveal_child(false);
        window_controls_revealer.set_visible(false);
        window_controls_revealer.set_child(Some(&controls_handle));

        window_controls_revealer.connect_child_revealed_notify(|r| {
            if !r.reveals_child() && !r.is_child_revealed() {
                r.set_visible(false);
            }
        });

        let root = GtkBox::new(Orientation::Vertical, 0);
        root.append(&window_controls_revealer);
        root.append(&tab_bar_row);
        root.append(&content_row);

        let hovering_controls = Rc::new(Cell::new(false));
        let drag_active = Rc::new(Cell::new(false));

        let handle_click = GestureClick::new();
        handle_click.set_button(1);
        handle_click.set_propagation_phase(PropagationPhase::Capture);
        {
            let drag_active = drag_active.clone();
            handle_click.connect_pressed(move |_, _, _, _| {
                drag_active.set(true);
            });
        }
        {
            let drag_active = drag_active.clone();
            handle_click.connect_released(move |_, _, _, _| {
                drag_active.set(false);
            });
        }
        controls_handle.add_controller(handle_click);

        let controls_motion = EventControllerMotion::new();
        {
            let hovering_controls = hovering_controls.clone();
            let drag_active = drag_active.clone();
            controls_motion.connect_enter(move |_, _, _| {
                hovering_controls.set(true);
                drag_active.set(false);
            });
        }
        {
            let hovering_controls = hovering_controls.clone();
            let drag_active = drag_active.clone();
            let revealer_weak = window_controls_revealer.downgrade();
            controls_motion.connect_leave(move |_| {
                hovering_controls.set(false);
                if !drag_active.get()
                    && let Some(r) = revealer_weak.upgrade()
                {
                    r.set_reveal_child(false);
                }
            });
        }
        window_controls_revealer.add_controller(controls_motion);

        let root_motion = EventControllerMotion::new();
        root_motion.set_propagation_phase(PropagationPhase::Capture);
        {
            let drag_active = drag_active.clone();
            root_motion.connect_enter(move |_, _, _| {
                drag_active.set(false);
            });
        }
        {
            let hovering_controls = hovering_controls.clone();
            let drag_active = drag_active.clone();
            let revealer_weak = window_controls_revealer.downgrade();
            let root_weak = root.downgrade();
            let stack_weak = stack.downgrade();
            let window_weak = window.downgrade();
            let app_settings = app_settings.clone();
            root_motion.connect_motion(move |_, x, y| {
                drag_active.set(false);
                if window_weak.upgrade().is_some_and(|w| w.is_fullscreen()) {
                    return;
                }
                if app_settings.borrow().tab_layout != TabLayoutMode::Vertical {
                    return;
                }
                if let Some(r) = revealer_weak.upgrade() {
                    let in_webview_top_padding =
                        if let (Some(root_w), Some(stack_w)) =
                            (root_weak.upgrade(), stack_weak.upgrade())
                        {
                            stack_w.compute_bounds(&root_w).is_some_and(|bounds| {
                                let left =
                                    f64::from(bounds.x()) - f64::from(stack_w.margin_start());
                                let right = f64::from(bounds.x() + bounds.width())
                                    + f64::from(stack_w.margin_end());
                                y <= 8.0 && x >= left && x <= right
                            })
                        } else {
                            false
                        };

                    if in_webview_top_padding {
                        r.set_visible(true);
                        r.set_reveal_child(true);
                    } else if !hovering_controls.get() && r.reveals_child() {
                        let hide_threshold = if r.is_child_revealed() {
                            (r.height() as f64).max(12.0)
                        } else {
                            44.0
                        };
                        if y > hide_threshold {
                            r.set_reveal_child(false);
                        }
                    }
                }
            });
        }
        {
            let hovering_controls = hovering_controls.clone();
            let drag_active = drag_active.clone();
            let revealer_weak = window_controls_revealer.downgrade();
            root_motion.connect_leave(move |_| {
                if !drag_active.get()
                    && !hovering_controls.get()
                    && let Some(r) = revealer_weak.upgrade()
                {
                    r.set_reveal_child(false);
                }
            });
        }
        root.add_controller(root_motion);

        {
            let drag_active = drag_active.clone();
            let hovering_controls = hovering_controls.clone();
            let revealer_weak = window_controls_revealer.downgrade();
            window.connect_is_active_notify(move |w| {
                if !w.is_active() {
                    drag_active.set(false);
                    if !hovering_controls.get()
                        && let Some(r) = revealer_weak.upgrade()
                    {
                        r.set_reveal_child(false);
                    }
                }
            });
        }

        let download_anim_layer = Fixed::new();
        download_anim_layer.set_halign(Align::Fill);
        download_anim_layer.set_valign(Align::Fill);
        download_anim_layer.set_can_target(false);
        download_anim_layer.set_visible(false);

        let window_overlay = Overlay::new();
        window_overlay.set_hexpand(true);
        window_overlay.set_vexpand(true);
        window_overlay.set_child(Some(&root));
        window_overlay.add_overlay(&download_anim_layer);
        window_overlay.set_measure_overlay(&download_anim_layer, false);
        window_overlay.set_clip_overlay(&download_anim_layer, false);

        let last_mouse_pos: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));
        let mouse_tracker = EventControllerMotion::new();
        mouse_tracker.set_propagation_phase(PropagationPhase::Capture);
        {
            let pos = last_mouse_pos.clone();
            mouse_tracker.connect_enter(move |_, x, y| {
                pos.set(Some((x, y)));
            });
        }
        {
            let pos = last_mouse_pos.clone();
            mouse_tracker.connect_motion(move |_, x, y| {
                pos.set(Some((x, y)));
            });
        }
        window_overlay.add_controller(mouse_tracker);

        window.set_child(Some(&window_overlay));

        let browser = Self {
            window,
            db,
            is_private,
            ephemeral_session,
            adblock,
            updater,
            app_settings,
            webkit_settings,
            header_bar,
            tab_bar_row,
            tab_strip,
            tab_sidebar,
            window_controls_revealer,
            window_overlay,
            download_anim_layer,
            last_mouse_pos,
            stack,
            library_sidebar,
            back_btn,
            forward_btn,
            reload_btn,
            new_tab_btn,
            sidebar_btn,
            downloads_btn,
            download_manager,
            downloads_popover,
            more_options_btn,
            more_options_popover,
            permission_prompt,
            find_bar,
            screenshot_overlay,
            url_entry,
            url_overlay,
            zoom_btn,
            url_box,
            autocomplete,
            suppress_autocomplete: Rc::new(Cell::new(false)),
            autocomplete_req_id: Rc::new(Cell::new(0)),
            progress_bar,
            tabs: Rc::new(RefCell::new(Vec::new())),
            closed_tabs: Rc::new(RefCell::new(Vec::new())),
            active_tab_id: Rc::new(Cell::new(None)),
            next_tab_id: Rc::new(Cell::new(1)),
            saved_window_width,
            saved_window_height,
            saved_window_maximized,
        };

        {
            let b = browser.clone();
            *open_url_cb.borrow_mut() = Some(Rc::new(move |url| b.open_tab(url)));
        }
        {
            let b = browser.clone();
            *open_library_cb.borrow_mut() = Some(Rc::new(move |section| {
                b.library_sidebar.open_section(section);
            }));
        }
        {
            let b = browser.clone();
            *library_open_changed_cb.borrow_mut() = Some(Rc::new(move |is_open| {
                b.tab_sidebar.set_library_mode(is_open);
                b.sidebar_btn.set_visible(!is_open);
                if is_open {
                    b.autocomplete.hide();
                    if b.app_settings.borrow().tab_layout == TabLayoutMode::Vertical
                        && b.tab_sidebar.is_compact()
                    {
                        b.toggle_compact_sidebar();
                    }
                }
            }));
        }
        {
            let b = browser.clone();
            *layout_changed_cb.borrow_mut() = Some(Rc::new(move |mode| b.apply_tab_layout(mode)));
        }
        {
            let b = browser.clone();
            *toggle_compact_cb.borrow_mut() = Some(Rc::new(move || b.toggle_compact_sidebar()));
        }
        {
            let b = browser.clone();
            *new_tab_cb.borrow_mut() = Some(Rc::new(move || {
                let home = b.app_settings.borrow().homepage.clone();
                b.open_tab(&home);
            }));
        }
        {
            let b = browser.clone();
            *new_private_tab_cb.borrow_mut() = Some(Rc::new(move || {
                b.open_private_window();
            }));
        }
        {
            let b = browser.clone();
            *suggestion_cb.borrow_mut() = Some(Rc::new(move |suggestion| {
                b.activate_suggestion(suggestion);
            }));
        }
        {
            let b = browser.clone();
            *open_inspector_cb.borrow_mut() = Some(Rc::new(move || {
                b.with_active_tab(|t| t.open_inspector());
            }));
        }
        {
            let b = browser.clone();
            *toggle_site_adblock_cb.borrow_mut() = Some(Rc::new(move |host, blocking_on| {
                let allowed = !blocking_on;
                if !b.is_private
                    && let Err(err) = b.db.set_adblock_site_allowed(host, allowed)
                {
                    eprintln!("Failed to save adblock allowlist entry for {host}: {err}");
                }
                b.adblock.set_site_allowed(host, allowed);
                b.with_active_tab(|t| {
                    t.sync_adblock();
                    t.reload();
                });
            }));
        }
        {
            let b = browser.clone();
            browser.adblock.connect_filters_changed(move || {
                for tab in b.tabs.borrow().iter() {
                    tab.sync_adblock();
                }
            });
        }
        {
            let b = browser.clone();
            *find_in_page_cb.borrow_mut() = Some(Rc::new(move || {
                b.open_find_bar();
            }));
        }
        {
            let b = browser.clone();
            *toggle_bookmark_cb.borrow_mut() = Some(Rc::new(move || {
                b.toggle_active_bookmark();
            }));
        }
        {
            let b = browser.clone();
            *screenshot_cb.borrow_mut() = Some(Rc::new(move || {
                b.open_screenshot_overlay();
            }));
        }
        {
            let b = browser.clone();
            *print_cb.borrow_mut() = Some(Rc::new(move || {
                b.with_active_tab(|t| t.print(&b.window));
            }));
        }
        {
            let b = browser.clone();
            *find_query_cb.borrow_mut() = Some(Rc::new(move |query| {
                b.update_find_query(query);
            }));
        }
        {
            let b = browser.clone();
            *find_next_cb.borrow_mut() = Some(Rc::new(move || {
                b.with_active_tab(|t| t.find_next());
            }));
        }
        {
            let b = browser.clone();
            *find_prev_cb.borrow_mut() = Some(Rc::new(move || {
                b.with_active_tab(|t| t.find_previous());
            }));
        }
        {
            let b = browser.clone();
            *find_close_cb.borrow_mut() = Some(Rc::new(move || {
                b.close_find_bar();
            }));
        }

        browser.apply_tab_layout(initial_layout);
        browser.wire_controls();
        browser.register_actions();
        browser
    }

    pub fn present(&self) {
        self.window.present();
        apply_theme(self.app_settings.borrow().theme);
    }

    pub fn open_homepage(&self) {
        let homepage = self.app_settings.borrow().homepage.clone();
        self.open_tab(&homepage);
    }

    pub fn open_initial_tabs(&self) {
        if !self.is_private && self.app_settings.borrow().session_restore {
            let saved: Vec<SessionTab> = self
                .db
                .load_session_tabs()
                .unwrap_or_default()
                .into_iter()
                .filter(|e| !e.url.is_empty())
                .collect();
            if !saved.is_empty() {
                let active_idx = saved
                    .iter()
                    .position(|e| e.is_active)
                    .unwrap_or(saved.len() - 1);
                let mut active_id_to_select = None;
                for (idx, entry) in saved.into_iter().enumerate() {
                    let id = if idx == active_idx {
                        self.open_tab_with_scroll(&entry.url, entry.scroll_x, entry.scroll_y)
                    } else {
                        self.open_unloaded_tab(
                            &entry.url,
                            &entry.title,
                            entry.scroll_x,
                            entry.scroll_y,
                        )
                    };
                    if idx == active_idx {
                        active_id_to_select = Some(id);
                    }
                }
                if let Some(target_id) = active_id_to_select {
                    self.activate_tab(target_id);
                }
                return;
            }
        }
        self.open_homepage();
    }

    fn persist_session(&self) {
        if self.is_private {
            return;
        }
        if self.app_settings.borrow().session_restore {
            let active_id = self.active_tab_id.get();
            let session_tabs: Vec<SessionTab> = self
                .tabs
                .borrow()
                .iter()
                .filter_map(|t| {
                    let url = t.current_uri().filter(|u| !u.is_empty())?;
                    let (scroll_x, scroll_y) = t.scroll_position();
                    Some(SessionTab {
                        url,
                        title: t.display_title(),
                        scroll_x,
                        scroll_y,
                        is_active: Some(t.id) == active_id,
                    })
                })
                .collect();
            if let Err(err) = self.db.save_session_tabs(&session_tabs) {
                eprintln!("Failed to save session tabs: {err}");
            }
        } else if let Err(err) = self.db.clear_session_tabs() {
            eprintln!("Failed to clear session tabs: {err}");
        }
    }

    fn install_css() {
        thread_local! {
            static CSS_INSTALLED: Cell<bool> = const { Cell::new(false) };
        }
        let already_installed = CSS_INSTALLED.with(|flag| {
            let was = flag.get();
            flag.set(true);
            was
        });
        if already_installed {
            return;
        }
        let provider = CssProvider::new();
        provider.load_from_string(BROWSER_CSS);
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    }

    fn detach_from_parent(widget: &impl IsA<gtk4::Widget>) {
        let w = widget.as_ref();
        if let Some(parent) = w.parent() {
            if let Ok(box_parent) = parent.clone().downcast::<GtkBox>() {
                box_parent.remove(w);
            } else if let Ok(hb_parent) = parent.downcast::<HeaderBar>() {
                hb_parent.remove(w);
            }
        }
    }

    pub fn apply_tab_layout(&self, mode: TabLayoutMode) {
        self.autocomplete.hide();
        self.downloads_popover.unparent();
        self.more_options_popover.unparent();
        self.permission_prompt.unparent();
        self.screenshot_overlay.cancel();
        let is_vertical = mode == TabLayoutMode::Vertical;
        self.library_sidebar
            .set_layout_mode(is_vertical, self.tab_sidebar.library_slot());
        if is_vertical {
            self.tab_bar_row.set_visible(false);
            self.header_bar.set_title_widget(None::<&gtk4::Widget>);
            self.header_bar.set_visible(false);
            self.url_entry.set_width_chars(12);
            self.url_entry.set_max_width_chars(0);
            self.url_entry.set_hexpand(true);
            self.url_overlay.set_hexpand(true);
            self.url_box.set_hexpand(true);
            self.tab_sidebar.attach_controls(
                &self.back_btn,
                &self.forward_btn,
                &self.reload_btn,
                &self.url_box,
                &self.tab_strip,
                &self.sidebar_btn,
                &self.downloads_btn,
            );
            self.stack.set_margin_top(8);
            self.stack.set_margin_start(if self.tab_sidebar.is_compact() {
                0
            } else {
                3
            });
            self.tab_sidebar.root.set_visible(true);
            let compact = self.tab_sidebar.is_compact();
            for tab in self.tabs.borrow().iter() {
                tab.set_layout_mode(true, compact);
            }
        } else {
            self.window_controls_revealer.set_reveal_child(false);
            self.window_controls_revealer.set_visible(false);
            self.tab_sidebar.root.set_visible(false);
            self.stack.set_margin_top(6);
            self.stack.set_margin_start(8);

            Self::detach_from_parent(&self.back_btn);
            Self::detach_from_parent(&self.forward_btn);
            Self::detach_from_parent(&self.reload_btn);
            Self::detach_from_parent(&self.new_tab_btn);
            Self::detach_from_parent(&self.url_box);
            Self::detach_from_parent(&self.sidebar_btn);
            Self::detach_from_parent(&self.downloads_btn);
            Self::detach_from_parent(&self.tab_strip);

            self.header_bar.pack_start(&self.back_btn);
            self.header_bar.pack_start(&self.forward_btn);
            self.header_bar.pack_start(&self.reload_btn);
            self.header_bar.pack_start(&self.new_tab_btn);

            self.url_entry.set_width_chars(44);
            self.url_entry.set_max_width_chars(56);
            self.url_entry.set_hexpand(false);
            self.url_overlay.set_hexpand(false);
            self.url_box.set_hexpand(false);
            self.header_bar.set_title_widget(Some(&self.url_box));

            self.header_bar.pack_end(&self.sidebar_btn);
            self.header_bar.pack_end(&self.downloads_btn);

            self.tab_strip.set_orientation(Orientation::Horizontal);
            self.tab_strip.set_homogeneous(true);
            self.tab_strip.set_spacing(4);
            self.tab_bar_row.append(&self.tab_strip);

            self.header_bar.set_visible(true);
            self.tab_bar_row.set_visible(true);

            for tab in self.tabs.borrow().iter() {
                tab.set_layout_mode(false, false);
            }
        }
        if self.window.is_fullscreen() {
            self.set_fullscreen_chrome(true);
        }
    }

    fn capture_window_geometry(&self) {
        if self.window.is_fullscreen() {
            return;
        }
        let maximized = self.window.is_maximized();
        self.saved_window_maximized.set(maximized);
        if !maximized {
            let w = self.window.width();
            let h = self.window.height();
            if w >= 320 && h >= 240 {
                self.saved_window_width.set(w);
                self.saved_window_height.set(h);
            }
        }
    }

    fn persist_window_geometry(&self) {
        self.capture_window_geometry();
        let w = self.saved_window_width.get().max(320);
        let h = self.saved_window_height.get().max(240);
        let maximized = self.saved_window_maximized.get();
        {
            let mut settings = self.app_settings.borrow_mut();
            settings.window_width = w;
            settings.window_height = h;
            settings.window_maximized = maximized;
        }
        if let Err(err) = self.db.save_window_geometry(w, h, maximized) {
            eprintln!("Failed to save window geometry: {err}");
        }
    }

    fn set_fullscreen_chrome(&self, fullscreen: bool) {
        if fullscreen {
            self.autocomplete.hide();
            self.downloads_popover.unparent();
            self.more_options_popover.unparent();
            self.permission_prompt.unparent();
            self.screenshot_overlay.cancel();
            self.window.add_css_class("fullscreen-window");
            self.stack.add_css_class("fullscreen-stack");
            self.header_bar.set_visible(false);
            self.window_controls_revealer.set_reveal_child(false);
            self.window_controls_revealer.set_visible(false);
            self.tab_bar_row.set_visible(false);
            self.tab_sidebar.root.set_visible(false);
            self.library_sidebar.set_fullscreen_hidden(true);
            self.stack.set_margin_top(0);
            self.stack.set_margin_bottom(0);
            self.stack.set_margin_start(0);
            self.stack.set_margin_end(0);
        } else {
            self.window.remove_css_class("fullscreen-window");
            self.stack.remove_css_class("fullscreen-stack");
            self.library_sidebar.set_fullscreen_hidden(false);
            self.stack.set_margin_bottom(8);
            self.stack.set_margin_end(8);
            if self.app_settings.borrow().tab_layout == TabLayoutMode::Vertical {
                self.header_bar.set_visible(false);
                self.tab_sidebar.root.set_visible(true);
                self.stack.set_margin_top(8);
                self.stack
                    .set_margin_start(if self.tab_sidebar.is_compact() { 0 } else { 3 });
            } else {
                self.header_bar.set_visible(true);
                self.tab_bar_row.set_visible(true);
                self.stack.set_margin_top(6);
                self.stack.set_margin_start(8);
            }
            let w = self.saved_window_width.get().max(320);
            let h = self.saved_window_height.get().max(240);
            self.window.set_default_size(w, h);
            if self.saved_window_maximized.get() {
                self.window.maximize();
            } else if self.window.is_maximized() {
                self.window.unmaximize();
            }
        }
    }

    fn toggle_compact_sidebar(&self) {
        if self.window.is_fullscreen()
            || self.app_settings.borrow().tab_layout != TabLayoutMode::Vertical
        {
            return;
        }
        self.autocomplete.hide();
        let next_compact = !self.tab_sidebar.is_compact();
        self.tab_sidebar.set_compact(next_compact);
        self.stack.set_margin_start(if next_compact { 0 } else { 3 });
        for tab in self.tabs.borrow().iter() {
            tab.set_layout_mode(true, next_compact);
        }
    }

    fn wire_controls(&self) {
        {
            let b = self.clone();
            self.window.connect_default_width_notify(move |_| {
                b.capture_window_geometry();
            });
        }
        {
            let b = self.clone();
            self.window.connect_default_height_notify(move |_| {
                b.capture_window_geometry();
            });
        }
        {
            let b = self.clone();
            self.window.connect_maximized_notify(move |_| {
                b.capture_window_geometry();
            });
        }
        {
            let b = self.clone();
            self.window.connect_close_request(move |_| {
                if b.is_private {
                    b.clear_private_data();
                } else {
                    b.persist_window_geometry();
                    b.persist_session();
                }
                b.cleanup_on_close();
                glib::Propagation::Proceed
            });
        }
        {
            let b = self.clone();
            self.window.connect_fullscreened_notify(move |win| {
                b.set_fullscreen_chrome(win.is_fullscreen());
            });
        }

        {
            let b = self.clone();
            self.new_tab_btn.connect_clicked(move |_| {
                let home = b.app_settings.borrow().homepage.clone();
                b.open_tab(&home);
            });
            let on_new_tab = {
                let b = self.clone();
                Rc::new(move || {
                    let home = b.app_settings.borrow().homepage.clone();
                    b.open_tab(&home);
                })
            };
            let on_new_private_tab = {
                let b = self.clone();
                Rc::new(move || {
                    b.open_private_window();
                })
            };
            attach_new_tab_context_menu(&self.new_tab_btn, on_new_tab, on_new_private_tab);
        }

        {
            let b = self.clone();
            self.back_btn.connect_clicked(move |_| {
                b.with_active_tab(|t| t.go_back());
            });
        }

        {
            let b = self.clone();
            self.forward_btn.connect_clicked(move |_| {
                b.with_active_tab(|t| t.go_forward());
            });
        }

        {
            let b = self.clone();
            self.reload_btn.connect_clicked(move |_| {
                b.with_active_tab(|t| {
                    if t.is_loading() {
                        t.stop_loading();
                    } else {
                        t.reload();
                    }
                });
            });
        }

        {
            let b = self.clone();
            self.zoom_btn.connect_clicked(move |_| {
                b.with_active_tab(|t| t.reset_zoom());
            });
        }

        {
            let b = self.clone();
            self.url_entry.connect_changed(move |entry| {
                if b.suppress_autocomplete.get() || !b.url_entry_is_focused() {
                    return;
                }
                b.update_autocomplete(entry.text().as_str());
            });
        }

        {
            let b = self.clone();
            let key_ctrl = EventControllerKey::new();
            key_ctrl.set_propagation_phase(PropagationPhase::Capture);
            key_ctrl.connect_key_pressed(move |_, key, _, _| match key {
                gdk::Key::Down => {
                    if b.autocomplete.move_selection(1) {
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                gdk::Key::Up => {
                    if b.autocomplete.move_selection(-1) {
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                gdk::Key::Escape => {
                    if b.autocomplete.is_visible() {
                        b.autocomplete.hide();
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                _ => glib::Propagation::Proceed,
            });
            self.url_entry.add_controller(key_ctrl);
        }

        {
            let b = self.clone();
            let was_focused = Rc::new(Cell::new(false));
            let legacy_ctrl = EventControllerLegacy::new();
            legacy_ctrl.set_propagation_phase(PropagationPhase::Capture);
            let entry_weak = self.url_entry.downgrade();
            legacy_ctrl.connect_event(move |_, event| {
                if let Some(btn_ev) = event.downcast_ref::<gdk::ButtonEvent>()
                    && btn_ev.button() == gdk::BUTTON_PRIMARY
                {
                    match event.event_type() {
                        gdk::EventType::ButtonPress => {
                            was_focused.set(b.url_entry_is_focused());
                        }
                        gdk::EventType::ButtonRelease => {
                            if !was_focused.get() {
                                let entry_weak = entry_weak.clone();
                                glib::idle_add_local_once(move || {
                                    if let Some(entry) = entry_weak.upgrade()
                                        && entry.selection_bounds().is_none()
                                    {
                                        entry.select_region(0, -1);
                                    }
                                });
                            }
                        }
                        _ => {}
                    }
                }
                glib::Propagation::Proceed
            });
            self.url_entry.add_controller(legacy_ctrl);
        }

        {
            let b = self.clone();
            let focus_ctrl = EventControllerFocus::new();
            focus_ctrl.connect_leave(move |_| {
                let b = b.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(120), move || {
                    if !b.url_entry_is_focused() {
                        b.autocomplete.hide();
                    }
                });
            });
            self.url_entry.add_controller(focus_ctrl);
        }

        {
            let b = self.clone();
            self.url_entry.connect_activate(move |entry| {
                if let Some(selected) = b.autocomplete.selected_suggestion() {
                    b.autocomplete.hide();
                    b.activate_suggestion(&selected);
                    return;
                }
                b.autocomplete.hide();
                let settings = b.app_settings.borrow().clone();
                let target = normalize_input(
                    entry.text().as_str(),
                    &settings.search_engine,
                    &settings.homepage,
                );
                if target.starts_with(DOWNLOADS_PAGE_URL) {
                    b.library_sidebar.open_section(LibrarySection::Downloads);
                    return;
                }
                b.with_active_tab(|t| {
                    t.load_uri(&target);
                    t.content_stack.grab_focus();
                });
            });
        }

        {
            let ls = self.library_sidebar.clone();
            self.sidebar_btn.connect_clicked(move |_| ls.toggle());
        }

        {
            let b = self.clone();
            self.downloads_btn.connect_clicked(move |_| {
                b.open_downloads_popover();
            });
        }

        {
            let b = self.clone();
            self.more_options_btn.connect_clicked(move |btn| {
                let (security, origin) = b
                    .active_tab_id
                    .get()
                    .and_then(|id| {
                        b.tabs.borrow().iter().find(|t| t.id == id).map(|t| {
                            let origin = t
                                .current_uri()
                                .and_then(|u| normalize_origin(&u));
                            (t.security_status(), origin)
                        })
                    })
                    .unwrap_or((PageSecurity::Unknown, None));
                let mut saved_permissions: HashMap<PermissionKind, PermissionDecision> =
                    HashMap::new();
                if let Some(orig) = origin.as_deref()
                    && let Ok(rows) = b.db.list_site_permissions(orig)
                {
                    for (perm, dec) in rows {
                        if let Some(kind) = PermissionKind::from_str_exact(&perm) {
                            saved_permissions
                                .insert(kind, PermissionDecision::from_str_lossy(&dec));
                        }
                    }
                }
                let show_dev_mode = b.webkit_settings.enables_developer_extras();
                let current_uri = b.active_tab_uri().unwrap_or_default();
                let can_bookmark =
                    !current_uri.is_empty() && !current_uri.starts_with("broski://");
                let is_bookmarked = can_bookmark
                    && b.db.is_bookmarked(&current_uri).unwrap_or(false);
                let adblock_host = normalize_site_host(Some(&current_uri));
                let adblock_global_enabled = b.adblock.is_enabled();
                let adblock_site_enabled = !b.adblock.is_site_allowed(Some(&current_uri));
                b.more_options_popover.open_for(
                    btn,
                    PositionType::Bottom,
                    &security,
                    show_dev_mode,
                    is_bookmarked,
                    origin.as_deref(),
                    &saved_permissions,
                    adblock_host.as_deref(),
                    adblock_global_enabled,
                    adblock_site_enabled,
                );
            });
        }

        {
            let btn = self.downloads_btn.clone();
            let dm = self.download_manager.clone();
            self.download_manager.subscribe(Rc::new(move || {
                btn.set_visible(dm.has_downloads());
            }));
        }

        {
            let b = self.clone();
            self.download_manager.subscribe_started(Rc::new(move || {
                b.animate_download_start();
            }));
        }

        // Memory Saver background tab discarder: checks idle tabs every 30s.
        {
            let b = self.clone();
            let win_weak = self.window.downgrade();
            glib::timeout_add_local(std::time::Duration::from_secs(30), move || {
                if win_weak.upgrade().is_none() {
                    return glib::ControlFlow::Break;
                }
                b.discard_idle_tabs();
                glib::ControlFlow::Continue
            });
        }
    }

    fn discard_idle_tabs(&self) {
        let (enabled, level) = {
            let s = self.app_settings.borrow();
            (s.memory_saver, s.memory_saver_level)
        };
        if !enabled {
            return;
        }
        let timeout = std::time::Duration::from_secs(memory_saver_timeout_secs(level));
        let active_id = self.active_tab_id.get();
        let now = Instant::now();
        let mut tabs = self.tabs.borrow_mut();
        for tab in tabs.iter_mut() {
            if Some(tab.id) == active_id {
                continue;
            }
            if tab.is_discardable() && now.duration_since(tab.last_active_at()) >= timeout {
                tab.discard();
            }
        }
    }

    fn open_downloads_popover(&self) {
        let pos = if self.app_settings.borrow().tab_layout == TabLayoutMode::Vertical {
            PositionType::Top
        } else {
            PositionType::Bottom
        };
        self.downloads_popover.open_for(&self.downloads_btn, pos);
    }

    fn animate_download_start(&self) {
        self.downloads_btn.set_visible(true);
        let animations_enabled = Settings::default().is_none_or(|s| s.is_gtk_enable_animations());
        if !animations_enabled {
            self.open_downloads_popover();
            return;
        }

        let b = self.clone();
        glib::idle_add_local_once(move || {
            let btn_w = b.downloads_btn.width() as f32;
            let btn_h = b.downloads_btn.height() as f32;
            if btn_w <= 0.0 || btn_h <= 0.0 || !b.downloads_btn.is_mapped() {
                b.open_downloads_popover();
                return;
            }
            let Some(end_pt) = b.downloads_btn.compute_point(
                &b.window_overlay,
                &graphene::Point::new(btn_w / 2.0, btn_h / 2.0),
            ) else {
                b.open_downloads_popover();
                return;
            };

            let (start_x, start_y) = b.last_mouse_pos.get().unwrap_or_else(|| {
                (
                    b.window_overlay.width() as f64 / 2.0,
                    b.window_overlay.height() as f64 / 2.0,
                )
            });
            let end_x = end_pt.x() as f64;
            let end_y = end_pt.y() as f64;

            const BADGE_SIZE: f64 = 34.0;
            const DURATION_MS: f64 = 480.0;

            let badge = GtkBox::new(Orientation::Horizontal, 0);
            badge.set_halign(Align::Center);
            badge.set_valign(Align::Center);
            badge.set_can_target(false);
            badge.add_css_class("flying-download-badge");

            let icon = Image::from_icon_name("folder-download-symbolic");
            icon.set_pixel_size(18);
            icon.set_hexpand(true);
            icon.set_vexpand(true);
            icon.set_halign(Align::Center);
            icon.set_valign(Align::Center);
            badge.append(&icon);

            b.download_anim_layer.set_visible(true);
            b.download_anim_layer.put(
                &badge,
                start_x - BADGE_SIZE / 2.0,
                start_y - BADGE_SIZE / 2.0,
            );

            let dist = ((end_x - start_x).powi(2) + (end_y - start_y).powi(2)).sqrt();
            let arc_height = (dist * 0.28).clamp(48.0, 120.0);
            let start_time = Instant::now();
            let layer = b.download_anim_layer.clone();
            let b_done = b.clone();

            badge.add_tick_callback(move |widget, _| {
                let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;
                let t = (elapsed / DURATION_MS).clamp(0.0, 1.0);
                // Smooth cubic ease-in-out
                let eased = if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                };
                let x = start_x + (end_x - start_x) * eased;
                let linear_y = start_y + (end_y - start_y) * eased;
                let y = linear_y - arc_height * 4.0 * t * (1.0 - t);

                layer.move_(widget, x - BADGE_SIZE / 2.0, y - BADGE_SIZE / 2.0);

                // Quick fade-in at launch and gentle fade-out as it lands in the button.
                let opacity = if t < 0.12 {
                    t / 0.12
                } else if t > 0.88 {
                    (1.0 - t) / 0.12
                } else {
                    1.0
                };
                widget.set_opacity(opacity);

                if t >= 1.0 {
                    layer.remove(widget);
                    if layer.first_child().is_none() {
                        layer.set_visible(false);
                    }
                    b_done.open_downloads_popover();
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        });
    }

    fn register_actions(&self) {
        let add_action = |name: &str, handler: Rc<dyn Fn()>| {
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(move |_, _| handler());
            self.window.add_action(&action);
        };

        {
            let b = self.clone();
            add_action(
                "new-tab",
                Rc::new(move || {
                    let home = b.app_settings.borrow().homepage.clone();
                    b.open_tab(&home);
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "new-private-tab",
                Rc::new(move || {
                    b.open_private_window();
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "reopen-closed-tab",
                Rc::new(move || {
                    b.reopen_last_closed_tab();
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "close-tab",
                Rc::new(move || {
                    if let Some(id) = b.active_tab_id.get() {
                        b.close_tab(id);
                    }
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "focus-url",
                Rc::new(move || {
                    if b.app_settings.borrow().tab_layout == TabLayoutMode::Vertical
                        && b.tab_sidebar.is_compact()
                    {
                        b.toggle_compact_sidebar();
                        let entry = b.url_entry.clone();
                        gtk4::glib::timeout_add_local_once(
                            std::time::Duration::from_millis(230),
                            move || {
                                entry.grab_focus();
                                entry.select_region(0, -1);
                            },
                        );
                    } else {
                        b.url_entry.grab_focus();
                        b.url_entry.select_region(0, -1);
                    }
                }),
            );
        }
        {
            let b = self.clone();
            add_action("find", Rc::new(move || b.open_find_bar()));
        }
        {
            let b = self.clone();
            add_action(
                "print",
                Rc::new(move || b.with_active_tab(|t| t.print(&b.window))),
            );
        }
        {
            let b = self.clone();
            add_action(
                "toggle-tab-sidebar",
                Rc::new(move || b.toggle_compact_sidebar()),
            );
        }
        {
            let b = self.clone();
            add_action(
                "reload",
                Rc::new(move || {
                    b.with_active_tab(|t| t.reload());
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "back",
                Rc::new(move || {
                    b.with_active_tab(|t| t.go_back());
                }),
            );
        }
        {
            let b = self.clone();
            add_action(
                "forward",
                Rc::new(move || {
                    b.with_active_tab(|t| t.go_forward());
                }),
            );
        }
        {
            let ls = self.library_sidebar.clone();
            add_action(
                "history",
                Rc::new(move || ls.toggle_section(LibrarySection::History)),
            );
        }
        {
            let ls = self.library_sidebar.clone();
            add_action(
                "downloads",
                Rc::new(move || ls.toggle_section(LibrarySection::Downloads)),
            );
        }
        {
            let ls = self.library_sidebar.clone();
            add_action(
                "settings",
                Rc::new(move || ls.toggle_section(LibrarySection::Settings)),
            );
        }
        {
            let b = self.clone();
            add_action(
                "zoom-in",
                Rc::new(move || b.with_active_tab(|t| t.zoom_in())),
            );
        }
        {
            let b = self.clone();
            add_action(
                "zoom-out",
                Rc::new(move || b.with_active_tab(|t| t.zoom_out())),
            );
        }
        {
            let b = self.clone();
            add_action(
                "zoom-reset",
                Rc::new(move || b.with_active_tab(|t| t.reset_zoom())),
            );
        }
        {
            let b = self.clone();
            add_action(
                "fullscreen",
                Rc::new(move || {
                    if b.window.is_fullscreen() {
                        b.window.unfullscreen();
                    } else {
                        b.capture_window_geometry();
                        b.window.fullscreen();
                    }
                }),
            );
        }
    }

    fn make_tab_callbacks(&self) -> TabCallbacks {
        TabCallbacks {
            adblock: self.adblock.clone(),
            on_activate: {
                let b = self.clone();
                Rc::new(move |tab_id| b.activate_tab(tab_id))
            },
            on_close: {
                let b = self.clone();
                Rc::new(move |tab_id| b.close_tab(tab_id))
            },
            on_state_changed: {
                let b = self.clone();
                Rc::new(move |tab_id| {
                    if b.active_tab_id.get() == Some(tab_id) {
                        b.sync_chrome_to_active_tab();
                    }
                })
            },
            on_open_new_tab: {
                let b = self.clone();
                Rc::new(move |uri| b.open_tab(uri))
            },
            on_create_web_view: {
                let b = self.clone();
                Rc::new(move |parent_wv, nav_action| b.handle_create_web_view(parent_wv, nav_action))
            },
            on_fullscreen_changed: {
                let b = self.clone();
                Rc::new(move |tab_id, fullscreen| {
                    if b.active_tab_id.get() == Some(tab_id) {
                        if fullscreen {
                            b.capture_window_geometry();
                            b.set_fullscreen_chrome(true);
                            if !b.window.is_fullscreen() {
                                b.window.fullscreen();
                            }
                        } else {
                            if b.window.is_fullscreen() {
                                b.window.unfullscreen();
                            }
                            b.set_fullscreen_chrome(false);
                        }
                    }
                })
            },
            on_find_state_changed: {
                let b = self.clone();
                Rc::new(move |tab_id, state| {
                    if b.active_tab_id.get() == Some(tab_id) {
                        b.sync_find_bar_state(state);
                    }
                })
            },
            on_permission_request: {
                let b = self.clone();
                Rc::new(move |tab_id, origin, kinds, detail, request| {
                    if b.active_tab_id.get() != Some(tab_id) {
                        b.activate_tab(tab_id);
                    }
                    b.permission_prompt.enqueue(
                        &b.more_options_btn,
                        tab_id,
                        origin,
                        kinds,
                        detail,
                        request,
                    );
                })
            },
        }
    }

    fn insert_tab(&self, tab: BrowserTab) -> u64 {
        let id = tab.id;
        let is_vertical = self.app_settings.borrow().tab_layout == TabLayoutMode::Vertical;
        tab.set_layout_mode(is_vertical, is_vertical && self.tab_sidebar.is_compact());

        self.tab_strip.append(&tab.tab_widget);
        self.stack.add_named(&tab.content_stack, Some(&tab.stack_name));
        tab.play_enter_animation(is_vertical);
        self.tabs.borrow_mut().push(tab);

        self.activate_tab(id);
        id
    }

    pub fn open_private_window(&self) {
        let Some(app) = self.window.application() else {
            return;
        };
        let settings = self.app_settings.borrow().clone();
        let private_win =
            BrowserWindow::new_private(&app, settings, self.adblock.clone(), self.updater.clone());
        private_win.present();
        private_win.open_homepage();
    }

    fn cleanup_on_close(&self) {
        self.autocomplete.hide();
        self.downloads_popover.unparent();
        self.more_options_popover.unparent();
        self.permission_prompt.unparent();
        self.screenshot_overlay.cancel();
        self.closed_tabs.borrow_mut().clear();

        let tabs: Vec<BrowserTab> = self.tabs.borrow_mut().drain(..).collect();
        for tab in tabs {
            self.tab_strip.remove(&tab.tab_widget);
            self.stack.remove(&tab.content_stack);
            if self.is_private {
                tab.terminate_web_process();
            }
        }
        self.active_tab_id.set(None);
    }

    fn clear_private_data(&self) {
        if let Some(session) = &self.ephemeral_session
            && let Some(dm) = session.website_data_manager()
        {
            dm.clear(
                webkit6::WebsiteDataTypes::ALL,
                glib::TimeSpan::from_seconds(0),
                None::<&gio::Cancellable>,
                |res| {
                    if let Err(err) = res {
                        eprintln!("Failed to clear private window data: {err}");
                    }
                },
            );
        }
        self.download_manager.clear_downloads();
    }

    fn open_unloaded_tab(&self, uri: &str, title: &str, scroll_x: f64, scroll_y: f64) -> u64 {
        let id = self.next_tab_id.get();
        self.next_tab_id.set(id + 1);

        let tab = BrowserTab::new_unloaded(
            id,
            uri,
            title,
            scroll_x,
            scroll_y,
            self.is_private,
            self.make_tab_callbacks(),
        );
        let is_vertical = self.app_settings.borrow().tab_layout == TabLayoutMode::Vertical;
        tab.set_layout_mode(is_vertical, is_vertical && self.tab_sidebar.is_compact());
        self.tab_strip.append(&tab.tab_widget);
        self.stack.add_named(&tab.content_stack, Some(&tab.stack_name));
        self.tabs.borrow_mut().push(tab);
        id
    }

    fn open_tab_with_scroll(&self, uri: &str, scroll_x: f64, scroll_y: f64) -> u64 {
        let id = self.next_tab_id.get();
        self.next_tab_id.set(id + 1);

        let tab = BrowserTab::new(
            id,
            &self.webkit_settings,
            self.ephemeral_session.as_ref(),
            self.db.clone(),
            &self.download_manager,
            uri,
            self.is_private,
            self.make_tab_callbacks(),
        );
        if scroll_x > 0.0 || scroll_y > 0.0 {
            tab.set_pending_scroll(scroll_x, scroll_y);
        }
        self.insert_tab(tab)
    }

    pub fn open_tab(&self, uri: &str) {
        if uri.starts_with(DOWNLOADS_PAGE_URL) {
            self.library_sidebar.open_section(LibrarySection::Downloads);
            return;
        }

        let id = self.next_tab_id.get();
        self.next_tab_id.set(id + 1);

        let tab = BrowserTab::new(
            id,
            &self.webkit_settings,
            self.ephemeral_session.as_ref(),
            self.db.clone(),
            &self.download_manager,
            uri,
            self.is_private,
            self.make_tab_callbacks(),
        );
        self.insert_tab(tab);
    }

    fn open_tab_with_web_view(&self, web_view: WebView) -> u64 {
        let id = self.next_tab_id.get();
        self.next_tab_id.set(id + 1);

        let tab = BrowserTab::from_web_view(
            id,
            web_view,
            self.db.clone(),
            &self.download_manager,
            self.is_private,
            self.make_tab_callbacks(),
        );
        self.insert_tab(tab)
    }

    fn handle_create_web_view(
        &self,
        parent_wv: &WebView,
        nav_action: &NavigationAction,
    ) -> Option<gtk4::Widget> {
        let nav_type = nav_action.navigation_type();
        enum ChildViewTarget {
            Pending,
            Tab,
            Popup(glib::WeakRef<gtk4::Window>),
            Closed,
        }

        let child_wv = WebView::builder()
            .related_view(parent_wv)
            .settings(&self.webkit_settings)
            .hexpand(true)
            .vexpand(true)
            .build();

        let target = Rc::new(RefCell::new(ChildViewTarget::Pending));

        {
            let target = target.clone();
            child_wv.connect_close(move |_| {
                let prev = std::mem::replace(&mut *target.borrow_mut(), ChildViewTarget::Closed);
                if let ChildViewTarget::Popup(win_weak) = prev
                    && let Some(win) = win_weak.upgrade()
                {
                    win.close();
                }
            });
        }

        {
            let b = self.clone();
            let win_weak = self.window.downgrade();
            let target = target.clone();
            child_wv.connect_ready_to_show(move |wv| {
                if !matches!(*target.borrow(), ChildViewTarget::Pending) {
                    return;
                }
                let Some(parent_window) = win_weak.upgrade() else {
                    return;
                };

                if is_popup_window(wv, nav_type) {
                    let create_cb = {
                        let b = b.clone();
                        Rc::new(move |p: &WebView, nav: &NavigationAction| {
                            b.handle_create_web_view(p, nav)
                        })
                    };
                    let open_tab_cb = {
                        let b = b.clone();
                        Rc::new(move |uri: &str| b.open_tab(uri))
                    };
                    let popup =
                        PopupWindow::new(&parent_window, wv.clone(), create_cb, open_tab_cb);
                    *target.borrow_mut() = ChildViewTarget::Popup(popup.window.downgrade());
                    popup.present();
                } else {
                    b.open_tab_with_web_view(wv.clone());
                    *target.borrow_mut() = ChildViewTarget::Tab;
                }
            });
        }

        Some(child_wv.upcast())
    }

    fn activate_tab(&self, id: u64) {
        self.autocomplete.hide();
        let prev_active_id = self.active_tab_id.replace(Some(id));
        let needs_materialize = self
            .tabs
            .borrow()
            .iter()
            .find(|t| t.id == id)
            .is_some_and(|t| !t.is_loaded());

        if needs_materialize {
            let callbacks = self.make_tab_callbacks();
            if let Some(tab) = self.tabs.borrow_mut().iter_mut().find(|t| t.id == id) {
                tab.materialize_web_view(
                    &self.webkit_settings,
                    self.ephemeral_session.as_ref(),
                    self.db.clone(),
                    &self.download_manager,
                    callbacks,
                );
            }
        }

        let mut tabs = self.tabs.borrow_mut();
        for tab in tabs.iter_mut() {
            if Some(tab.id) == prev_active_id && tab.id != id {
                tab.mark_active();
            }
            let is_active = tab.id == id;
            tab.set_active_style(is_active);
            if is_active {
                tab.mark_active();
                self.stack.set_visible_child_name(&tab.stack_name);
            }
        }
        drop(tabs);
        self.sync_chrome_to_active_tab();
        if self.find_bar.is_open() {
            let query = self.find_bar.query();
            if query.is_empty() {
                self.find_bar.set_match_state(0, 0, false, false);
            } else {
                self.with_active_tab(|t| t.find_text(&query));
            }
        }
    }

    fn close_tab(&self, id: u64) {
        let mut tabs = self.tabs.borrow_mut();
        let Some(idx) = tabs.iter().position(|t| t.id == id) else {
            return;
        };

        let removed = tabs.remove(idx);
        self.permission_prompt.cancel_for_tab(id);
        if !self.is_private
            && let Some(url) = removed.current_uri().filter(|u| !u.is_empty())
        {
            let (scroll_x, scroll_y) = removed.scroll_position();
            let mut closed = self.closed_tabs.borrow_mut();
            closed.push((url, scroll_x, scroll_y));
            if closed.len() > 25 {
                closed.remove(0);
            }
        }
        self.tab_strip.remove(&removed.tab_widget);
        self.stack.remove(&removed.content_stack);

        if tabs.is_empty() {
            drop(tabs);
            self.active_tab_id.set(None);
            self.open_homepage();
            return;
        }

        let next_id = if self.active_tab_id.get() == Some(id) {
            let next_idx = idx.min(tabs.len() - 1);
            Some(tabs[next_idx].id)
        } else {
            None
        };
        drop(tabs);

        if let Some(target_id) = next_id {
            self.activate_tab(target_id);
        }
    }

    fn reopen_last_closed_tab(&self) {
        if self.is_private {
            return;
        }
        let last = self.closed_tabs.borrow_mut().pop();
        if let Some((url, scroll_x, scroll_y)) = last {
            self.open_tab_with_scroll(&url, scroll_x, scroll_y);
        }
    }

    fn with_active_tab(&self, f: impl FnOnce(&BrowserTab)) {
        let Some(active_id) = self.active_tab_id.get() else {
            return;
        };
        let tabs = self.tabs.borrow();
        if let Some(tab) = tabs.iter().find(|t| t.id == active_id) {
            f(tab);
        }
    }

    fn open_find_bar(&self) {
        self.autocomplete.hide();
        self.find_bar.open();
        let query = self.find_bar.query();
        if !query.is_empty() {
            self.with_active_tab(|t| t.find_text(&query));
        }
    }

    fn open_screenshot_overlay(&self) {
        self.autocomplete.hide();
        self.close_find_bar();
        let window = self.window.clone().upcast::<gtk4::Window>();
        let overlay = self.screenshot_overlay.clone();
        self.with_active_tab(|t| {
            if let Some(wv) = t.web_view() {
                overlay.open(wv, &window);
            }
        });
    }

    fn active_tab_uri(&self) -> Option<String> {
        let active_id = self.active_tab_id.get()?;
        self.tabs
            .borrow()
            .iter()
            .find(|t| t.id == active_id)
            .and_then(|t| t.current_uri())
    }

    fn toggle_active_bookmark(&self) {
        let info = self.active_tab_id.get().and_then(|active_id| {
            self.tabs
                .borrow()
                .iter()
                .find(|t| t.id == active_id)
                .and_then(|t| Some((t.current_uri()?, t.display_title())))
        });
        let Some((url, title)) = info else {
            return;
        };
        if url.is_empty() || url.starts_with("broski://") {
            return;
        }
        let already = self.db.is_bookmarked(&url).unwrap_or(false);
        let res = if already {
            self.db.remove_bookmark_by_url(&url).map(|_| ())
        } else {
            self.db.add_bookmark(&url, &title).map(|_| ())
        };
        if let Err(err) = res {
            eprintln!("Failed to update bookmark: {err}");
            return;
        }
        self.library_sidebar.refresh_bookmarks();
    }

    fn close_find_bar(&self) {
        self.find_bar.close();
        for tab in self.tabs.borrow().iter() {
            tab.clear_find();
        }
        self.with_active_tab(|t| {
            t.content_stack.grab_focus();
        });
    }

    fn update_find_query(&self, query: &str) {
        if query.is_empty() {
            for tab in self.tabs.borrow().iter() {
                tab.clear_find();
            }
            self.find_bar.set_match_state(0, 0, false, false);
            return;
        }
        self.with_active_tab(|t| t.find_text(query));
    }

    fn sync_find_bar_state(&self, state: FindState) {
        let has_query = !self.find_bar.query().is_empty();
        self.find_bar
            .set_match_state(state.current, state.total, has_query, state.capped);
    }

    fn sync_chrome_to_active_tab(&self) {
        let Some(active_id) = self.active_tab_id.get() else {
            return;
        };
        let tabs = self.tabs.borrow();
        let Some(tab) = tabs.iter().find(|t| t.id == active_id) else {
            return;
        };

        self.back_btn.set_sensitive(tab.can_go_back());
        self.forward_btn.set_sensitive(tab.can_go_forward());

        if tab.is_loading() {
            self.reload_btn.set_icon_name("process-stop-symbolic");
            self.reload_btn.set_tooltip_text(Some("Stop"));
        } else {
            self.reload_btn.set_icon_name("view-refresh-symbolic");
            self.reload_btn.set_tooltip_text(Some("Reload (Ctrl+R)"));
        }

        let progress = tab.estimated_load_progress();
        if tab.is_loading() && progress > 0.0 && progress < 1.0 {
            self.progress_bar.set_fraction(progress);
            self.progress_bar.set_visible(true);
        } else {
            self.progress_bar.set_visible(false);
        }

        let zoom = tab.zoom_level();
        if is_default_zoom(zoom) {
            self.zoom_btn.set_visible(false);
            self.url_entry.remove_css_class("has-zoom-badge");
        } else {
            self.zoom_btn.set_label(&format_zoom_percent(zoom));
            self.zoom_btn.set_visible(true);
            self.url_entry.add_css_class("has-zoom-badge");
        }

        if !self.url_entry_is_focused()
            && let Some(uri) = tab.current_uri()
        {
            self.set_url_text_silently(&uri);
        }

        let title = tab.display_title();
        if self.is_private {
            self.window
                .set_title(Some(&format!("{title} — Broski (Private)")));
        } else {
            self.window.set_title(Some(&format!("{title} — Broski")));
        }
    }

    fn url_entry_is_focused(&self) -> bool {
        self.url_entry.has_focus() || self.url_entry.focus_child().is_some()
    }

    fn set_url_text_silently(&self, text: &str) {
        self.suppress_autocomplete.set(true);
        self.url_entry.set_text(text);
        self.suppress_autocomplete.set(false);
    }

    fn activate_suggestion(&self, suggestion: &Suggestion) {
        match suggestion.kind {
            SuggestionKind::OpenTab { tab_id } => {
                self.activate_tab(tab_id);
                self.with_active_tab(|t| {
                    t.content_stack.grab_focus();
                });
            }
            SuggestionKind::History | SuggestionKind::SearchQuery => {
                self.set_url_text_silently(&suggestion.url);
                self.with_active_tab(|t| {
                    t.load_uri(&suggestion.url);
                    t.content_stack.grab_focus();
                });
            }
        }
    }

    fn open_tab_candidates(&self) -> Vec<crate::browser::autocomplete::OpenTabCandidate> {
        self.tabs
            .borrow()
            .iter()
            .map(|t| crate::browser::autocomplete::OpenTabCandidate {
                id: t.id,
                title: t.display_title(),
                url: t.current_uri().unwrap_or_default(),
            })
            .collect()
    }

    fn update_autocomplete(&self, query: &str) {
        let local = collect_local_suggestions(
            query,
            &self.open_tab_candidates(),
            self.active_tab_id.get(),
            &self.db,
        );
        let settings = self.app_settings.borrow().clone();
        self.autocomplete
            .set_suggestions(local.clone(), settings.tab_layout);

        let req_id = self.autocomplete_req_id.get().wrapping_add(1);
        self.autocomplete_req_id.set(req_id);

        if !settings.enable_search_suggestions || !should_fetch_remote_suggestions(query) {
            return;
        }

        let query_owned = query.to_string();
        let b = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            if b.autocomplete_req_id.get() != req_id || !b.url_entry_is_focused() {
                return;
            }
            let search_engine = settings.search_engine.clone();
            let layout = settings.tab_layout;
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let remote = fetch_search_suggestions_sync(
                    &query_owned,
                    &search_engine,
                    MAX_SEARCH_SUGGESTIONS,
                );
                let _ = tx.send(remote);
            });

            let b_poll = b.clone();
            glib::timeout_add_local(std::time::Duration::from_millis(20), move || {
                if b_poll.autocomplete_req_id.get() != req_id || !b_poll.url_entry_is_focused() {
                    return glib::ControlFlow::Break;
                }
                match rx.try_recv() {
                    Ok(remote) => {
                        let mut combined = local.clone();
                        for item in remote {
                            if !combined.iter().any(|existing| existing.url == item.url) {
                                combined.push(item);
                            }
                        }
                        b_poll.autocomplete.set_suggestions(combined, layout);
                        glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
                }
            });
        });
    }
}
