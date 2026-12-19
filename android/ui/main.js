// The app's screens. Everything that talks to T3 goes through the Tauri commands in src-tauri/src/lib.rs, which
// call sahai-core; a failure comes back as { message, signedOut }.
const { invoke } = window.__TAURI__.core;

const $ = (id) => document.getElementById(id);
const SYNC_EVERY_MS = 15000;

const state = {
  threads: [],
  projects: [],
  errors: [],
  filter: "inbox",
  /** The thread shown, by id; null on the other screens. */
  selected: null,
  /** The project a new thread goes to, by id. */
  project: null,
  models: [],
  /** The model for a new thread; null is the project's default. */
  model: null,
  modelsLoaded: false,
  syncing: false,
  /** Counts the screens' loads of a thread's reply: only the latest one's result counts. */
  reportVersion: 0,
};

function message(error) {
  return typeof error === "object" && error !== null && "message" in error ? error.message : String(error);
}

function setNotice(element, text, isError = false) {
  element.textContent = text;
  element.classList.toggle("error", isError);
}

// Screens. The thread and new-request screens are pushed onto the WebView's history, so that Android's back
// gesture returns to the inbox instead of closing the app.

function show(screen) {
  for (const id of ["signin", "inbox", "thread", "compose"]) {
    $(id).hidden = id !== screen;
  }
}

function openScreen(screen) {
  if (history.state?.screen !== screen) {
    history.pushState({ screen }, "");
  }
  show(screen);
}

window.addEventListener("popstate", () => {
  if ($("signin").hidden) {
    state.selected = null;
    show("inbox");
    renderThreads();
  }
});

for (const back of document.querySelectorAll(".back")) {
  back.addEventListener("click", () => history.back());
}

/** Back to the sign-in screen, with `notice` on it. */
function signedOut(notice) {
  // From a screen on top of the inbox, drop its history entry as well: Android's back is to close the app here.
  if ($("signin").hidden && ["thread", "compose"].includes(history.state?.screen)) {
    history.back();
  }
  state.threads = [];
  state.projects = [];
  state.models = [];
  state.modelsLoaded = false;
  state.selected = null;
  setNotice($("signin-notice"), notice, Boolean(notice));
  show("signin");
}

/** Runs a command; a refused token signs out. */
async function call(command, args) {
  try {
    return await invoke(command, args);
  } catch (error) {
    if (error?.signedOut) {
      signedOut(error.message);
    }
    throw error;
  }
}

// Sign-in.

$("signin-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const button = $("signin-button");
  button.disabled = true;
  setNotice($("signin-notice"), "T3 に接続中…");
  try {
    const address = $("address").value;
    remember(address);
    // On success the window moves to T3's approval page, and comes back here once it is done.
    await invoke("sign_in", { address });
  } catch (error) {
    setNotice($("signin-notice"), message(error), true);
    button.disabled = false;
  }
});

$("signout").addEventListener("click", async () => {
  try {
    await invoke("sign_out");
    signedOut("");
  } catch (error) {
    alert(message(error));
  }
});

// The last address typed, kept in the WebView's storage: typing a tailnet name on a phone is tedious, and the
// saved sign-in has none until a sign-in works.
function remember(address) {
  try {
    localStorage.setItem("server", address);
  } catch {
    // Storage is a convenience; without it the field starts empty.
  }
}

function remembered() {
  try {
    return localStorage.getItem("server") ?? "";
  } catch {
    return "";
  }
}

// The inbox.

function enterInbox() {
  history.replaceState({ screen: "inbox" }, "");
  show("inbox");
  renderThreads();
  sync();
}

function needsPerson(thread) {
  return thread.group < 2;
}

function projectName(root) {
  const parts = root.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? root;
}

