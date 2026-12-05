//! The inbox behind Sahai's window: which T3 threads need a person, their latest replies, new requests and the
//! results marked reviewed.

mod auth;
mod store;
mod t3;

pub use auth::{Credentials, SignIn, server_address};
pub use store::Store;
pub use t3::{Mcp, SIGNED_OUT, T3};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A thread as the inbox lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// The project's folder on the T3 server. Also the key of the results marked reviewed.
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

/// A project on the T3 server.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub title: String,
    /// Its folder on the server.
    pub workspace_root: String,
    /// The model its new threads start with; None leaves it to the client (T3's own app remembers the last one).
    #[serde(default, rename = "defaultModelSelection")]
    pub default_model: Option<Value>,
}

/// A model T3 can start a thread with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    /// The provider instance, such as `claudeAgent`.
    pub provider: String,
    pub provider_name: String,
    pub id: String,
    pub label: String,
}

impl Project {
    /// Whether `selector` names this project: its id, its folder, or a path inside the folder.
    fn depth_of(&self, selector: &str) -> Option<usize> {
        let trim = |s: &str| s.trim_end_matches(['/', '\\']).to_owned();
        let (root, selector) = (trim(&self.workspace_root), trim(selector));
        let inside = selector.strip_prefix(&root).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']));
        if selector == self.id {
            Some(usize::MAX)
        } else if inside {
            Some(root.len())
        } else {
            None
        }
    }
}

/// The chosen projects' rows, newest first, the projects listed, and the ones that could not be.
#[derive(Debug, Default)]
pub struct Snapshot {
    pub rows: Vec<Row>,
    pub projects: Vec<Project>,
    pub errors: Vec<String>,
}

/// A thread's latest reply (or its error), and how many requests in it wait for a person.
#[derive(Debug, PartialEq)]
pub struct Report {
    pub text: String,
    pub pending: u64,
}

