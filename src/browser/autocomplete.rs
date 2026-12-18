use std::collections::HashSet;
use std::time::Duration;

use crate::browser::url::{has_scheme, percent_encode};
use crate::db::Database;

const MAX_OPEN_TAB_SUGGESTIONS: usize = 4;
const MAX_HISTORY_SUGGESTIONS: usize = 5;
pub const MAX_SEARCH_SUGGESTIONS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestionKind {
    OpenTab { tab_id: u64 },
    History,
    SearchQuery,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    pub title: String,
    pub subtitle: String,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct OpenTabCandidate {
    pub id: u64,
    pub title: String,
    pub url: String,
}

/// Collects local suggestions in strict precedence:
/// 1. Open Tabs
/// 2. Visited Links + History (deduplicated against Open Tabs and by URL)
pub fn collect_local_suggestions(
    query: &str,
    open_tabs: &[OpenTabCandidate],
    active_tab_id: Option<u64>,
    db: &Database,
) -> Vec<Suggestion> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let needle = trimmed.to_ascii_lowercase();
    let mut results = Vec::new();
    let mut seen_urls = HashSet::new();

    // 1. Open Tabs
    for tab in open_tabs {
        if Some(tab.id) == active_tab_id || tab.url.is_empty() {
            continue;
        }
        let matches = tab.title.to_ascii_lowercase().contains(&needle)
            || tab.url.to_ascii_lowercase().contains(&needle);
        if matches {
            seen_urls.insert(tab.url.clone());
            let title = if tab.title.is_empty() {
                tab.url.clone()
            } else {
                tab.title.clone()
            };
            results.push(Suggestion {
                kind: SuggestionKind::OpenTab { tab_id: tab.id },
                title,
                subtitle: format!("Switch to Tab · {}", tab.url),
                url: tab.url.clone(),
            });
            if results.len() >= MAX_OPEN_TAB_SUGGESTIONS {
                break;
            }
        }
    }

    // 2. Visited Links + History
    let mut history_count = 0;
    if let Ok(entries) = db.search_history_distinct(trimmed, MAX_HISTORY_SUGGESTIONS + 6) {
        for entry in entries {
            if seen_urls.contains(&entry.url) {
                continue;
            }
            seen_urls.insert(entry.url.clone());
            let title = if entry.title.is_empty() {
                entry.url.clone()
            } else {
                entry.title
            };
            results.push(Suggestion {
                kind: SuggestionKind::History,
                title,
                subtitle: entry.url.clone(),
                url: entry.url,
            });
            history_count += 1;
            if history_count >= MAX_HISTORY_SUGGESTIONS {
                break;
            }
        }
    }

    results
}

/// Returns `true` when `query` should trigger a remote search-engine autocomplete request.
pub fn should_fetch_remote_suggestions(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() || has_scheme(trimmed) {
        return false;
    }
    if !trimmed.contains(' ')
        && (trimmed == "localhost"
            || trimmed.starts_with("localhost:")
            || trimmed.starts_with("localhost/")
            || trimmed.contains('.'))
    {
        return false;
    }
    true
}

/// Maps the configured search engine URL template to its OpenSearch-JSON suggestion endpoint.
pub fn autocomplete_endpoint(
    search_engine_template: &str,
    query: &str,
) -> Option<(&'static str, String)> {
    let encoded = percent_encode(query.trim());
    if encoded.is_empty() {
        return None;
    }

    if search_engine_template.contains("duckduckgo.com") {
        Some((
            "DuckDuckGo",
            format!("https://duckduckgo.com/ac/?q={encoded}&type=list"),
        ))
    } else if search_engine_template.contains("google.com") {
        Some((
            "Google",
            format!("https://suggestqueries.google.com/complete/search?client=firefox&q={encoded}"),
        ))
    } else if search_engine_template.contains("search.brave.com") {
        Some((
            "Brave Search",
            format!("https://search.brave.com/api/suggest?q={encoded}"),
        ))
    } else if search_engine_template.contains("bing.com") {
        Some((
            "Bing",
            format!("https://api.bing.com/osjson.aspx?query={encoded}"),
        ))
    } else {
        None
    }
}

