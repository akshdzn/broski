use rusqlite::{Connection, Result, params};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabRecord {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub is_active: bool,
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
            );",
        )?;
        Ok(Self { conn })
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
}

pub fn app_data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Ok(dir) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(dir).join("mini-browser");
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(dir) = std::env::var("XDG_DATA_HOME") {
            return PathBuf::from(dir).join("mini-browser");
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("mini-browser");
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
}
