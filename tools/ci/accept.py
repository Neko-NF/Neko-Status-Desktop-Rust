"""Bind independent GitHub check reports to a clean Windows candidate.

Read-only, with no fallback to PR labels, text supplied on dispatch or local
reports. Never import, extract or execute anything from the Windows bundle.
"""
import argparse
from datetime import datetime, timedelta, timezone
import importlib.util
import json
import os
from pathlib import Path
import re
import tempfile
import zipfile


def load_publisher():
    path = Path(__file__).resolve().parents[2] / ".github/neko/publish.py"
    spec = importlib.util.spec_from_file_location("neko_publish", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


pub = load_publisher()
require = pub.require
ROLES = {
    "privacy": {"privacy"},
    "windows": {"real_windows", "keyboard_dpi", "rollback"},
    "ui": {"ui_six_views"},
    "distribution": {"licensing", "clean_unzip"},
}
STABLE = {"privacy": "service_compatibility", "windows": "soak", "distribution": "stable_scope"}
FILES = {pub.BUNDLE, "NOTES.md", "VERSION"}
PRODUCT = {"neko-desktop.exe", "README.md", "THIRD-PARTY.txt", "PulsoIcon-LICENSE.txt",
           "NOTES.md", "DISTRIBUTION.txt"}


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate field in evidence")
        result[key] = value
    return result


def date(value):
    stamp = datetime.fromisoformat(value)
    require(stamp.tzinfo is not None, "missing timezone")
    return stamp


def layout(archive, names):
    items = archive.infolist()
    require(len(items) == len(names) and {f.orig_filename for f in items} == names,
            "unexpected files, paths or duplicate names")
    require(all(0 < f.file_size and not f.is_dir() and not f.flag_bits & 1 and
                (f.external_attr >> 28) in {0, 8} for f in items) and
            sum(f.file_size for f in items) < 256 * 1024**2, "unsafe or oversized archive")


def fetch(folder, run, sha, branch):
    row = pub.api(f"actions/runs/{run}")
    pub.run_ok(row, sha, branch, "neko-windows.yml", "push")
    require(str(row["id"]) == run, "wrong run")
    name = f"neko-candidate-{sha}"
    response = pub.api(f"actions/runs/{run}/artifacts?name={name}&per_page=100")
    require(response["total_count"] == 1 and len(response["artifacts"]) == 1, "missing or ambiguous artifact")
    item = response["artifacts"][0]
    require(item["name"] == name and item["expired"] is False and
            item["workflow_run"]["id"] == row["id"] and item["workflow_run"]["head_sha"] == sha and
            type(item["id"]) is int and 0 < item["size_in_bytes"] < 128 * 1024**2, "invalid artifact")
    archive = folder.parent / "download.zip"
    archive.write_bytes(pub.gh("api", f"repos/{pub.REPO}/actions/artifacts/{item['id']}/zip"))
    require(item["digest"] == "sha256:" + pub.digest(archive), "artifact bytes changed")
    with zipfile.ZipFile(archive) as z:
        layout(z, FILES)
        for filename in FILES:
            (folder / filename).write_bytes(z.read(filename))
    with zipfile.ZipFile(folder / pub.BUNDLE) as z:
        layout(z, PRODUCT)
        require(z.read("NOTES.md") == (folder / "NOTES.md").read_bytes() and z.testzip() is None,
                "candidate and notes differ")
    return item


def reports(sha, issuer):
    # Refuse ambiguous old/new results rather than selecting a convenient pass.
    result = pub.api(f"commits/{sha}/check-runs?app_id={issuer}&filter=all&per_page=100")
    rows = result["check_runs"]
    require(len(rows) == result["total_count"] <= 100, "incomplete list of reviews")
    selected = {}
    for role in ROLES:
        matches = [r for r in rows if r["name"] == f"Neko review / {role}"]
        require(len(matches) == 1, f"missing or conflicting {role} review")
        selected[role] = matches[0]
    return selected


def evaluate(rows, issuer, item, binding, now):
    created = date(item["created_at"])
    require(now < date(item["expires_at"]) and created <= now, "candidate expired or not yet available")
    checks, reviews, reviewers, ids = {}, {}, set(), set()
    for role, baseline in ROLES.items():
        row = rows[role]
        app = row["app"]
        require(app["id"] == issuer and app["slug"] != "github-actions" and
                row["name"] == f"Neko review / {role}" and row["head_sha"] == binding["sha"]
                and row["status"] == "completed" and row["conclusion"] == "success", "untrusted or failing check")
        require(created <= date(row["started_at"]) <= date(row["completed_at"]) <= now and
                now - date(row["completed_at"]) <= timedelta(days=7), "stale review")
        number = row["id"]
        require(type(number) is int and number > 0 and number not in ids, "check reused")
        ids.add(number)
        # The check itself is the evidence, not a link supplied by the report.
        url = f"https://github.com/{pub.REPO}/runs/{number}"
        reviews[role] = url
        summary = row["output"]["summary"]
        require(isinstance(summary, str) and len(summary) <= 60000, "check lacks a bounded report")
        proof = json.loads(summary, object_pairs_hook=unique)
        require(type(proof) is dict and proof["role"] == role and
                all(proof[k] == v for k, v in binding.items()) and
                proof["artifact_digest"] == item["digest"] and proof["decision"] == "pass" and
                type(proof["blocking_findings"]) is int and proof["blocking_findings"] == 0,
                "review scope, digest or decision mismatch")
        reviewer = proof["reviewer_id"]
        require(type(reviewer) is int and reviewer > 0 and reviewer not in reviewers, "reviewer not independent")
        reviewers.add(reviewer)
        gates = set(baseline)
        if binding["channel"] == "stable" and role in STABLE:
            gates.add(STABLE[role])
        evidence = proof["evidence"]
        require(type(evidence) is dict and set(evidence) == gates, "wrong review coverage")
        for gate in gates:
            result = evidence[gate]
            require(result["passed"] is True and all(isinstance(result[k], str) and result[k].strip()
                    for k in ("conditions", "observations", "retest")), "unsupported finding")
            checks[gate] = True
    return dict(binding, reviews=reviews, checks=checks, decision="pass", blocking_findings=0)


def main():
    parser = argparse.ArgumentParser()
    for arg in ("sha", "run", "channel", "out"):
        parser.add_argument("--" + arg, required=True)
    args = parser.parse_args()
    sha, branch = args.sha, os.environ["DEFAULT_BRANCH"]
    require(os.environ.get("GITHUB_REPOSITORY") == pub.REPO and
            os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and
            os.environ.get("GITHUB_REF") == "refs/heads/" + branch and os.environ.get("GITHUB_SHA") == sha and
            re.fullmatch("[a-f0-9]{40}", sha) and re.fullmatch("[1-9][0-9]{0,19}", args.run) and
            args.channel in {"stable", "preview"} and args.out == "VERDICT.json", "invalid dispatch")
    issuer = os.environ.get("NEKO_REVIEW_APP_ID", "")
    require(re.fullmatch("[1-9][0-9]{0,18}", issuer), "independent review App is not configured")
    pub.check_head(branch, sha)
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) / "candidate"
        folder.mkdir()
        item = fetch(folder, args.run, sha, branch)
        binding = dict(sha=sha, candidate_run=args.run, channel=args.channel,
                       tag=(folder / "VERSION").read_text(encoding="ascii").strip(),
                       sha256={name: pub.digest(folder / name) for name in FILES})
        record = evaluate(reports(sha, int(issuer)), int(issuer), item, binding, datetime.now(timezone.utc))
        pub.validate(record, sha, args.run, args.channel, folder)
        pub.check_head(branch, sha)
        with Path(args.out).open("x", encoding="utf-8") as out:
            json.dump(record, out, sort_keys=True)


if __name__ == "__main__":
    main()
