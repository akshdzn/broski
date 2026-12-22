use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, DrawingArea, EventControllerKey, EventControllerMotion,
    GestureDrag, Label, Orientation, Overlay, PropagationPhase, Separator, gdk, gio, glib,
    graphene,
};
use webkit6::prelude::*;
use webkit6::{SnapshotOptions, SnapshotRegion, WebView};

use crate::browser::downloads::default_downloads_dir;

const MIN_CROP_SIZE: f64 = 32.0;
const HANDLE_HIT_RADIUS: f64 = 12.0;
const HANDLE_ARM_LEN: f64 = 18.0;
const EDGE_HANDLE_LEN: f64 = 24.0;
const HIDE_BEFORE_SNAPSHOT_MS: u64 = 70;
const SCROLL_SETTLE_MS: u64 = 160;
const MAX_SCROLL_STEPS: usize = 25;
const MAX_SCROLL_HEIGHT_PX: usize = 16_384;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CropRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl CropRect {
    fn right(self) -> f64 {
        self.x + self.w
    }

    fn bottom(self) -> f64 {
        self.y + self.h
    }

    fn normalized(self) -> Self {
        let (x, w) = if self.w < 0.0 {
            (self.x + self.w, -self.w)
        } else {
            (self.x, self.w)
        };
        let (y, h) = if self.h < 0.0 {
            (self.y + self.h, -self.h)
        } else {
            (self.y, self.h)
        };
        Self { x, y, w, h }
    }

    fn clamp_to(self, max_w: f64, max_h: f64) -> Self {
        let max_w = max_w.max(MIN_CROP_SIZE);
        let max_h = max_h.max(MIN_CROP_SIZE);
        let w = self.w.clamp(MIN_CROP_SIZE.min(max_w), max_w);
        let h = self.h.clamp(MIN_CROP_SIZE.min(max_h), max_h);
        let x = self.x.clamp(0.0, (max_w - w).max(0.0));
        let y = self.y.clamp(0.0, (max_h - h).max(0.0));
        Self { x, y, w, h }
    }

    fn centered_square(view_w: f64, view_h: f64) -> Self {
        let min_dim = view_w.min(view_h);
        let side = (min_dim * 0.6)
            .max(MIN_CROP_SIZE.min(min_dim))
            .min((min_dim - 32.0).max(MIN_CROP_SIZE.min(min_dim)));
        let x = ((view_w - side) / 2.0).max(0.0);
        let y = ((view_h - side) / 2.0).max(0.0);
        Self {
            x,
            y,
            w: side,
            h: side,
        }
    }

    fn contains(self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragMode {
    None,
    Move,
    NewRect,
    ResizeNW,
    ResizeN,
    ResizeNE,
    ResizeE,
    ResizeSE,
    ResizeS,
    ResizeSW,
    ResizeW,
}

impl DragMode {
    fn cursor_name(self) -> &'static str {
        match self {
            DragMode::ResizeNW => "nw-resize",
            DragMode::ResizeN => "n-resize",
            DragMode::ResizeNE => "ne-resize",
            DragMode::ResizeE => "e-resize",
            DragMode::ResizeSE => "se-resize",
            DragMode::ResizeS => "s-resize",
            DragMode::ResizeSW => "sw-resize",
            DragMode::ResizeW => "w-resize",
            DragMode::Move => "move",
            DragMode::NewRect | DragMode::None => "crosshair",
        }
    }
}

fn hit_test(rect: CropRect, px: f64, py: f64) -> DragMode {
    let r = HANDLE_HIT_RADIUS;
    let left = rect.x;
    let right = rect.right();
    let top = rect.y;
    let bottom = rect.bottom();
    let mid_x = left + rect.w / 2.0;
    let mid_y = top + rect.h / 2.0;

    let near = |ax: f64, ay: f64| (px - ax).abs() <= r && (py - ay).abs() <= r;

    if near(left, top) {
        DragMode::ResizeNW
    } else if near(right, top) {
        DragMode::ResizeNE
    } else if near(right, bottom) {
        DragMode::ResizeSE
    } else if near(left, bottom) {
        DragMode::ResizeSW
    } else if near(mid_x, top) {
        DragMode::ResizeN
    } else if near(mid_x, bottom) {
        DragMode::ResizeS
    } else if near(left, mid_y) {
        DragMode::ResizeW
    } else if near(right, mid_y) {
        DragMode::ResizeE
    } else if rect.contains(px, py) {
        DragMode::Move
    } else {
        DragMode::NewRect
    }
}

#[derive(Clone)]
struct CaptureTarget {
    web_view: WebView,
    window: gtk4::Window,
}

#[derive(Clone)]
struct ScrollInfo {
    scroll_x: f64,
    scroll_y: f64,
    scroll_height: f64,
    inner_height: f64,
}

struct ScrollCaptureState {
    web_view: WebView,
    window: gtk4::Window,
    orig_scroll_x: f64,
    orig_scroll_y: f64,
    positions: Vec<f64>,
    step_index: usize,
    prev_y_px: Option<usize>,
    out_width: usize,
    out_height: usize,
    pixels: Vec<u8>,
}

/// Croppable screenshot overlay displayed over the web content area.
#[derive(Clone)]
pub struct ScreenshotOverlay {
    pub root: Overlay,
    drawing_area: DrawingArea,
    crop: Rc<Cell<CropRect>>,
    initialized: Rc<Cell<bool>>,
    is_dragging: Rc<Cell<bool>>,
    target: Rc<RefCell<Option<CaptureTarget>>>,
}

impl ScreenshotOverlay {
    pub fn new() -> Self {
        let root = Overlay::new();
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_visible(false);
        root.add_css_class("screenshot-overlay");

        let drawing_area = DrawingArea::new();
        drawing_area.set_hexpand(true);
        drawing_area.set_vexpand(true);
        drawing_area.set_focusable(true);
        drawing_area.set_cursor_from_name(Some("crosshair"));
        root.set_child(Some(&drawing_area));

        let crop = Rc::new(Cell::new(CropRect::default()));
        let initialized = Rc::new(Cell::new(false));
        let is_dragging = Rc::new(Cell::new(false));
        let drag_mode = Rc::new(Cell::new(DragMode::None));
        let drag_start_crop = Rc::new(Cell::new(CropRect::default()));
        let drag_origin = Rc::new(Cell::new((0.0_f64, 0.0_f64)));
        let target: Rc<RefCell<Option<CaptureTarget>>> = Rc::new(RefCell::new(None));

        // Drawing routine: dim scrim, clear crop interior, border, handles, dimensions pill.
        {
            let crop = crop.clone();
            let initialized = initialized.clone();
            let is_dragging = is_dragging.clone();
            drawing_area.set_draw_func(move |_area, cr, width, height| {
                let w = width as f64;
                let h = height as f64;
                if w <= 1.0 || h <= 1.0 {
                    return;
                }

                if !initialized.get() {
                    crop.set(CropRect::centered_square(w, h));
                    initialized.set(true);
                }
                let rect = crop.get().clamp_to(w, h);
                crop.set(rect);

                // Dark scrim outside the crop rect.
                cr.save().ok();
                cr.rectangle(0.0, 0.0, w, h);
                cr.rectangle(rect.x, rect.y, rect.w, rect.h);
                cr.set_fill_rule(gtk4::cairo::FillRule::EvenOdd);
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.48);
                let _ = cr.fill();
                cr.restore().ok();

                // Rule-of-thirds grid while dragging (or subtle when idle).
                let grid_alpha = if is_dragging.get() { 0.42 } else { 0.16 };
                cr.set_source_rgba(1.0, 1.0, 1.0, grid_alpha);
                cr.set_line_width(1.0);
                for i in 1..3 {
                    let t = i as f64 / 3.0;
                    let gx = rect.x + rect.w * t;
                    let gy = rect.y + rect.h * t;
                    cr.move_to(gx, rect.y);
                    cr.line_to(gx, rect.bottom());
                    cr.move_to(rect.x, gy);
                    cr.line_to(rect.right(), gy);
                }
                let _ = cr.stroke();

                // Outer dark hairline for contrast on light websites.
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.45);
                cr.set_line_width(3.0);
                cr.rectangle(rect.x, rect.y, rect.w, rect.h);
                let _ = cr.stroke();

                // Crisp white border.
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
                cr.set_line_width(1.5);
                cr.rectangle(rect.x, rect.y, rect.w, rect.h);
                let _ = cr.stroke();

                // Corner L-bracket handles.
                let arm = HANDLE_ARM_LEN.min(rect.w / 3.0).min(rect.h / 3.0);
                cr.set_line_cap(gtk4::cairo::LineCap::Round);
                cr.set_line_join(gtk4::cairo::LineJoin::Round);

                let draw_corners = || {
                    // Top-left
                    cr.move_to(rect.x, rect.y + arm);
                    cr.line_to(rect.x, rect.y);
                    cr.line_to(rect.x + arm, rect.y);
                    // Top-right
                    cr.move_to(rect.right() - arm, rect.y);
                    cr.line_to(rect.right(), rect.y);
                    cr.line_to(rect.right(), rect.y + arm);
                    // Bottom-right
                    cr.move_to(rect.right(), rect.bottom() - arm);
                    cr.line_to(rect.right(), rect.bottom());
                    cr.line_to(rect.right() - arm, rect.bottom());
                    // Bottom-left
                    cr.move_to(rect.x + arm, rect.bottom());
                    cr.line_to(rect.x, rect.bottom());
                    cr.line_to(rect.x, rect.bottom() - arm);
                };

                // Edge midpoint handles.
                let draw_edges = || {
                    let half_edge_x = (EDGE_HANDLE_LEN / 2.0).min(rect.w / 4.0);
                    let half_edge_y = (EDGE_HANDLE_LEN / 2.0).min(rect.h / 4.0);
                    let mid_x = rect.x + rect.w / 2.0;
                    let mid_y = rect.y + rect.h / 2.0;
                    // Top
                    cr.move_to(mid_x - half_edge_x, rect.y);
                    cr.line_to(mid_x + half_edge_x, rect.y);
                    // Bottom
                    cr.move_to(mid_x - half_edge_x, rect.bottom());
                    cr.line_to(mid_x + half_edge_x, rect.bottom());
                    // Left
                    cr.move_to(rect.x, mid_y - half_edge_y);
                    cr.line_to(rect.x, mid_y + half_edge_y);
                    // Right
                    cr.move_to(rect.right(), mid_y - half_edge_y);
                    cr.line_to(rect.right(), mid_y + half_edge_y);
                };

                cr.set_source_rgba(0.0, 0.0, 0.0, 0.45);
                cr.set_line_width(5.5);
                draw_corners();
                draw_edges();
                let _ = cr.stroke();

                cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
                cr.set_line_width(3.5);
                draw_corners();
                draw_edges();
                let _ = cr.stroke();

                // Dimension badge.
                let dim_text = format!("{} × {}", rect.w.round() as i32, rect.h.round() as i32);
                cr.select_font_face(
                    "Sans",
                    gtk4::cairo::FontSlant::Normal,
                    gtk4::cairo::FontWeight::Bold,
                );
                cr.set_font_size(12.0);
                if let Ok(extents) = cr.text_extents(&dim_text) {
                    let pad_x = 8.0;
                    let pad_y = 4.0;
                    let badge_w = extents.width() + pad_x * 2.0;
                    let badge_h = extents.height() + pad_y * 2.0;
                    let badge_x = rect.x.clamp(8.0, (w - badge_w - 8.0).max(8.0));
                    let badge_y = if rect.y >= badge_h + 10.0 {
                        rect.y - badge_h - 8.0
                    } else {
                        rect.y + 10.0
                    };

                    draw_rounded_rect(cr, badge_x, badge_y, badge_w, badge_h, 6.0);
                    cr.set_source_rgba(0.08, 0.08, 0.08, 0.82);
                    let _ = cr.fill();

                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
                    cr.move_to(
                        badge_x + pad_x - extents.x_bearing(),
                        badge_y + pad_y - extents.y_bearing(),
                    );
                    let _ = cr.show_text(&dim_text);
                }
            });
        }

        // Hover cursor updates.
        {
            let crop = crop.clone();
            let is_dragging = is_dragging.clone();
            let da = drawing_area.clone();
            let motion = EventControllerMotion::new();
            motion.connect_motion(move |_, x, y| {
                if is_dragging.get() {
                    return;
                }
                let mode = hit_test(crop.get(), x, y);
                da.set_cursor_from_name(Some(mode.cursor_name()));
            });
            drawing_area.add_controller(motion);
        }

        // Dragging: move, resize handles, or draw a new rectangle.
        {
            let crop = crop.clone();
            let is_dragging = is_dragging.clone();
            let drag_mode = drag_mode.clone();
            let drag_start_crop = drag_start_crop.clone();
            let drag_origin = drag_origin.clone();
            let da = drawing_area.clone();

            let drag = GestureDrag::new();
            drag.set_button(gdk::BUTTON_PRIMARY);
            {
                let crop = crop.clone();
                let is_dragging = is_dragging.clone();
                let drag_mode = drag_mode.clone();
                let drag_start_crop = drag_start_crop.clone();
                let drag_origin = drag_origin.clone();
                let da = da.clone();
                drag.connect_drag_begin(move |_, start_x, start_y| {
                    da.grab_focus();
                    let cur = crop.get();
                    let mode = hit_test(cur, start_x, start_y);
                    drag_mode.set(mode);
                    drag_start_crop.set(cur);
                    drag_origin.set((start_x, start_y));
                    is_dragging.set(true);
                    da.set_cursor_from_name(Some(mode.cursor_name()));
                    if mode == DragMode::NewRect {
                        crop.set(CropRect {
                            x: start_x,
                            y: start_y,
                            w: 1.0,
                            h: 1.0,
                        });
                    }
                    da.queue_draw();
                });
            }
            {
                let crop = crop.clone();
                let drag_mode = drag_mode.clone();
                let drag_start_crop = drag_start_crop.clone();
                let drag_origin = drag_origin.clone();
                let da = da.clone();
                drag.connect_drag_update(move |_, dx, dy| {
                    let max_w = da.width() as f64;
                    let max_h = da.height() as f64;
                    let s = drag_start_crop.get();
                    let (ox, oy) = drag_origin.get();
                    let mode = drag_mode.get();

                    let next = match mode {
                        DragMode::None => return,
                        DragMode::Move => CropRect {
                            x: (s.x + dx).clamp(0.0, (max_w - s.w).max(0.0)),
                            y: (s.y + dy).clamp(0.0, (max_h - s.h).max(0.0)),
                            w: s.w,
                            h: s.h,
                        },
                        DragMode::NewRect => {
                            let x2 = (ox + dx).clamp(0.0, max_w);
                            let y2 = (oy + dy).clamp(0.0, max_h);
                            CropRect {
                                x: ox,
                                y: oy,
                                w: x2 - ox,
                                h: y2 - oy,
                            }
                            .normalized()
                            .clamp_to(max_w, max_h)
                        }
                        _ => resize_rect(s, mode, dx, dy, max_w, max_h),
                    };

                    crop.set(next);
                    da.queue_draw();
                });
            }
            {
                let is_dragging = is_dragging.clone();
                let drag_mode = drag_mode.clone();
                let da = da.clone();
                drag.connect_drag_end(move |_, _, _| {
                    is_dragging.set(false);
                    drag_mode.set(DragMode::None);
                    da.queue_draw();
                });
            }
            drawing_area.add_controller(drag);
        }

        // Bottom floating action bar.
        let toolbar = GtkBox::new(Orientation::Horizontal, 6);
        toolbar.set_valign(Align::Center);
        toolbar.add_css_class("screenshot-toolbar");

        let capture_content = GtkBox::new(Orientation::Horizontal, 6);
        capture_content.set_valign(Align::Center);
        let capture_icon = gtk4::Image::from_icon_name("camera-photo-symbolic");
        capture_icon.set_pixel_size(15);
        let capture_label = Label::new(Some("Screenshot"));
        capture_content.append(&capture_icon);
        capture_content.append(&capture_label);

        let capture_btn = Button::new();
        capture_btn.set_has_frame(false);
        capture_btn.set_focus_on_click(false);
        capture_btn.set_tooltip_text(Some("Capture selected area (Enter)"));
        capture_btn.add_css_class("screenshot-action-btn");
        capture_btn.add_css_class("screenshot-primary-btn");
        capture_btn.set_child(Some(&capture_content));

        let scroll_content = GtkBox::new(Orientation::Horizontal, 6);
        scroll_content.set_valign(Align::Center);
        let scroll_icon = gtk4::Image::from_icon_name("view-paged-symbolic");
        scroll_icon.set_pixel_size(15);
        let scroll_label = Label::new(Some("Scrolling Screenshot"));
        scroll_content.append(&scroll_icon);
        scroll_content.append(&scroll_label);

        let scroll_btn = Button::new();
        scroll_btn.set_has_frame(false);
        scroll_btn.set_focus_on_click(false);
        scroll_btn.set_tooltip_text(Some("Capture full scrolling page"));
        scroll_btn.add_css_class("screenshot-action-btn");
        scroll_btn.add_css_class("screenshot-secondary-btn");
        scroll_btn.set_child(Some(&scroll_content));

        let sep = Separator::new(Orientation::Vertical);
        sep.set_margin_top(4);
        sep.set_margin_bottom(4);
        sep.add_css_class("screenshot-sep");

        let cancel_btn = Button::from_icon_name("window-close-symbolic");
        cancel_btn.set_has_frame(false);
        cancel_btn.set_focus_on_click(false);
        cancel_btn.set_tooltip_text(Some("Cancel (Esc)"));
        cancel_btn.add_css_class("screenshot-cancel-btn");

        toolbar.append(&capture_btn);
        toolbar.append(&scroll_btn);
        toolbar.append(&sep);
        toolbar.append(&cancel_btn);

        let toolbar_wrap = GtkBox::new(Orientation::Horizontal, 0);
        toolbar_wrap.set_halign(Align::Center);
        toolbar_wrap.set_valign(Align::End);
        toolbar_wrap.set_margin_bottom(24);
        toolbar_wrap.append(&toolbar);
        root.add_overlay(&toolbar_wrap);

        let overlay = Self {
            root,
            drawing_area,
            crop,
            initialized,
            is_dragging,
            target,
        };

        // Wire buttons.
        {
            let ov = overlay.clone();
            capture_btn.connect_clicked(move |_| {
                ov.trigger_capture();
            });
        }
        {
            let ov = overlay.clone();
            scroll_btn.connect_clicked(move |_| {
                ov.trigger_scrolling_capture();
            });
        }
        {
            let ov = overlay.clone();
            cancel_btn.connect_clicked(move |_| {
                ov.cancel();
            });
        }

        // Keyboard shortcuts: Esc to cancel, Enter to capture.
        {
            let ov = overlay.clone();
            let key_ctrl = EventControllerKey::new();
            key_ctrl.set_propagation_phase(PropagationPhase::Capture);
            key_ctrl.connect_key_pressed(move |_, key, _, _| match key {
                gdk::Key::Escape => {
                    ov.cancel();
                    glib::Propagation::Stop
                }
                gdk::Key::Return | gdk::Key::KP_Enter => {
                    ov.trigger_capture();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            });
            overlay.root.add_controller(key_ctrl);
        }

        overlay
    }

    pub fn open(&self, web_view: &WebView, window: &gtk4::Window) {
        *self.target.borrow_mut() = Some(CaptureTarget {
            web_view: web_view.clone(),
            window: window.clone(),
        });
        self.is_dragging.set(false);
        self.initialized.set(false);
        let w = self.drawing_area.width() as f64;
        let h = self.drawing_area.height() as f64;
        if w > 1.0 && h > 1.0 {
            self.crop.set(CropRect::centered_square(w, h));
            self.initialized.set(true);
        }
        self.root.set_visible(true);
        self.drawing_area.queue_draw();

        let da_weak = self.drawing_area.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(da) = da_weak.upgrade() {
                da.grab_focus();
            }
        });
    }

    pub fn cancel(&self) {
        self.is_dragging.set(false);
        self.root.set_visible(false);
        *self.target.borrow_mut() = None;
    }

    fn compute_crop_in_webview(&self, web_view: &WebView) -> (f64, f64, f64, f64, f64, f64) {
        let rect = self.crop.get();
        let wv_w = web_view.width().max(1) as f64;
        let wv_h = web_view.height().max(1) as f64;

        let origin = self
            .drawing_area
            .compute_point(web_view, &graphene::Point::new(rect.x as f32, rect.y as f32))
            .map(|p| (p.x() as f64, p.y() as f64))
            .unwrap_or((rect.x, rect.y));

        let x = origin.0.clamp(0.0, wv_w);
        let y = origin.1.clamp(0.0, wv_h);
        let w = rect.w.clamp(1.0, (wv_w - x).max(1.0));
        let h = rect.h.clamp(1.0, (wv_h - y).max(1.0));
        (x, y, w, h, wv_w, wv_h)
    }

    fn trigger_capture(&self) {
        let Some(target) = self.target.borrow_mut().take() else {
            self.cancel();
            return;
        };
        let (crop_x, crop_y, crop_w, crop_h, wv_w, wv_h) =
            self.compute_crop_in_webview(&target.web_view);
        self.root.set_visible(false);

        let web_view = target.web_view;
        let window = target.window;
        glib::timeout_add_local_once(Duration::from_millis(HIDE_BEFORE_SNAPSHOT_MS), move || {
            web_view.snapshot(
                SnapshotRegion::Visible,
                SnapshotOptions::NONE,
                gio::Cancellable::NONE,
                move |res| {
                    let Ok(texture) = res else {
                        if let Err(err) = res {
                            eprintln!("Screenshot snapshot failed: {err}");
                        }
                        return;
                    };
                    let tex_w = texture.width();
                    let tex_h = texture.height();
                    if tex_w <= 0 || tex_h <= 0 {
                        return;
                    }
                    let scale_x = tex_w as f64 / wv_w;
                    let scale_y = tex_h as f64 / wv_h;

                    let px_x = (crop_x * scale_x).round().clamp(0.0, (tex_w - 1) as f64) as usize;
                    let px_y = (crop_y * scale_y).round().clamp(0.0, (tex_h - 1) as f64) as usize;
                    let px_w = (crop_w * scale_x)
                        .round()
                        .clamp(1.0, (tex_w as usize - px_x) as f64) as usize;
                    let px_h = (crop_h * scale_y)
                        .round()
                        .clamp(1.0, (tex_h as usize - px_y) as f64) as usize;

                    let mut downloader = gdk::TextureDownloader::new(&texture);
                    downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
                    let (bytes, stride) = downloader.download_bytes();

                    let cropped = crop_rgba_bytes(&bytes, stride, px_x, px_y, px_w, px_h);
                    let out_stride = px_w * 4;
                    let cropped_tex = gdk::MemoryTexture::new(
                        px_w as i32,
                        px_h as i32,
                        gdk::MemoryFormat::R8g8b8a8,
                        &glib::Bytes::from_owned(cropped),
                        out_stride,
                    );
                    prompt_save_texture(cropped_tex.upcast::<gdk::Texture>(), &window, false);
                },
            );
        });
    }

    fn trigger_scrolling_capture(&self) {
        let Some(target) = self.target.borrow_mut().take() else {
            self.cancel();
            return;
        };
        self.root.set_visible(false);

        let web_view = target.web_view;
        let window = target.window;
        glib::timeout_add_local_once(Duration::from_millis(HIDE_BEFORE_SNAPSHOT_MS), move || {
            let query_js = "\
                JSON.stringify({\
                    scrollX: window.scrollX || 0,\
                    scrollY: window.scrollY || 0,\
                    scrollHeight: Math.max(\
                        document.documentElement ? document.documentElement.scrollHeight : 0,\
                        document.body ? document.body.scrollHeight : 0\
                    ),\
                    innerHeight: window.innerHeight || 1\
                })";
            let wv_cb = web_view.clone();
            let win_cb = window.clone();
            web_view.evaluate_javascript(
                query_js,
                None,
                None,
                gio::Cancellable::NONE,
                move |eval_res| {
                    let info = eval_res
                        .ok()
                        .and_then(|v| parse_scroll_info(&v.to_str()))
                        .unwrap_or(ScrollInfo {
                            scroll_x: 0.0,
                            scroll_y: 0.0,
                            scroll_height: 0.0,
                            inner_height: 1.0,
                        });

                    let max_scroll = (info.scroll_height - info.inner_height).max(0.0);
                    let mut positions = Vec::new();
                    if max_scroll <= 1.0 {
                        positions.push(info.scroll_y);
                    } else {
                        let step = info.inner_height.max(1.0);
                        let mut y = 0.0;
                        while y < max_scroll - 1.0 && positions.len() < MAX_SCROLL_STEPS - 1 {
                            positions.push(y);
                            y += step;
                        }
                        positions.push(max_scroll);
                    }

                    let state = ScrollCaptureState {
                        web_view: wv_cb,
                        window: win_cb,
                        orig_scroll_x: info.scroll_x,
                        orig_scroll_y: info.scroll_y,
                        positions,
                        step_index: 0,
                        prev_y_px: None,
                        out_width: 0,
                        out_height: 0,
                        pixels: Vec::new(),
                    };
                    run_scroll_capture_step(state);
                },
            );
        });
    }
}

