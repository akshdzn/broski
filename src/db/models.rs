#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub visited_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkEntry {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub created_at: i64,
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
    pub session_restore: bool,
    pub window_width: i32,
    pub window_height: i32,
    pub window_maximized: bool,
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
            session_restore: false,
            window_width: 1200,
            window_height: 800,
            window_maximized: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionTab {
    pub url: String,
    pub scroll_x: f64,
    pub scroll_y: f64,
    pub is_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadStatus {
    InProgress,
    Completed,
    Failed,
    Cancelled,
}

impl DownloadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "in_progress" => Self::InProgress,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Failed,
        }
    }

    pub fn is_active(self) -> bool {
        self == Self::InProgress
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadEntry {
    pub id: i64,
    pub url: String,
    pub filename: String,
    pub destination_path: String,
    pub total_bytes: i64,
    pub received_bytes: i64,
    pub status: DownloadStatus,
    pub error_message: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}
