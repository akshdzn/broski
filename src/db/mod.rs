pub mod models;

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk4::glib;
use rusqlite::{Connection, params};

use models::{AppSettings, HistoryEntry, TabLayoutMode, ThemeMode};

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
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        let db = Self {
            conn: Rc::new(RefCell::new(conn)),
        };
        db.init_schema()?;
        Ok(db)
    }

    #[cfg(test)]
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
            ",
        )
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

    /// Seeds realistic dummy history entries when the history table is empty.
    pub fn seed_dummy_history_if_empty(&self) -> rusqlite::Result<()> {
        let count: i64 = self
            .conn
            .borrow()
            .query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))?;
        if count > 0 {
            return Ok(());
        }
        let now = Self::now_unix_secs();
        let entries: &[(&str, &str, i64)] = &[
            ("https://www.google.com/", "Google", 60),
            ("https://www.youtube.com/", "YouTube", 300),
            ("https://github.com/akshdzn/broski", "akshdzn/broski — GitHub", 600),
            ("https://docs.rs/gtk4/latest/gtk4/", "gtk4 - Rust", 900),
            ("https://www.wikipedia.org/", "Wikipedia", 1400),
            ("https://news.ycombinator.com/", "Hacker News", 2100),
            ("https://www.reddit.com/r/rust/", "r/rust — Reddit", 3200),
            ("https://crates.io/", "crates.io: Rust Package Registry", 4800),
            ("https://www.google.com/search?q=minecraft", "minecraft - Google Search", 5400),
            ("https://archlinux.org/", "Arch Linux", 7200),
            ("https://duckduckgo.com/", "DuckDuckGo — Privacy, simplified.", 90000),
            ("https://stackoverflow.com/", "Stack Overflow", 93600),
            ("https://www.rust-lang.org/", "Rust Programming Language", 97200),
        ];
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;
        for (url, title, age_secs) in entries {
            tx.execute(
                "INSERT INTO history (url, title, visited_at) VALUES (?1, ?2, ?3)",
                params![url, title, now - age_secs],
            )?;
        }
        tx.commit()?;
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
                _ => {}
            }
        }
        Ok(settings)
    }

    pub fn save_settings(&self, settings: &AppSettings) -> rusqlite::Result<()> {
        let mut conn = self.conn.borrow_mut();
        let tx = conn.transaction()?;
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
        };
        db.save_settings(&custom).unwrap();
        let loaded = db.load_settings().unwrap();
        assert_eq!(loaded, custom);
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
}