fn run_scroll_capture_step(mut state: ScrollCaptureState) {
    if state.step_index >= state.positions.len() || state.out_height >= MAX_SCROLL_HEIGHT_PX {
        finalize_scroll_capture(state);
        return;
    }

    let target_y = state.positions[state.step_index];
    let scroll_js = format!(
        "(() => {{\
            window.scrollTo({{ left: {}, top: {}, behavior: 'instant' }});\
            return JSON.stringify({{\
                scrollX: window.scrollX || 0,\
                scrollY: window.scrollY || 0,\
                scrollHeight: Math.max(\
                    document.documentElement ? document.documentElement.scrollHeight : 0,\
                    document.body ? document.body.scrollHeight : 0\
                ),\
                innerHeight: window.innerHeight || 1\
            }});\
        }})()",
        state.orig_scroll_x, target_y
    );
    let wv = state.web_view.clone();
    wv.evaluate_javascript(
        &scroll_js,
        None,
        None,
        gio::Cancellable::NONE,
        move |eval_res| {
            let actual = eval_res
                .ok()
                .and_then(|v| parse_scroll_info(&v.to_str()));
            let actual_y = actual.as_ref().map(|i| i.scroll_y).unwrap_or(target_y);
            let inner_h = actual
                .as_ref()
                .map(|i| i.inner_height)
                .filter(|&h| h > 1.0)
                .unwrap_or_else(|| state.web_view.height().max(1) as f64);

            glib::timeout_add_local_once(Duration::from_millis(SCROLL_SETTLE_MS), move || {
                let wv_snap = state.web_view.clone();
                wv_snap.snapshot(
                    SnapshotRegion::Visible,
                    SnapshotOptions::NONE,
                    gio::Cancellable::NONE,
                    move |res| {
                        let Ok(texture) = res else {
                            if let Err(err) = res {
                                eprintln!("Scrolling screenshot snapshot failed: {err}");
                            }
                            finalize_scroll_capture(state);
                            return;
                        };

                        let tex_w = texture.width().max(0) as usize;
                        let tex_h = texture.height().max(0) as usize;
                        if tex_w == 0 || tex_h == 0 {
                            finalize_scroll_capture(state);
                            return;
                        }

                        let mut downloader = gdk::TextureDownloader::new(&texture);
                        downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
                        let (bytes, stride) = downloader.download_bytes();

                        let scale_y = tex_h as f64 / inner_h;
                        let cur_y_px = (actual_y * scale_y).round().max(0.0) as usize;

                        let skip_rows = match state.prev_y_px {
                            Some(prev_y) => {
                                let prev_bottom = prev_y + tex_h;
                                prev_bottom.saturating_sub(cur_y_px).min(tex_h)
                            }
                            None => 0,
                        };

                        let remaining_cap = MAX_SCROLL_HEIGHT_PX.saturating_sub(state.out_height);
                        let take_rows = tex_h.saturating_sub(skip_rows).min(remaining_cap);

                        if state.out_width == 0 {
                            state.out_width = tex_w;
                        }

                        if take_rows > 0 && tex_w == state.out_width {
                            let strip = crop_rgba_bytes(&bytes, stride, 0, skip_rows, tex_w, take_rows);
                            state.pixels.extend_from_slice(&strip);
                            state.out_height += take_rows;
                        }

                        state.prev_y_px = Some(cur_y_px);
                        state.step_index += 1;
                        run_scroll_capture_step(state);
                    },
                );
            });
        },
    );
}

