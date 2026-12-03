import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
import bridge


def row(id="thread", run="a", **extra):
    return dict(threadId=id, latestRunId=run, title="日本語の依頼", status="completed",
                updatedAt="2026-12-03", settled=False, snoozed=False) | extra


class Integration(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name)
        env = patch.dict(os.environ, T3_INBOX_HOME=folder.name)
        env.start()
        self.addCleanup(env.stop)

    def sync(self, items):
        with patch.object(bridge, "t3", return_value=items):
            return bridge.handle(dict(action="sync", projects=["alpha"]))["rows"]

    def test_review_survives_restart_but_next_turn_reappears(self):
        first, = self.sync([row()])
        self.assertFalse(first["reviewed"])
        bridge.handle(first | {"action": "ack"})
        self.assertTrue(self.sync([row()])[0]["reviewed"])
        self.assertFalse(self.sync([row(run="b")])[0]["reviewed"])

    def test_project_failure_is_isolated(self):
        def listing(*args):
            if "offline" in args:
                raise RuntimeError("offline")
            return [row(), row("old", settled=True), row("later", snoozed=True)]
        with patch.object(bridge, "t3", side_effect=listing):
            result = bridge.handle(dict(action="sync", projects=["alpha", "offline"]))
        self.assertEqual([r["id"] for r in result["rows"]], ["thread"])
        self.assertEqual(len(result["errors"]), 1)

    def test_waiting_on_work_and_waiting_on_user(self):
        for pending, expected in [(0, "background_wait"), (1, "waiting")]:
            with patch.object(bridge, "t3", side_effect=[
                [row(status="waiting")], {"thread": {"status": "waiting", "pendingRequestCount": pending}}
            ]):
                self.assertEqual(bridge.list_project("alpha")[0]["status"], expected)

    def test_report_matches_latest_run(self):
        show = dict(thread=dict(latestRunId="b", pendingRequestCount=1),
                    messages=[dict(role="assistant", runId="a", text="old")])
        with patch.object(bridge, "t3", return_value=show):
            out = bridge.handle(dict(action="show", id="thread"))
            self.assertNotIn("old", out["text"])
            self.assertEqual(out["pending"], 1)
            show["messages"].append(dict(role="assistant", runId="b", text="result"))
            self.assertEqual(bridge.handle(dict(action="show", id="thread"))["text"], "result")

    @unittest.skipIf(os.name == "nt", "POSIX fixture executable")
    def test_real_subprocess_boundary_for_launch_and_followup(self):
        fake = self.path / "t3"
        fake.write_text("#!" + sys.executable + "\nimport sys,json\n"
                        "print(json.dumps([sys.argv[1:],sys.stdin.read()]))\n")
        fake.chmod(0o700)
        prompt = "調査して\n$(exit 1) ' --help"
        for target, expected in [(None, ["start", "my project"]), ("th123", ["send", "th123"])]:
            req = dict(action="send", project="my project", id=target, prompt=prompt)
            output = subprocess.check_output([sys.executable, ROOT / "src/bridge.py"],
                     input=json.dumps(req), text=True, env=os.environ | {"T3_BIN": str(fake)})
            self.assertEqual(json.loads(output), [["thread", *expected, "-", "--json"], prompt])

    def test_failed_send_is_not_retried(self):
        with patch.object(bridge, "t3", side_effect=TimeoutError) as mocked:
            with self.assertRaises(TimeoutError):
                bridge.handle(dict(action="send", project="a", prompt="hello"))
            self.assertEqual(mocked.call_count, 1)
