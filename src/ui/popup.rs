use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, EventControllerKey, HeaderBar, Label, Orientation, Overlay,
    ProgressBar, Window, gdk, glib, pango,
};
use webkit6::prelude::*;
use webkit6::{NavigationType, WebView};

use crate::browser::tab::{CreateWebViewCallback, connect_middle_click_new_tab};

/// Determines whether a newly created `WebView` should open as a dedicated
/// popup window rather than a browser tab, based on its `WindowProperties`.
pub fn should_open_as_popup(
    width: i32,
    height: i32,
    toolbar_visible: bool,
    menubar_visible: bool,
    locationbar_visible: bool,
    statusbar_visible: bool,
) -> bool {
    let has_size = width > 0 || height > 0;
    let hides_chrome =
        !toolbar_visible || !menubar_visible || !locationbar_visible || !statusbar_visible;
    has_size || hides_chrome
}

/// Checks both the triggering `NavigationType` and the WebKit `WebView`'s `WindowProperties`
/// so normal link clicks and form submissions always open as tabs even if WebKit sets
/// non-default window properties.
pub fn should_open_as_popup_for_nav(
    nav_type: NavigationType,
    width: i32,
    height: i32,
    toolbar_visible: bool,
    menubar_visible: bool,
    locationbar_visible: bool,
    statusbar_visible: bool,
) -> bool {
    if matches!(
        nav_type,
        NavigationType::LinkClicked
            | NavigationType::FormSubmitted
            | NavigationType::FormResubmitted
    ) {
        return false;
    }
    should_open_as_popup(
        width,
        height,
        toolbar_visible,
        menubar_visible,
        locationbar_visible,
        statusbar_visible,
    )
}

/// Checks a WebKit `WebView`'s `WindowProperties` and originating `NavigationType`
/// to decide between popup window and tab.
pub fn is_popup_window(web_view: &WebView, nav_type: NavigationType) -> bool {
    let Some(props) = web_view.window_properties() else {
        return false;
    };
    let geom = props.geometry();
    should_open_as_popup_for_nav(
        nav_type,
        geom.width(),
        geom.height(),
        props.is_toolbar_visible(),
        props.is_menubar_visible(),
        props.is_locationbar_visible(),
        props.is_statusbar_visible(),
    )
}

/// Resolves initial popup dimensions from WebKit geometry, falling back to sensible defaults.
pub fn resolve_popup_size(width: i32, height: i32) -> (i32, i32) {
    let w = if width > 0 {
        width.clamp(360, 1400)
    } else {
        520
    };
    let h = if height > 0 {
        height.clamp(280, 1000)
    } else {
        680
    };
    (w, h)
}

/// Dedicated browser popup window (e.g. for OAuth / Google Sign-In dialogs).
pub struct PopupWindow {
    pub window: Window,
}

impl PopupWindow {
    pub fn new(
        parent_window: &impl IsA<Window>,
        web_view: WebView,
        on_create_web_view: CreateWebViewCallback,
        on_open_new_tab: Rc<dyn Fn(&str)>,
    ) -> Self {
        let (width, height, is_fullscreen) = if let Some(props) = web_view.window_properties() {
            let geom = props.geometry();
            let (w, h) = resolve_popup_size(geom.width(), geom.height());
            (w, h, props.is_fullscreen())
        } else {
            let (w, h) = resolve_popup_size(0, 0);
            (w, h, false)
        };

        let window = Window::builder()
            .transient_for(parent_window)
            .destroy_with_parent(true)
            .modal(false)
            .title("Popup — Broski")
            .default_width(width)
            .default_height(height)
            .resizable(true)
            .build();

        let header_bar = HeaderBar::new();
        header_bar.set_show_title_buttons(true);
        header_bar.set_decoration_layout(Some(":minimize,maximize,close"));

        let back_btn = Button::from_icon_name("go-previous-symbolic");
        back_btn.set_tooltip_text(Some("Back (Alt+Left)"));
        back_btn.set_sensitive(false);

        let forward_btn = Button::from_icon_name("go-next-symbolic");
        forward_btn.set_tooltip_text(Some("Forward (Alt+Right)"));
        forward_btn.set_sensitive(false);

        let reload_btn = Button::from_icon_name("view-refresh-symbolic");
        reload_btn.set_tooltip_text(Some("Reload (Ctrl+R)"));

        header_bar.pack_start(&back_btn);
        header_bar.pack_start(&forward_btn);
        header_bar.pack_start(&reload_btn);

        let title_label = Label::new(Some("Loading..."));
        title_label.set_ellipsize(pango::EllipsizeMode::End);
        title_label.set_xalign(0.5);
        title_label.add_css_class("popup-title");

        let url_label = Label::new(None);
        url_label.set_ellipsize(pango::EllipsizeMode::End);
        url_label.set_xalign(0.5);
        url_label.add_css_class("dim-label");
        url_label.add_css_class("popup-url");

        let title_box = GtkBox::new(Orientation::Vertical, 1);
        title_box.set_valign(Align::Center);
        title_box.append(&title_label);
        title_box.append(&url_label);
        header_bar.set_title_widget(Some(&title_box));

        let progress_bar = ProgressBar::new();
        progress_bar.set_valign(Align::Start);
        progress_bar.set_halign(Align::Fill);
        progress_bar.set_hexpand(true);
        progress_bar.set_can_target(false);
        progress_bar.set_visible(false);
        progress_bar.add_css_class("url-progress-bar");

        web_view.set_hexpand(true);
        web_view.set_vexpand(true);

        let overlay = Overlay::new();
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);
        overlay.add_css_class("webview-stack");
        overlay.set_child(Some(&web_view));
        overlay.add_overlay(&progress_bar);