fn finalize_scroll_capture(state: ScrollCaptureState) {
    let restore_js = format!(
        "window.scrollTo({{ left: {}, top: {}, behavior: 'instant' }});",
        state.orig_scroll_x, state.orig_scroll_y
    );
    state
        .web_view
        .evaluate_javascript(&restore_js, None, None, gio::Cancellable::NONE, |_| {});

    if state.out_width == 0 || state.out_height == 0 || state.pixels.is_empty() {
        return;
    }

    let out_stride = state.out_width * 4;
    let tex = gdk::MemoryTexture::new(
        state.out_width as i32,
        state.out_height as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(state.pixels),
        out_stride,
    );
    prompt_save_texture(tex.upcast::<gdk::Texture>(), &state.window, true);
}

fn prompt_save_texture(texture: gdk::Texture, parent: &gtk4::Window, is_scrolling: bool) {
    let prefix = if is_scrolling {
        "scrolling-screenshot"
    } else {
        "screenshot"
    };
    let stamp = glib::DateTime::now_local()
        .ok()
        .and_then(|dt| dt.format("%Y-%m-%d-%H%M%S").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "capture".to_string());
    let filename = format!("{prefix}-{stamp}.png");

    let dialog = gtk4::FileDialog::builder()
        .title(if is_scrolling {
            "Save Scrolling Screenshot"
        } else {
            "Save Screenshot"
        })
        .initial_name(&filename)
        .initial_folder(&gio::File::for_path(default_downloads_dir()))
        .build();

    dialog.save(Some(parent), gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else {
            return;
        };
        let Some(path) = file.path() else {
            return;
        };
        if let Err(err) = texture.save_to_png(&path) {
            eprintln!("Failed to save screenshot to {}: {err}", path.display());
        }
    });
}

