//! The commands the UI calls. Each takes and returns plain data, so that a native Android app can later call the
//! same sahai-core functions through UniFFI instead.
//!
//! Every command that talks to T3 is async and does the work on a blocking thread: Tauri runs plain commands on
//! the main thread, which a request to T3 would freeze.

use sahai_core::{Credentials, Inbox, Mcp, Model, Row, SIGNED_OUT, SignIn, Store};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tauri::{Manager, State, WebviewWindow};
use tauri_plugin_opener::OpenerExt;

/// What the app keeps between commands.
struct App {
    /// The app's private data folder, where sahai-core keeps the sign-in and the results marked reviewed.
    dir: PathBuf,
    /// None until signed in, and again once T3 refuses the token.
    inbox: Mutex<Option<Arc<Inbox>>>,
    /// Counts the sign-ins started: only the latest one may bring the app back from T3's approval page.
    sign_in_attempt: AtomicU64,
}

impl App {
    fn store(&self) -> Store {
        Store::new(&self.dir)
    }

    fn connect(&self, credentials: &Credentials) {
        let inbox = Inbox::new(Mcp::new(&credentials.server, &credentials.token), self.store());
        *self.inbox.lock().unwrap() = Some(Arc::new(inbox));
    }

    fn inbox(&self) -> Result<Arc<Inbox>, Failure> {
        self.inbox.lock().unwrap().clone().ok_or_else(|| Failure::signed_out(SIGNED_OUT.into()))
    }
}

/// An error as the UI gets it: the message, and whether it means signing in again.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Failure {
    message: String,
    signed_out: bool,
}

impl Failure {
    fn signed_out(message: String) -> Self {
        Self { message, signed_out: true }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        let signed_out = message == SIGNED_OUT;
        Self { message, signed_out }
    }
}

type Answer<T> = Result<T, Failure>;

/// Runs `job` on a blocking thread with the inbox; once T3 refuses the token, the app is signed out.
async fn with_inbox<T: Send + 'static>(
    app: State<'_, App>,
    job: impl FnOnce(&Inbox) -> Result<T, String> + Send + 'static,
) -> Answer<T> {
    let inbox = app.inbox()?;
    let result = tauri::async_runtime::spawn_blocking(move || job(&inbox)).await.map_err(|e| e.to_string())?;
    result.map_err(|e| {
        let failure = Failure::from(e);
        if failure.signed_out {
            *app.inbox.lock().unwrap() = None;
        }
        failure
    })
}

/// Where the app starts: signed in or not, the address to offer, and why it is signed out.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    signed_in: bool,
    server: String,
    notice: String,
}

/// The saved sign-in. The app's page calls this once, each time it has loaded.
#[tauri::command]
fn session(window: WebviewWindow, app: State<'_, App>) -> Session {
    forget_history(&window);
    // The app's page loads again after a sign-in, or when the person went back from T3's approval page: either way
    // a sign-in still waiting is abandoned, and must not navigate away from here later.
    app.sign_in_attempt.fetch_add(1, Ordering::SeqCst);
    let saved = app.store().credentials();
    let server = saved.as_ref().map(|c| c.server.clone()).unwrap_or_default();
    let notice = match &saved {
        Some(c) if c.expired() => "サインインの期限が切れました。".into(),
        _ => String::new(),
    };
    if let Some(credentials) = saved.filter(|c| !c.expired()) {
        app.connect(&credentials);
    }
    let signed_in = app.inbox.lock().unwrap().is_some();
    Session { signed_in, server, notice }
}

