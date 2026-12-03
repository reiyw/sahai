//! The inbox behind Sahai's window: which T3 threads need a person, their latest replies, new requests and the
//! results marked reviewed.

mod store;
mod t3;

pub use store::Store;
pub use t3::{Cli, T3};

use serde::Deserialize;
use serde_json::Value;

/// A thread as the inbox lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub project: String,
    pub id: String,
    pub title: String,
    pub status: String,
    pub run: String,
    pub updated: String,
    pub link: String,
    pub reviewed: bool,
}

impl Row {
    /// 0: waits for a person's input. 1: a finished turn not yet reviewed. 2: everything else, shown only under
    /// "all". The inbox shows 0 and 1.
    pub fn group(&self) -> usize {
        match self.status.as_str() {
            "waiting" => 0,
            "completed" | "failed" | "interrupted" | "cancelled" | "rolled_back" if !self.reviewed => 1,
            _ => 2,
        }
    }

    pub fn label(&self) -> &str {
        match self.status.as_str() {
            "waiting" => "入力待ち",
            "completed" if self.reviewed => "確認済み",
            "completed" => "返答あり",
            "running" => "実行中",
            "idle" => "待機中",
            "background_wait" => "処理待ち",
            "queued" => "キュー",
            "preparing" | "starting" => "準備中",
            "failed" => "失敗",
            "interrupted" => "中断",
            "cancelled" => "キャンセル",
            "rolled_back" => "ロールバック",
            other => other,
        }
    }
}

/// Every project's rows, newest first, and the projects that could not be listed.
#[derive(Debug, Default)]
pub struct Snapshot {
    pub rows: Vec<Row>,
    pub errors: Vec<String>,
}

/// A thread's latest reply (or its error), and how many requests in it wait for a person.
#[derive(Debug, PartialEq)]
pub struct Report {
    pub text: String,
    pub pending: u64,
}

// The parts of `t3 thread list|show --json` that Sahai reads. The contract:
// https://github.com/pingdotgg/t3code/blob/a75e74eb48d6bb7b758401bc85a8d24d9c690bfa/apps/server/src/cli/thread.ts

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedThread {
    thread_id: String,
    title: String,
    status: String,
    latest_run_id: Option<String>,
    updated_at: String,
    link: Option<String>,
    settled: bool,
    snoozed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadDetail {
    status: String,
    latest_run_id: Option<String>,
    pending_request_count: u64,
}

#[derive(Deserialize)]
struct Shown {
    thread: ThreadDetail,
    #[serde(default)]
    messages: Vec<Message>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    role: String,
    run_id: Option<String>,
    text: Option<String>,
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|e| format!("t3 の出力を読めません: {e}"))
}

pub struct Inbox<C = Cli> {
    t3: C,
    store: Store,
}

impl Inbox {
    /// The CLI and store that the environment names (`T3_BIN`, `T3_INBOX_HOME`).
    pub fn from_env() -> Self {
        Self::new(Cli::from_env(), Store::from_env())
    }
}

impl<C: T3> Inbox<C> {
    pub fn new(t3: C, store: Store) -> Self {
        Self { t3, store }
    }

    /// Lists every project at once. A project that fails is reported and leaves the others' rows.
    pub fn sync(&self, projects: &[String]) -> Result<Snapshot, String> {
        let results: Vec<_> = std::thread::scope(|scope| {
            let jobs: Vec<_> = projects.iter().map(|p| scope.spawn(move || self.list_project(p))).collect();
            jobs.into_iter().map(|j| j.join().expect("project listing")).collect()
        });
        let mut snapshot = Snapshot::default();
        for (project, result) in projects.iter().zip(results) {
            match result {
                Ok(rows) => snapshot.rows.extend(rows),
                Err(e) => snapshot.errors.push(format!("{project} — {e}")),
            }
        }
        let reviewed = self.store.reviewed()?;
        for row in &mut snapshot.rows {
            let key = (row.project.clone(), row.id.clone(), row.run.clone(), row.status.clone());
            row.reviewed = reviewed.contains(&key);
        }
        snapshot.rows.sort_by(|a, b| b.updated.cmp(&a.updated));
        Ok(snapshot)
    }

