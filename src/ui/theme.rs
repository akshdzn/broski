use std::cell::RefCell;

use gtk4::{CssProvider, gdk};
use libadwaita::{ColorScheme, StyleManager};

use crate::db::models::ThemeMode;

const DARK_CSS: &str = "
@define-color window_bg_color #111111;
@define-color view_bg_color #111111;
@define-color headerbar_bg_color #111111;
@define-color popover_bg_color #161616;
@define-color dialog_bg_color #141414;
@define-color card_bg_color #1a1a1a;

window,
window.background,
window.csd,
headerbar,
.tab-strip-row,
.library-rail,
.library-content,
.library-horizontal-panel,
.tab-sidebar,
.top-window-controls,
.clear-data-dialog {
    background-color: #111111;
    background-image: none;
}

/* Floating menus, popovers, and context menus */
popover,
popover.background,
popover.menu {
    background: transparent;
}
popover > contents,
popover.background > contents,
popover.menu > contents,
.autocomplete-popover > contents,
.downloads-popover > contents,
.more-options-popover > contents,
.history-context-popover > contents {
    background-color: #161616;
    background-image: none;
    color: @window_fg_color;
    border: 1px solid alpha(white, 0.10);
    box-shadow: 0 6px 20px alpha(black, 0.65);
}
popover > arrow,
popover.background > arrow,
popover.menu > arrow {
    background-color: #161616;
    border: 1px solid alpha(white, 0.10);
}
popover separator,
popover.menu separator {
    background-color: alpha(white, 0.08);
}
popover.menu modelbutton,
.history-context-btn {
    background-color: transparent;
    background-image: none;
    color: @window_fg_color;
    border: none;
    box-shadow: none;
}
popover.menu modelbutton:hover,
popover.menu modelbutton:selected,
.history-context-btn:hover {
    background-color: alpha(white, 0.09);
}
popover.menu modelbutton:active,
.history-context-btn:active {
    background-color: alpha(white, 0.14);
}
button.destructive-action.history-context-btn {
    background-color: transparent;
    background-image: none;
    color: #ff7b7b;
}
button.destructive-action.history-context-btn:hover {
    background-color: #432022;
}

/* Dropdowns and their popup lists */
dropdown > button,
dropdown > button.toggle {
    background-color: #1a1a1a;
    background-image: none;
    color: @window_fg_color;
    border: 1px solid alpha(white, 0.10);
    box-shadow: none;
}
dropdown > button:hover,
dropdown > button.toggle:hover {
    background-color: #222222;
}
dropdown > button:active,
dropdown > button:checked,
dropdown > button.toggle:checked {
    background-color: #262626;
}
dropdown popover > contents {
    background-color: #161616;
    background-image: none;
    border: 1px solid alpha(white, 0.10);
    box-shadow: 0 6px 20px alpha(black, 0.65);
}
dropdown popover listview,
dropdown popover listview.view {
    background-color: transparent;
    color: @window_fg_color;
}
dropdown popover listview > row {
    background-color: transparent;
    border-radius: 6px;
}
dropdown popover listview > row:hover {
    background-color: alpha(white, 0.09);
}
dropdown popover listview > row:selected {
    background-color: alpha(white, 0.14);
}

/* Tooltips */
tooltip,
tooltip.background {
    background-color: #161616;
    background-image: none;
    color: @window_fg_color;
    border: 1px solid alpha(white, 0.10);
    border-radius: 8px;
}

