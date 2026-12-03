"""JSON on stdio between the desktop view and the local T3 CLI."""
import concurrent.futures
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys


def t3(*args, prompt=None):
    command = [os.environ.get("T3_BIN", "t3"), "thread", *args, "--json"]
    result = subprocess.run(command, input=prompt or "", capture_output=True,
                            encoding="utf-8", timeout=30)
    if result.returncode:
        raise RuntimeError(result.stderr.strip() or result.stdout.strip() or
                           f"t3 exited with code {result.returncode}")
    return json.loads(result.stdout)


def database():
    folder = Path(os.environ.get("T3_INBOX_HOME", Path.home() / ".t3-inbox"))
    folder.mkdir(parents=True, exist_ok=True, mode=0o700)
    db = sqlite3.connect(folder / "inbox.sqlite3")
    db.execute("CREATE TABLE IF NOT EXISTS reviewed (project TEXT, thread TEXT, run TEXT, "
               "status TEXT, PRIMARY KEY(project, thread, run, status))")
    return db


def list_project(project):
    rows = []
    for item in t3("list", "--project", project):
        if item["settled"] or item["snoozed"]:
            continue
        status = item["status"]
        if status == "waiting":
            # Run status also covers waits on delegated work. Only the detail
            # has the outstanding human request count.
            detail = t3("show", item["threadId"], "--messages", "0")["thread"]
            status = detail["status"]
            if status == "waiting" and not detail["pendingRequestCount"]:
                status = "background_wait"
        rows.append(dict(project=project, id=item["threadId"], title=item["title"],
                         status=status, run=item["latestRunId"] or "",
                         updated=item["updatedAt"], link=item.get("link", "")))
    return rows


def handle(req):
    action = req["action"]
    if action == "sync":
        rows, errors = [], []
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            pending = {pool.submit(list_project, p): p for p in req["projects"]}
            for job in concurrent.futures.as_completed(pending):
                try:
                    rows.extend(job.result())
                except Exception as exc:
                    errors.append(f"{pending[job]} — {exc}")
        with database() as db:
            seen = set(db.execute("SELECT project, thread, run, status FROM reviewed"))
        for row in rows:
            row["reviewed"] = (row["project"], row["id"], row["run"], row["status"]) in seen
        return dict(rows=sorted(rows, key=lambda r: r["updated"], reverse=True), errors=errors)
    if action == "ack":
        with database() as db:
            db.execute("INSERT OR IGNORE INTO reviewed VALUES (?,?,?,?)",
                       [req[key] for key in ("project", "id", "run", "status")])
        return {}
    if action == "show":
        data = t3("show", req["id"], "--messages", "6")
        current = data["thread"]["latestRunId"]
        replies = [m["text"] for m in data["messages"]
                   if m["role"] == "assistant" and m["runId"] == current]
        return dict(text=data.get("error") or (replies[-1] if replies else "このターンの返答はまだありません。"),
                    pending=data["thread"]["pendingRequestCount"])
    if action == "send":
        if not req["prompt"].strip():
            raise ValueError("依頼を入力してください。")
        args = ("send", req["id"]) if req.get("id") else ("start", req["project"])
        return t3(*args, "-", prompt=req["prompt"])
    raise ValueError(f"Unknown action {action}")


if __name__ == "__main__":
    try:
        print(json.dumps(handle(json.load(sys.stdin)), ensure_ascii=True))
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        sys.exit(1)
