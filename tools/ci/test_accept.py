"""Local in-memory acceptance fixtures, never write a verdict or contact GitHub."""
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import patch
import importlib.util
import io
import json
import tempfile
import unittest
import zipfile


spec = importlib.util.spec_from_file_location("accept", Path(__file__).with_name("accept.py"))
a = importlib.util.module_from_spec(spec)
spec.loader.exec_module(a)


def archive(items):
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w") as z:
        for name, content in items.items():
            z.writestr(name, content)
    return stream.getvalue()


class Evidence(unittest.TestCase):
    def setUp(self):
        self.now = datetime(2025, 3, 1, tzinfo=timezone.utc)
        self.item = dict(digest="sha256:" + "7" * 64, created_at=(self.now - timedelta(days=1)).isoformat(),
                         expires_at=(self.now + timedelta(days=1)).isoformat())
        self.binding = dict(evaluation_digest="sha256:" + "a"*64, sha="b" * 40, candidate_run="27", channel="stable", tag="v1.2.3",
                            sha256={name: "e" * 64 for name in a.FILES})
        self.rows = {}
        for index, (role, gates) in enumerate(a.ROLES.items(), 1):
            checks = {key: dict(passed=True, conditions="fixture only", observations="fixture",
                                retest="fixture") for key in set(gates) | ({a.STABLE[role]} if role in a.STABLE else set())}
            proof = dict(self.binding, role=role, reviewer_id=index + 100, decision="pass",
                         artifact_digest=self.item["digest"], blocking_findings=0, evidence=checks)
            self.rows[role] = dict(id=10000000000+index, name="Neko review / " + role, head_sha=self.binding["sha"],
                                   started_at=self.now.isoformat(), completed_at=self.now.isoformat(),
                                   app={"id": 31, "slug": "fixture"}, status="completed", conclusion="success",
                                   output={"summary": json.dumps(proof)})

    def check(self):
        return a.evaluate(self.rows, 31, self.item, self.binding, self.now)

    def test_exact_checks_only(self):
        result = self.check()
        self.assertEqual(set(result["reviews"]), a.pub.CORE)
        self.assertEqual(set(result["checks"]), a.pub.GATES | set(a.STABLE.values()))
        self.rows["ui"]["app"]["id"] = 99
        with self.assertRaises(SystemExit):
            self.check()

    def test_changed_candidate_or_reviewer(self):
        out = self.rows["privacy"]["output"]
        baseline = json.loads(out["summary"])
        for changes in (dict(sha="a"*40), dict(candidate_run="28"), dict(channel="preview"), dict(reviewer_id=102),
                        dict(artifact_digest="other"), dict(blocking_findings=False), dict(sha256={}),
                        dict(role="ui"), dict(decision="fail"), dict(evidence={})):
            out["summary"] = json.dumps(baseline | changes)
            with self.assertRaises(SystemExit):
                self.check()
        out["summary"] = '{"decision":"fail",' + json.dumps(baseline)[1:]
        with self.assertRaises(SystemExit):
            self.check()

    def test_unreadable_partial_or_late(self):
        row = self.rows["ui"]
        for changes in (dict(id=10000000001), dict(status="queued"), dict(conclusion="failure"),
                        dict(app={"id": 31, "slug": "github-actions"}), dict(head_sha="z" * 40),
                        dict(started_at="2023-04-01T00:00:00Z"), dict(completed_at="2030-01-01T00:00:00Z")):
            self.rows["ui"] = row | changes
            with self.assertRaises(SystemExit):
                self.check()
        self.rows["ui"] = row
        self.now += timedelta(days=8)
        with self.assertRaises(SystemExit):
            self.check()

    def test_conflicting_or_truncated_review_list(self):
        items = list(self.rows.values())
        with patch.object(a.pub, "api", return_value=dict(total_count=5, check_runs=items)):
            with self.assertRaises(SystemExit):
                a.pub.reports(self.binding["sha"], 31)
            items.append(items[0])
            with self.assertRaises(SystemExit):
                a.pub.reports(self.binding["sha"], 31)

    def test_withdrawal_after_acceptance(self):
        import os
        self.now = datetime.now(timezone.utc)
        self.item.update(created_at=(self.now-timedelta(hours=1)).isoformat(),
                         expires_at=(self.now+timedelta(hours=1)).isoformat())
        for row in self.rows.values():
            row.update(started_at=self.now.isoformat(), completed_at=self.now.isoformat())
        verdict = self.check()
        item = dict(self.item, expired=False, name="neko-desktop-evaluation-" + verdict["sha"],
                    workflow_run=dict(id=27, head_sha=verdict["sha"]), digest=verdict["evaluation_digest"])
        with patch.dict(os.environ, {"NEKO_REVIEW_APP_ID": "31"}), \
                patch.object(a.pub, "reports", return_value=self.rows), \
                patch.object(a.pub, "api", return_value=dict(total_count=1, artifacts=[item])):
            a.pub.recheck_reviews(verdict)
            item["expired"] = True
            with self.assertRaises(SystemExit):
                a.pub.recheck_reviews(verdict)
            item["expired"] = False
            self.rows["privacy"]["conclusion"] = "failure"
            with self.assertRaises(SystemExit):
                a.pub.recheck_reviews(verdict)

    def test_view_binding(self):
        import struct
        files = {f"evaluation-views/{w}x{h}-{mode}.png":
                 bytes.fromhex("89504e470d0a1a0a0000000d49484452") + struct.pack(">II", w, h)
                 for w, h in ((960, 640), (1120, 720), (1280, 800)) for mode in ("light", "dark")}
        files["desktop-soak/desktop-soak.json"] = b'{"executableSha256":"example"}'
        self.assertEqual(len(a.view_hashes(io.BytesIO(archive(files)), "example")), 6)
        with self.assertRaises(SystemExit):
            a.view_hashes(io.BytesIO(archive(files)), "different")
        files["evaluation-views/960x640-dark.png"] = b"wrong image"
        with self.assertRaises(SystemExit):
            a.view_hashes(io.BytesIO(archive(files)), "example")

    def test_download_and_member_binding(self):
        import hashlib
        sha = self.binding["sha"]
        repo = dict(full_name=a.pub.REPO)
        row = dict(id=27, head_sha=sha, head_branch="handoff", head_repository=repo, repository=repo,
                   path=".github/workflows/neko-windows.yml", event="push", status="completed", conclusion="success")
        for case in ("valid", "extra", "other_notes", "substitution", "debug", "fork"):
            members = {name: b"fixture" for name in a.PRODUCT}
            if case == "extra":
                members["../extra"] = b"unexpected"
            if case == "other_notes":
                members["NOTES.md"] = b"other"
            tag = "v1.2.3-dev.1" if case == "debug" else self.binding["tag"]
            blob = archive({a.pub.BUNDLE: archive(members), "NOTES.md": b"fixture", "VERSION": tag.encode()})
            digest = hashlib.sha256(blob).hexdigest()
            item = dict(self.item, id=88, expired=False, name="neko-candidate-" + sha, workflow_run=row,
                        size_in_bytes=len(blob), digest="sha256:" + digest)
            if case == "substitution":
                blob += b"changed"
            run = row if case != "fork" else dict(row, head_repository={"full_name": "fixture/fork"})
            with tempfile.TemporaryDirectory() as root, patch.object(a.pub, "gh", return_value=blob), \
                    patch.object(a.pub, "api", side_effect=[run, dict(total_count=1, artifacts=[item])]):
                folder = Path(root) / "candidate"
                folder.mkdir()
                if case in {"valid", "debug"}:
                    a.fetch(folder, "27", sha, "handoff")
                    verdict = self.check()
                    verdict.update(tag=tag, sha256={n: a.pub.digest(folder / n) for n in a.FILES})
                    if case == "debug":
                        with self.assertRaises(SystemExit):
                            a.pub.validate(verdict, sha, "27", "stable", folder)
                    else:
                        self.assertEqual(a.pub.validate(verdict, sha, "27", "stable", folder)[0], tag)
                else:
                    with self.assertRaises(SystemExit):
                        a.fetch(folder, "27", sha, "handoff")


if __name__ == "__main__":
    unittest.main()
