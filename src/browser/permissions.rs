//! Site permission classification, origin normalization, and WebKit6 support notes.
//!
//! Verified working on desktop WebKitGTK (with the PipeWire socket exposed to the sandbox):
//! - Notifications, Location (exact & approximate)
//! - Camera, Microphone, Camera + Microphone, Pan-Tilt-Zoom, Screen Share
//!
//! Unsupported or unavailable on desktop WebKitGTK (not Broski bugs):
//! - Idle Detection, Show Open File Picker, Show Directory Picker, NFC (Chromium-only)
//! - Protocol Handler (`registerProtocolHandler`), MIDI / MIDI + SysEx, Bluetooth, USB, Serial, HID,
//!   Persistent Storage, WebAuthn Attestation, `<keygen>` (unsupported in WebKitGTK)
//! - Device Orientation / Device Motion (no desktop accelerometer/gyroscope backend)
//! - Virtual Reality / Augmented Reality (WebXR): `XRPermissionRequest` is handled, requires an
//!   active OpenXR/WebXR runtime
//! - Encrypted Media (EME): `MediaKeySystemPermissionRequest` is handled, requires a separate CDM
//!   (e.g. Widevine)

use webkit6::functions::{
    user_media_permission_is_for_audio_device, user_media_permission_is_for_display_device,
    user_media_permission_is_for_video_device,
};
use webkit6::prelude::*;
use webkit6::{
    ClipboardPermissionRequest, DeviceInfoPermissionRequest, GeolocationPermissionRequest,
    MediaKeySystemPermissionRequest, NotificationPermissionRequest, PermissionRequest,
    PermissionState, PointerLockPermissionRequest, SecurityOrigin, UserMediaPermissionRequest,
    WebsiteDataAccessPermissionRequest, XRPermissionRequest,
};

/// All site permissions supported by WebKit6.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionKind {
    Microphone,
    Camera,
    ScreenShare,
    Geolocation,
    Notifications,
    Clipboard,
    DeviceInfo,
    MediaKeySystem,
    PointerLock,
    WebsiteDataAccess,
    Xr,
}

impl PermissionKind {
    pub const ALL: &'static [PermissionKind] = &[
        Self::Microphone,
        Self::Camera,
        Self::ScreenShare,
        Self::Geolocation,
        Self::Notifications,
        Self::Clipboard,
        Self::DeviceInfo,
        Self::MediaKeySystem,
        Self::PointerLock,
        Self::WebsiteDataAccess,
        Self::Xr,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Microphone => "microphone",
            Self::Camera => "camera",
            Self::ScreenShare => "screen_share",
            Self::Geolocation => "geolocation",
            Self::Notifications => "notifications",
            Self::Clipboard => "clipboard",
            Self::DeviceInfo => "device_info",
            Self::MediaKeySystem => "media_key_system",
            Self::PointerLock => "pointer_lock",
            Self::WebsiteDataAccess => "website_data_access",
            Self::Xr => "xr",
        }
    }

    pub fn from_str_exact(s: &str) -> Option<Self> {
        match s {
            "microphone" => Some(Self::Microphone),
            "camera" => Some(Self::Camera),
            "screen_share" => Some(Self::ScreenShare),
            "geolocation" => Some(Self::Geolocation),
            "notifications" => Some(Self::Notifications),
            "clipboard" => Some(Self::Clipboard),
            "device_info" => Some(Self::DeviceInfo),
            "media_key_system" => Some(Self::MediaKeySystem),
            "pointer_lock" => Some(Self::PointerLock),
            "website_data_access" => Some(Self::WebsiteDataAccess),
            "xr" => Some(Self::Xr),
            _ => None,
        }
    }

    /// Maps a WebKit `PermissionStateQuery::name()` string to a `PermissionKind`.
    pub fn from_webkit_query_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "microphone" => Some(Self::Microphone),
            "camera" => Some(Self::Camera),
            "display-capture" => Some(Self::ScreenShare),
            "geolocation" => Some(Self::Geolocation),
            "notifications" => Some(Self::Notifications),
            "clipboard-read" => Some(Self::Clipboard),
            "screen-wake-lock" => None,
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Microphone => "Microphone",
            Self::Camera => "Camera",
            Self::ScreenShare => "Screen Sharing",
            Self::Geolocation => "Location",
            Self::Notifications => "Notifications",
            Self::Clipboard => "Clipboard",
            Self::DeviceInfo => "Media Devices",
            Self::MediaKeySystem => "Protected Media",
            Self::PointerLock => "Pointer Lock",
            Self::WebsiteDataAccess => "Cross-Site Data",
            Self::Xr => "AR / VR (WebXR)",
        }
    }

    pub fn prompt_phrase(self) -> &'static str {
        match self {
            Self::Microphone => "use your microphone",
            Self::Camera => "use your camera",
            Self::ScreenShare => "share your screen",
            Self::Geolocation => "access your location",
            Self::Notifications => "show notifications",
            Self::Clipboard => "read your clipboard",
            Self::DeviceInfo => "list your media devices",
            Self::MediaKeySystem => "play protected media (DRM)",
            Self::PointerLock => "lock your pointer",
            Self::WebsiteDataAccess => "access cookies and website data",
            Self::Xr => "start an AR/VR session",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Microphone => "audio-input-microphone-symbolic",
            Self::Camera => "camera-video-symbolic",
            Self::ScreenShare => "video-display-symbolic",
            Self::Geolocation => "find-location-symbolic",
            Self::Notifications => "preferences-system-notifications-symbolic",
            Self::Clipboard => "edit-paste-symbolic",
            Self::DeviceInfo => "multimedia-volume-control-symbolic",
            Self::MediaKeySystem => "changes-prevent-symbolic",
            Self::PointerLock => "input-mouse-symbolic",
            Self::WebsiteDataAccess => "folder-remote-symbolic",
            Self::Xr => "applications-games-symbolic",
        }
    }
}

