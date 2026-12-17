#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub visited_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSettings {
    pub homepage: String,
    pub search_engine: String,
    pub enable_javascript: bool,
    pub enable_developer_extras: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            homepage: "https://duckduckgo.com".to_string(),
            search_engine: "https://duckduckgo.com/?q=%s".to_string(),
            enable_javascript: true,
            enable_developer_extras: false,
        }
    }
}
