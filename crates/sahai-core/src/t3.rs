//! The T3 CLI: `t3 thread <args> --json`, with a message on stdin.

use serde_json::Value;
use std::{
    ffi::OsString,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Runs `t3 thread <args> --json` with `stdin` as its input and returns what it prints.
pub trait T3: Sync {
    fn thread(&self, args: &[&str], stdin: &str) -> Result<Value, String>;
}

/// Tests stand in for the CLI with a closure.
impl<F> T3 for F
where
    F: Fn(&[&str], &str) -> Result<Value, String> + Sync,
{
    fn thread(&self, args: &[&str], stdin: &str) -> Result<Value, String> {
        self(args, stdin)
    }
}

/// The installed CLI.
pub struct Cli {
    bin: PathBuf,
    timeout: Duration,
}

impl Cli {
    pub fn new(bin: impl Into<PathBuf>, timeout: Duration) -> Self {
        Self { bin: bin.into(), timeout }
    }

    /// `T3_BIN` if set, otherwise `t3` from PATH, with 30 seconds for each call.
    pub fn from_env() -> Self {
        let bin = std::env::var_os("T3_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| which::which("t3").unwrap_or_else(|_| OsString::from("t3").into()));
        Self::new(bin, Duration::from_secs(30))
    }
}

impl T3 for Cli {
    fn thread(&self, args: &[&str], stdin: &str) -> Result<Value, String> {
        let mut command = Command::new(&self.bin);
        command
            .arg("thread")
            .args(args)
            .arg("--json")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A GUI process has no console, and Windows would open one for every call (every 15 seconds).
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|e| format!("{} を起動できません: {e}", self.bin.display()))?;

        // Written and read on their own threads, so that a full pipe cannot stop the child.
        let mut input = child.stdin.take().expect("piped stdin");
        let message = stdin.to_owned();
        let writer = thread::spawn(move || input.write_all(message.as_bytes()));
        let stdout = read_all(child.stdout.take().expect("piped stdout"));
        let stderr = read_all(child.stderr.take().expect("piped stderr"));

        let deadline = Instant::now() + self.timeout;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("t3 が {} 秒以内に終わりませんでした", self.timeout.as_secs()));
            }
            thread::sleep(Duration::from_millis(20));
        };
        let written = writer.join().expect("stdin writer");
        let stdout = stdout.join().expect("stdout reader").map_err(|e| e.to_string())?;
        let stderr = stderr.join().expect("stderr reader").map_err(|e| e.to_string())?;

        if !status.success() {
            let (stderr, stdout) = (String::from_utf8_lossy(&stderr), String::from_utf8_lossy(&stdout));
            let message = [stderr.trim(), stdout.trim()].into_iter().find(|s| !s.is_empty());
            return Err(message.map_or_else(|| format!("t3 が失敗しました ({status})"), str::to_owned));
        }
        // t3 exited well without reading all of the message: it may have acted on part of it.
        written.map_err(|e| format!("t3 に入力を渡せません: {e}"))?;
        serde_json::from_slice(&stdout).map_err(|e| format!("t3 の出力を読めません: {e}"))
    }
}

fn read_all(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<std::io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut buffer = Vec::new();
        pipe.read_to_end(&mut buffer).map(|_| buffer)
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::Path,
        sync::{Mutex, MutexGuard},
    };

    /// Held by every test that writes or starts a program. A process another test forks while a script is being
    /// written inherits the script's open file, and running the script then fails with ETXTBSY ("Text file busy").
    fn serial() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn script(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("t3");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn arguments_and_message_reach_the_cli_unchanged() {
        let _serial = serial();
        let dir = tempfile::tempdir().unwrap();
        let bin = script(dir.path(), r#"printf '%s\n' "$@" > "$0.args"; cat > "$0.stdin"; echo '{"ok":1}'"#);
        let prompt = "調査して\n$(exit 1) ' --help";
        let cli = Cli::new(&bin, Duration::from_secs(10));
        let out = cli.thread(&["start", "my project", "-"], prompt).unwrap();
        assert_eq!(out["ok"], 1);
        let args = fs::read_to_string(dir.path().join("t3.args")).unwrap();
        assert_eq!(args.lines().collect::<Vec<_>>(), ["thread", "start", "my project", "-", "--json"]);
        assert_eq!(fs::read_to_string(dir.path().join("t3.stdin")).unwrap(), prompt);
    }

    #[test]
    fn failure_reports_stderr() {
        let _serial = serial();
        let dir = tempfile::tempdir().unwrap();
        let bin = script(dir.path(), "echo 'no such project' >&2; exit 3");
        let err = Cli::new(bin, Duration::from_secs(10)).thread(&["list"], "").unwrap_err();
        assert_eq!(err, "no such project");
    }

    #[test]
    fn a_hung_cli_times_out() {
        let _serial = serial();
        let dir = tempfile::tempdir().unwrap();
        let bin = script(dir.path(), "exec sleep 10");
        let started = Instant::now();
        let err = Cli::new(bin, Duration::from_millis(200)).thread(&["list"], "").unwrap_err();
        assert!(err.contains("終わりませんでした"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_missing_cli_is_reported() {
        let _serial = serial();
        let err = Cli::new("/nonexistent/t3", Duration::from_secs(1)).thread(&["list"], "").unwrap_err();
        assert!(err.contains("起動できません"), "{err}");
    }
}