fn crop_rgba_bytes(
    src: &glib::Bytes,
    src_stride: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
) -> Vec<u8> {
    let data = src.as_ref();
    let row_bytes = w * 4;
    let mut out = Vec::with_capacity(row_bytes * h);
    for row in 0..h {
        let src_start = (y + row) * src_stride + x * 4;
        let src_end = src_start + row_bytes;
        if src_end <= data.len() {
            out.extend_from_slice(&data[src_start..src_end]);
        } else {
            out.resize(out.len() + row_bytes, 0);
        }
    }
    out
}

fn parse_scroll_info(json: &str) -> Option<ScrollInfo> {
    let val: serde_json::Value = serde_json::from_str(json).ok()?;
    Some(ScrollInfo {
        scroll_x: val.get("scrollX")?.as_f64()?,
        scroll_y: val.get("scrollY")?.as_f64()?,
        scroll_height: val.get("scrollHeight")?.as_f64()?,
        inner_height: val.get("innerHeight")?.as_f64()?,
    })
}

fn resize_rect(
    s: CropRect,
    mode: DragMode,
    dx: f64,
    dy: f64,
    max_w: f64,
    max_h: f64,
) -> CropRect {
    let mut left = s.x;
    let mut top = s.y;
    let mut right = s.right();
    let mut bottom = s.bottom();

    match mode {
        DragMode::ResizeNW | DragMode::ResizeW | DragMode::ResizeSW => {
            left = (left + dx).clamp(0.0, (right - MIN_CROP_SIZE).max(0.0));
        }
        DragMode::ResizeNE | DragMode::ResizeE | DragMode::ResizeSE => {
            right = (right + dx).clamp((left + MIN_CROP_SIZE).min(max_w), max_w);
        }
        _ => {}
    }

    match mode {
        DragMode::ResizeNW | DragMode::ResizeN | DragMode::ResizeNE => {
            top = (top + dy).clamp(0.0, (bottom - MIN_CROP_SIZE).max(0.0));
        }
        DragMode::ResizeSW | DragMode::ResizeS | DragMode::ResizeSE => {
            bottom = (bottom + dy).clamp((top + MIN_CROP_SIZE).min(max_h), max_h);
        }
        _ => {}
    }

    CropRect {
        x: left,
        y: top,
        w: right - left,
        h: bottom - top,
    }
}