function when(updated) {
  const date = new Date(updated);
  if (Number.isNaN(date.getTime())) {
    return updated;
  }
  return date.toLocaleString("ja-JP", { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

function renderThreads() {
  const count = state.threads.filter(needsPerson).length;
  $("tab-inbox").textContent = `要対応 ${count}`;
  $("tab-inbox").classList.toggle("chosen", state.filter === "inbox");
  $("tab-all").classList.toggle("chosen", state.filter === "all");
  $("refresh").textContent = state.syncing ? "同期中…" : "更新";
  $("sync-errors").hidden = state.errors.length === 0;
  $("sync-errors").textContent = state.errors.join("\n");

  const shown = state.threads
    .filter((t) => state.filter === "all" || needsPerson(t))
    .sort((a, b) => a.group - b.group);
  const list = $("threads");
  list.replaceChildren();
  if (shown.length === 0) {
    const empty = document.createElement("li");
    empty.className = "empty";
    empty.textContent =
      state.errors.length > 0 ? "同期できたスレッドはありません" : state.syncing ? "読み込み中…" : "対象のスレッドはありません";
    list.append(empty);
  }
  for (const thread of shown) {
    const item = document.createElement("li");
    const meta = document.createElement("p");
    meta.className = "meta";
    meta.textContent = `${thread.label} · ${projectName(thread.project)} · ${when(thread.updated)}`;
    const title = document.createElement("div");
    title.className = "title";
    title.textContent = thread.title;
    item.append(meta, title);
    item.addEventListener("click", () => openThread(thread.id));
    list.append(item);
  }
}

async function sync() {
  if (state.syncing || !$("signin").hidden) {
    return;
  }
  state.syncing = true;
  renderThreads();
  try {
    const snapshot = await call("sync");
    const previous = currentThread()?.updated;
    state.threads = snapshot.threads;
    state.projects = snapshot.projects;
    state.errors = snapshot.errors;
    if (state.selected !== null && !$("thread").hidden) {
      const current = currentThread();
      if (current === undefined) {
        $("report").textContent = "このスレッドを取得できません。次の同期を待ってください。";
      } else if (current.updated !== previous) {
        renderThread();
        loadReport();
      }
    }
  } catch (error) {
    if (!error?.signedOut) {
      state.errors = [message(error)];
    }
  } finally {
    state.syncing = false;
    if (!$("inbox").hidden) {
      renderThreads();
    }
  }
}

$("refresh").addEventListener("click", sync);
$("tab-inbox").addEventListener("click", () => {
  state.filter = "inbox";
  renderThreads();
});
$("tab-all").addEventListener("click", () => {
  state.filter = "all";
  renderThreads();
});

setInterval(() => {
  if (document.visibilityState === "visible") {
    sync();
  }
}, SYNC_EVERY_MS);
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") {
    sync();
  }
});

// One thread.

function currentThread() {
  return state.threads.find((t) => t.id === state.selected);
}

function openThread(id) {
  state.selected = id;
  const thread = currentThread();
  if (thread) {
    state.project = state.projects.find((p) => p.root === thread.project)?.id ?? state.project;
  }
  const composer = $("thread").querySelector(".composer");
  setNotice(composer.querySelector(".notice"), "");
  renderThread();
  openScreen("thread");
  loadReport();
}

function renderThread() {
  const thread = currentThread();
  if (!thread) {
    return;
  }
  $("thread-meta").textContent = `${thread.label} · ${thread.project}`;
  $("thread-title").textContent = thread.title;
  $("open-link").hidden = !/^https?:\/\//.test(thread.link);
  $("ack").hidden = thread.group !== 1;
}

async function loadReport() {
  const id = state.selected;
  const version = ++state.reportVersion;
  $("report").textContent = "返答を取得中…";
  let text;
  try {
    const report = await call("show", { id });
    text = report.pending > 0 ? `T3 で回答が必要です（${report.pending} 件）。\n\n${report.text}` : report.text;
  } catch (error) {
    text = `取得失敗: ${message(error)}`;
  }
  if (version === state.reportVersion) {
    $("report").textContent = text;
  }
}

$("open-link").addEventListener("click", async () => {
  try {
    await invoke("open_link", { url: currentThread()?.link ?? "" });
  } catch (error) {
    alert(message(error));
  }
});

$("ack").addEventListener("click", async () => {
  const thread = currentThread();
  if (!thread) {
    return;
  }
  const entry = history.state;
  $("ack").disabled = true;
  try {
    await call("ack", { thread });
    // Not if the person has already left this screen: that would close the one they went on to.
    if (history.state === entry) {
      history.back();
    }
    await sync();
  } catch (error) {
    alert(message(error));
  } finally {
    $("ack").disabled = false;
  }
});

