#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub visited_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    Device,
    Light,
    Dark,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::Device,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabLayoutMode {
    #[default]
    Vertical,
    Horizontal,
}

impl TabLayoutMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vertical => "vertical",
            Self::Horizontal => "horizontal",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "horizontal" => Self::Horizontal,
            _ => Self::Vertical,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSettings {
    pub homepage: String,
    pub search_engine: String,
    pub theme: ThemeMode,
    pub tab_layout: TabLayoutMode,
    pub enable_javascript: bool,
    pub enable_developer_extras: bool,
    pub enable_search_suggestions: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            homepage: "https://duckduckgo.com".to_string(),
            search_engine: "https://duckduckgo.com/?q=%s".to_string(),
            theme: ThemeMode::Device,
            tab_layout: TabLayoutMode::Vertical,
            enable_javascript: true,
            enable_developer_extras: false,
            enable_search_suggestions: true,
        }
    }
}