pub fn build_search_url(search_engine_template: &str, query: &str) -> String {
    let encoded = percent_encode(query.trim());
    if search_engine_template.contains("%s") {
        search_engine_template.replace("%s", &encoded)
    } else {
        format!("{search_engine_template}{encoded}")
    }
}

/// Parses an OpenSearch JSON array (`[query, ["suggestion1", ...]]`) into `Suggestion` items.
pub fn parse_opensearch_suggestions(
    body: &str,
    engine_name: &str,
    search_engine_template: &str,
    limit: usize,
) -> Vec<Suggestion> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(items) = val.get(1).and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    items
        .iter()
        .filter_map(|item| item.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(limit)
        .map(|s| Suggestion {
            kind: SuggestionKind::SearchQuery,
            title: s.to_string(),
            subtitle: format!("Search with {engine_name}"),
            url: build_search_url(search_engine_template, s),
        })
        .collect()
}

/// Blocking HTTP fetch for search engine autocomplete; intended for a background thread.
pub fn fetch_search_suggestions_sync(
    query: &str,
    search_engine_template: &str,
    limit: usize,
) -> Vec<Suggestion> {
    if !should_fetch_remote_suggestions(query) {
        return Vec::new();
    }
    let Some((engine_name, endpoint)) = autocomplete_endpoint(search_engine_template, query) else {
        return Vec::new();
    };

    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(2)))
        .build();
    let agent = config.new_agent();

    let Ok(mut response) = agent
        .get(&endpoint)
        .header("User-Agent", "Broski/0.1")
        .call()
    else {
        return Vec::new();
    };

    let Ok(body) = response.body_mut().read_to_string() else {
        return Vec::new();
    };

    parse_opensearch_suggestions(&body, engine_name, search_engine_template, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_open_tabs_before_history_and_deduplicated() {
        let db = Database::open_in_memory().unwrap();
        db.record_visit("https://rust-lang.org", "Rust Programming")
            .unwrap();
        db.record_visit("https://docs.rs", "Docs.rs").unwrap();

        let tabs = vec![
            OpenTabCandidate {
                id: 1,
                title: "Active Tab".to_string(),
                url: "https://example.com".to_string(),
            },
            OpenTabCandidate {
                id: 2,
                title: "Rust Programming".to_string(),
                url: "https://rust-lang.org".to_string(),
            },
        ];

        let suggestions = collect_local_suggestions("r", &tabs, Some(1), &db);
        // Active tab (id 1) is excluded; rust-lang.org appears once as OpenTab, docs.rs as History
        assert_eq!(suggestions.len(), 2);
        assert_eq!(
            suggestions[0].kind,
            SuggestionKind::OpenTab { tab_id: 2 }
        );
        assert_eq!(suggestions[0].url, "https://rust-lang.org");
        assert_eq!(suggestions[1].kind, SuggestionKind::History);
        assert_eq!(suggestions[1].url, "https://docs.rs");
    }

    #[test]
    fn skips_remote_for_urls_and_empty_queries() {
        assert!(!should_fetch_remote_suggestions(""));
        assert!(!should_fetch_remote_suggestions("   "));
        assert!(!should_fetch_remote_suggestions("https://rust-lang.org"));
        assert!(!should_fetch_remote_suggestions("example.com"));
        assert!(!should_fetch_remote_suggestions("localhost:8080"));
        assert!(should_fetch_remote_suggestions("rust gtk4"));
    }

    #[test]
    fn parses_opensearch_json_payload() {
        let json = r#"["rust",["rust programming","rustlings","rust std"]]"#;
        let parsed = parse_opensearch_suggestions(
            json,
            "DuckDuckGo",
            "https://duckduckgo.com/?q=%s",
            2,
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].kind, SuggestionKind::SearchQuery);
        assert_eq!(parsed[0].title, "rust programming");
        assert_eq!(parsed[0].subtitle, "Search with DuckDuckGo");
        assert_eq!(parsed[0].url, "https://duckduckgo.com/?q=rust+programming");
        assert_eq!(parsed[1].title, "rustlings");
    }
}