/// Stored per-origin decision for a permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PermissionDecision {
    #[default]
    Ask,
    Allow,
    Deny,
}

impl PermissionDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "allow" => Self::Allow,
            "deny" => Self::Deny,
            _ => Self::Ask,
        }
    }

    pub fn to_webkit_state(self) -> PermissionState {
        match self {
            Self::Allow => PermissionState::Granted,
            Self::Deny => PermissionState::Denied,
            Self::Ask => PermissionState::Prompt,
        }
    }

    pub fn to_dropdown_index(self) -> u32 {
        match self {
            Self::Ask => 0,
            Self::Allow => 1,
            Self::Deny => 2,
        }
    }

    pub fn from_dropdown_index(idx: u32) -> Self {
        match idx {
            1 => Self::Allow,
            2 => Self::Deny,
            _ => Self::Ask,
        }
    }
}

/// Classifies a `WebKitPermissionRequest` into one or more `PermissionKind`s.
pub fn classify_permission_request(request: &PermissionRequest) -> Vec<PermissionKind> {
    if let Some(um) = request.downcast_ref::<UserMediaPermissionRequest>() {
        let mut kinds = Vec::new();
        if user_media_permission_is_for_display_device(um) {
            kinds.push(PermissionKind::ScreenShare);
        } else {
            if user_media_permission_is_for_audio_device(um) || um.is_for_audio_device() {
                kinds.push(PermissionKind::Microphone);
            }
            if user_media_permission_is_for_video_device(um) || um.is_for_video_device() {
                kinds.push(PermissionKind::Camera);
            }
        }
        if kinds.is_empty() {
            kinds.push(PermissionKind::Camera);
        }
        kinds
    } else if request.is::<GeolocationPermissionRequest>() {
        vec![PermissionKind::Geolocation]
    } else if request.is::<NotificationPermissionRequest>() {
        vec![PermissionKind::Notifications]
    } else if request.is::<ClipboardPermissionRequest>() {
        vec![PermissionKind::Clipboard]
    } else if request.is::<DeviceInfoPermissionRequest>() {
        vec![PermissionKind::DeviceInfo]
    } else if request.is::<MediaKeySystemPermissionRequest>() {
        vec![PermissionKind::MediaKeySystem]
    } else if request.is::<PointerLockPermissionRequest>() {
        vec![PermissionKind::PointerLock]
    } else if request.is::<WebsiteDataAccessPermissionRequest>() {
        vec![PermissionKind::WebsiteDataAccess]
    } else if request.is::<XRPermissionRequest>() {
        vec![PermissionKind::Xr]
    } else {
        Vec::new()
    }
}

/// Returns optional extra context for a permission request (e.g. cross-site domain details).
pub fn permission_request_detail(request: &PermissionRequest) -> Option<String> {
    if let Some(wd) = request.downcast_ref::<WebsiteDataAccessPermissionRequest>() {
        let req_domain = wd.requesting_domain();
        let cur_domain = wd.current_domain();
        if let (Some(req_d), Some(cur_d)) = (req_domain, cur_domain) {
            return Some(format!(
                "Allow {req_d} to access its cookies and data while on {cur_d}."
            ));
        }
    }
    None
}

/// Formats one or more permission kinds into a natural phrase.
pub fn format_permission_prompt_text(kinds: &[PermissionKind]) -> String {
    match kinds {
        [] => "request a permission".to_string(),
        [single] => single.prompt_phrase().to_string(),
        [first, second] => format!("{} and {}", first.prompt_phrase(), second.prompt_phrase()),
        many => {
            let mut parts: Vec<&str> = many.iter().map(|k| k.prompt_phrase()).collect();
            let last = parts.pop().unwrap_or_default();
            format!("{}, and {last}", parts.join(", "))
        }
    }
}

