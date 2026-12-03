//! The results marked reviewed: the only state Sahai keeps. T3 holds the threads and conversations.

use rusqlite::Connection;
use std::{collections::HashSet, path::PathBuf};

/// Project, thread, run and status of a result marked reviewed.
pub type Reviewed = (String, String, String, String);

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// `T3_INBOX_HOME` if set, otherwise `~/.t3-inbox`.
    pub fn from_env() -> Self {
        let dir = std::env::var_os("T3_INBOX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".t3-inbox"));
        Self::new(dir)
    }

    /// One connection per call, as the calls come from several threads and are few.
    fn open(&self) -> Result<Connection, String> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.dir).map_err(|e| format!("{} を作れません: {e}", self.dir.display()))?;
        let db = Connection::open(self.dir.join("inbox.sqlite3")).map_err(|e| e.to_string())?;
        db.execute(
            "CREATE TABLE IF NOT EXISTS reviewed (project TEXT, thread TEXT, run TEXT, \
             status TEXT, PRIMARY KEY(project, thread, run, status))",
            (),
        )
        .map_err(|e| e.to_string())?;
        Ok(db)
    }

    pub fn reviewed(&self) -> Result<HashSet<Reviewed>, String> {
        let db = self.open()?;
        let mut query = db.prepare("SELECT project, thread, run, status FROM reviewed").map_err(|e| e.to_string())?;
        let rows =
            query.query_map((), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn mark(&self, project: &str, thread: &str, run: &str, status: &str) -> Result<(), String> {
        self.open()?
            .execute("INSERT OR IGNORE INTO reviewed VALUES (?1, ?2, ?3, ?4)", (project, thread, run, status))
            .map(drop)
            .map_err(|e| e.to_string())
    }
}
