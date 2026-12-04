// A release build on Windows opens no console window beside its own.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use gpui::{prelude::*, *};
use gpui_component::{
    Root,
    input::{Input, InputState},
};
use sahai_core::{Credentials, Inbox, Mcp, Model, Project, Row, SIGNED_OUT, SignIn, Store};
use std::{sync::Arc, time::Duration};

#[derive(Clone, PartialEq)]
enum Filter {
    Inbox,
    All,
}

struct InboxView {
    /// None until signed in, and again once T3 refuses the token.
    inbox: Option<Arc<Inbox>>,
    /// The projects given on the command line; none means every project on the server.
    selectors: Vec<String>,
    projects: Vec<Project>,
    project: usize,
    /// What new threads can start with, loaded once per sign-in.
    models: Vec<Model>,
    loading_models: bool,
    /// The model for new threads; None is the project's default. Kept from the last new thread.
    model: Option<Model>,
    rows: Vec<Row>,
    filter: Filter,
    selected: Option<String>,
    report: String,
    editor: Entity<InputState>,
    syncing: bool,
    sending: bool,
    sync_errors: String,
    notice: String,
    sent_draft: Option<String>,
    detail_version: u64,
    server: Entity<InputState>,
    signing_in: bool,
    /// Counts the sign-ins started: only the latest one's result counts.
    sign_in_attempt: u64,
    sign_in_notice: String,
}

fn connect(credentials: &Credentials) -> Arc<Inbox> {
    Arc::new(Inbox::new(Mcp::new(&credentials.server, &credentials.token), Store::from_env()))
}

