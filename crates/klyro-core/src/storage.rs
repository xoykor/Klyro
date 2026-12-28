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
        Self::reconcile_stale_downloads(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn reconcile_stale_downloads(conn: &Connection) -> Result<()> {
        let stale: Vec<(i64, String, i64)> = {
            let mut stmt = conn.prepare(
                "SELECT id, file_path, total_bytes FROM downloads WHERE status = 'in_progress'",
            )?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for (id, file_path, total_bytes) in stale {
            let completed_len = std::fs::metadata(&file_path)
                .ok()
                .filter(|m| m.is_file() && m.len() > 0)
                .and_then(|m| {
                    let len = i64::try_from(m.len()).ok()?;
                    if total_bytes <= 0 || len == total_bytes {
                        Some(len)
                    } else {
                        None
                    }
                });
            if let Some(len) = completed_len {
                conn.execute(
                    "UPDATE downloads SET status = 'completed', received_bytes = ?1 WHERE id = ?2",
                    params![len, id],
                )?;
            } else {
                conn.execute(
                    "UPDATE downloads SET status = 'failed' WHERE id = ?1",
                    params![id],
                )?;
            }
        }
        Ok(())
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
            PRAGMA busy_timeout = 5000;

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

    fn escape_like(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            if matches!(c, '\\' | '%' | '_') {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }

    fn safe_limit(limit: usize) -> i64 {
        i64::try_from(limit.min(50_000)).unwrap_or(50_000)
    }

    fn lock_conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_recordable_url(url: &str) -> bool {
        let u = url.trim();
        if u.is_empty() {
            return false;
        }
        let lower = u.to_ascii_lowercase();
        !lower.starts_with("about:")
            && !lower.starts_with("data:")
            && !lower.starts_with("javascript:")
            && !lower.starts_with("klyro:")
            && !lower.starts_with("file:")
    }

    // ---- Favoritos ----

    pub fn add_bookmark(&self, url: &str, title: &str, folder: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let existed: bool = conn
            .query_row(
                "SELECT 1 FROM bookmarks WHERE url = ?1 LIMIT 1",
                params![url],
                |_| Ok(true),
            )
            .unwrap_or(false);
        conn.execute(
            "INSERT INTO bookmarks (url, title, folder, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(url) DO UPDATE SET title = excluded.title, folder = excluded.folder",
            params![url, title, folder, Self::now_ts()],
        )?;
        Ok(!existed)
    }

    pub fn insert_bookmark_if_missing(&self, url: &str, title: &str, folder: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let changed = conn.execute(
            "INSERT OR IGNORE INTO bookmarks (url, title, folder, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![url, title, folder, Self::now_ts()],
        )?;
        Ok(changed > 0)
    }

    pub fn remove_bookmark(&self, url: &str) -> Result<bool> {
        let conn = self.lock_conn();
        let changed = conn.execute("DELETE FROM bookmarks WHERE url = ?1", params![url])?;
        Ok(changed > 0)
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        let conn = self.lock_conn();
        conn.query_row(
            "SELECT 1 FROM bookmarks WHERE url = ?1 LIMIT 1",
            params![url],
            |_| Ok(()),
        )
        .is_ok()
    }

    pub fn list_toolbar_bookmarks(&self) -> Result<Vec<BookmarkEntry>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, url, title, folder, created_at
             FROM bookmarks
             WHERE folder IN ('Barra de favoritos', 'toolbar', 'Geral')
             ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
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

    pub fn list_bookmarks(&self, query: &str) -> Result<Vec<BookmarkEntry>> {
        let conn = self.lock_conn();
        let pattern = format!("%{}%", Self::escape_like(query.trim()));
        let mut stmt = conn.prepare(
            "SELECT id, url, title, folder, created_at
             FROM bookmarks
             WHERE url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\' OR folder LIKE ?1 ESCAPE '\\'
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
        if !Self::is_recordable_url(url) {
            return Ok(());
        }
        let conn = self.lock_conn();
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
        let lower = url.to_ascii_lowercase();
        if url.is_empty() || (!lower.starts_with("http://") && !lower.starts_with("https://")) {
            return Ok(false);
        }
        let conn = self.lock_conn();
        let changed = conn.execute(
            "INSERT OR IGNORE INTO history (url, title, visit_count, last_visit)
             VALUES (?1, ?2, ?3, ?4)",
            params![url, title, visit_count.max(1), last_visit],
        )?;
        Ok(changed > 0)
    }

    pub fn list_history(&self, query: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
        let conn = self.lock_conn();
        let pattern = format!("%{}%", Self::escape_like(query.trim()));
        let mut stmt = conn.prepare(
            "SELECT id, url, title, visit_count, last_visit
             FROM history
             WHERE url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\'
             ORDER BY last_visit DESC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![pattern, Self::safe_limit(limit)], |row| {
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
        let conn = self.lock_conn();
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
        let conn = self.lock_conn();
        let mut out: Vec<UrlSuggestion> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let lim = Self::safe_limit(limit);

        if q.is_empty() {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT url, title FROM history ORDER BY visit_count DESC, last_visit DESC LIMIT ?1",
            ) && let Ok(rows) = stmt.query_map(params![lim], |r| {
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

        let escaped = Self::escape_like(&q);
        let like = format!("%{escaped}%");
        let prefix_https = format!("https://{escaped}%");
        let prefix_http = format!("http://{escaped}%");
        let prefix_www = format!("https://www.{escaped}%");

        // Favoritos primeiro (alta relevância).
        if let Ok(mut stmt) = conn.prepare(
            "SELECT url, title FROM bookmarks
             WHERE lower(url) LIKE ?1 ESCAPE '\\' OR lower(title) LIKE ?1 ESCAPE '\\'
             ORDER BY
               CASE WHEN lower(url) LIKE ?2 ESCAPE '\\' OR lower(url) LIKE ?3 ESCAPE '\\' OR lower(url) LIKE ?4 ESCAPE '\\' THEN 0 ELSE 1 END,
               length(url) ASC
             LIMIT ?5",
        ) && let Ok(rows) = stmt.query_map(
            params![like, prefix_https, prefix_http, prefix_www, lim],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        ) {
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
            let remaining = Self::safe_limit(limit.saturating_sub(out.len()).saturating_mul(2));
            if let Ok(mut stmt) = conn.prepare(
                "SELECT url, title FROM history
                 WHERE lower(url) LIKE ?1 ESCAPE '\\' OR lower(title) LIKE ?1 ESCAPE '\\'
                 ORDER BY
                   CASE WHEN lower(url) LIKE ?2 ESCAPE '\\' OR lower(url) LIKE ?3 ESCAPE '\\' OR lower(url) LIKE ?4 ESCAPE '\\' THEN 0 ELSE 1 END,
                   visit_count DESC,
                   last_visit DESC
                 LIMIT ?5",
            ) && let Ok(rows) = stmt.query_map(
                params![like, prefix_https, prefix_http, prefix_www, remaining],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            ) {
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
        let conn = self.lock_conn();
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
        let conn = self.lock_conn();
        conn.execute(
            "UPDATE downloads SET received_bytes = ?1, total_bytes = ?2, status = ?3 WHERE id = ?4",
            params![received_bytes, total_bytes, status.as_str(), id],
        )?;
        Ok(())
    }

    pub fn list_downloads(&self, limit: usize) -> Result<Vec<DownloadEntry>> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare(
            "SELECT id, url, file_path, received_bytes, total_bytes, status, started_at
             FROM downloads
             ORDER BY started_at DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![Self::safe_limit(limit)], |row| {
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
        let conn = self.lock_conn();
        conn.execute("DELETE FROM downloads WHERE status != 'in_progress'", [])?;
        Ok(())
    }

    pub fn remove_download(&self, id: i64) -> Result<()> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM downloads WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ---- Sessão ----

    pub fn save_session(&self, tabs: &[SessionTab]) -> Result<()> {
        let mut conn = self.lock_conn();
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
        let conn = self.lock_conn();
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

    #[test]
    fn reconciles_stale_in_progress_downloads_and_removes_individual_row() {
        let dir = std::env::temp_dir().join("klyro_storage_stale_dl_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.sqlite3");
        let missing_file = dir.join("missing.jpg").display().to_string();
        let done_file = dir.join("done.jpg");
        std::fs::write(&done_file, vec![0u8; 42]).unwrap();
        let done_file_str = done_file.display().to_string();

        let (id_missing, id_done) = {
            let s = Storage::open(&db_path).unwrap();
            let a = s
                .add_download("https://example.com/missing.jpg", &missing_file, 100)
                .unwrap();
            let b = s
                .add_download("https://example.com/done.jpg", &done_file_str, 42)
                .unwrap();
            (a, b)
        };

        let reopened = Storage::open(&db_path).unwrap();
        let list = reopened.list_downloads(10).unwrap();
        let row_missing = list.iter().find(|d| d.id == id_missing).unwrap();
        let row_done = list.iter().find(|d| d.id == id_done).unwrap();
        assert_eq!(row_missing.status, DownloadStatus::Failed);
        assert_eq!(row_done.status, DownloadStatus::Completed);
        assert_eq!(row_done.received_bytes, 42);

        reopened.remove_download(id_missing).unwrap();
        let list_after = reopened.list_downloads(10).unwrap();
        assert_eq!(list_after.len(), 1);
        assert_eq!(list_after[0].id, id_done);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
