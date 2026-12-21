use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookmarkEntry {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub folder: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub visit_count: i64,
    pub last_visit: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadStatus {
    InProgress,
    Completed,
    Cancelled,
    Failed,
}

impl DownloadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "completed" => Self::Completed,
            "cancelled" => Self::Cancelled,
            "failed" => Self::Failed,
            _ => Self::InProgress,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::InProgress => "Baixando",
            Self::Completed => "Concluído",
            Self::Cancelled => "Cancelado",
            Self::Failed => "Falhou",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadEntry {
    pub id: i64,
    pub url: String,
    pub file_path: String,
    pub received_bytes: i64,
    pub total_bytes: i64,
    pub status: DownloadStatus,
    pub started_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryClearRange {
    LastHour,
    LastWeek,
    AllTime,
}

impl HistoryClearRange {
    pub fn cutoff_ts(self, now_ts: i64) -> Option<i64> {
        match self {
            Self::LastHour => Some(now_ts - 3600),
            Self::LastWeek => Some(now_ts - 7 * 86_400),
            Self::AllTime => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LastHour => "da última hora",
            Self::LastWeek => "da última semana",
            Self::AllTime => "desde o início",
        }
    }
}

#[derive(Debug, Clone)]
pub struct UrlSuggestion {
    pub url: String,
    pub title: String,
    pub is_bookmark: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTab {
    pub position: i64,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub active: bool,
}

/// Camada SQLite local (favoritos, histórico, downloads e restauração de sessão).
#[derive(Clone)]
pub struct Storage {
    conn: Arc<Mutex<Connection>>,
}

impl Storage {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("Falha ao abrir banco SQLite {}", path.display()))?;
        Self::init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn init_schema(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;

            CREATE TABLE IF NOT EXISTS bookmarks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL DEFAULT '',
                folder TEXT NOT NULL DEFAULT 'Geral',
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL DEFAULT '',
                visit_count INTEGER NOT NULL DEFAULT 1,
                last_visit INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_history_last_visit ON history(last_visit DESC);

            CREATE TABLE IF NOT EXISTS downloads (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url TEXT NOT NULL,
                file_path TEXT NOT NULL,
                received_bytes INTEGER NOT NULL DEFAULT 0,
                total_bytes INTEGER NOT NULL DEFAULT -1,
                status TEXT NOT NULL DEFAULT 'in_progress',
                started_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS session_tabs (
                position INTEGER PRIMARY KEY,
                url TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                pinned INTEGER NOT NULL DEFAULT 0,
                active INTEGER NOT NULL DEFAULT 0
            );
            ",
        )?;
        Ok(())
    }

    fn now_ts() -> i64 {
        chrono::Utc::now().timestamp()
    }

    // ---- Favoritos ----

    pub fn add_bookmark(&self, url: &str, title: &str, folder: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "INSERT INTO bookmarks (url, title, folder, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(url) DO UPDATE SET title = excluded.title, folder = excluded.folder",
            params![url, title, folder, Self::now_ts()],
        )?;
        Ok(changed > 0)
    }

    pub fn insert_bookmark_if_missing(&self, url: &str, title: &str, folder: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "INSERT OR IGNORE INTO bookmarks (url, title, folder, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![url, title, folder, Self::now_ts()],
        )?;
        Ok(changed > 0)
    }

    pub fn remove_bookmark(&self, url: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute("DELETE FROM bookmarks WHERE url = ?1", params![url])?;
        Ok(changed > 0)
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT 1 FROM bookmarks WHERE url = ?1 LIMIT 1",
            params![url],
            |_| Ok(()),
        )
        .is_ok()
    }

    pub fn list_bookmarks(&self, query: &str) -> Result<Vec<BookmarkEntry>> {
        let conn = self.conn.lock().unwrap();
        let pattern = format!("%{}%", query.trim());
        let mut stmt = conn.prepare(
            "SELECT id, url, title, folder, created_at
             FROM bookmarks
             WHERE url LIKE ?1 OR title LIKE ?1 OR folder LIKE ?1
             ORDER BY folder ASC, title ASC, created_at DESC",
        )?;
        let rows = stmt
            .query_map(params![pattern], |row| {
                Ok(BookmarkEntry {
                    id: row.get(0)?,
                    url: row.get(1)?,
                    title: row.get(2)?,
                    folder: row.get(3)?,
                    created_at: row.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // ---- Histórico ----

    pub fn record_visit(&self, url: &str, title: &str) -> Result<()> {
        if url.is_empty() || url.starts_with("about:") || url.starts_with("data:") {
            return Ok(());
        }
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO history (url, title, visit_count, last_visit)
             VALUES (?1, ?2, 1, ?3)
             ON CONFLICT(url) DO UPDATE SET
               title = CASE WHEN excluded.title != '' THEN excluded.title ELSE history.title END,
               visit_count = history.visit_count + 1,
               last_visit = excluded.last_visit",
            params![url, title, Self::now_ts()],
        )?;
        Ok(())
    }

    pub fn import_history_item(
        &self,
        url: &str,
        title: &str,
        visit_count: i64,
        last_visit: i64,
    ) -> Result<bool> {
        if url.is_empty() || (!url.starts_with("http://") && !url.starts_with("https://")) {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "INSERT OR IGNORE INTO history (url, title, visit_count, last_visit)
             VALUES (?1, ?2, ?3, ?4)",
            params![url, title, visit_count.max(1), last_visit],
        )?;
        Ok(changed > 0)
    }

    pub fn list_history(&self, query: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
        let conn = self.conn.lock().unwrap();
        let pattern = format!("%{}%", query.trim());
        let mut stmt = conn.prepare(
            "SELECT id, url, title, visit_count, last_visit
             FROM history
             WHERE url LIKE ?1 OR title LIKE ?1
             ORDER BY last_visit DESC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![pattern, limit as i64], |row| {
                Ok(HistoryEntry {
                    id: row.get(0)?,
                    url: row.get(1)?,
                    title: row.get(2)?,
                    visit_count: row.get(3)?,
                    last_visit: row.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn clear_history(&self) -> Result<()> {
        let _ = self.clear_history_range(HistoryClearRange::AllTime)?;
        Ok(())
    }

    /// Remove entradas do histórico dentro do intervalo escolhido e retorna quantas foram apagadas.
    pub fn clear_history_range(&self, range: HistoryClearRange) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let deleted = match range.cutoff_ts(Self::now_ts()) {
            Some(cutoff) => conn.execute(
                "DELETE FROM history WHERE last_visit >= ?1",
                params![cutoff],
            )?,
            None => conn.execute("DELETE FROM history", [])?,
        };
        Ok(deleted)
    }

    /// Sugere URLs para o preenchimento automático da barra de endereço combinando
    /// favoritos e histórico local ordenados por relevância e frequência.
    pub fn suggest_urls(&self, query: &str, limit: usize) -> Vec<UrlSuggestion> {
        let q = query.trim().to_ascii_lowercase();
        let conn = self.conn.lock().unwrap();
        let mut out: Vec<UrlSuggestion> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        if q.is_empty() {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT url, title FROM history ORDER BY visit_count DESC, last_visit DESC LIMIT ?1",
            ) && let Ok(rows) = stmt.query_map(params![limit as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }) {
                for row in rows.flatten() {
                    if seen.insert(row.0.clone()) {
                        out.push(UrlSuggestion {
                            url: row.0,
                            title: row.1,
                            is_bookmark: false,
                        });
                    }
                }
            }
            return out;
        }

        let like = format!("%{q}%");
        let prefix_https = format!("https://{q}%");
        let prefix_www = format!("https://www.{q}%");

        // Favoritos primeiro (alta relevância).
        if let Ok(mut stmt) = conn.prepare(
            "SELECT url, title FROM bookmarks
             WHERE lower(url) LIKE ?1 OR lower(title) LIKE ?1
             ORDER BY
               CASE WHEN lower(url) LIKE ?2 OR lower(url) LIKE ?3 THEN 0 ELSE 1 END,
               length(url) ASC
             LIMIT ?4",
        ) && let Ok(rows) = stmt.query_map(params![like, prefix_https, prefix_www, limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            for row in rows.flatten() {
                if seen.insert(row.0.clone()) {
                    out.push(UrlSuggestion {
                        url: row.0,
                        title: row.1,
                        is_bookmark: true,
                    });
                }
            }
        }

        if out.len() < limit {
            let remaining = (limit - out.len()) as i64;
            if let Ok(mut stmt) = conn.prepare(
                "SELECT url, title FROM history
                 WHERE lower(url) LIKE ?1 OR lower(title) LIKE ?1
                 ORDER BY
                   CASE WHEN lower(url) LIKE ?2 OR lower(url) LIKE ?3 THEN 0 ELSE 1 END,
                   visit_count DESC,
                   last_visit DESC
                 LIMIT ?4",
            ) && let Ok(rows) =
                stmt.query_map(params![like, prefix_https, prefix_www, remaining * 2], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
            {
                for row in rows.flatten() {
                    if out.len() >= limit {
                        break;
                    }
                    if seen.insert(row.0.clone()) {
                        out.push(UrlSuggestion {
                            url: row.0,
                            title: row.1,
                            is_bookmark: false,
                        });
                    }
                }
            }
        }

        out
    }

    // ---- Downloads ----

    pub fn add_download(&self, url: &str, file_path: &str, total_bytes: i64) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO downloads (url, file_path, received_bytes, total_bytes, status, started_at)
             VALUES (?1, ?2, 0, ?3, 'in_progress', ?4)",
            params![url, file_path, total_bytes, Self::now_ts()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn update_download(
        &self,
        id: i64,
        received_bytes: i64,
        total_bytes: i64,
        status: DownloadStatus,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE downloads SET received_bytes = ?1, total_bytes = ?2, status = ?3 WHERE id = ?4",
            params![received_bytes, total_bytes, status.as_str(), id],
        )?;
        Ok(())
    }

    pub fn list_downloads(&self, limit: usize) -> Result<Vec<DownloadEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, url, file_path, received_bytes, total_bytes, status, started_at
             FROM downloads
             ORDER BY started_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                let status_raw: String = row.get(5)?;
                Ok(DownloadEntry {
                    id: row.get(0)?,
                    url: row.get(1)?,
                    file_path: row.get(2)?,
                    received_bytes: row.get(3)?,
                    total_bytes: row.get(4)?,
                    status: DownloadStatus::from_db(&status_raw),
                    started_at: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn clear_completed_downloads(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM downloads WHERE status != 'in_progress'", [])?;
        Ok(())
    }

    // ---- Sessão ----

    pub fn save_session(&self, tabs: &[SessionTab]) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM session_tabs", [])?;
        for tab in tabs {
            tx.execute(
                "INSERT INTO session_tabs (position, url, title, pinned, active)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    tab.position,
                    tab.url,
                    tab.title,
                    i64::from(tab.pinned),
                    i64::from(tab.active)
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn load_session(&self) -> Result<Vec<SessionTab>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT position, url, title, pinned, active
             FROM session_tabs
             ORDER BY position ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                let pinned: i64 = row.get(3)?;
                let active: i64 = row.get(4)?;
                Ok(SessionTab {
                    position: row.get(0)?,
                    url: row.get(1)?,
                    title: row.get(2)?,
                    pinned: pinned != 0,
                    active: active != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_history_and_session_roundtrip() {
        let storage = Storage::open_in_memory().unwrap();
        assert!(storage.add_bookmark("https://rust-lang.org", "Rust", "Dev").unwrap());
        assert!(storage.is_bookmarked("https://rust-lang.org"));
        assert_eq!(storage.list_bookmarks("Rust").unwrap().len(), 1);

        storage.record_visit("https://youtube.com", "YouTube").unwrap();
        storage.record_visit("https://youtube.com", "YouTube Home").unwrap();
        let hist = storage.list_history("youtube", 10).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].visit_count, 2);

        storage
            .save_session(&[SessionTab {
                position: 0,
                url: "https://bing.com".into(),
                title: "Bing".into(),
                pinned: true,
                active: true,
            }])
            .unwrap();
        let restored = storage.load_session().unwrap();
        assert_eq!(restored.len(), 1);
        assert!(restored[0].pinned);
    }

    #[test]
    fn clears_history_by_time_range() {
        let storage = Storage::open_in_memory().unwrap();
        let now = Storage::now_ts();
        storage
            .import_history_item("https://a.example", "Recent", 1, now - 300)
            .unwrap();
        storage
            .import_history_item("https://b.example", "Three days ago", 1, now - 3 * 86_400)
            .unwrap();
        storage
            .import_history_item("https://c.example", "Month ago", 1, now - 30 * 86_400)
            .unwrap();

        assert_eq!(
            storage.clear_history_range(HistoryClearRange::LastHour).unwrap(),
            1
        );
        assert_eq!(storage.list_history("", 10).unwrap().len(), 2);

        assert_eq!(
            storage.clear_history_range(HistoryClearRange::LastWeek).unwrap(),
            1
        );
        let left = storage.list_history("", 10).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].url, "https://c.example");

        assert_eq!(
            storage.clear_history_range(HistoryClearRange::AllTime).unwrap(),
            1
        );
        assert!(storage.list_history("", 10).unwrap().is_empty());
    }
}