/* Entries, switches, and existing dark overrides */
entry {
    background-color: alpha(white, 0.07);
    color: @window_fg_color;
}
.history-search {
    background-color: alpha(@window_fg_color, 0.08);
}
.clear-data-option-row {
    background-color: #181818;
    border: 1px solid alpha(white, 0.06);
}
.settings-group {
    background-color: #181818;
    border: none;
}
.settings-group dropdown > button,
.settings-group dropdown > button.toggle {
    background-color: #222222;
    border: none;
    box-shadow: none;
}
.settings-group dropdown > button:hover,
.settings-group dropdown > button.toggle:hover {
    background-color: #2a2a2a;
}
.settings-group dropdown > button:active,
.settings-group dropdown > button:checked,
.settings-group dropdown > button.toggle:checked {
    background-color: #303030;
}
.settings-separator {
    background-color: alpha(white, 0.05);
}
switch {
    background-color: alpha(white, 0.18);
    box-shadow: inset 0 1px 2px alpha(black, 0.28);
}
switch:hover {
    background-color: alpha(white, 0.24);
}
switch:checked {
    background-color: @accent_bg_color;
    box-shadow: inset 0 1px 2px alpha(black, 0.18);
}
switch:checked:hover {
    background-color: shade(@accent_bg_color, 1.08);
}
button.destructive-action.history-clear-btn,
.history-clear-btn {
    background-color: #432022;
    background-image: none;
}
.history-list-fade {
    background-image: linear-gradient(to top, #111111 0%, alpha(#111111, 0.0) 100%);
}
";

const PRIVATE_CSS: &str = "
window.private-window,
window.private-window.background,
window.private-window.csd,
window.private-window headerbar,
window.private-window .tab-strip-row,
window.private-window .library-rail,
window.private-window .library-content,
window.private-window .library-horizontal-panel,
window.private-window .tab-sidebar,
window.private-window .top-window-controls,
window.private-window .clear-data-dialog {
    background-color: #181024;
    background-image: none;
    color: #f3efff;
}

window.private-window popover,
window.private-window popover.background,
window.private-window popover.menu {
    background: transparent;
}

window.private-window popover > contents,
window.private-window popover.background > contents,
window.private-window popover.menu > contents,
window.private-window .autocomplete-popover > contents,
window.private-window .downloads-popover > contents,
window.private-window .more-options-popover > contents,
window.private-window .history-context-popover > contents {
    background-color: #211633;
    background-image: none;
    color: #f3efff;
    border: 1px solid alpha(#c4b5fd, 0.16);
    box-shadow: 0 6px 20px alpha(black, 0.65);
}

window.private-window popover > arrow,
window.private-window popover.background > arrow,
window.private-window popover.menu > arrow {
    background-color: #211633;
    border: 1px solid alpha(#c4b5fd, 0.16);
}

window.private-window .history-context-btn,
window.private-window popover.menu modelbutton {
    background-color: transparent;
    background-image: none;
    color: #f3efff;
    border: none;
    box-shadow: none;
}

window.private-window .history-context-btn:hover,
window.private-window popover.menu modelbutton:hover,
window.private-window popover.menu modelbutton:selected {
    background-color: alpha(#c4b5fd, 0.12);
}

window.private-window .history-context-btn:active,
window.private-window popover.menu modelbutton:active {
    background-color: alpha(#c4b5fd, 0.18);
}

window.private-window entry {
    background-color: alpha(#c4b5fd, 0.10);
    color: #f3efff;
}

window.private-window entry placeholder {
    color: alpha(#f3efff, 0.55);
}

window.private-window .browser-tab:hover,
window.private-window .browser-tab.vertical-tab:hover,
window.private-window .new-tab-vertical-btn:hover,
window.private-window .tab-sidebar button:hover,
window.private-window .library-rail-btn:hover {
    background-color: alpha(#c4b5fd, 0.10);
}

window.private-window .browser-tab.active-tab,
window.private-window .browser-tab.vertical-tab.active-tab,
window.private-window .library-rail-indicator {
    background-color: alpha(#c4b5fd, 0.18);
}

window.private-window .library-rail-btn.active,
window.private-window .library-rail-btn.active:hover {
    background-color: transparent;
}

window.private-window .find-bar {
    background-color: #211633;
    border: 1px solid alpha(#c4b5fd, 0.20);
    color: #f3efff;
}

window.private-window .settings-group {
    background-color: alpha(#c4b5fd, 0.06);
    border: none;
}

window.private-window .settings-group dropdown > button,
window.private-window .settings-group dropdown > button.toggle {
    background-color: alpha(#c4b5fd, 0.10);
    border: none;
    box-shadow: none;
}

window.private-window .settings-group dropdown > button:hover,
window.private-window .settings-group dropdown > button.toggle:hover {
    background-color: alpha(#c4b5fd, 0.14);
}

window.private-window .settings-group dropdown > button:active,
window.private-window .settings-group dropdown > button:checked,
window.private-window .settings-group dropdown > button.toggle:checked {
    background-color: alpha(#c4b5fd, 0.18);
}

window.private-window .settings-separator {
    background-color: alpha(#c4b5fd, 0.07);
}

window.private-window switch {
    background-color: alpha(#c4b5fd, 0.18);
    box-shadow: inset 0 1px 2px alpha(black, 0.28);
}

window.private-window switch:hover {
    background-color: alpha(#c4b5fd, 0.26);
}

window.private-window switch:checked {
    background-color: @accent_bg_color;
}

window.private-window .screenshot-toolbar {
    background-color: #211633;
    border: 1px solid alpha(#c4b5fd, 0.08);
    color: #f3efff;
}

window.private-window .private-history-empty-icon {
    opacity: 0.65;
    color: #c4b5fd;
}

window.private-window .private-history-empty-label {
    opacity: 0.80;
    font-size: 0.92em;
    color: #f3efff;
}

window.private-window .history-list-fade {
    background-image: linear-gradient(to top, #181024 0%, alpha(#181024, 0.0) 100%);
}
";

const BLUR_LIGHT_CSS: &str = "
window.blur-enabled,
window.blur-enabled.background,
window.blur-enabled.csd {
    background-color: rgba(246, 246, 248, 0.72);
    background-image: none;
    backdrop-filter: blur(24px);
}

window.blur-enabled headerbar,
window.blur-enabled .tab-strip-row,
window.blur-enabled .library-rail,
window.blur-enabled .library-content,
window.blur-enabled .library-horizontal-panel,
window.blur-enabled .tab-sidebar,
window.blur-enabled .top-window-controls {
    background-color: transparent;
    background-image: none;
}

window.blur-enabled .clear-data-dialog {
    background-color: rgba(246, 246, 248, 0.80);
    background-image: none;
    backdrop-filter: blur(24px);
}

window.blur-enabled popover > contents,
window.blur-enabled popover.background > contents,
window.blur-enabled popover.menu > contents,
window.blur-enabled .autocomplete-popover > contents,
window.blur-enabled .downloads-popover > contents,
window.blur-enabled .more-options-popover > contents,
window.blur-enabled .history-context-popover > contents {
    background-color: rgba(250, 250, 252, 0.80);
    backdrop-filter: blur(20px);
}

window.blur-enabled popover > arrow,
window.blur-enabled popover.background > arrow,
window.blur-enabled popover.menu > arrow {
    background-color: rgba(250, 250, 252, 0.80);
}

window.blur-enabled .history-list-fade {
    background-image: none;
}
";

const BLUR_DARK_CSS: &str = "
window.blur-enabled,
window.blur-enabled.background,
window.blur-enabled.csd {
    background-color: rgba(17, 17, 17, 0.62);
    background-image: none;
    backdrop-filter: blur(24px);
}

window.blur-enabled headerbar,
window.blur-enabled .tab-strip-row,
window.blur-enabled .library-rail,
window.blur-enabled .library-content,
window.blur-enabled .library-horizontal-panel,
window.blur-enabled .tab-sidebar,
window.blur-enabled .top-window-controls {
    background-color: transparent;
    background-image: none;
}

window.blur-enabled .clear-data-dialog {
    background-color: rgba(20, 20, 20, 0.78);
    background-image: none;
    backdrop-filter: blur(24px);
}

window.blur-enabled popover > contents,
window.blur-enabled popover.background > contents,
window.blur-enabled popover.menu > contents,
window.blur-enabled .autocomplete-popover > contents,
window.blur-enabled .downloads-popover > contents,
window.blur-enabled .more-options-popover > contents,
window.blur-enabled .history-context-popover > contents {
    background-color: rgba(22, 22, 22, 0.78);
    backdrop-filter: blur(20px);
}

window.blur-enabled popover > arrow,
window.blur-enabled popover.background > arrow,
window.blur-enabled popover.menu > arrow {
    background-color: rgba(22, 22, 22, 0.78);
}

window.blur-enabled .history-list-fade {
    background-image: none;
}
";

const BLUR_PRIVATE_CSS: &str = "
window.private-window.blur-enabled,
window.private-window.blur-enabled.background,
window.private-window.blur-enabled.csd {
    background-color: rgba(24, 16, 36, 0.65);
    background-image: none;
    backdrop-filter: blur(24px);
}

window.private-window.blur-enabled headerbar,
window.private-window.blur-enabled .tab-strip-row,
window.private-window.blur-enabled .library-rail,
window.private-window.blur-enabled .library-content,
window.private-window.blur-enabled .library-horizontal-panel,
window.private-window.blur-enabled .tab-sidebar,
window.private-window.blur-enabled .top-window-controls {
    background-color: transparent;
    background-image: none;
}

window.private-window.blur-enabled .clear-data-dialog {
    background-color: rgba(24, 16, 36, 0.80);
    background-image: none;
    backdrop-filter: blur(24px);
}

window.private-window.blur-enabled popover > contents,
window.private-window.blur-enabled popover.background > contents,
window.private-window.blur-enabled popover.menu > contents,
window.private-window.blur-enabled .autocomplete-popover > contents,
window.private-window.blur-enabled .downloads-popover > contents,
window.private-window.blur-enabled .more-options-popover > contents,
window.private-window.blur-enabled .history-context-popover > contents {
    background-color: rgba(33, 22, 51, 0.80);
    backdrop-filter: blur(20px);
}

window.private-window.blur-enabled popover > arrow,
window.private-window.blur-enabled popover.background > arrow,
window.private-window.blur-enabled popover.menu > arrow {
    background-color: rgba(33, 22, 51, 0.80);
}

window.private-window.blur-enabled .history-list-fade {
    background-image: none;
}
";

thread_local! {
    static DARK_CSS_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
    static PRIVATE_CSS_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
    static BLUR_CSS_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
}

pub fn ensure_private_css_installed() {
    PRIVATE_CSS_PROVIDER.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let p = CssProvider::new();
            p.load_from_string(PRIVATE_CSS);
            if let Some(display) = gdk::Display::default() {
                gtk4::style_context_add_provider_for_display(
                    &display,
                    &p,
                    gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
                );
            }
            *slot = Some(p);
        }
    });
}

pub fn apply_theme(theme: ThemeMode) {
    let style_manager = StyleManager::default();
    match theme {
        ThemeMode::Device => style_manager.set_color_scheme(ColorScheme::Default),
        ThemeMode::Light => style_manager.set_color_scheme(ColorScheme::ForceLight),
        ThemeMode::Dark => style_manager.set_color_scheme(ColorScheme::ForceDark),
    }

    let use_dark = match theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::Device => style_manager.is_dark(),
    };

    DARK_CSS_PROVIDER.with(|cell| {
        let mut slot = cell.borrow_mut();
        let provider = slot.get_or_insert_with(|| {
            let p = CssProvider::new();
            if let Some(display) = gdk::Display::default() {
                gtk4::style_context_add_provider_for_display(
                    &display,
                    &p,
                    gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
                );
            }
            p
        });
        provider.load_from_string(if use_dark { DARK_CSS } else { "" });
    });

    BLUR_CSS_PROVIDER.with(|cell| {
        let mut slot = cell.borrow_mut();
        let provider = slot.get_or_insert_with(|| {
            let p = CssProvider::new();
            if let Some(display) = gdk::Display::default() {
                gtk4::style_context_add_provider_for_display(
                    &display,
                    &p,
                    gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 3,
                );
            }
            p
        });
        let base = if use_dark {
            BLUR_DARK_CSS
        } else {
            BLUR_LIGHT_CSS
        };
        provider.load_from_string(&format!("{base}\n{BLUR_PRIVATE_CSS}"));
    });
}