    fn list_project(&self, project: &str) -> Result<Vec<Row>, String> {
        let listed: Vec<ListedThread> = parse(self.t3.thread(&["list", "--project", project], "")?)?;
        let mut rows = vec![];
        for item in listed {
            if item.settled || item.snoozed {
                continue;
            }
            let mut status = item.status;
            if status == "waiting" {
                // A run also waits on delegated work. Only the detail counts the requests waiting for a person.
                let shown: Shown = parse(self.t3.thread(&["show", &item.thread_id, "--messages", "0"], "")?)?;
                status = shown.thread.status;
                if status == "waiting" && shown.thread.pending_request_count == 0 {
                    status = "background_wait".into();
                }
            }
            rows.push(Row {
                project: project.to_owned(),
                id: item.thread_id,
                title: item.title,
                status,
                run: item.latest_run_id.unwrap_or_default(),
                updated: item.updated_at,
                link: item.link.unwrap_or_default(),
                reviewed: false,
            });
        }
        Ok(rows)
    }

    /// The last reply of the thread's latest turn, among its last six messages.
    pub fn show(&self, id: &str) -> Result<Report, String> {
        let shown: Shown = parse(self.t3.thread(&["show", id, "--messages", "6"], "")?)?;
        let current = shown.thread.latest_run_id;
        let reply =
            shown.messages.into_iter().rfind(|m| m.role == "assistant" && m.run_id == current).and_then(|m| m.text);
        let text = shown
            .error
            .filter(|e| !e.is_empty())
            .or(reply)
            .unwrap_or_else(|| "このターンの返答はまだありません。".into());
        Ok(Report { text, pending: shown.thread.pending_request_count })
    }

    /// Starts a thread in `project`, or sends to thread `id`. Never retried: a failure may still have reached T3.
    pub fn send(&self, project: &str, id: Option<&str>, prompt: &str) -> Result<(), String> {
        if prompt.trim().is_empty() {
            return Err("依頼を入力してください。".into());
        }
        let args = match id {
            Some(id) => ["send", id, "-"],
            None => ["start", project, "-"],
        };
        self.t3.thread(&args, prompt).map(drop)
    }

