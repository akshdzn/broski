pub mod models;

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk4::glib;
use rusqlite::{Connection, params};

use models::{
    AppSettings, DownloadEntry, DownloadStatus, HistoryEntry, SessionTab, TabLayoutMode, ThemeMode,
};

#[derive(Clone)]
pub struct Database {
    conn: Rc<RefCell<Connection>>,
}

impl Database {
    /// Opens (or creates) the SQLite database in the user's XDG data directory.
    pub fn open_default() -> rusqlite::Result<Self> {
        let mut path = glib::user_data_dir();
        path.push("broski");
        if let Err(err) = fs::create_dir_all(&path) {
            eprintln!("Failed to create data directory {}: {err}", path.display());
        }
        path.push("broski.db");
        Self::open_path(&path)
    }

    pub fn open_path(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA cache_size = -1024; PRAGMA temp_store = MEMORY;",
        )?;
        let db = Self {
            conn: Rc::new(RefCell::new(conn)),
        };
        db.init_schema()?;
        Ok(db)
    }

    pub fn open_in_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn: Rc::new(RefCell::new(conn)),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS history (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                url        TEXT NOT NULL,
                title      TEXT NOT NULL DEFAULT '',
                visited_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_history_visited_at
                ON history(visited_at DESC, id DESC);

            CREATE TABLE IF NOT EXISTS settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS downloads_list (
                id               INTEGER PRIMARY KEY AUTOINCREMENT,
                url              TEXT NOT NULL,
                filename         TEXT NOT NULL,
                destination_path TEXT NOT NULL,
                total_bytes      INTEGER NOT NULL DEFAULT 0,
                received_bytes   INTEGER NOT NULL DEFAULT 0,
                status           TEXT NOT NULL DEFAULT 'in_progress',
                error_message    TEXT,
                created_at       INTEGER NOT NULL,
                updated_at       INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_downloads_created_at
                ON downloads_list(created_at DESC, id DESC);

            CREATE TABLE IF NOT EXISTS session_tabs (
                id        INTEGER PRIMARY KEY AUTOINCREMENT,
                url       TEXT NOT NULL,
                title     TEXT NOT NULL DEFAULT '',
                scroll_x  REAL NOT NULL DEFAULT 0.0,
                scroll_y  REAL NOT NULL DEFAULT 0.0,
                is_active INTEGER NOT NULL DEFAULT 0,
                position  INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS site_permissions (
                origin     TEXT NOT NULL,
                permission TEXT NOT NULL,
                decision   TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (origin, permission)
            );

            CREATE TABLE IF NOT EXISTS bookmarks (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                url        TEXT NOT NULL UNIQUE,
                title      TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_bookmarks_created_at
                ON bookmarks(created_at DESC, id DESC);

            CREATE TABLE IF NOT EXISTS adblock_allowlist (
                host       TEXT PRIMARY KEY,
                created_at INTEGER NOT NULL
            );
            ",
        )?;
        // Safe idempotent migration for existing databases created before `title` was added.
        let _ = conn.execute(
            "ALTER TABLE session_tabs ADD COLUMN title TEXT NOT NULL DEFAULT ''",
            [],
        );
        Ok(())
    }

    fn now_unix_secs() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    /// Appends a new chronological visit entry and returns its row ID.
    pub fn record_visit(&self, url: &str, title: &str) -> rusqlite::Result<i64> {
        let conn = self.conn.borrow();
        let now = Self::now_unix_secs();
        conn.execute(
            "INSERT INTO history (url, title, visited_at) VALUES (?1, ?2, ?3)",
            params![url, title, now],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Updates the title of an already-recorded visit row.
    pub fn update_visit_title(&self, id: i64, title: &str) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        conn.execute(
            "UPDATE history SET title = ?1 WHERE id = ?2",
            params![title, id],
        )?;
        Ok(())
    }

    /// Returns matching history entries in reverse chronological order (newest first).
    pub fn search_history(&self, query: &str, limit: usize) -> rusqlite::Result<Vec<HistoryEntry>> {
        let conn = self.conn.borrow();
        let trimmed = query.trim();
        let limit_i64 = limit as i64;

        let mut stmt = if trimmed.is_empty() {
            conn.prepare(
                "SELECT id, url, title, visited_at
                 FROM history
                 ORDER BY visited_at DESC, id DESC
                 LIMIT ?1",
            )?
        } else {
            conn.prepare(
                "SELECT id, url, title, visited_at
                 FROM history
                 WHERE url LIKE ?1 OR title LIKE ?1
                 ORDER BY visited_at DESC, id DESC
                 LIMIT ?2",
            )?
        };

        let map_row = |row: &rusqlite::Row<'_>| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                visited_at: row.get(3)?,
            })
        };

        let rows = if trimmed.is_empty() {
            stmt.query_map(params![limit_i64], map_row)?
        } else {
            let pattern = format!("%{trimmed}%");
            stmt.query_map(params![pattern, limit_i64], map_row)?
        };

        rows.collect()
    }

    /// Returns distinct-URL history entries matching `query`, ordered by most recent visit.
    pub fn search_history_distinct(
        &self,
        query: &str,
        limit: usize,
    ) -> rusqlite::Result<Vec<HistoryEntry>> {
        let conn = self.conn.borrow();
        let trimmed = query.trim();
        let limit_i64 = limit as i64;

        let map_row = |row: &rusqlite::Row<'_>| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                visited_at: row.get(3)?,
            })
        };

        if trimmed.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT MAX(id) AS max_id, url,
                        COALESCE(NULLIF((SELECT h2.title FROM history h2
                                         WHERE h2.url = history.url AND h2.title != ''
                                         ORDER BY h2.visited_at DESC, h2.id DESC LIMIT 1), ''), '') AS title,
                        MAX(visited_at) AS max_visited
                 FROM history
                 GROUP BY url
                 ORDER BY max_visited DESC, max_id DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit_i64], map_row)?;
            rows.collect()
        } else {
            let mut stmt = conn.prepare(
                "SELECT MAX(id) AS max_id, url,
                        COALESCE(NULLIF((SELECT h2.title FROM history h2
                                         WHERE h2.url = history.url AND h2.title != ''
                                         ORDER BY h2.visited_at DESC, h2.id DESC LIMIT 1), ''), '') AS title,
                        MAX(visited_at) AS max_visited
                 FROM history
                 WHERE url LIKE ?1 OR title LIKE ?1
                 GROUP BY url
                 ORDER BY max_visited DESC, max_id DESC
                 LIMIT ?2",
            )?;
            let pattern = format!("%{trimmed}%");
            let rows = stmt.query_map(params![pattern, limit_i64], map_row)?;
            rows.collect()
        }
    }

    pub fn clear_history(&self) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        conn.execute("DELETE FROM history", [])?;
        Ok(())
    }

    pub fn delete_history_entry(&self, id: i64) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        conn.execute("DELETE FROM history WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn clear_history_since(&self, min_visited_at: i64) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        conn.execute(
            "DELETE FROM history WHERE visited_at >= ?1",
            params![min_visited_at],
        )?;
        Ok(())
    }

    pub fn load_settings(&self) -> rusqlite::Result<AppSettings> {
        let conn = self.conn.borrow();
        let mut settings = AppSettings::default();
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let rows = stmt.query_map([], |row| {
            let key: String = row.get(0)?;
            let value: String = row.get(1)?;
            Ok((key, value))
        })?;

        for row in rows {
            let (key, value) = row?;
            match key.as_str() {
                "homepage" => settings.homepage = value,
                "search_engine" => settings.search_engine = value,
                "theme" => settings.theme = ThemeMode::from_str_lossy(&value),
                "tab_layout" => settings.tab_layout = TabLayoutMode::from_str_lossy(&value),
                "enable_javascript" => settings.enable_javascript = value == "true",
                "enable_developer_extras" => settings.enable_developer_extras = value == "true",
                "enable_search_suggestions" => {
                    settings.enable_search_suggestions = value == "true"
                }
                "session_restore" => settings.session_restore = value == "true",
                "memory_saver" => settings.memory_saver = value == "true",
                "memory_saver_level" => {
                    if let Ok(lvl) = value.parse::<u8>() {
                        settings.memory_saver_level = lvl.min(4);
                    }
                }
                "enable_blur" => settings.enable_blur = value == "true",
                "enable_adblock" => settings.enable_adblock = value == "true",
                "enable_itp" => settings.enable_itp = value == "true",
                "check_updates_on_startup" => settings.check_updates_on_startup = value == "true",
                "window_width" => {
                    if let Ok(w) = value.parse::<i32>()
                        && w >= 320
                    {
                        settings.window_width = w;
                    }
                }
                "window_height" => {
                    if let Ok(h) = value.parse::<i32>()
                        && h >= 240
                    {
                        settings.window_height = h;
                    }
                }
                "window_maximized" => settings.window_maximized = value == "true",
                _ => {}
            }
        }
        Ok(settings)
    }

    pub fn save_settings(&self, settings: &AppSettings) -> rusqlite::Result<()> {
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;
        let width_str = settings.window_width.to_string();
        let height_str = settings.window_height.to_string();
        let mem_level_str = settings.memory_saver_level.min(4).to_string();
        let pairs = [
            ("homepage", settings.homepage.as_str()),
            ("search_engine", settings.search_engine.as_str()),
            ("theme", settings.theme.as_str()),
            ("tab_layout", settings.tab_layout.as_str()),
            (
                "enable_javascript",
                if settings.enable_javascript {
                    "true"
                } else {
                    "false"
                },
            ),
            (
                "enable_developer_extras",
                if settings.enable_developer_extras {
                    "true"
                } else {
                    "false"
                },
            ),
            (
                "enable_search_suggestions",
                if settings.enable_search_suggestions {
                    "true"
                } else {
                    "false"
                },
            ),
            (
                "session_restore",
                if settings.session_restore {
                    "true"
                } else {
                    "false"
                },
            ),
            (
                "memory_saver",
                if settings.memory_saver {
                    "true"
                } else {
                    "false"
                },
            ),
            ("memory_saver_level", mem_level_str.as_str()),
            (
                "enable_blur",
                if settings.enable_blur {
                    "true"
                } else {
                    "false"
                },
            ),
            (
                "enable_adblock",
                if settings.enable_adblock {
                    "true"
                } else {
                    "false"
                },
            ),
            (
                "enable_itp",
                if settings.enable_itp {
                    "true"
                } else {
                    "false"
                },
            ),
            (
                "check_updates_on_startup",
                if settings.check_updates_on_startup {
                    "true"
                } else {
                    "false"
                },
            ),
            ("window_width", width_str.as_str()),
            ("window_height", height_str.as_str()),
            (
                "window_maximized",
                if settings.window_maximized {
                    "true"
                } else {
                    "false"
                },
            ),
        ];

        for (key, value) in pairs {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
        }
        tx.commit()
    }

    pub fn save_window_geometry(
        &self,
        width: i32,
        height: i32,
        maximized: bool,
    ) -> rusqlite::Result<()> {
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;
        let width_str = width.to_string();
        let height_str = height.to_string();
        let pairs = [
            ("window_width", width_str.as_str()),
            ("window_height", height_str.as_str()),
            ("window_maximized", if maximized { "true" } else { "false" }),
        ];
        for (key, value) in pairs {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
        }
        tx.commit()
    }

    pub fn insert_download(
        &self,
        url: &str,
        filename: &str,
        destination_path: &str,
        total_bytes: i64,
    ) -> rusqlite::Result<i64> {
        let conn = self.conn.borrow();
        let now = Self::now_unix_secs();
        conn.execute(
            "INSERT INTO downloads_list
                (url, filename, destination_path, total_bytes, received_bytes, status, error_message, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 0, 'in_progress', NULL, ?5, ?5)",
            params![url, filename, destination_path, total_bytes.max(0), now],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn update_download_progress(
        &self,
        id: i64,
        received_bytes: i64,
        total_bytes: i64,
    ) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        let now = Self::now_unix_secs();
        conn.execute(
            "UPDATE downloads_list
             SET received_bytes = ?1,
                 total_bytes = CASE WHEN ?2 > 0 THEN ?2 ELSE total_bytes END,
                 updated_at = ?3
             WHERE id = ?4",
            params![received_bytes.max(0), total_bytes.max(0), now, id],
        )?;
        Ok(())
    }

    pub fn update_download_status(
        &self,
        id: i64,
        status: DownloadStatus,
        error_message: Option<&str>,
    ) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        let now = Self::now_unix_secs();
        conn.execute(
            "UPDATE downloads_list
             SET status = ?1, error_message = ?2, updated_at = ?3
             WHERE id = ?4",
            params![status.as_str(), error_message, now, id],
        )?;
        Ok(())
    }

    pub fn get_download(&self, id: i64) -> rusqlite::Result<Option<DownloadEntry>> {
        let conn = self.conn.borrow();
        let mut stmt = conn.prepare(
            "SELECT id, url, filename, destination_path, total_bytes, received_bytes,
                    status, error_message, created_at, updated_at
             FROM downloads_list
             WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map(params![id], Self::map_download_row)?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn list_downloads(&self, query: &str, limit: usize) -> rusqlite::Result<Vec<DownloadEntry>> {
        let conn = self.conn.borrow();
        let trimmed = query.trim();
        let limit_i64 = limit as i64;

        let mut stmt = if trimmed.is_empty() {
            conn.prepare(
                "SELECT id, url, filename, destination_path, total_bytes, received_bytes,
                        status, error_message, created_at, updated_at
                 FROM downloads_list
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?1",
            )?
        } else {
            conn.prepare(
                "SELECT id, url, filename, destination_path, total_bytes, received_bytes,
                        status, error_message, created_at, updated_at
                 FROM downloads_list
                 WHERE filename LIKE ?1 OR url LIKE ?1
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?2",
            )?
        };

        let rows = if trimmed.is_empty() {
            stmt.query_map(params![limit_i64], Self::map_download_row)?
        } else {
            let pattern = format!("%{trimmed}%");
            stmt.query_map(params![pattern, limit_i64], Self::map_download_row)?
        };
        rows.collect()
    }

    pub fn save_session_tabs(&self, tabs: &[SessionTab]) -> rusqlite::Result<()> {
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM session_tabs", [])?;
        for (pos, tab) in tabs.iter().enumerate() {
            tx.execute(
                "INSERT INTO session_tabs (url, title, scroll_x, scroll_y, is_active, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    tab.url,
                    tab.title,
                    tab.scroll_x,
                    tab.scroll_y,
                    i32::from(tab.is_active),
                    pos as i64
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn load_session_tabs(&self) -> rusqlite::Result<Vec<SessionTab>> {
        let conn = self.conn.borrow();
        let mut stmt = conn.prepare(
            "SELECT url, title, scroll_x, scroll_y, is_active
             FROM session_tabs
             ORDER BY position ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(SessionTab {
                url: row.get(0)?,
                title: row.get(1)?,
                scroll_x: row.get(2)?,
                scroll_y: row.get(3)?,
                is_active: row.get::<_, i32>(4)? != 0,
            })
        })?;
        rows.collect()
    }

    pub fn clear_session_tabs(&self) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        conn.execute("DELETE FROM session_tabs", [])?;
        Ok(())
    }

    pub fn get_site_permission(
        &self,
        origin: &str,
        permission: &str,
    ) -> rusqlite::Result<Option<String>> {
        let conn = self.conn.borrow();
        let mut stmt = conn.prepare(
            "SELECT decision FROM site_permissions WHERE origin = ?1 AND permission = ?2",
        )?;
        let mut rows = stmt.query_map(params![origin, permission], |row| row.get(0))?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn set_site_permission(
        &self,
        origin: &str,
        permission: &str,
        decision: &str,
    ) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        let now = Self::now_unix_secs();
        conn.execute(
            "INSERT INTO site_permissions (origin, permission, decision, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(origin, permission)
             DO UPDATE SET decision = excluded.decision, updated_at = excluded.updated_at",
            params![origin, permission, decision, now],
        )?;
        Ok(())
    }

    pub fn delete_site_permission(&self, origin: &str, permission: &str) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        conn.execute(
            "DELETE FROM site_permissions WHERE origin = ?1 AND permission = ?2",
            params![origin, permission],
        )?;
        Ok(())
    }

    pub fn list_site_permissions(&self, origin: &str) -> rusqlite::Result<Vec<(String, String)>> {
        let conn = self.conn.borrow();
        let mut stmt = conn.prepare(
            "SELECT permission, decision FROM site_permissions WHERE origin = ?1",
        )?;
        let rows = stmt.query_map(params![origin], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect()
    }

    pub fn is_bookmarked(&self, url: &str) -> rusqlite::Result<bool> {
        let conn = self.conn.borrow();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM bookmarks WHERE url = ?1",
            params![url],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    pub fn add_bookmark(&self, url: &str, title: &str) -> rusqlite::Result<i64> {
        let conn = self.conn.borrow();
        let now = Self::now_unix_secs();
        conn.execute(
            "INSERT INTO bookmarks (url, title, created_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(url) DO UPDATE SET title = excluded.title",
            params![url, title, now],
        )?;
        let id: i64 =
            conn.query_row("SELECT id FROM bookmarks WHERE url = ?1", params![url], |row| {
                row.get(0)
            })?;
        Ok(id)
    }

    pub fn remove_bookmark_by_url(&self, url: &str) -> rusqlite::Result<bool> {
        let conn = self.conn.borrow();
        let removed = conn.execute("DELETE FROM bookmarks WHERE url = ?1", params![url])?;
        Ok(removed > 0)
    }

    pub fn delete_bookmark(&self, id: i64) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        conn.execute("DELETE FROM bookmarks WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_bookmarks(
        &self,
        query: &str,
        limit: usize,
    ) -> rusqlite::Result<Vec<crate::db::models::BookmarkEntry>> {
        let conn = self.conn.borrow();
        let trimmed = query.trim();
        let limit = limit as i64;
        if trimmed.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT id, url, title, created_at
                 FROM bookmarks
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit], |row| {
                Ok(crate::db::models::BookmarkEntry {
                    id: row.get(0)?,
                    url: row.get(1)?,
                    title: row.get(2)?,
                    created_at: row.get(3)?,
                })
            })?;
            rows.collect()
        } else {
            let pattern = format!("%{trimmed}%");
            let mut stmt = conn.prepare(
                "SELECT id, url, title, created_at
                 FROM bookmarks
                 WHERE title LIKE ?1 OR url LIKE ?1
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![pattern, limit], |row| {
                Ok(crate::db::models::BookmarkEntry {
                    id: row.get(0)?,
                    url: row.get(1)?,
                    title: row.get(2)?,
                    created_at: row.get(3)?,
                })
            })?;
            rows.collect()
        }
    }

    pub fn has_downloads(&self) -> rusqlite::Result<bool> {
        let conn = self.conn.borrow();
        let count: i64 =
            conn.query_row("SELECT COUNT(*) FROM downloads_list", [], |row| row.get(0))?;
        Ok(count > 0)
    }

    pub fn clear_inactive_downloads(&self) -> rusqlite::Result<usize> {
        let conn = self.conn.borrow();
        conn.execute(
            "DELETE FROM downloads_list WHERE status != 'in_progress'",
            [],
        )
    }

    pub fn mark_interrupted_downloads_failed(&self) -> rusqlite::Result<usize> {
        let conn = self.conn.borrow();
        let now = Self::now_unix_secs();
        conn.execute(
            "UPDATE downloads_list
             SET status = 'failed', error_message = 'Interrupted', updated_at = ?1
             WHERE status = 'in_progress'",
            params![now],
        )
    }

    fn map_download_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DownloadEntry> {
        let status_str: String = row.get(6)?;
        Ok(DownloadEntry {
            id: row.get(0)?,
            url: row.get(1)?,
            filename: row.get(2)?,
            destination_path: row.get(3)?,
            total_bytes: row.get(4)?,
            received_bytes: row.get(5)?,
            status: DownloadStatus::from_str_lossy(&status_str),
            error_message: row.get(7)?,
            created_at: row.get(8)?,
            updated_at: row.get(9)?,
        })
    }

    pub fn load_adblock_allowlist(&self) -> rusqlite::Result<Vec<String>> {
        let conn = self.conn.borrow();
        let mut stmt = conn.prepare("SELECT host FROM adblock_allowlist ORDER BY host ASC")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect()
    }

    pub fn set_adblock_site_allowed(&self, host: &str, allowed: bool) -> rusqlite::Result<()> {
        let conn = self.conn.borrow();
        if allowed {
            let now = Self::now_unix_secs();
            conn.execute(
                "INSERT INTO adblock_allowlist (host, created_at)
                 VALUES (?1, ?2)
                 ON CONFLICT(host) DO UPDATE SET created_at = excluded.created_at",
                params![host, now],
            )?;
        } else {
            conn.execute(
                "DELETE FROM adblock_allowlist WHERE host = ?1",
                params![host],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chronological_history_and_title_update() {
        let db = Database::open_in_memory().unwrap();
        let id1 = db.record_visit("https://example.com", "").unwrap();
        db.update_visit_title(id1, "Example Domain").unwrap();
        let _id2 = db
            .record_visit("https://duckduckgo.com", "DuckDuckGo")
            .unwrap();
        let _id3 = db
            .record_visit("https://example.com", "Example Domain")
            .unwrap();

        let entries = db.search_history("", 50).unwrap();
        assert_eq!(entries.len(), 3);
        // Most recent first
        assert_eq!(entries[0].url, "https://example.com");
        assert_eq!(entries[1].url, "https://duckduckgo.com");
        assert_eq!(entries[2].title, "Example Domain");

        let filtered = db.search_history("duck", 50).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].url, "https://duckduckgo.com");

        db.clear_history().unwrap();
        assert!(db.search_history("", 50).unwrap().is_empty());
    }

    #[test]
    fn settings_roundtrip() {
        let db = Database::open_in_memory().unwrap();
        let defaults = db.load_settings().unwrap();
        assert_eq!(defaults, AppSettings::default());

        let custom = AppSettings {
            homepage: "https://rust-lang.org".to_string(),
            search_engine: "https://search.brave.com/search?q=%s".to_string(),
            theme: ThemeMode::Dark,
            tab_layout: TabLayoutMode::Horizontal,
            enable_javascript: false,
            enable_developer_extras: true,
            enable_search_suggestions: false,
            session_restore: true,
            memory_saver: true,
            memory_saver_level: 3,
            enable_blur: true,
            enable_adblock: false,
            enable_itp: false,
            check_updates_on_startup: false,
            window_width: 1440,
            window_height: 900,
            window_maximized: true,
        };
        db.save_settings(&custom).unwrap();
        let loaded = db.load_settings().unwrap();
        assert_eq!(loaded, custom);

        db.save_window_geometry(1024, 720, false).unwrap();
        let after_geom = db.load_settings().unwrap();
        assert_eq!(after_geom.window_width, 1024);
        assert_eq!(after_geom.window_height, 720);
        assert!(!after_geom.window_maximized);
    }

    #[test]
    fn adblock_allowlist_roundtrip() {
        let db = Database::open_in_memory().unwrap();
        assert!(db.load_adblock_allowlist().unwrap().is_empty());

        db.set_adblock_site_allowed("example.com", true).unwrap();
        db.set_adblock_site_allowed("news.org", true).unwrap();
        db.set_adblock_site_allowed("example.com", true).unwrap();
        assert_eq!(
            db.load_adblock_allowlist().unwrap(),
            vec!["example.com".to_string(), "news.org".to_string()]
        );

        db.set_adblock_site_allowed("example.com", false).unwrap();
        assert_eq!(
            db.load_adblock_allowlist().unwrap(),
            vec!["news.org".to_string()]
        );
    }

    #[test]
    fn distinct_history_search() {
        let db = Database::open_in_memory().unwrap();
        db.record_visit("https://example.com", "Example Old")
            .unwrap();
        db.record_visit("https://rust-lang.org", "Rust").unwrap();
        db.record_visit("https://example.com", "Example New")
            .unwrap();

        let results = db.search_history_distinct("example", 10).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].url, "https://example.com");
        assert_eq!(results[0].title, "Example New");

        let all = db.search_history_distinct("", 10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].url, "https://example.com");
        assert_eq!(all[1].url, "https://rust-lang.org");
    }

    #[test]
    fn delete_entry_and_clear_since() {
        let db = Database::open_in_memory().unwrap();
        let now = Database::now_unix_secs();
        {
            let conn = db.conn.borrow();
            conn.execute(
                "INSERT INTO history (url, title, visited_at) VALUES (?1, ?2, ?3)",
                params!["https://old.example", "Old", now - 7200],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO history (url, title, visited_at) VALUES (?1, ?2, ?3)",
                params!["https://recent1.example", "Recent 1", now - 300],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO history (url, title, visited_at) VALUES (?1, ?2, ?3)",
                params!["https://recent2.example", "Recent 2", now - 60],
            )
            .unwrap();
        }

        let entries = db.search_history("", 10).unwrap();
        assert_eq!(entries.len(), 3);
        let recent2_id = entries
            .iter()
            .find(|e| e.url == "https://recent2.example")
            .unwrap()
            .id;

        db.delete_history_entry(recent2_id).unwrap();
        let after_single = db.search_history("", 10).unwrap();
        assert_eq!(after_single.len(), 2);

        db.clear_history_since(now - 900).unwrap();
        let after_range = db.search_history("", 10).unwrap();
        assert_eq!(after_range.len(), 1);
        assert_eq!(after_range[0].url, "https://old.example");
    }

    #[test]
    fn downloads_list_crud_search_and_clear() {
        let db = Database::open_in_memory().unwrap();
        assert!(!db.has_downloads().unwrap());

        let id1 = db
            .insert_download(
                "https://example.com/archive.tar.gz",
                "archive.tar.gz",
                "/tmp/archive.tar.gz",
                1000,
            )
            .unwrap();
        let id2 = db
            .insert_download(
                "https://rust-lang.org/installer.sh",
                "installer.sh",
                "/tmp/installer.sh",
                0,
            )
            .unwrap();

        assert!(db.has_downloads().unwrap());

        db.update_download_progress(id1, 500, 1000).unwrap();
        db.update_download_status(id1, DownloadStatus::Completed, None)
            .unwrap();

        let entry1 = db.get_download(id1).unwrap().unwrap();
        assert_eq!(entry1.received_bytes, 500);
        assert_eq!(entry1.total_bytes, 1000);
        assert_eq!(entry1.status, DownloadStatus::Completed);

        let filtered = db.list_downloads("installer", 50).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, id2);

        // Clear inactive removes Completed (id1) but keeps InProgress (id2)
        db.clear_inactive_downloads().unwrap();
        let remaining = db.list_downloads("", 50).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, id2);

        // Startup recovery marks in_progress as failed, then clear removes it
        db.mark_interrupted_downloads_failed().unwrap();
        assert_eq!(
            db.get_download(id2).unwrap().unwrap().status,
            DownloadStatus::Failed
        );
        db.clear_inactive_downloads().unwrap();
        assert!(!db.has_downloads().unwrap());
    }

    #[test]
    fn session_tabs_roundtrip_and_clear() {
        let db = Database::open_in_memory().unwrap();
        assert!(db.load_session_tabs().unwrap().is_empty());

        let tabs = vec![
            SessionTab {
                url: "https://example.com".to_string(),
                title: "Example".to_string(),
                scroll_x: 0.0,
                scroll_y: 420.5,
                is_active: false,
            },
            SessionTab {
                url: "https://rust-lang.org".to_string(),
                title: "Rust".to_string(),
                scroll_x: 12.0,
                scroll_y: 980.0,
                is_active: true,
            },
        ];
        db.save_session_tabs(&tabs).unwrap();
        let loaded = db.load_session_tabs().unwrap();
        assert_eq!(loaded, tabs);

        // Overwriting replaces previous rows
        let replacement = vec![SessionTab {
            url: "https://duckduckgo.com".to_string(),
            title: "DuckDuckGo".to_string(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            is_active: true,
        }];
        db.save_session_tabs(&replacement).unwrap();
        assert_eq!(db.load_session_tabs().unwrap(), replacement);

        db.clear_session_tabs().unwrap();
        assert!(db.load_session_tabs().unwrap().is_empty());
    }

    #[test]
    fn site_permissions_crud() {
        let db = Database::open_in_memory().unwrap();
        let origin = "https://meet.example.com";
        assert_eq!(db.get_site_permission(origin, "microphone").unwrap(), None);

        db.set_site_permission(origin, "microphone", "allow")
            .unwrap();
        db.set_site_permission(origin, "camera", "deny").unwrap();
        assert_eq!(
            db.get_site_permission(origin, "microphone").unwrap(),
            Some("allow".to_string())
        );
        assert_eq!(
            db.get_site_permission(origin, "camera").unwrap(),
            Some("deny".to_string())
        );
        assert_eq!(db.list_site_permissions(origin).unwrap().len(), 2);

        // Update existing decision
        db.set_site_permission(origin, "camera", "allow").unwrap();
        assert_eq!(
            db.get_site_permission(origin, "camera").unwrap(),
            Some("allow".to_string())
        );

        // Delete reverts to None (Ask)
        db.delete_site_permission(origin, "microphone").unwrap();
        assert_eq!(db.get_site_permission(origin, "microphone").unwrap(), None);
        assert_eq!(db.list_site_permissions(origin).unwrap().len(), 1);
    }

    #[test]
    fn bookmarks_crud_and_search() {
        let db = Database::open_in_memory().unwrap();
        let url1 = "https://example.com/docs";
        let url2 = "https://rust-lang.org/";

        assert!(!db.is_bookmarked(url1).unwrap());
        let id1 = db.add_bookmark(url1, "Example Docs").unwrap();
        let _id2 = db.add_bookmark(url2, "Rust Programming").unwrap();
        assert!(db.is_bookmarked(url1).unwrap());
        assert_eq!(db.list_bookmarks("", 50).unwrap().len(), 2);

        // Re-adding updates the title without duplicating.
        db.add_bookmark(url1, "Updated Docs").unwrap();
        let all = db.list_bookmarks("", 50).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|b| b.url == url1 && b.title == "Updated Docs"));

        // Search filters by title or URL.
        let filtered = db.list_bookmarks("rust", 50).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].url, url2);

        // Delete by ID and by URL.
        db.delete_bookmark(id1).unwrap();
        assert!(!db.is_bookmarked(url1).unwrap());
        assert!(db.remove_bookmark_by_url(url2).unwrap());
        assert!(!db.remove_bookmark_by_url(url2).unwrap());
        assert!(db.list_bookmarks("", 50).unwrap().is_empty());
    }
}