fn draw_rounded_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    let deg = std::f64::consts::PI / 180.0;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -90.0 * deg, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, 90.0 * deg);
    cr.arc(x + r, y + h - r, r, 90.0 * deg, 180.0 * deg);
    cr.arc(x + r, y + r, r, 180.0 * deg, 270.0 * deg);
    cr.close_path();
}

#[cfg(test)]
mod tests {
    use super::{CropRect, DragMode, crop_rgba_bytes, hit_test, parse_scroll_info, resize_rect};
    use gtk4::glib;

    #[test]
    fn centered_square_fits_and_centers() {
        let r = CropRect::centered_square(1000.0, 600.0);
        assert_eq!(r.w, r.h);
        assert_eq!(r.w, 360.0);
        assert_eq!(r.x, 320.0);
        assert_eq!(r.y, 120.0);
    }

    #[test]
    fn hit_test_detects_handles_interior_and_outside() {
        let r = CropRect {
            x: 100.0,
            y: 100.0,
            w: 200.0,
            h: 200.0,
        };
        assert_eq!(hit_test(r, 100.0, 100.0), DragMode::ResizeNW);
        assert_eq!(hit_test(r, 300.0, 300.0), DragMode::ResizeSE);
        assert_eq!(hit_test(r, 200.0, 100.0), DragMode::ResizeN);
        assert_eq!(hit_test(r, 300.0, 200.0), DragMode::ResizeE);
        assert_eq!(hit_test(r, 200.0, 200.0), DragMode::Move);
        assert_eq!(hit_test(r, 20.0, 20.0), DragMode::NewRect);
    }