/// Extracts a normalized origin string (`scheme://host[:port]`) for permission storage.
/// Returns `None` for empty, internal (`broski://`), `about:`, or `data:` URIs.
pub fn normalize_origin(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (scheme_raw, rest) = trimmed.split_once("://")?;
    let scheme = scheme_raw.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    if host_port.is_empty() {
        return None;
    }

    let (host, port) = if host_port.starts_with('[') {
        let end = host_port.find(']')?;
        let ipv6 = &host_port[..=end];
        let port = host_port[end + 1..].strip_prefix(':');
        (ipv6.to_ascii_lowercase(), port)
    } else if let Some((h, p)) = host_port.rsplit_once(':') {
        if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
            (h.to_ascii_lowercase(), Some(p))
        } else {
            (host_port.to_ascii_lowercase(), None)
        }
    } else {
        (host_port.to_ascii_lowercase(), None)
    };

    if host.is_empty() {
        return None;
    }

    let default_port = if scheme == "https" { "443" } else { "80" };
    match port {
        Some(p) if p != default_port => Some(format!("{scheme}://{host}:{p}")),
        _ => Some(format!("{scheme}://{host}")),
    }
}

/// Converts a WebKit `SecurityOrigin` to a normalized origin key.
pub fn normalize_security_origin(origin: &SecurityOrigin) -> Option<String> {
    let s = origin.to_str();
    normalize_origin(s.as_str())
}

/// Returns a display-friendly host (with non-default port) from a normalized origin.
pub fn display_origin(origin: &str) -> &str {
    origin
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(origin)
}

#[cfg(test)]
mod tests {
    use super::{
        PermissionDecision, PermissionKind, display_origin, format_permission_prompt_text,
        normalize_origin,
    };

    #[test]
    fn normalizes_origins_and_strips_default_ports() {
        assert_eq!(
            normalize_origin("https://Example.COM:443/path?q=1"),
            Some("https://example.com".to_string())
        );
        assert_eq!(
            normalize_origin("http://localhost:8080/app"),
            Some("http://localhost:8080".to_string())
        );
        assert_eq!(
            normalize_origin("http://example.com:80/"),
            Some("http://example.com".to_string())
        );
        assert_eq!(
            normalize_origin("https://[::1]:8443/test"),
            Some("https://[::1]:8443".to_string())
        );
        assert_eq!(normalize_origin("broski://downloads"), None);
        assert_eq!(normalize_origin("about:blank"), None);
        assert_eq!(normalize_origin("file:///tmp/index.html"), None);
        assert_eq!(normalize_origin(""), None);
    }

    #[test]
    fn display_origin_strips_scheme() {
        assert_eq!(display_origin("https://example.com"), "example.com");
        assert_eq!(display_origin("http://localhost:3000"), "localhost:3000");
    }

    #[test]
    fn permission_decision_roundtrips() {
        for dec in [
            PermissionDecision::Ask,
            PermissionDecision::Allow,
            PermissionDecision::Deny,
        ] {
            assert_eq!(PermissionDecision::from_str_lossy(dec.as_str()), dec);
            assert_eq!(
                PermissionDecision::from_dropdown_index(dec.to_dropdown_index()),
                dec
            );
        }
    }

    #[test]
    fn permission_kind_roundtrips() {
        for kind in PermissionKind::ALL {
            assert_eq!(PermissionKind::from_str_exact(kind.as_str()), Some(*kind));
        }
        assert_eq!(
            PermissionKind::from_webkit_query_name("microphone"),
            Some(PermissionKind::Microphone)
        );
        assert_eq!(
            PermissionKind::from_webkit_query_name("camera"),
            Some(PermissionKind::Camera)
        );
        assert_eq!(
            PermissionKind::from_webkit_query_name("display-capture"),
            Some(PermissionKind::ScreenShare)
        );
        assert_eq!(
            PermissionKind::from_webkit_query_name("geolocation"),
            Some(PermissionKind::Geolocation)
        );
        assert_eq!(
            PermissionKind::from_webkit_query_name("notifications"),
            Some(PermissionKind::Notifications)
        );
    }

    #[test]
    fn formats_prompt_text_naturally() {
        assert_eq!(
            format_permission_prompt_text(&[PermissionKind::Microphone]),
            "use your microphone"
        );
        assert_eq!(
            format_permission_prompt_text(&[PermissionKind::Microphone, PermissionKind::Camera]),
            "use your microphone and use your camera"
        );
    }
}