/// Registers Sahai on the server, and shows T3's approval page in the app's own window. Once the person approves
/// or denies (or after five minutes), the window comes back to the app's page, signed in or with
/// `?signin_error=` saying why not.
///
/// Not in the browser: while the browser is in front, Android freezes the app (Android 14 and later freeze cached
/// apps), and the redirect to the loopback address that sahai-core listens on is never answered.
#[tauri::command]
async fn sign_in(window: WebviewWindow, state: State<'_, App>, address: String) -> Answer<()> {
    let attempt = state.sign_in_attempt.fetch_add(1, Ordering::SeqCst) + 1;
    let sign_in =
        tauri::async_runtime::spawn_blocking(move || SignIn::start(&address)).await.map_err(|e| e.to_string())??;
    if state.sign_in_attempt.load(Ordering::SeqCst) != attempt {
        return Ok(());
    }
    let mut home = window.url().map_err(|e| e.to_string())?;
    home.set_query(None);
    let approval = tauri::Url::parse(&sign_in.url).map_err(|e| format!("{}: {e}", sign_in.url))?;
    let store = state.store();
    let back = window.clone();
    tauri::async_runtime::spawn(async move {
        let finished = tauri::async_runtime::spawn_blocking(move || {
            let credentials = sign_in.finish(Duration::from_secs(300))?;
            store.save_credentials(&credentials)?;
            Ok::<_, String>(credentials)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        let app = back.state::<App>();
        if app.sign_in_attempt.load(Ordering::SeqCst) != attempt {
            return;
        }
        match finished {
            Ok(credentials) => app.connect(&credentials),
            Err(e) => {
                home.query_pairs_mut().append_pair("signin_error", &e);
            }
        }
        let _ = back.navigate(home);
    });
    window.navigate(approval).map_err(|e| e.to_string())?;
    Ok(())
}

/// Signs out on this phone. The token stays valid on the server until it expires.
#[tauri::command]
fn sign_out(app: State<'_, App>) -> Answer<()> {
    app.store().forget_credentials()?;
    *app.inbox.lock().unwrap() = None;
    Ok(())
}

/// A row as the UI shows it: sahai-core's row with its label and group worked out.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    project: String,
    id: String,
    title: String,
    status: String,
    run: String,
    updated: String,
    link: String,
    reviewed: bool,
    #[serde(default)]
    label: String,
    #[serde(default)]
    group: usize,
}

impl From<Row> for Thread {
    fn from(r: Row) -> Self {
        let (label, group) = (r.label().to_owned(), r.group());
        Self {
            project: r.project,
            id: r.id,
            title: r.title,
            status: r.status,
            run: r.run,
            updated: r.updated,
            link: r.link,
            reviewed: r.reviewed,
            label,
            group,
        }
    }
}

impl From<Thread> for Row {
    fn from(t: Thread) -> Self {
        Self {
            project: t.project,
            id: t.id,
            title: t.title,
            status: t.status,
            run: t.run,
            updated: t.updated,
            link: t.link,
            reviewed: t.reviewed,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    id: String,
    title: String,
    root: String,
    has_default_model: bool,
}

#[derive(Serialize)]
struct Snapshot {
    threads: Vec<Thread>,
    projects: Vec<Project>,
    errors: Vec<String>,
}

/// Every project's threads on the server, newest first.
#[tauri::command]
async fn sync(app: State<'_, App>) -> Answer<Snapshot> {
    let snapshot = with_inbox(app, |inbox| inbox.sync(&[])).await?;
    Ok(Snapshot {
        threads: snapshot.rows.into_iter().map(Thread::from).collect(),
        projects: snapshot
            .projects
            .into_iter()
            .map(|p| Project {
                has_default_model: p.default_model.is_some(),
                id: p.id,
                title: p.title,
                root: p.workspace_root,
            })
            .collect(),
        errors: snapshot.errors,
    })
}

#[derive(Serialize)]
struct Report {
    text: String,
    pending: u64,
}

/// The thread's latest reply, and how many requests in it wait for a person.
#[tauri::command]
async fn show(app: State<'_, App>, id: String) -> Answer<Report> {
    let report = with_inbox(app, move |inbox| inbox.show(&id)).await?;
    Ok(Report { text: report.text, pending: report.pending })
}

/// The models a new thread can start with, and the one the last new thread started with.
#[derive(Serialize)]
struct Models {
    models: Vec<Model>,
    last: Option<Model>,
}

#[tauri::command]
async fn models(app: State<'_, App>) -> Answer<Models> {
    let last = app.store().model();
    let models = with_inbox(app, |inbox| inbox.models()).await?;
    Ok(Models { models, last })
}

/// Starts a thread in `project` (with `model`, or the project's default), or adds to thread `id`.
#[tauri::command]
async fn send(
    app: State<'_, App>,
    project: String,
    id: Option<String>,
    model: Option<Model>,
    prompt: String,
) -> Answer<()> {
    let store = app.store();
    with_inbox(app, move |inbox| {
        inbox.send(&project, id.as_deref(), model.as_ref(), &prompt)?;
        // Only a model that started a thread is worth starting the next one with.
        if let (None, Some(model)) = (&id, &model) {
            let _ = store.save_model(model);
        }
        Ok(())
    })
    .await
}

/// Takes this turn's result off the inbox.
#[tauri::command]
async fn ack(app: State<'_, App>, thread: Thread) -> Answer<()> {
    with_inbox(app, move |inbox| inbox.ack(&thread.into())).await
}

/// Opens a thread's web link in the browser. Only http(s): the desktop app's `t3code://` links mean nothing here.
#[tauri::command]
fn open_link(app: tauri::AppHandle, url: String) -> Answer<()> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(format!("{url} はこの端末では開けません").into());
    }
    app.opener().open_url(&url, None::<&str>).map_err(|e| format!("ブラウザーを開けません: {e}").into())
}

/// Forgets the pages before the app's own once it has loaded again: T3's approval page and the loopback reply of
/// a sign-in. Otherwise Android's back gesture leads from the app to those pages, whose sign-in is over.
///
/// Not from Tauri's `on_page_load`: Android's WebView also reports a page as finished on `history.pushState`, so
/// that would drop the history of the app's own screens, and there would be no way back from them.
fn forget_history(webview: &WebviewWindow) {
    #[cfg(target_os = "android")]
    let _ = webview.with_webview(|platform| {
        platform.jni_handle().exec(|env, _activity, webview| {
            let _ = env.call_method(webview, "clearHistory", "()V", &[]);
        })
    });
    #[cfg(not(target_os = "android"))]
    let _ = webview;
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            app.manage(App { dir, inbox: Mutex::new(None), sign_in_attempt: AtomicU64::new(0) });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![session, sign_in, sign_out, sync, show, models, send, ack, open_link])
        .run(tauri::generate_context!())
        .expect("Tauri app");
}