        window.set_titlebar(Some(&header_bar));
        window.set_child(Some(&overlay));

        {
            let wv_weak = web_view.downgrade();
            back_btn.connect_clicked(move |_| {
                if let Some(wv) = wv_weak.upgrade() {
                    wv.go_back();
                }
            });
        }
        {
            let wv_weak = web_view.downgrade();
            forward_btn.connect_clicked(move |_| {
                if let Some(wv) = wv_weak.upgrade() {
                    wv.go_forward();
                }
            });
        }
        {
            let wv_weak = web_view.downgrade();
            reload_btn.connect_clicked(move |_| {
                if let Some(wv) = wv_weak.upgrade() {
                    if wv.is_loading() {
                        wv.stop_loading();
                    } else {
                        wv.reload();
                    }
                }
            });
        }

        let sync_chrome = {
            let win_weak = window.downgrade();
            let title_label = title_label.clone();
            let url_label = url_label.clone();
            let back_btn = back_btn.clone();
            let forward_btn = forward_btn.clone();
            let reload_btn = reload_btn.clone();
            let progress_bar = progress_bar.clone();
            Rc::new(move |wv: &WebView| {
                let uri = wv.uri().map(|u| u.to_string()).unwrap_or_default();
                let title = wv
                    .title()
                    .map(|t| t.to_string())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| {
                        if uri.is_empty() {
                            "Popup".to_string()
                        } else {
                            uri.clone()
                        }
                    });

                title_label.set_text(&title);
                if uri.is_empty() {
                    url_label.set_visible(false);
                    url_label.set_tooltip_text(None);
                } else {
                    url_label.set_text(&uri);
                    url_label.set_tooltip_text(Some(&uri));
                    url_label.set_visible(true);
                }

                if let Some(win) = win_weak.upgrade() {
                    win.set_title(Some(&format!("{title} — Broski")));
                }

                back_btn.set_sensitive(wv.can_go_back());
                forward_btn.set_sensitive(wv.can_go_forward());

                if wv.is_loading() {
                    reload_btn.set_icon_name("process-stop-symbolic");
                    reload_btn.set_tooltip_text(Some("Stop"));
                } else {
                    reload_btn.set_icon_name("view-refresh-symbolic");
                    reload_btn.set_tooltip_text(Some("Reload (Ctrl+R)"));
                }

                let progress = wv.estimated_load_progress();
                if wv.is_loading() && progress > 0.0 && progress < 1.0 {
                    progress_bar.set_fraction(progress);
                    progress_bar.set_visible(true);
                } else {
                    progress_bar.set_visible(false);
                }
            })
        };

        {
            let sync = sync_chrome.clone();
            web_view.connect_title_notify(move |wv| sync(wv));
        }
        {
            let sync = sync_chrome.clone();
            web_view.connect_uri_notify(move |wv| sync(wv));
        }
        {
            let sync = sync_chrome.clone();
            web_view.connect_estimated_load_progress_notify(move |wv| sync(wv));
        }
        {
            let sync = sync_chrome.clone();
            web_view.connect_load_changed(move |wv, _| sync(wv));
        }

        web_view.connect_create(move |wv, nav_action| on_create_web_view(wv, nav_action));
        connect_middle_click_new_tab(&web_view, on_open_new_tab);

        if let Some(props) = web_view.window_properties() {
            let win_weak = window.downgrade();
            props.connect_notify_local(Some("geometry"), move |p, _| {
                let geom = p.geometry();
                if geom.width() > 0
                    && geom.height() > 0
                    && let Some(win) = win_weak.upgrade()
                {
                    let (w, h) = resolve_popup_size(geom.width(), geom.height());
                    win.set_default_size(w, h);
                }
            });
        }

        let key_ctrl = EventControllerKey::new();
        {
            let win_weak = window.downgrade();
            let wv_weak = web_view.downgrade();
            key_ctrl.connect_key_pressed(move |_, key, _, state| {
                let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
                let alt = state.contains(gdk::ModifierType::ALT_MASK);
                if ctrl && matches!(key, gdk::Key::w | gdk::Key::W) {
                    if let Some(win) = win_weak.upgrade() {
                        win.close();
                    }
                    return glib::Propagation::Stop;
                }
                if (ctrl && matches!(key, gdk::Key::r | gdk::Key::R)) || key == gdk::Key::F5 {
                    if let Some(wv) = wv_weak.upgrade() {
                        wv.reload();
                    }
                    return glib::Propagation::Stop;
                }
                if alt && key == gdk::Key::Left {
                    if let Some(wv) = wv_weak.upgrade() {
                        wv.go_back();
                    }
                    return glib::Propagation::Stop;
                }
                if alt && key == gdk::Key::Right {
                    if let Some(wv) = wv_weak.upgrade() {
                        wv.go_forward();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        window.add_controller(key_ctrl);

        sync_chrome(&web_view);

        if is_fullscreen {
            window.fullscreen();
        }

        Self { window }
    }

    pub fn present(&self) {
        self.window.present();
    }
}

#[cfg(test)]
mod tests {
    use webkit6::NavigationType;

    use super::{resolve_popup_size, should_open_as_popup, should_open_as_popup_for_nav};

    #[test]
    fn default_window_properties_open_as_tab() {
        assert!(!should_open_as_popup(0, 0, true, true, true, true));
    }

    #[test]
    fn explicit_dimensions_open_as_popup() {
        assert!(should_open_as_popup(500, 600, true, true, true, true));
        assert!(should_open_as_popup(500, 0, true, true, true, true));
        assert!(should_open_as_popup(0, 600, true, true, true, true));
    }

    #[test]
    fn hidden_chrome_bars_open_as_popup() {
        assert!(should_open_as_popup(0, 0, false, true, true, true));
        assert!(should_open_as_popup(0, 0, true, false, true, true));
        assert!(should_open_as_popup(0, 0, true, true, false, true));
        assert!(should_open_as_popup(0, 0, true, true, true, false));
    }

    #[test]
    fn link_clicks_and_forms_always_open_as_tab() {
        assert!(!should_open_as_popup_for_nav(
            NavigationType::LinkClicked,
            500,
            600,
            false,
            false,
            false,
            false
        ));
        assert!(!should_open_as_popup_for_nav(
            NavigationType::FormSubmitted,
            0,
            0,
            false,
            true,
            true,
            false
        ));
        assert!(!should_open_as_popup_for_nav(
            NavigationType::FormResubmitted,
            400,
            400,
            true,
            true,
            true,
            true
        ));
        assert!(should_open_as_popup_for_nav(
            NavigationType::Other,
            500,
            600,
            true,
            true,
            true,
            true
        ));
    }

    #[test]
    fn popup_size_defaults_and_clamps() {
        assert_eq!(resolve_popup_size(0, 0), (520, 680));
        assert_eq!(resolve_popup_size(-1, -1), (520, 680));
        assert_eq!(resolve_popup_size(500, 620), (500, 620));
        assert_eq!(resolve_popup_size(100, 100), (360, 280));
        assert_eq!(resolve_popup_size(4000, 4000), (1400, 1000));
    }
}