// The parts of T3's MCP tools' results that Sahai reads. The contract:
// https://github.com/pingdotgg/t3code/blob/23edd5bf83519a18e85277abc618d79e07447513/packages/contracts/src/orchestratorMcp.ts

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectPage {
    projects: Vec<Project>,
    next_cursor: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadPage {
    threads: Vec<ListedThread>,
    next_cursor: Option<u64>,
}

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
    relationship_to_parent: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadDetail {
    status: String,
    latest_run_id: Option<String>,
    pending_request_count: u64,
}

#[derive(Deserialize)]
struct Read {
    thread: ThreadDetail,
    #[serde(default)]
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    position: u64,
    #[serde(rename = "type")]
    kind: String,
    run_id: Option<String>,
    text: Option<String>,
    text_truncated: bool,
}

#[derive(Deserialize)]
struct Capabilities {
    providers: Vec<Provider>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provider {
    provider_instance_id: String,
    display_name: String,
    #[serde(default)]
    models: Vec<ProviderModel>,
    #[serde(default)]
    constraints: Vec<String>,
}

#[derive(Deserialize)]
struct ProviderModel {
    id: String,
    label: Option<String>,
}

fn parse<T: serde::de::DeserializeOwned>(tool: &str, value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|e| format!("T3 の {tool} の応答を読めません: {e}"))
}

/// The first line of `prompt`, cut to the 80 characters T3's CLI allows a title.
fn title(prompt: &str) -> String {
    let line = prompt.trim().lines().next().unwrap_or("").trim();
    if line.chars().count() <= 80 {
        return line.to_owned();
    }
    let kept: String = line.chars().take(79).collect();
    format!("{}…", kept.trim_end())
}

pub struct Inbox<C = Mcp> {
    t3: C,
    store: Store,
}

impl<C: T3> Inbox<C> {
    pub fn new(t3: C, store: Store) -> Self {
        Self { t3, store }
    }

    fn call<T: serde::de::DeserializeOwned>(&self, tool: &str, args: Value) -> Result<T, String> {
        parse(tool, self.t3.call(tool, args)?)
    }

    fn projects(&self) -> Result<Vec<Project>, String> {
        let (mut projects, mut cursor) = (vec![], Some(0));
        while let Some(at) = cursor {
            let page: ProjectPage = self.call("t3_project_list", json!({"cursor": at, "limit": 100}))?;
            projects.extend(page.projects);
            cursor = page.next_cursor;
        }
        Ok(projects)
    }

    /// The models of the providers that can start a thread. A provider with any constraint (such as being
    /// disabled) is left out.
    pub fn models(&self) -> Result<Vec<Model>, String> {
        let capabilities: Capabilities = self.call("orchestrator_capabilities", json!({}))?;
        let usable = capabilities.providers.into_iter().filter(|p| p.constraints.is_empty());
        Ok(usable
            .flat_map(|p| {
                p.models.into_iter().map(move |m| Model {
                    provider: p.provider_instance_id.clone(),
                    provider_name: p.display_name.clone(),
                    label: m.label.unwrap_or_else(|| m.id.clone()),
                    id: m.id,
                })
            })
            .collect())
    }

    /// The projects that `selectors` name (ids, or paths on the server), or every project without any. Each
    /// selector that names none is an error. A failure to list the projects fails the whole sync.
    pub fn sync(&self, selectors: &[String]) -> Result<Snapshot, String> {
        let all = self.projects()?;
        let mut snapshot = Snapshot::default();
        if selectors.is_empty() {
            snapshot.projects = all.clone();
        }
        for selector in selectors {
            let best = all.iter().filter_map(|p| Some((p.depth_of(selector)?, p))).max_by_key(|(depth, _)| *depth);
            match best {
                Some((_, project)) if !snapshot.projects.contains(project) => snapshot.projects.push(project.clone()),
                Some(_) => {}
                None => snapshot.errors.push(format!("{selector} — T3 にこのプロジェクトはありません")),
            }
        }
        snapshot.projects.sort_by(|a, b| a.workspace_root.cmp(&b.workspace_root));

        let results: Vec<_> = std::thread::scope(|scope| {
            let jobs: Vec<_> = snapshot.projects.iter().map(|p| scope.spawn(move || self.list_project(p))).collect();
            jobs.into_iter().map(|j| j.join().expect("project listing")).collect()
        });
        for (project, result) in snapshot.projects.iter().zip(results) {
            match result {
                Ok(rows) => snapshot.rows.extend(rows),
                Err(e) if e == SIGNED_OUT => return Err(e),
                Err(e) => snapshot.errors.push(format!("{} — {e}", project.workspace_root)),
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

    fn list_project(&self, project: &Project) -> Result<Vec<Row>, String> {
        let (mut rows, mut cursor) = (vec![], Some(0));
        while let Some(at) = cursor {
            let args = json!({"projectId": project.id, "includeSubagents": true, "limit": 100, "cursor": at});
            let page: ThreadPage = self.call("t3_thread_list", args)?;
            cursor = page.next_cursor;
            for item in page.threads {
                // A subagent's thread is its parent's work; the parent is what a person answers.
                if item.settled || item.snoozed || item.relationship_to_parent.as_deref() == Some("subagent") {
                    continue;
                }
                let mut status = item.status;
                if status == "waiting" {
                    // A run also waits on delegated work. Only the detail counts the requests waiting for a person.
                    let read: Read =
                        self.call("t3_thread_read", json!({"threadId": item.thread_id, "limit": 1, "runLimit": 1}))?;
                    status = read.thread.status;
                    if status == "waiting" && read.thread.pending_request_count == 0 {
                        status = "background_wait".into();
                    }
                }
                rows.push(Row {
                    project: project.workspace_root.clone(),
                    id: item.thread_id,
                    title: item.title,
                    status,
                    run: item.latest_run_id.unwrap_or_default(),
                    updated: item.updated_at,
                    link: item.link.unwrap_or_default(),
                    reviewed: false,
                });
            }
        }
        Ok(rows)
    }

    /// The newest `limit` items of a view of the thread (the read's default order: newest first).
    fn read(&self, id: &str, view: &str, limit: u64) -> Result<Read, String> {
        let args = json!({"threadId": id, "view": view, "limit": limit, "runLimit": 1, "maxCharsPerItem": 20000});
        self.call("t3_thread_read", args)
    }

    /// The last reply of the thread's latest turn, among its newest messages; for a turn that ended without
    /// completing, its error.
    pub fn show(&self, id: &str) -> Result<Report, String> {
        let read = self.read(id, "messages", 20)?;
        let current = read.thread.latest_run_id.clone();
        let last = |items: Vec<Item>, kind: &str| {
            items.into_iter().filter(|i| i.kind == kind && i.run_id == current).max_by_key(|i| i.position).and_then(
                |i| {
                    let text = i.text?;
                    Some(if i.text_truncated {
                        format!("{text}\n\n…（長いので途中までです。続きは T3 で読んでください）")
                    } else {
                        text
                    })
                },
            )
        };
        let ended_badly = matches!(read.thread.status.as_str(), "failed" | "interrupted" | "cancelled" | "rolled_back");
        let error = if ended_badly { last(self.read(id, "activity", 50)?.items, "error") } else { None };
        let text = error
            .filter(|e| !e.is_empty())
            .or_else(|| last(read.items, "assistant_message"))
            .unwrap_or_else(|| "このターンの返答はまだありません。".into());
        Ok(Report { text, pending: read.thread.pending_request_count })
    }

    /// Starts a thread in project `project_id` with `model` (None: the project's default), or sends to thread `id`
    /// (queued after its current turn, as the T3 CLI does; `model` is ignored). Never retried: a failure may still
    /// have reached T3.
    pub fn send(&self, project_id: &str, id: Option<&str>, model: Option<&Model>, prompt: &str) -> Result<(), String> {
        if prompt.trim().is_empty() {
            return Err("依頼を入力してください。".into());
        }
        let (tool, args) = match id {
            Some(id) => ("t3_thread_send", json!({"threadId": id, "message": prompt, "mode": "queue"})),
            None => {
                let mut args = json!({"projectId": project_id, "title": title(prompt), "message": prompt});
                if let Some(m) = model {
                    args["modelSelection"] = json!({"instanceId": m.provider, "model": m.id});
                }
                ("t3_thread_launch", args)
            }
        };
        self.t3.call(tool, args).map(drop)
    }

    /// Takes this turn's result off the inbox. The thread in T3 is not changed; its next turn shows again.
    pub fn ack(&self, row: &Row) -> Result<(), String> {
        self.store.mark(&row.project, &row.id, &row.run, &row.status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    fn listed(id: &str, run: &str, extra: Value) -> Value {
        let mut item = json!({
            "threadId": id, "latestRunId": run, "title": "日本語の依頼", "status": "completed",
            "updatedAt": "2026-12-03", "settled": false, "snoozed": false, "relationshipToParent": null,
        });
        item.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        item
    }

    fn project(id: &str, root: &str) -> Value {
        json!({"id": id, "title": id, "workspaceRoot": root})
    }

    /// A server with projects `alpha` (/src/alpha) and `beta` (/src/beta), whose threads `threads(projectId)`
    /// gives; other tools go to `other`.
    fn server(
        threads: impl Fn(&str) -> Result<Vec<Value>, String> + Sync,
        other: impl Fn(&str, &Value) -> Result<Value, String> + Sync,
    ) -> impl T3 {
        move |tool: &str, args: Value| match tool {
            "t3_project_list" => Ok(
                json!({"projects": [project("alpha", "/src/alpha"), project("beta", "/src/beta/")], "nextCursor": null}),
            ),
            "t3_thread_list" => {
                Ok(json!({"threads": threads(args["projectId"].as_str().unwrap())?, "nextCursor": null}))
            }
            _ => other(tool, &args),
        }
    }

    fn unused(tool: &str, _: &Value) -> Result<Value, String> {
        Err(format!("unexpected {tool}"))
    }

    fn fixture<C: T3>(t3: C) -> (Inbox<C>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Inbox::new(t3, Store::new(dir.path())), dir)
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    fn ids(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn review_survives_restart_but_next_turn_reappears() {
        let dir = tempfile::tempdir().unwrap();
        let sync = |run: &'static str| {
            let t3 = server(move |_| Ok(vec![listed("thread", run, json!({}))]), unused);
            Inbox::new(t3, Store::new(dir.path())).sync(&strings(&["alpha"])).unwrap().rows
        };
        let first = sync("a").remove(0);
        assert!(!first.reviewed);
        assert_eq!((first.group(), first.project.as_str()), (1, "/src/alpha"));
        let t3 = |_: &str, _: Value| Err("unused".to_owned());
        Inbox::new(t3, Store::new(dir.path())).ack(&first).unwrap();
        let again = sync("a").remove(0);
        assert!(again.reviewed);
        assert_eq!((again.group(), again.label()), (2, "確認済み"));
        assert!(!sync("b")[0].reviewed);
    }

    #[test]
    fn projects_are_named_by_id_or_path_or_all_by_none() {
        let (inbox, _dir) = fixture(server(|p| Ok(vec![listed(p, "a", json!({}))]), unused));
        let roots = |selectors: &[&str]| {
            let snapshot = inbox.sync(&strings(selectors)).unwrap();
            (snapshot.projects.into_iter().map(|p| p.id).collect::<Vec<_>>(), snapshot.errors)
        };
        assert_eq!(roots(&[]), (strings(&["alpha", "beta"]), vec![]));
        assert_eq!(roots(&["beta"]), (strings(&["beta"]), vec![]));
        assert_eq!(roots(&["/src/beta", "/src/alpha/crates/x/", "alpha"]), (strings(&["alpha", "beta"]), vec![]));
        assert_eq!(
            roots(&["/src/alphabet", "/src"]),
            (
                vec![],
                strings(&[
                    "/src/alphabet — T3 にこのプロジェクトはありません",
                    "/src — T3 にこのプロジェクトはありません"
                ])
            )
        );
    }

    #[test]
    fn a_failing_project_leaves_the_others() {
        let threads = |p: &str| {
            if p == "beta" {
                return Err("offline".to_owned());
            }
            Ok(vec![
                listed("thread", "a", json!({})),
                listed("old", "a", json!({"settled": true})),
                listed("later", "a", json!({"snoozed": true})),
                listed("helper", "a", json!({"relationshipToParent": "subagent"})),
                listed("fork", "a", json!({"relationshipToParent": "fork"})),
            ])
        };
        let (inbox, _dir) = fixture(server(threads, unused));
        let snapshot = inbox.sync(&[]).unwrap();
        assert_eq!(ids(&snapshot.rows), ["thread", "fork"]);
        assert_eq!(snapshot.errors, ["/src/beta/ — offline"]);
    }

    #[test]
    fn signing_out_fails_the_whole_sync() {
        let (inbox, _dir) = fixture(server(|_| Err(SIGNED_OUT.to_owned()), unused));
        assert_eq!(inbox.sync(&[]).unwrap_err(), SIGNED_OUT);
    }

    #[test]
    fn pages_are_followed() {
        let calls = Mutex::new(vec![]);
        let t3 = |tool: &str, args: Value| {
            calls.lock().unwrap().push(format!("{tool} {}", args["cursor"]));
            let next = if args["cursor"] == 0 { json!(5) } else { Value::Null };
            match tool {
                "t3_project_list" => {
                    let id = if next.is_null() { "beta" } else { "alpha" };
                    Ok(json!({"projects": [project(id, &format!("/{id}"))], "nextCursor": next}))
                }
                _ => {
                    let id = format!("{}-{}", args["projectId"].as_str().unwrap(), args["cursor"]);
                    Ok(json!({"threads": [listed(&id, "a", json!({}))], "nextCursor": next}))
                }
            }
        };
        let (inbox, _dir) = fixture(t3);
        let mut rows = ids(&inbox.sync(&strings(&["alpha"])).unwrap().rows).join(" ");
        rows = rows.split(' ').collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" ");
        assert_eq!(rows, "alpha-0 alpha-5");
        let mut calls = calls.into_inner().unwrap();
        calls.sort();
        assert_eq!(calls, ["t3_project_list 0", "t3_project_list 5", "t3_thread_list 0", "t3_thread_list 5"]);
    }

    #[test]
    fn rows_are_newest_first_across_projects() {
        let threads = |p: &str| {
            let updated = if p == "alpha" { "2026-12-01" } else { "2026-12-02" };
            Ok(vec![listed(p, "a", json!({"updatedAt": updated}))])
        };
        let (inbox, _dir) = fixture(server(threads, unused));
        assert_eq!(ids(&inbox.sync(&[]).unwrap().rows), ["beta", "alpha"]);
    }

    #[test]
    fn waiting_on_work_and_waiting_on_a_person() {
        for (pending, expected) in [(0, "background_wait"), (1, "waiting")] {
            let detail = move |_: &str, args: &Value| {
                assert_eq!(args["threadId"], "thread");
                Ok(json!({"thread": {"status": "waiting", "latestRunId": "a", "pendingRequestCount": pending}}))
            };
            let (inbox, _dir) =
                fixture(server(|_| Ok(vec![listed("thread", "a", json!({"status": "waiting"}))]), detail));
            assert_eq!(inbox.sync(&strings(&["alpha"])).unwrap().rows[0].status, expected);
        }
    }

    fn item(position: u64, kind: &str, run: &str, text: &str) -> Value {
        json!({"position": position, "type": kind, "runId": run, "text": text, "textTruncated": false})
    }

    /// A thread `status` whose latest run is `b`, with `messages` and `activity`.
    fn thread(status: &'static str, messages: Value, activity: Value) -> impl T3 {
        move |_: &str, args: Value| {
            let items = if args["view"] == "activity" { activity.clone() } else { messages.clone() };
            Ok(json!({"thread": {"status": status, "latestRunId": "b", "pendingRequestCount": 1}, "items": items}))
        }
    }

    #[test]
    fn report_is_the_latest_turns_reply() {
        let (inbox, _dir) = fixture(thread("completed", json!([item(0, "assistant_message", "a", "old")]), json!([])));
        let report = inbox.show("thread").unwrap();
        assert_eq!((report.text.as_str(), report.pending), ("このターンの返答はまだありません。", 1));

        // Newest first, as the read returns them.
        let messages = json!([
            item(7, "assistant_message", "b", "result"),
            item(6, "plan", "b", "a plan"),
            item(5, "assistant_message", "b", "progress"),
            item(4, "user_message", "b", "question"),
            item(3, "assistant_message", "a", "old"),
        ]);
        let (inbox, _dir) = fixture(thread("completed", messages, json!([])));
        assert_eq!(inbox.show("thread").unwrap().text, "result");
    }

    #[test]
    fn a_cut_reply_says_so() {
        let mut cut = item(1, "assistant_message", "b", "長い返答");
        cut["textTruncated"] = json!(true);
        let (inbox, _dir) = fixture(thread("completed", json!([cut]), json!([])));
        assert!(inbox.show("thread").unwrap().text.starts_with("長い返答\n\n…（長いので途中まで"));
    }

    #[test]
    fn report_prefers_the_error() {
        let activity = json!([item(9, "error", "b", "boom"), item(2, "error", "a", "older")]);
        let (inbox, _dir) = fixture(thread("failed", json!([item(1, "assistant_message", "b", "partial")]), activity));
        assert_eq!(inbox.show("thread").unwrap().text, "boom");
    }

    #[test]
    fn send_starts_or_continues_a_thread() {
        let calls = Mutex::new(vec![]);
        let (inbox, _dir) = fixture(|tool: &str, args: Value| {
            calls.lock().unwrap().push((tool.to_owned(), args));
            Ok(json!({}))
        });
        let model =
            Model { provider: "claudeAgent".into(), provider_name: "Claude".into(), id: "m".into(), label: "M".into() };
        inbox.send("alpha", None, None, "\n調べて\n詳しく").unwrap();
        inbox.send("alpha", Some("th123"), Some(&model), "続けて").unwrap();
        inbox.send("alpha", None, Some(&model), "作って").unwrap();
        assert!(inbox.send("alpha", None, None, "  \n").is_err());
        assert_eq!(
            calls.into_inner().unwrap(),
            [
                (
                    "t3_thread_launch".into(),
                    json!({"projectId": "alpha", "title": "調べて", "message": "\n調べて\n詳しく"})
                ),
                ("t3_thread_send".into(), json!({"threadId": "th123", "message": "続けて", "mode": "queue"})),
                (
                    "t3_thread_launch".into(),
                    json!({"projectId": "alpha", "title": "作って", "message": "作って",
                           "modelSelection": {"instanceId": "claudeAgent", "model": "m"}})
                ),
            ]
        );
    }

    #[test]
    fn models_of_usable_providers() {
        let (inbox, _dir) = fixture(|tool: &str, _: Value| {
            assert_eq!(tool, "orchestrator_capabilities");
            Ok(json!({"runtimeMode": "approval-required", "providers": [
                {"providerInstanceId": "codex", "displayName": "Codex", "constraints": [],
                 "models": [{"id": "gpt", "options": []}, {"id": "gpt-mini", "label": "GPT mini"}]},
                {"providerInstanceId": "grok", "displayName": "Grok", "models": [{"id": "grok"}],
                 "constraints": ["Provider instance is disabled."]},
                {"providerInstanceId": "cursor", "displayName": "Cursor", "models": []},
            ]}))
        });
        let models: Vec<_> =
            inbox.models().unwrap().into_iter().map(|m| (m.provider, m.provider_name, m.id, m.label)).collect();
        let row = |p: &str, n: &str, id: &str, l: &str| (p.to_owned(), n.to_owned(), id.to_owned(), l.to_owned());
        assert_eq!(models, [row("codex", "Codex", "gpt", "gpt"), row("codex", "Codex", "gpt-mini", "GPT mini")]);
    }

    #[test]
    fn titles_are_the_first_line_cut_to_80() {
        assert_eq!(title("  一行目  \n二行目"), "一行目");
        let long = "あ".repeat(81);
        assert_eq!(title(&long), format!("{}…", "あ".repeat(79)));
        assert_eq!(title(&"あ".repeat(80)), "あ".repeat(80));
    }

    #[test]
    fn a_failed_send_is_not_retried() {
        let calls = AtomicUsize::new(0);
        let (inbox, _dir) = fixture(|_: &str, _: Value| {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("timeout".to_owned())
        });
        assert!(inbox.send("a", None, None, "hello").is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