    /// Takes this turn's result off the inbox. The thread in T3 is not changed; its next turn shows again.
    pub fn ack(&self, row: &Row) -> Result<(), String> {
        self.store.mark(&row.project, &row.id, &row.run, &row.status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn listed(id: &str, run: &str, extra: Value) -> Value {
        let mut item = json!({
            "threadId": id, "latestRunId": run, "title": "日本語の依頼", "status": "completed",
            "updatedAt": "2026-12-03", "settled": false, "snoozed": false, "link": null,
        });
        item.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        item
    }

    fn fixture<C: T3>(t3: C) -> (Inbox<C>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Inbox::new(t3, Store::new(dir.path())), dir)
    }

    fn projects(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn review_survives_restart_but_next_turn_reappears() {
        let dir = tempfile::tempdir().unwrap();
        let sync = |run: &'static str| {
            let t3 = move |_: &[&str], _: &str| Ok(json!([listed("thread", run, json!({}))]));
            Inbox::new(t3, Store::new(dir.path())).sync(&projects(&["alpha"])).unwrap().rows
        };
        let first = sync("a").remove(0);
        assert!(!first.reviewed);
        assert_eq!(first.group(), 1);
        let t3 = |_: &[&str], _: &str| Err("unused".to_owned());
        Inbox::new(t3, Store::new(dir.path())).ack(&first).unwrap();
        let again = sync("a").remove(0);
        assert!(again.reviewed);
        assert_eq!((again.group(), again.label()), (2, "確認済み"));
        assert!(!sync("b")[0].reviewed);
    }

    #[test]
    fn a_failing_project_leaves_the_others() {
        let (inbox, _dir) = fixture(|args: &[&str], _: &str| {
            if args.contains(&"offline") {
                return Err("offline".to_owned());
            }
            Ok(json!([
                listed("thread", "a", json!({})),
                listed("old", "a", json!({"settled": true})),
                listed("later", "a", json!({"snoozed": true})),
            ]))
        });
        let snapshot = inbox.sync(&projects(&["alpha", "offline"])).unwrap();
        assert_eq!(snapshot.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["thread"]);
        assert_eq!(snapshot.errors, ["offline — offline"]);
    }

    #[test]
    fn rows_are_newest_first_across_projects() {
        let (inbox, _dir) = fixture(|args: &[&str], _: &str| {
            let updated = if args.contains(&"alpha") { "2026-12-01" } else { "2026-12-02" };
            Ok(json!([listed(args[2], "a", json!({"updatedAt": updated}))]))
        });
        let rows = inbox.sync(&projects(&["alpha", "beta"])).unwrap().rows;
        assert_eq!(rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["beta", "alpha"]);
    }

    #[test]
    fn waiting_on_work_and_waiting_on_a_person() {
        for (pending, expected) in [(0, "background_wait"), (1, "waiting")] {
            let (inbox, _dir) = fixture(move |args: &[&str], _: &str| match args[0] {
                "list" => Ok(json!([listed("thread", "a", json!({"status": "waiting"}))])),
                _ => Ok(json!({"thread": {"status": "waiting", "latestRunId": "a", "pendingRequestCount": pending}})),
            });
            assert_eq!(inbox.list_project("alpha").unwrap()[0].status, expected);
        }
    }

    #[test]
    fn report_is_the_latest_turns_reply() {
        let shown = |messages: Value| {
            move |_: &[&str], _: &str| {
                Ok(json!({"thread": {"status": "completed", "latestRunId": "b", "pendingRequestCount": 1},
                          "messages": messages.clone(), "error": null}))
            }
        };
        let old = json!([{"role": "assistant", "runId": "a", "text": "old"}]);
        let (inbox, _dir) = fixture(shown(old));
        let report = inbox.show("thread").unwrap();
        assert!(!report.text.contains("old"));
        assert_eq!(report.pending, 1);

        let both = json!([
            {"role": "assistant", "runId": "a", "text": "old"},
            {"role": "user", "runId": "b", "text": "question"},
            {"role": "assistant", "runId": "b", "text": "result"},
        ]);
        let (inbox, _dir) = fixture(shown(both));
        assert_eq!(inbox.show("thread").unwrap().text, "result");
    }

    #[test]
    fn report_prefers_the_error() {
        let (inbox, _dir) = fixture(|_: &[&str], _: &str| {
            Ok(json!({"thread": {"status": "failed", "latestRunId": "a", "pendingRequestCount": 0},
                      "messages": [{"role": "assistant", "runId": "a", "text": "partial"}], "error": "boom"}))
        });
        assert_eq!(inbox.show("thread").unwrap().text, "boom");
    }

    #[test]
    fn send_starts_or_continues_a_thread() {
        let calls = std::sync::Mutex::new(vec![]);
        let (inbox, _dir) = fixture(|args: &[&str], stdin: &str| {
            calls.lock().unwrap().push((args.join(" "), stdin.to_owned()));
            Ok(json!({}))
        });
        inbox.send("my project", None, "調べて").unwrap();
        inbox.send("my project", Some("th123"), "続けて").unwrap();
        assert!(inbox.send("my project", None, "  \n").is_err());
        assert_eq!(
            *calls.lock().unwrap(),
            [("start my project -".to_owned(), "調べて".to_owned()), ("send th123 -".to_owned(), "続けて".to_owned())]
        );
    }

    #[test]
    fn a_failed_send_is_not_retried() {
        let calls = AtomicUsize::new(0);
        let (inbox, _dir) = fixture(|_: &[&str], _: &str| {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("timeout".to_owned())
        });
        assert!(inbox.send("a", None, "hello").is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