impl InboxView {
    fn new(selectors: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| InputState::new(window, cx).multi_line(true).placeholder("T3 に依頼する内容…"));
        let saved = Store::from_env().credentials();
        let address = saved
            .as_ref()
            .map(|c| c.server.clone())
            .or_else(|| std::env::var("T3_SERVER").ok())
            .unwrap_or_else(|| "http://127.0.0.1:3773".into());
        let server =
            cx.new(|cx| InputState::new(window, cx).default_value(address).placeholder("http://127.0.0.1:3773"));
        let expired = saved.as_ref().is_some_and(Credentials::expired);
        let inbox = saved.filter(|c| !c.expired()).map(|c| connect(&c));
        cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |view, cx| view.sync(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(15)).await;
            }
        })
        .detach();
        Self {
            inbox,
            selectors,
            projects: vec![],
            project: 0,
            models: vec![],
            loading_models: false,
            model: Store::from_env().model(),
            rows: vec![],
            filter: Filter::Inbox,
            selected: None,
            report: String::new(),
            editor,
            syncing: false,
            sending: false,
            sync_errors: String::new(),
            notice: String::new(),
            sent_draft: None,
            detail_version: 0,
            server,
            signing_in: false,
            sign_in_attempt: 0,
            sign_in_notice: if expired {
                "サインインの期限が切れました。".into()
            } else {
                String::new()
            },
        }
    }

    /// Back to the sign-in screen, with `notice` on it.
    fn sign_out(&mut self, notice: impl Into<String>) {
        self.inbox = None;
        self.rows.clear();
        self.projects.clear();
        self.models.clear();
        self.selected = None;
        self.detail_version += 1;
        self.sync_errors.clear();
        self.sign_in_notice = notice.into();
    }

    /// Opens T3's approval page in the browser and waits (up to five minutes) for the person to approve. Pressed
    /// again meanwhile (the tab was closed, the address was wrong), it starts over and the earlier one is ignored.
    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let address = self.server.read(cx).value().to_string();
        self.sign_in_attempt += 1;
        let attempt = self.sign_in_attempt;
        self.signing_in = true;
        self.sign_in_notice = "T3 に接続中…".into();
        cx.spawn(async move |this, cx| {
            let started = cx.background_executor().spawn(async move { SignIn::start(&address) }).await;
            let sign_in = match started {
                Ok(sign_in) => sign_in,
                Err(e) => {
                    let _ = this.update(cx, |v, cx| {
                        if v.sign_in_attempt == attempt {
                            v.signing_in = false;
                            v.sign_in_notice = e;
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let url = sign_in.url.clone();
            let current = this.update(cx, |v, cx| {
                if v.sign_in_attempt != attempt {
                    return false;
                }
                cx.open_url(&url);
                v.sign_in_notice = "ブラウザーで T3 の承認ページを開きました。承認するとここに戻ります。".into();
                cx.notify();
                true
            });
            if !matches!(current, Ok(true)) {
                return;
            }
            let finished =
                cx.background_executor().spawn(async move { sign_in.finish(Duration::from_secs(300)) }).await;
            let _ = this.update(cx, |v, cx| {
                if v.sign_in_attempt != attempt {
                    return;
                }
                v.signing_in = false;
                match finished.and_then(|c| Store::from_env().save_credentials(&c).map(|()| c)) {
                    Ok(credentials) => {
                        v.inbox = Some(connect(&credentials));
                        v.sign_in_notice.clear();
                        v.sync(cx);
                    }
                    Err(e) => v.sign_in_notice = e,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs `job` off the UI thread (it waits on T3), then `done` with its result on the view. Nothing while signed
    /// out.
    fn request<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Inbox) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        let Some(inbox) = self.inbox.clone() else { return };
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { job(&inbox) }).await;
            let _ = this.update(cx, |view, cx| {
                done(view, result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.syncing || self.inbox.is_none() {
            return;
        }
        self.syncing = true;
        let selectors = self.selectors.clone();
        self.request(
            cx,
            move |inbox| inbox.sync(&selectors),
            |v, result, cx| {
                v.syncing = false;
                match result {
                    Ok(snapshot) => {
                        v.sync_errors = snapshot.errors.join("\n");
                        if v.projects.get(v.project) != snapshot.projects.get(v.project) {
                            let chosen = v.projects.get(v.project).map(|p| p.id.clone());
                            v.project =
                                snapshot.projects.iter().position(|p| Some(&p.id) == chosen.as_ref()).unwrap_or(0);
                        }
                        v.projects = snapshot.projects;
                        if v.models.is_empty() {
                            v.load_models(cx);
                        }
                        let previous = v.current().map(|r| r.updated.clone());
                        v.rows = snapshot.rows;
                        if v.selected.is_some() && v.current().is_none() {
                            v.detail_version += 1;
                            v.report =
                                "このスレッドを取得できません。次の同期を待つか、新しい依頼を選んでください。".into();
                        } else if v.current().map(|r| r.updated.clone()) != previous {
                            v.load_report(cx);
                        }
                    }
                    Err(e) if e == SIGNED_OUT => v.sign_out(e),
                    Err(e) => v.sync_errors = e,
                }
            },
        );
    }

    fn load_models(&mut self, cx: &mut Context<Self>) {
        if self.loading_models {
            return;
        }
        self.loading_models = true;
        self.request(
            cx,
            |inbox| inbox.models(),
            |v, result, _| {
                v.loading_models = false;
                match result {
                    Ok(models) => v.models = models,
                    Err(e) if e == SIGNED_OUT => v.sign_out(e),
                    Err(e) => v.notice = format!("モデルの一覧を取得できません: {e}"),
                }
            },
        );
    }

    fn current(&self) -> Option<&Row> {
        self.rows.iter().find(|r| Some(&r.id) == self.selected.as_ref())
    }

    fn load_report(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        self.detail_version += 1;
        let version = self.detail_version;
        self.report = "返答を取得中…".into();
        self.request(
            cx,
            move |inbox| inbox.show(&id),
            move |v, result, _| {
                if v.detail_version != version {
                    return;
                }
                v.report = match result {
                    Ok(r) if r.pending > 0 => format!("T3 で回答が必要です（{} 件）。\n\n{}", r.pending, r.text),
                    Ok(r) => r.text,
                    Err(e) => format!("取得失敗: {e}"),
                };
            },
        );
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let prompt = self.editor.read(cx).value().to_string();
        if self.sending || prompt.trim().is_empty() {
            return;
        }
        if self.selected.is_some() && self.current().is_none() {
            return;
        }
        let id = self.selected.clone();
        let Some(project) =
            self.projects.get(self.project).map(|p| p.id.clone()).or(id.as_ref().map(|_| String::new()))
        else {
            self.notice = "送り先のプロジェクトがありません。".into();
            return;
        };
        let model = if id.is_none() { self.model.clone() } else { None };
        let project_default = self.projects.get(self.project).is_some_and(|p| p.default_model.is_some());
        if id.is_none() && model.is_none() && !project_default {
            self.notice = "モデルを選んでください。このプロジェクトには既定のモデルがありません。".into();
            return;
        }
        self.sending = true;
        self.notice = "送信中…".into();
        let sent = prompt.clone();
        self.request(
            cx,
            move |inbox| {
                inbox.send(&project, id.as_deref(), model.as_ref(), &prompt)?;
                // Only a model that started a thread is worth starting the next one with.
                if let Some(model) = &model {
                    let _ = Store::from_env().save_model(model);
                }
                Ok(())
            },
            move |v, result, cx| {
                v.sending = false;
                match result {
                    Ok(()) => {
                        v.sent_draft = Some(sent);
                        v.notice = "T3 が依頼を受け付けました。".into();
                        v.filter = Filter::All;
                    }
                    Err(e) if e == SIGNED_OUT => v.sign_out(e),
                    Err(e) => v.notice = format!("送信を確認できません。再送前に T3 を確認してください。 {e}"),
                }
                v.sync(cx);
            },
        );
    }
}

fn button(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(0xe0e9e6))
        .text_color(rgb(0x19483d))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0xc9ded6)))
        .child(label.into())
}

impl Render for InboxView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.inbox.is_none() {
            return self.render_sign_in(cx).into_any_element();
        }
        if let Some(sent) = self.sent_draft.take()
            && self.editor.read(cx).value() == sent
        {
            self.editor.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let count = self.rows.iter().filter(|r| r.group() < 2).count();
        let mut rows: Vec<_> =
            self.rows.iter().filter(|r| self.filter == Filter::All || r.group() < 2).cloned().collect();
        rows.sort_by_key(Row::group);
        let mut list = div().id("threads").overflow_y_scroll().flex_1().flex().flex_col().gap_1();
        if rows.is_empty() {
            list = list.child(if !self.sync_errors.is_empty() {
                "同期できたスレッドはありません"
            } else if self.syncing {
                "読み込み中…"
            } else {
                "対象のスレッドはありません"
            });
        }
        for r in rows {
            let id = r.id.clone();
            let chosen = self.selected.as_ref() == Some(&id);
            list = list.child(
                div()
                    .id(SharedString::from(format!("row-{id}")))
                    .p_3()
                    .rounded_md()
                    .bg(rgb(if chosen { 0xe0ede7 } else { 0xffffff }))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0xeaf2ee)))
                    .child(div().text_xs().text_color(rgb(0x477165)).child(format!(
                        "{}   ·   {}",
                        r.label(),
                        r.project
                    )))
                    .child(r.title.clone())
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.selected = Some(id.clone());
                        if let Some(i) = v.projects.iter().position(|p| p.workspace_root == r.project) {
                            v.project = i;
                        }
                        v.load_report(cx);
                        cx.notify();
                    })),
            );
        }
        let mut detail = div().id("details").overflow_y_scroll().flex_1().flex().flex_col().gap_3();
        if let Some(r) = self.current().cloned() {
            detail = detail
                .child(div().text_xs().child(format!("{}  /  {}", r.project, r.label())))
                .child(div().text_xl().child(r.title.clone()));
            let mut actions = div().flex().gap_2();
            if ["https://", "http://", "t3code://"].iter().any(|s| r.link.starts_with(s)) {
                let url = r.link.clone();
                actions = actions.child(button("open", "T3 で開く").on_click(move |_, _, cx| cx.open_url(&url)));
            }
            let id = r.id.clone();
            actions = actions.child(button("copy", "ID をコピー").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
            }));
            if r.group() == 1 {
                actions = actions.child(button("ack", "確認済みにする").on_click(cx.listener(move |v, _, _, cx| {
                    let row = r.clone();
                    v.request(
                        cx,
                        move |inbox| inbox.ack(&row),
                        |v, result, cx| {
                            if let Err(e) = result {
                                v.notice = e;
                            }
                            v.sync(cx);
                        },
                    );
                })));
            }
            detail = detail.child(actions).child(self.report.clone());
        } else if self.selected.is_some() {
            detail = detail.child(self.report.clone());
        } else {
            detail = detail.child(div().text_xl().child("新しい依頼"));
            for (i, project) in self.projects.iter().enumerate() {
                detail = detail.child(
                    div()
                        .id(("project", i))
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .bg(rgb(if i == self.project { 0xdcebe4 } else { 0xf7f9f8 }))
                        .child(format!("{}   ·   {}", project.title, project.workspace_root))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.project = i;
                            cx.notify();
                        })),
                );
            }
            detail = detail.child(self.render_models(cx));
        }
        let inbox_active = self.filter == Filter::Inbox;
        let target =
            if self.selected.is_some() { "このスレッドに追加依頼" } else { "新規スレッドに送信" };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0xf5f7f5))
            .text_color(rgb(0x192b25))
            .p_4()
            .gap_3()
            .child(
                div().flex().items_center().justify_between().child(div().text_2xl().child("Sahai")).child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("refresh", if self.syncing { "同期中…" } else { "更新" }).on_click(cx.listener(
                            |v, _, _, cx| {
                                v.sync(cx);
                                cx.notify();
                            },
                        )))
                        .child(button("sign-out", "サインアウト").on_click(cx.listener(|v, _, _, cx| {
                            if let Err(e) = Store::from_env().forget_credentials() {
                                v.notice = e;
                            } else {
                                v.sign_out("");
                            }
                            cx.notify();
                        }))),
                ),
            )
            .when(!self.sync_errors.is_empty(), |e| {
                e.child(div().text_color(rgb(0x903618)).child(self.sync_errors.clone()))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap_4()
                    .child(
                        div()
                            .w(px(335.))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(
                                        button("inbox", format!("要対応  {count}"))
                                            .when(inbox_active, |e| e.border_b_2())
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.filter = Filter::Inbox;
                                                cx.notify();
                                            })),
                                    )
                                    .child(button("all", "すべて").when(!inbox_active, |e| e.border_b_2()).on_click(
                                        cx.listener(|v, _, _, cx| {
                                            v.filter = Filter::All;
                                            cx.notify();
                                        }),
                                    )),
                            )
                            .child(list),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .p_4()
                            .bg(rgb(0xffffff))
                            .rounded_md()
                            .child(div().flex().justify_end().child(button("new", "＋ 新しい依頼").on_click(
                                cx.listener(|v, _, _, cx| {
                                    v.selected = None;
                                    v.detail_version += 1;
                                    v.notice.clear();
                                    cx.notify();
                                }),
                            )))
                            .child(detail)
                            .child(Input::new(&self.editor).h(px(100.)))
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .items_center()
                                    .child(div().text_sm().child(self.notice.clone()))
                                    .child(button("send", if self.sending { "送信中…" } else { target }).on_click(
                                        cx.listener(|v, _, _, cx| {
                                            v.submit(cx);
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, chosen: bool) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .px_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .bg(rgb(if chosen { 0xdcebe4 } else { 0xf7f9f8 }))
        .hover(|s| s.bg(rgb(0xeaf2ee)))
        .child(label.into())
}

impl InboxView {
    /// The models to start the new thread with: the project's default when it has one, then every model T3
    /// offers, as "provider · model".
    fn render_models(&self, cx: &mut Context<Self>) -> Div {
        let project_default = self.projects.get(self.project).is_some_and(|p| p.default_model.is_some());
        let mut chips = div().flex().flex_wrap().gap_1();
        if project_default {
            chips = chips.child(chip("model-default", "プロジェクトの既定", self.model.is_none()).on_click(
                cx.listener(|v, _, _, cx| {
                    v.model = None;
                    cx.notify();
                }),
            ));
        }
        for (i, model) in self.models.iter().enumerate() {
            let chosen = self.model.as_ref().is_some_and(|m| m.provider == model.provider && m.id == model.id);
            let picked = model.clone();
            chips =
                chips.child(chip(("model", i), format!("{} · {}", model.provider_name, model.label), chosen).on_click(
                    cx.listener(move |v, _, _, cx| {
                        v.model = Some(picked.clone());
                        cx.notify();
                    }),
                ));
        }
        if self.models.is_empty() {
            chips = chips.child(div().text_sm().child(if self.loading_models {
                "モデルを取得中…"
            } else {
                "モデルはありません"
            }));
        }
        div().flex().flex_col().gap_1().child(div().text_sm().text_color(rgb(0x477165)).child("モデル")).child(chips)
    }

    fn render_sign_in(&mut self, cx: &mut Context<Self>) -> Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(rgb(0xf5f7f5))
            .text_color(rgb(0x192b25))
            .p_4()
            .child(div().text_2xl().child("Sahai"))
            .child("T3 のサーバーのアドレスを入れて、ブラウザーで承認してください。")
            .child(div().w(px(420.)).child(Input::new(&self.server)))
            .child(
                button("sign-in", if self.signing_in { "もう一度サインイン" } else { "ブラウザーでサインイン" })
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.sign_in(cx);
                        cx.notify();
                    })),
            )
            .child(div().max_w(px(600.)).text_sm().text_color(rgb(0x477165)).child(self.sign_in_notice.clone()))
    }
}

fn main() {
    let mut projects: Vec<String> = std::env::args().skip(1).collect();
    projects.sort();
    projects.dedup();
    Application::new().run(move |cx| {
        gpui_component::init(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(990.), px(690.)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            |window, cx| {
                let view = cx.new(|cx| InboxView::new(projects, window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            },
        )
        .expect("GPUI window");
        cx.activate(true);
    });
}
