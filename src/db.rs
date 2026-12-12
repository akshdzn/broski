use rusqlite::{Connection, Result, params};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabRecord {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub visited_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowState {
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
    pub minimized: bool,
}

pub struct TabDb {
    conn: Connection,
}

impl TabDb {
    pub fn open_default() -> Result<Self> {
        let path = default_db_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tabs (
                id        INTEGER PRIMARY KEY AUTOINCREMENT,
                url       TEXT NOT NULL,
                title     TEXT NOT NULL DEFAULT '',
                position  INTEGER NOT NULL,
                is_active INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS history (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                url        TEXT NOT NULL,
                title      TEXT NOT NULL DEFAULT '',
                visited_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS window_state (
                id        INTEGER PRIMARY KEY CHECK (id = 1),
                width     REAL NOT NULL,
                height    REAL NOT NULL,
                maximized INTEGER NOT NULL DEFAULT 0,
                minimized INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );",
        )?;
        Self::migrate_legacy_history(&conn)?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_history_visited_at ON history(visited_at DESC, id DESC)",
            [],
        )?;
        Ok(Self { conn })
    }

    fn migrate_legacy_history(conn: &Connection) -> Result<()> {
        let mut stmt = conn.prepare("PRAGMA table_info(history)")?;
        let has_legacy_col = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .any(|name| name == "last_visited_at");
        drop(stmt);

        if has_legacy_col {
            conn.execute_batch(
                "BEGIN;
                CREATE TABLE history_new (
                    id         INTEGER PRIMARY KEY AUTOINCREMENT,
                    url        TEXT NOT NULL,
                    title      TEXT NOT NULL DEFAULT '',
                    visited_at INTEGER NOT NULL
                );
                INSERT INTO history_new (id, url, title, visited_at)
                SELECT id, url, title, last_visited_at FROM history;
                DROP TABLE history;
                ALTER TABLE history_new RENAME TO history;
                CREATE INDEX IF NOT EXISTS idx_history_visited_at ON history(visited_at DESC, id DESC);
                COMMIT;",
            )?;
        }
        Ok(())
    }

    pub fn load_tabs(&self) -> Result<Vec<TabRecord>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, url, title, is_active FROM tabs ORDER BY position ASC, id ASC")?;
        let rows = stmt.query_map([], |row| {
            Ok(TabRecord {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                is_active: row.get::<_, i64>(3)? != 0,
            })
        })?;
        rows.collect()
    }

    pub fn create_tab(&mut self, url: &str, title: &str, active: bool) -> Result<TabRecord> {
        let tx = self.conn.transaction()?;
        if active {
            tx.execute("UPDATE tabs SET is_active = 0 WHERE is_active != 0", [])?;
        }
        let next_pos: i64 = tx.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM tabs",
            [],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO tabs (url, title, position, is_active) VALUES (?1, ?2, ?3, ?4)",
            params![url, title, next_pos, i64::from(active)],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;

        Ok(TabRecord {
            id,
            url: url.to_string(),
            title: title.to_string(),
            is_active: active,
        })
    }

    pub fn set_active_tab(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("UPDATE tabs SET is_active = 0 WHERE is_active != 0", [])?;
        tx.execute("UPDATE tabs SET is_active = 1 WHERE id = ?1", params![id])?;
        tx.commit()
    }

    pub fn update_tab_url(&self, id: i64, url: &str) -> Result<()> {
        self.conn
            .execute("UPDATE tabs SET url = ?1 WHERE id = ?2", params![url, id])?;
        Ok(())
    }

    pub fn update_tab_title(&self, id: i64, title: &str) -> Result<()> {
        self.conn
            .execute("UPDATE tabs SET title = ?1 WHERE id = ?2", params![title, id])?;
        Ok(())
    }

    pub fn delete_tab(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM tabs WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn record_visit(&self, url: &str, title: &str) -> Result<()> {
        const RAPID_RELOAD_SECS: i64 = 10;
        let now: i64 = self
            .conn
            .query_row("SELECT unixepoch()", [], |row| row.get(0))?;
        self.record_visit_at(url, title, now, RAPID_RELOAD_SECS)
    }

    fn record_visit_at(
        &self,
        url: &str,
        title: &str,
        visited_at: i64,
        rapid_reload_secs: i64,
    ) -> Result<()> {
        let latest: Option<(i64, String, i64)> = self
            .conn
            .query_row(
                "SELECT id, url, visited_at FROM history ORDER BY visited_at DESC, id DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .ok();

        if let Some((id, latest_url, latest_ts)) = latest {
            if latest_url == url && (visited_at - latest_ts).abs() <= rapid_reload_secs {
                self.conn.execute(
                    "UPDATE history
                     SET title = CASE WHEN ?1 != '' THEN ?1 ELSE title END,
                         visited_at = ?2
                     WHERE id = ?3",
                    params![title, visited_at, id],
                )?;
                return Ok(());
            }
        }

        self.conn.execute(
            "INSERT INTO history (url, title, visited_at) VALUES (?1, ?2, ?3)",
            params![url, title, visited_at],
        )?;
        Ok(())
    }

    pub fn update_history_title(&self, url: &str, title: &str) -> Result<()> {
        if title.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE history
             SET title = ?1
             WHERE id = (
                 SELECT id FROM history
                 WHERE url = ?2
                 ORDER BY visited_at DESC, id DESC
                 LIMIT 1
             )",
            params![title, url],
        )?;
        Ok(())
    }

    pub fn search_history(&self, query: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
        let trimmed = query.trim();
        let limit = limit as i64;
        let map_row = |row: &rusqlite::Row<'_>| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                visited_at: row.get(3)?,
            })
        };

        if trimmed.is_empty() {
            let mut stmt = self.conn.prepare(
                "SELECT id, url, title, visited_at
                 FROM history
                 ORDER BY visited_at DESC, id DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit], map_row)?;
            rows.collect()
        } else {
            let pattern = format!("%{}%", escape_like(trimmed));
            let mut stmt = self.conn.prepare(
                "SELECT id, url, title, visited_at
                 FROM history
                 WHERE url LIKE ?1 ESCAPE '\\' COLLATE NOCASE
                    OR title LIKE ?1 ESCAPE '\\' COLLATE NOCASE
                 ORDER BY visited_at DESC, id DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![pattern, limit], map_row)?;
            rows.collect()
        }
    }

    /// Searches history for autocomplete, returning at most one (most recent) entry per URL.
    pub fn search_history_unique(&self, query: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
        let trimmed = query.trim();
        let limit = limit as i64;
        let map_row = |row: &rusqlite::Row<'_>| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                visited_at: row.get(3)?,
            })
        };

        if trimmed.is_empty() {
            let mut stmt = self.conn.prepare(
                "SELECT id, url, title, MAX(visited_at) AS visited_at
                 FROM history
                 GROUP BY url
                 ORDER BY visited_at DESC, id DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit], map_row)?;
            rows.collect()
        } else {
            let pattern = format!("%{}%", escape_like(trimmed));
            let mut stmt = self.conn.prepare(
                "SELECT id, url, title, MAX(visited_at) AS visited_at
                 FROM history
                 WHERE url LIKE ?1 ESCAPE '\\' COLLATE NOCASE
                    OR title LIKE ?1 ESCAPE '\\' COLLATE NOCASE
                 GROUP BY url
                 ORDER BY visited_at DESC, id DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![pattern, limit], map_row)?;
            rows.collect()
        }
    }

    pub fn delete_history_entry(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM history WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn clear_history(&self) -> Result<()> {
        self.conn.execute("DELETE FROM history", [])?;
        Ok(())
    }

    pub fn load_window_state(&self) -> Result<Option<WindowState>> {
        let mut stmt = self.conn.prepare(
            "SELECT width, height, maximized, minimized FROM window_state WHERE id = 1",
        )?;
        let mut rows = stmt.query_map([], |row| {
            Ok(WindowState {
                width: row.get(0)?,
                height: row.get(1)?,
                maximized: row.get::<_, i64>(2)? != 0,
                minimized: row.get::<_, i64>(3)? != 0,
            })
        })?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn save_window_state(&self, state: &WindowState) -> Result<()> {
        self.conn.execute(
            "INSERT INTO window_state (id, width, height, maximized, minimized)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                 width = excluded.width,
                 height = excluded.height,
                 maximized = excluded.maximized,
                 minimized = excluded.minimized",
            params![
                state.width,
                state.height,
                i64::from(state.maximized),
                i64::from(state.minimized),
            ],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT value FROM settings WHERE key = ?1")?;
        let mut rows = stmt.query_map(params![key], |row| row.get(0))?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value)
             VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn app_data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Ok(dir) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(dir).join("broski");
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(dir) = std::env::var("XDG_DATA_HOME") {
            return PathBuf::from(dir).join("broski");
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("broski");
        }
    }

    PathBuf::from(".")
}

fn default_db_path() -> PathBuf {
    app_data_dir().join("tabs.db")
}

#[cfg(test)]
mod tests {
    use super::TabDb;

    #[test]
    fn crud_and_active_tab_switching() {
        let mut db = TabDb::open_in_memory().unwrap();
        assert!(db.load_tabs().unwrap().is_empty());

        let t1 = db.create_tab("https://example.com", "Example", true).unwrap();
        let t2 = db.create_tab("https://rust-lang.org", "Rust", false).unwrap();

        let tabs = db.load_tabs().unwrap();
        assert_eq!(tabs.len(), 2);
        assert!(tabs[0].is_active);
        assert!(!tabs[1].is_active);

        db.set_active_tab(t2.id).unwrap();
        db.update_tab_url(t2.id, "https://doc.rust-lang.org").unwrap();
        db.update_tab_title(t2.id, "Rust Docs").unwrap();

        let tabs = db.load_tabs().unwrap();
        assert!(!tabs[0].is_active);
        assert!(tabs[1].is_active);
        assert_eq!(tabs[1].url, "https://doc.rust-lang.org");
        assert_eq!(tabs[1].title, "Rust Docs");

        db.delete_tab(t1.id).unwrap();
        let tabs = db.load_tabs().unwrap();
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].id, t2.id);
    }

    #[test]
    fn history_timeline_search_delete_and_clear() {
        let db = TabDb::open_in_memory().unwrap();
        assert!(db.search_history("", 50).unwrap().is_empty());

        db.record_visit_at("https://example.com", "Example", 1000, 10)
            .unwrap();
        // Rapid reload within 10s updates the same entry rather than duplicating.
        db.record_visit_at("https://example.com", "Example Updated", 1005, 10)
            .unwrap();
        db.record_visit_at("https://rust-lang.org", "", 1020, 10)
            .unwrap();
        db.update_history_title("https://rust-lang.org", "Rust Lang")
            .unwrap();
        // Visiting example.com again later creates a separate timeline entry.
        db.record_visit_at("https://example.com", "Example Latest", 1050, 10)
            .unwrap();
        db.record_visit_at("https://100_percent.test/a%b", "100% Test", 1060, 10)
            .unwrap();

        let all = db.search_history("", 50).unwrap();
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].url, "https://100_percent.test/a%b");
        assert_eq!(all[1].url, "https://example.com");
        assert_eq!(all[1].visited_at, 1050);
        assert_eq!(all[1].title, "Example Latest");
        assert_eq!(all[2].url, "https://rust-lang.org");
        assert_eq!(all[2].title, "Rust Lang");
        assert_eq!(all[3].url, "https://example.com");
        assert_eq!(all[3].visited_at, 1005);
        assert_eq!(all[3].title, "Example Updated");

        let by_title = db.search_history("rust", 50).unwrap();
        assert_eq!(by_title.len(), 1);
        assert_eq!(by_title[0].url, "https://rust-lang.org");

        let literal_like = db.search_history("100%", 50).unwrap();
        assert_eq!(literal_like.len(), 1);
        assert_eq!(literal_like[0].url, "https://100_percent.test/a%b");

        let unique = db.search_history_unique("example.com", 50).unwrap();
        assert_eq!(unique.len(), 1);
        assert_eq!(unique[0].visited_at, 1050);
        assert_eq!(unique[0].title, "Example Latest");

        // Deleting only the newer example.com visit keeps the older one.
        db.delete_history_entry(all[1].id).unwrap();
        let after_delete = db.search_history("example.com", 50).unwrap();
        assert_eq!(after_delete.len(), 1);
        assert_eq!(after_delete[0].visited_at, 1005);

        db.clear_history().unwrap();
        assert!(db.search_history("", 50).unwrap().is_empty());
    }

    #[test]
    fn migrates_legacy_history_table() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE history (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                url             TEXT NOT NULL UNIQUE,
                title           TEXT NOT NULL DEFAULT '',
                visit_count     INTEGER NOT NULL DEFAULT 1,
                last_visited_at INTEGER NOT NULL
            );
            INSERT INTO history (url, title, visit_count, last_visited_at)
            VALUES ('https://example.com', 'Example', 4, 1700000000);",
        )
        .unwrap();

        let db = TabDb::init(conn).unwrap();
        db.record_visit_at("https://example.com", "Example Again", 1700000100, 10)
            .unwrap();

        let all = db.search_history("", 50).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].visited_at, 1700000100);
        assert_eq!(all[1].visited_at, 1700000000);
    }

    #[test]
    fn window_state_roundtrip() {
        use super::WindowState;

        let db = TabDb::open_in_memory().unwrap();
        assert_eq!(db.load_window_state().unwrap(), None);

        let s1 = WindowState {
            width: 1440.0,
            height: 900.0,
            maximized: true,
            minimized: false,
        };
        db.save_window_state(&s1).unwrap();
        assert_eq!(db.load_window_state().unwrap(), Some(s1));

        let s2 = WindowState {
            width: 1024.0,
            height: 768.0,
            maximized: false,
            minimized: true,
        };
        db.save_window_state(&s2).unwrap();
        assert_eq!(db.load_window_state().unwrap(), Some(s2));
    }
}
