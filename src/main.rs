use gpui::{prelude::*, *};
use gpui_component::{Root, input::{Input, InputState}};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Write, process::{Command, Stdio}, time::Duration};

#[derive(Clone, Deserialize)]
struct Row {
    project: String, id: String, title: String, status: String, run: String,
    updated: String, link: String, reviewed: bool,
}

impl Row {
    fn group(&self) -> usize {
        match self.status.as_str() {
            "waiting" => 0,
            "completed" | "failed" | "interrupted" | "cancelled" | "rolled_back"
                if !self.reviewed => 1,
            _ => 2,
        }
    }

    fn label(&self) -> &str {
        match self.status.as_str() {
            "waiting" => "入力待ち", "completed" if self.reviewed => "確認済み",
            "completed" => "返答あり", "running" => "実行中", "idle" => "待機中",
            "background_wait" => "処理待ち", "queued" => "キュー", "preparing" | "starting" => "準備中",
            "failed" => "失敗", "interrupted" => "中断", "cancelled" => "キャンセル",
            "rolled_back" => "ロールバック", other => other,
        }
    }
}

#[derive(Deserialize)]
struct Snapshot { rows: Vec<Row>, errors: Vec<String> }

fn bridge(request: Value) -> Result<Value, String> {
    let default = if cfg!(windows) { "python" } else { "python3" };
    let exe = std::env::var("T3_INBOX_PYTHON").unwrap_or_else(|_| default.into());
    let mut child = Command::new(exe)
        .args(["-X", "utf8", "-c", include_str!("bridge.py")])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| format!("Python を起動できません: {e}"))?;
    let write_result = child.stdin.take().unwrap().write_all(request.to_string().as_bytes());
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()); }
    write_result.map_err(|e| e.to_string())?;
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

#[derive(Clone, PartialEq)]
enum Filter { Inbox, All }

struct Inbox {
    projects: Vec<String>, project: usize, rows: Vec<Row>, filter: Filter,
    selected: Option<String>, report: String, editor: Entity<InputState>,
    syncing: bool, sending: bool, sync_errors: String, notice: String,
    sent_draft: Option<String>, detail_version: u64,
}

impl Inbox {
    fn new(projects: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| InputState::new(window, cx).multi_line(true)
                            .placeholder("T3 に依頼する内容…"));
        cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |view, cx| view.sync(cx)).is_err() { break; }
                cx.background_executor().timer(Duration::from_secs(15)).await;
            }
        }).detach();
        Self { projects, project: 0, rows: vec![], filter: Filter::Inbox, selected: None,
               report: String::new(), editor, syncing: false, sending: false,
               sync_errors: String::new(), notice: String::new(), sent_draft: None, detail_version: 0 }
    }

    fn request(&self, req: Value, cx: &mut Context<Self>,
               done: impl FnOnce(&mut Self, Result<Value, String>, &mut Context<Self>) + 'static) {
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { bridge(req) }).await;
            let _ = this.update(cx, |view, cx| { done(view, result, cx); cx.notify(); });
        }).detach();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.syncing { return; }
        self.syncing = true;
        self.request(json!({"action":"sync","projects":self.projects}), cx, |v, r, cx| {
            v.syncing = false;
            match r.and_then(|x| serde_json::from_value::<Snapshot>(x).map_err(|e| e.to_string())) {
                Ok(s) => {
                    v.sync_errors = s.errors.join("\n");
                    let previous = v.current().map(|r| r.updated.clone());
                    v.rows = s.rows;
                    if v.selected.is_some() && v.current().is_none() {
                        v.detail_version += 1;
                        v.report = "このスレッドを取得できません。次の同期を待つか、新しい依頼を選んでください。".into();
                    } else if v.current().map(|r| r.updated.clone()) != previous {
                        v.load_report(cx);
                    }
                }
                Err(e) => v.sync_errors = e,
            }
        });
    }

    fn current(&self) -> Option<&Row> {
        self.rows.iter().find(|r| Some(&r.id) == self.selected.as_ref())
    }

    fn load_report(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        self.detail_version += 1;
        let version = self.detail_version;
        self.report = "返答を取得中…".into();
        self.request(json!({"action":"show","id":id}), cx, move |v, result, _| {
            if v.detail_version != version { return; }
            v.report = match result {
                Ok(data) => {
                    let text = data["text"].as_str().unwrap_or("");
                    let pending = data["pending"].as_u64().unwrap_or(0);
                    if pending > 0 { format!("T3 で回答が必要です（{pending} 件）。\n\n{text}") }
                    else { text.to_owned() }
                }
                Err(e) => format!("取得失敗: {e}"),
            };
        });
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let prompt = self.editor.read(cx).value().to_string();
        if self.sending || prompt.trim().is_empty() { return; }
        let project = self.projects[self.project].clone();
        if self.selected.is_some() && self.current().is_none() { return; }
        self.sending = true;
        self.notice = "送信中…".into();
        self.request(json!({"action":"send","project":project,"id":self.selected,"prompt":prompt}),
                     cx, move |v, r, cx| {
            v.sending = false;
            match r {
                Ok(_) => {
                    v.sent_draft = Some(prompt);
                    v.notice = "T3 が依頼を受け付けました。".into();
                    v.filter = Filter::All;
                }
                Err(e) => v.notice = format!("送信を確認できません。再送前に T3 を確認してください。 {e}"),
            }
            v.sync(cx);
        });
    }
}

fn button(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id).px_3().py_1().rounded_md().bg(rgb(0xe0e9e6)).text_color(rgb(0x19483d))
        .cursor_pointer().hover(|s| s.bg(rgb(0xc9ded6))).child(label.into())
}

