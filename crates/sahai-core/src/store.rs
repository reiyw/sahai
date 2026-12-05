//! What Sahai keeps: the results marked reviewed, and the sign-in. T3 holds the threads and conversations.

use crate::{Model, auth::Credentials};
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

    fn create_dir(&self) -> Result<(), String> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.dir).map_err(|e| format!("{} を作れません: {e}", self.dir.display()))
    }

    /// One connection per call, as the calls come from several threads and are few.
    fn open(&self) -> Result<Connection, String> {
        self.create_dir()?;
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

    fn model_path(&self) -> PathBuf {
        self.dir.join("model.json")
    }

    /// The model the last new thread was started with.
    pub fn model(&self) -> Option<Model> {
        serde_json::from_str(&std::fs::read_to_string(self.model_path()).ok()?).ok()
    }

    pub fn save_model(&self, model: &Model) -> Result<(), String> {
        self.create_dir()?;
        let text = serde_json::to_string_pretty(model).expect("plain data");
        std::fs::write(self.model_path(), text)
            .map_err(|e| format!("{} に保存できません: {e}", self.model_path().display()))
    }

    fn credentials_path(&self) -> PathBuf {
        self.dir.join("credentials.json")
    }

    /// The last sign-in, expired or not; None before the first.
    pub fn credentials(&self) -> Option<Credentials> {
        let text = std::fs::read_to_string(self.credentials_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Signs out on this machine. The token stays valid on the server until it expires.
    pub fn forget_credentials(&self) -> Result<(), String> {
        match std::fs::remove_file(self.credentials_path()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("サインアウトできません: {e}")),
            _ => Ok(()),
        }
    }

    /// Kept as a file only its owner can read, like an SSH key: the token is a password to T3 until it expires.
    pub fn save_credentials(&self, credentials: &Credentials) -> Result<(), String> {
        use std::io::Write;
        self.create_dir()?;
        let path = self.credentials_path();
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let text = serde_json::to_string_pretty(credentials).expect("plain data");
        options
            .open(&path)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(|e| format!("{} に保存できません: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_model_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("home"));
        assert_eq!(store.model(), None);
        let model =
            Model { provider: "codex".into(), provider_name: "Codex".into(), id: "gpt".into(), label: "GPT".into() };
        store.save_model(&model).unwrap();
        assert_eq!(store.model(), Some(model));
    }

    #[test]
    fn credentials_round_trip_and_stay_private() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("home"));
        assert_eq!(store.credentials(), None);
        let credentials = Credentials { server: "http://127.0.0.1:3773".into(), token: "t".into(), expires_at: 9 };
        store.save_credentials(&credentials).unwrap();
        assert_eq!(store.credentials(), Some(credentials));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.credentials_path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        store.forget_credentials().unwrap();
        store.forget_credentials().unwrap();
        assert_eq!(store.credentials(), None);
    }
}