// A new thread.

$("new").addEventListener("click", () => {
  state.selected = null;
  if (!state.projects.some((p) => p.id === state.project)) {
    state.project = state.projects[0]?.id ?? null;
  }
  setNotice($("compose").querySelector(".notice"), "");
  renderCompose();
  openScreen("compose");
  loadModels();
});

function chip(label, chosen, onPick) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = chosen ? "chip chosen" : "chip";
  button.textContent = label;
  button.addEventListener("click", () => {
    onPick();
    renderCompose();
  });
  return button;
}

function sameModel(a, b) {
  return a !== null && b !== null && a.provider === b.provider && a.id === b.id;
}

function currentProject() {
  return state.projects.find((p) => p.id === state.project);
}

function renderCompose() {
  const projects = $("projects");
  projects.replaceChildren();
  if (state.projects.length === 0) {
    projects.textContent = "プロジェクトがありません。";
  }
  for (const project of state.projects) {
    projects.append(
      chip(`${project.title} · ${project.root}`, project.id === state.project, () => {
        state.project = project.id;
      }),
    );
  }

  const models = $("models");
  models.replaceChildren();
  if (currentProject()?.hasDefaultModel) {
    models.append(
      chip("プロジェクトの既定", state.model === null, () => {
        state.model = null;
      }),
    );
  }
  if (!state.modelsLoaded) {
    models.append("読み込み中…");
  }
  for (const model of state.models) {
    models.append(
      chip(`${model.provider_name} · ${model.label}`, sameModel(model, state.model), () => {
        state.model = model;
      }),
    );
  }
}

async function loadModels() {
  if (state.modelsLoaded) {
    return;
  }
  try {
    const { models, last } = await call("models");
    state.models = models;
    state.modelsLoaded = true;
    if (state.model === null && last !== null) {
      state.model = models.find((m) => sameModel(m, last)) ?? null;
    }
  } catch (error) {
    setNotice($("compose").querySelector(".notice"), `モデルの一覧を取得できません: ${message(error)}`, true);
  }
  renderCompose();
}

// Sending, from either screen.

for (const form of document.querySelectorAll(".composer")) {
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const textarea = form.querySelector("textarea");
    const notice = form.querySelector(".notice");
    const button = form.querySelector("button");
    const prompt = textarea.value;
    if (button.disabled || prompt.trim() === "") {
      return;
    }
    const toThread = form.dataset.target === "thread";
    let args;
    if (toThread) {
      if (!currentThread()) {
        return;
      }
      args = { project: "", id: state.selected, model: null, prompt };
    } else {
      const project = currentProject();
      if (!project) {
        setNotice(notice, "送り先のプロジェクトがありません。", true);
        return;
      }
      if (state.model === null && !project.hasDefaultModel) {
        setNotice(notice, "モデルを選んでください。このプロジェクトには既定のモデルがありません。", true);
        return;
      }
      args = { project: project.id, id: null, model: state.model, prompt };
    }
    const entry = history.state;
    button.disabled = true;
    setNotice(notice, "送信中…");
    try {
      await call("send", args);
      // The person may have gone on to type the next request meanwhile. Keep it, and on a screen opened since,
      // do not say that T3 has accepted it.
      const sent = textarea.value === prompt;
      if (sent) {
        textarea.value = "";
      }
      setNotice(notice, sent || history.state === entry ? "T3 が依頼を受け付けました。" : "");
      // As for ack: only if this screen is still the one shown.
      if (!toThread && history.state === entry) {
        state.filter = "all";
        history.back();
      }
    } catch (error) {
      setNotice(notice, `送信を確認できません。再送前に T3 を確認してください。 ${message(error)}`, true);
    } finally {
      button.disabled = false;
      sync();
    }
  });
}

// Start: the saved sign-in, or the sign-in screen.

// A sign-in that did not work comes back with ?signin_error=.
const signInError = new URLSearchParams(location.search).get("signin_error");
history.replaceState(null, "", location.pathname);
const session = await invoke("session");
$("address").value = session.server || remembered();
if (session.signedIn) {
  enterInbox();
} else {
  signedOut(signInError ?? session.notice);
}