impl Render for Inbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(sent) = self.sent_draft.take() {
            if self.editor.read(cx).value().to_string() == sent {
                self.editor.update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        let count = self.rows.iter().filter(|r| r.group() < 2).count();
        let mut rows: Vec<_> = self.rows.iter()
            .filter(|r| self.filter == Filter::All || r.group() < 2).cloned().collect();
        rows.sort_by_key(Row::group);
        let mut list = div().id("threads").overflow_y_scroll().flex_1().flex().flex_col().gap_1();
        if rows.is_empty() {
            list = list.child(if !self.sync_errors.is_empty() { "同期できたスレッドはありません" }
                              else if self.syncing { "読み込み中…" } else { "対象のスレッドはありません" });
        }
        for r in rows {
            let id = r.id.clone();
            let chosen = self.selected.as_ref() == Some(&id);
            list = list.child(div().id(SharedString::from(format!("row-{id}")))
                .p_3().rounded_md().bg(rgb(if chosen { 0xe0ede7 } else { 0xffffff }))
                .cursor_pointer().hover(|s| s.bg(rgb(0xeaf2ee)))
                .child(div().text_xs().text_color(rgb(0x477165)).child(format!("{}   ·   {}", r.label(), r.project)))
                .child(r.title.clone()).on_click(cx.listener(move |v, _, _, cx| {
                    v.selected = Some(id.clone());
                    if let Some(i) = v.projects.iter().position(|p| p == &r.project) { v.project = i; }
                    v.load_report(cx); cx.notify();
                })));
        }
        let mut detail = div().id("details").overflow_y_scroll().flex_1().flex().flex_col().gap_3();
        if let Some(r) = self.current().cloned() {
            detail = detail.child(div().text_xs().child(format!("{}  /  {}", r.project, r.label())))
                .child(div().text_xl().child(r.title.clone()));
            let mut actions = div().flex().gap_2();
            if r.link.starts_with("https://") || r.link.starts_with("http://") || r.link.starts_with("t3code://") {
                let url = r.link.clone();
                actions = actions.child(button("open", "T3 で開く").on_click(move |_, _, cx| cx.open_url(&url)));
            }
            let id = r.id.clone();
            actions = actions.child(button("copy", "ID をコピー").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
            }));
            if r.group() == 1 {
                actions = actions.child(button("ack", "確認済みにする").on_click(cx.listener(move |v, _, _, cx| {
                    v.request(json!({"action":"ack","id":r.id,"project":r.project,"run":r.run,"status":r.status}),
                              cx, |v, result, cx| {
                        if let Err(e) = result { v.notice = e; }
                        v.sync(cx);
                    });
                })));
            }
            detail = detail.child(actions).child(self.report.clone());
        } else if self.selected.is_some() {
            detail = detail.child(self.report.clone());
        } else {
            detail = detail.child(div().text_xl().child("新しい依頼"));
            for (i, project) in self.projects.iter().enumerate() {
                detail = detail.child(div().id(("project", i)).cursor_pointer().px_2().py_1()
                    .bg(rgb(if i == self.project { 0xdcebe4 } else { 0xf7f9f8 }))
                    .child(project.clone()).on_click(cx.listener(move |v, _, _, cx| { v.project = i; cx.notify(); })));
            }
        }
        let inbox_active = self.filter == Filter::Inbox;
        let target = if self.selected.is_some() { "このスレッドに追加依頼" } else { "新規スレッドに送信" };
        div().size_full().flex().flex_col().bg(rgb(0xf5f7f5)).text_color(rgb(0x192b25)).p_4().gap_3()
            .child(div().flex().items_center().justify_between()
                .child(div().text_2xl().child("Sahai"))
                .child(button("refresh", if self.syncing { "同期中…" } else { "更新" })
                    .on_click(cx.listener(|v, _, _, cx| { v.sync(cx); cx.notify(); }))))
            .when(!self.sync_errors.is_empty(), |e| e.child(div().text_color(rgb(0x903618)).child(self.sync_errors.clone())))
            .child(div().flex().flex_1().min_h_0().gap_4()
                .child(div().w(px(335.)).flex().flex_col().gap_2()
                    .child(div().flex().gap_2()
                        .child(button("inbox", format!("要対応  {count}")).when(inbox_active, |e| e.border_b_2())
                            .on_click(cx.listener(|v, _, _, cx| { v.filter = Filter::Inbox; cx.notify(); })))
                        .child(button("all", "すべて").when(!inbox_active, |e| e.border_b_2())
                            .on_click(cx.listener(|v, _, _, cx| { v.filter = Filter::All; cx.notify(); }))))
                    .child(list))
                .child(div().flex_1().min_w_0().flex().flex_col().gap_3().p_4().bg(rgb(0xffffff)).rounded_md()
                    .child(div().flex().justify_end().child(button("new", "＋ 新しい依頼")
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.selected = None; v.detail_version += 1; v.notice.clear(); cx.notify();
                        }))))
                    .child(detail)
                    .child(Input::new(&self.editor).h(px(100.)))
                    .child(div().flex().justify_between().items_center()
                        .child(div().text_sm().child(self.notice.clone()))
                        .child(button("send", if self.sending { "送信中…" } else { target })
                            .on_click(cx.listener(|v, _, _, cx| { v.submit(cx); cx.notify(); }))))))
    }
}

fn main() {
    let mut projects: Vec<String> = std::env::args().skip(1).collect();
    if projects.is_empty() { projects.push(".".into()); }
    projects.sort(); projects.dedup();
    Application::new().run(move |cx| {
        gpui_component::init(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() { cx.quit(); }
        }).detach();
        let bounds = Bounds::centered(None, size(px(990.), px(690.)), cx);
        cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default()
        }, |window, cx| {
            let view = cx.new(|cx| Inbox::new(projects, window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        }).expect("GPUI window");
        cx.activate(true);
    });
}
