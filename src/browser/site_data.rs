use gtk4::glib;
use webkit6::{NetworkSession, WebsiteDataManager, WebsiteDataTypes};

/// Time ranges available in the Clear Browsing Data step slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearRange {
    Last15Minutes,
    LastHour,
    Last24Hours,
    Last7Days,
    Last30Days,
    Everything,
}

impl ClearRange {
    pub const MAX_STEP: f64 = 5.0;

    pub fn from_step(step: u32) -> Self {
        match step {
            0 => Self::Last15Minutes,
            1 => Self::LastHour,
            2 => Self::Last24Hours,
            3 => Self::Last7Days,
            4 => Self::Last30Days,
            _ => Self::Everything,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Last15Minutes => "Last 15 minutes",
            Self::LastHour => "Last hour",
            Self::Last24Hours => "Last 24 hours",
            Self::Last7Days => "Last 7 days",
            Self::Last30Days => "Last 30 days",
            Self::Everything => "Everything",
        }
    }

    pub fn seconds(self) -> Option<i64> {
        match self {
            Self::Last15Minutes => Some(15 * 60),
            Self::LastHour => Some(60 * 60),
            Self::Last24Hours => Some(24 * 60 * 60),
            Self::Last7Days => Some(7 * 24 * 60 * 60),
            Self::Last30Days => Some(30 * 24 * 60 * 60),
            Self::Everything => None,
        }
    }

    pub fn webkit_timespan(self) -> glib::TimeSpan {
        match self.seconds() {
            Some(secs) => glib::TimeSpan::from_seconds(secs),
            None => glib::TimeSpan::from_seconds(0),
        }
    }
}

/// Extracts the lowercased hostname (without port) from a URL string.
pub fn extract_host(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port
            .split_once(']')
            .map(|(ipv6, _)| format!("{ipv6}]"))
            .unwrap_or_else(|| host_port.to_string())
    } else {
        host_port
            .split(':')
            .next()
            .unwrap_or_default()
            .to_string()
    };
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty() {
        None
    } else {
        Some(lower)
    }
}

/// Returns `true` when a WebKit `WebsiteData::name()` matches the given host
/// exactly or as a parent registrable domain (e.g. `github.com` matches `www.github.com`).
pub fn domain_matches_host(data_name: &str, host: &str) -> bool {
    let data = data_name.trim_end_matches('.').to_ascii_lowercase();
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if data.is_empty() || host.is_empty() {
        return false;
    }
    host == data || host.ends_with(&format!(".{data}"))
}

fn default_data_manager() -> Option<WebsiteDataManager> {
    NetworkSession::default().and_then(|s| s.website_data_manager())
}

/// Removes all WebKit website data matching the domain of `url`.
pub fn remove_site_data_for_url(url: &str) {
    let Some(host) = extract_host(url) else {
        return;
    };
    let Some(dm) = default_data_manager() else {
        return;
    };
    let dm_remove = dm.clone();
    dm.fetch(WebsiteDataTypes::ALL, None::<&gtk4::gio::Cancellable>, move |res| {
        let Ok(data_list) = res else {
            return;
        };
        let matching: Vec<_> = data_list
            .iter()
            .filter(|d| {
                d.name()
                    .is_some_and(|name| domain_matches_host(name.as_str(), &host))
            })
            .collect();
        if matching.is_empty() {
            return;
        }
        dm_remove.remove(
            WebsiteDataTypes::ALL,
            &matching,
            None::<&gtk4::gio::Cancellable>,
            move |remove_res| {
                if let Err(err) = remove_res {
                    eprintln!("Failed to remove site data for {host}: {err}");
                }
            },
        );
    });
}

/// Clears all WebKit website data modified within `range`.
pub fn clear_site_data(range: ClearRange) {
    let Some(dm) = default_data_manager() else {
        return;
    };
    dm.clear(
        WebsiteDataTypes::ALL,
        range.webkit_timespan(),
        None::<&gtk4::gio::Cancellable>,
        |res| {
            if let Err(err) = res {
                eprintln!("Failed to clear site data: {err}");
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::{ClearRange, domain_matches_host, extract_host};

    #[test]
    fn clear_range_steps_and_timespans() {
        assert_eq!(ClearRange::from_step(0), ClearRange::Last15Minutes);
        assert_eq!(ClearRange::from_step(0).seconds(), Some(900));
        assert_eq!(ClearRange::from_step(1), ClearRange::LastHour);
        assert_eq!(ClearRange::from_step(2), ClearRange::Last24Hours);
        assert_eq!(ClearRange::from_step(3), ClearRange::Last7Days);
        assert_eq!(ClearRange::from_step(4), ClearRange::Last30Days);
        assert_eq!(ClearRange::from_step(5), ClearRange::Everything);
        assert_eq!(ClearRange::from_step(5).seconds(), None);
        assert_eq!(ClearRange::from_step(99), ClearRange::Everything);
    }

    #[test]
    fn host_extraction_and_domain_matching() {
        assert_eq!(
            extract_host("https://www.github.com:443/akshdzn/broski?tab=code"),
            Some("www.github.com".to_string())
        );
        assert_eq!(
            extract_host("http://localhost:8080/test"),
            Some("localhost".to_string())
        );
        assert!(domain_matches_host("github.com", "github.com"));
        assert!(domain_matches_host("github.com", "www.github.com"));
        assert!(domain_matches_host("GITHUB.COM", "api.github.com"));
        assert!(!domain_matches_host("github.com", "notgithub.com"));
        assert!(!domain_matches_host("", "github.com"));
    }
}