    #[test]
    fn resize_rect_clamps_to_min_and_bounds() {
        let r = CropRect {
            x: 100.0,
            y: 100.0,
            w: 100.0,
            h: 100.0,
        };
        let shrunk = resize_rect(r, DragMode::ResizeNW, 500.0, 500.0, 400.0, 400.0);
        assert_eq!(shrunk.w, 32.0);
        assert_eq!(shrunk.h, 32.0);
        let expanded = resize_rect(r, DragMode::ResizeSE, 500.0, 500.0, 400.0, 400.0);
        assert_eq!(expanded.right(), 400.0);
        assert_eq!(expanded.bottom(), 400.0);
    }

    #[test]
    fn crop_rgba_respects_padded_stride() {
        // 3x2 image with stride 16 (4 padding bytes per row).
        let src = vec![
            1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 99, 99, 99, 99,
            10, 11, 12, 255, 13, 14, 15, 255, 16, 17, 18, 255, 99, 99, 99, 99,
        ];
        let bytes = glib::Bytes::from_owned(src);
        let cropped = crop_rgba_bytes(&bytes, 16, 1, 0, 2, 2);
        assert_eq!(
            cropped,
            vec![
                4, 5, 6, 255, 7, 8, 9, 255,
                13, 14, 15, 255, 16, 17, 18, 255,
            ]
        );
    }

    #[test]
    fn parse_scroll_info_extracts_fields() {
        let parsed = parse_scroll_info(
            r#"{"scrollX":10,"scrollY":240.5,"scrollHeight":3200,"innerHeight":800}"#,
        )
        .unwrap();
        assert_eq!(parsed.scroll_x, 10.0);
        assert_eq!(parsed.scroll_y, 240.5);
        assert_eq!(parsed.scroll_height, 3200.0);
        assert_eq!(parsed.inner_height, 800.0);
    }
}
