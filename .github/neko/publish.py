"""Release only reviewed bytes. No unpacked candidate is ever executed here."""
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.parse import quote

REPO = "Neko-NF/Neko-Status-Desktop-Rust"
BUNDLE = "Neko-Status-Desktop-Rust-windows-x64.zip"
CORE = {"privacy", "windows", "ui", "distribution"}
GATES = {"real_windows", "ui_six_views", "keyboard_dpi", "privacy", "rollback", "licensing", "clean_unzip"}
VERSION = r"(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)"


def require(condition, message):
    if not condition:
        raise SystemExit("STOP: " + message)


def gh(*args, data=None):
    return subprocess.run(["gh", *args], check=True, input=data, stdout=subprocess.PIPE,
                          env={**os.environ, "GH_REPO": REPO, "GH_PROMPT_DISABLED": "1"}).stdout


def api(path, method="GET", payload=None):
    argv = ["api", "--method", method, "repos/" + REPO + "/" + path]
    if payload is None:
        return json.loads(gh(*argv))
    return json.loads(gh(*argv, "--input", "-", data=json.dumps(payload).encode()))


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def run_ok(row, sha, branch, workflow, event):
    require(row["head_sha"] == sha and row["head_branch"] == branch and
            row["head_repository"]["full_name"] == REPO and row["repository"]["full_name"] == REPO,
            "wrong workflow source")
    require(row["path"] == ".github/workflows/" + workflow and row["event"] == event and
            row["status"] == "completed" and row["conclusion"] == "success", "wrong run or status")


def reports(sha, issuer):
    # Refuse ambiguous old/new results rather than selecting a convenient pass.
    result = api(f"commits/{sha}/check-runs?app_id={issuer}&filter=all&per_page=100")
    rows = result["check_runs"]
    require(len(rows) == result["total_count"] <= 100, "incomplete list of reviews")
    selected = {}
    for role in CORE:
        matches = [r for r in rows if r["name"] == f"Neko review / {role}"]
        require(len(matches) == 1, f"missing or conflicting {role} review")
        selected[role] = matches[0]
    return selected


def report_digest(rows):
    # Freeze only review fields, never unstable counters or user display data.
    summary = {key: [r["id"], r["head_sha"], r["app"]["id"], r["status"], r["conclusion"],
                     r["started_at"], r["completed_at"], r["output"]["summary"]]
               for key, r in rows.items()}
    return hashlib.sha256(json.dumps(summary, sort_keys=True).encode()).hexdigest()


def recheck_reviews(record):
    issuer = os.environ.get("NEKO_REVIEW_APP_ID", "")
    require(re.fullmatch("[1-9][0-9]{0,18}", issuer) and record["review_app_id"] == int(issuer),
            "independent review source changed")
    rows = reports(record["sha"], int(issuer))
    require(report_digest(rows) == record["report_digest"], "reviews changed since acceptance")
    now = datetime.now(timezone.utc)
    run = record["candidate_run"]
    name = "neko-desktop-evaluation-" + record["sha"]
    result = api(f"actions/runs/{run}/artifacts?name={name}&per_page=100")
    require(len(result["artifacts"]) == result["total_count"] == 1, "missing evaluation artifact")
    item = result["artifacts"][0]
    require(item["name"] == name and item["expired"] is False and
            now < datetime.fromisoformat(item["expires_at"]) and
            str(item["workflow_run"]["id"]) == run and item["workflow_run"]["head_sha"] == record["sha"]
            and item["digest"] == record["evaluation_digest"], "evaluation changed or expired")
    for row in rows.values():
        age = now - datetime.fromisoformat(row["completed_at"])
        require(timedelta() <= age <= timedelta(days=7), "expired review")


def validate(record, sha, build, channel, folder):
    require(channel in {"preview", "stable"}, "bad channel")
    paths = {BUNDLE, "NOTES.md", "VERSION"}
    require({p.name for p in folder.iterdir()} == paths, "unexpected candidate files")
    for name in paths:
        p = folder / name
        require(p.is_file() and not p.is_symlink() and p.stat().st_size > 0, "bad file")
    require((folder / "NOTES.md").stat().st_size <= 60000 and
            (folder / "VERSION").stat().st_size <= 120, "oversize metadata")
    notes = (folder / "NOTES.md").read_text(encoding="utf-8").strip()
    tag = (folder / "VERSION").read_text(encoding="ascii").strip()
    suffix = r"-(?:alpha|beta|rc)\.[1-9]\d*" if channel == "preview" else ""
    require(notes and re.fullmatch("v" + VERSION + suffix, tag, re.ASCII), "bad tag or release notes")
    require(record["sha"] == sha and record["candidate_run"] == build and
            record["channel"] == channel and record["tag"] == tag, "wrong approval scope")
    require(record["sha256"] == {name: digest(folder / name) for name in paths}, "bytes changed")
    require(record["blocking_findings"] == 0 and record["decision"] == "pass", "not accepted")
    gates = GATES | ({"service_compatibility", "stable_scope", "soak"} if channel == "stable" else set())
    require(all(record["checks"].get(g) is True for g in gates), "missing required evidence")
    refs = [record["reviews"][role] for role in CORE]
    require(all(isinstance(x, str) and x.startswith("https://github.com/" + REPO + "/")
                and len(x) > 60 and not any(s.isspace() for s in x) for x in refs)
            and len(set(refs)) == len(CORE), "review references missing or duplicated")
    return tag, notes


def verify_assets(release, files):
    assets = {a["name"]: a for a in release["assets"]}
    require(set(assets) == set(files) and len(release["assets"]) == len(files), "release assets differ")
    for name, path in files.items():
        item = assets[name]
        require(item["state"] == "uploaded" and item["size"] == path.stat().st_size, "incomplete upload")
        result = hashlib.sha256()
        with subprocess.Popen(["gh", "api", "-H", "Accept: application/octet-stream",
                               f"repos/{REPO}/releases/assets/{int(item['id'])}"], stdout=subprocess.PIPE) as p:
            for chunk in iter(lambda: p.stdout.read(1048576), b""):
                result.update(chunk)
            require(p.wait() == 0 and result.hexdigest() == digest(path), "asset download hash mismatch")


def check_head(branch, sha):
    require(api("branches/" + quote(branch, safe=""))["commit"]["sha"] == sha, "default branch advanced")


def main():
    require(sys.argv[1:] in ([], ["--publish"]), "invalid invocation")
    publish = bool(sys.argv[1:])
    e = os.environ
    sha, branch = e["GITHUB_SHA"], e["DEFAULT_BRANCH"]
    require(e["GITHUB_REPOSITORY"] == REPO and e["GITHUB_REF"] == "refs/heads/" + branch and
            e["GITHUB_EVENT_NAME"] == "workflow_dispatch" and re.fullmatch(r"[a-f0-9]{40}", sha),
            "must dispatch on default branch in original repository")
    build, accept, channel = e["CANDIDATE_RUN"], e["ACCEPTANCE_RUN"], e["CHANNEL"]
    require(all(re.fullmatch(r"[1-9][0-9]{0,19}", s) for s in [build, accept]) and build != accept,
            "invalid run IDs")
    if publish:
        require(e.get("RELEASE_MODE") == "stable" or
                (e.get("RELEASE_MODE") == "preview" and channel == "preview"), "publication disabled")
    check_head(branch, sha)
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp)
        for run_id, workflow, event, kind in [
            (build, "neko-windows.yml", "push", "candidate"),
            (accept, "neko-accept.yml", "workflow_dispatch", "accepted"),
        ]:
            row = api("actions/runs/" + run_id)
            run_ok(row, sha, branch, workflow, event)
            gh("run", "download", run_id, "--name", "neko-" + kind + "-" + sha,
               "--dir", str(folder / kind))
        proof = folder / "accepted" / "VERDICT.json"
        require(proof.is_file() and not proof.is_symlink() and proof.stat().st_size < 100000, "no verdict")
        c = folder / "candidate"
        record = json.loads(proof.read_text("utf-8"))
        tag, notes = validate(record, sha, build, channel, c)
        recheck_reviews(record)
        preview = channel == "preview"
        require(not any(r["ref"] == "refs/tags/" + tag for r in api("git/matching-refs/tags/" + tag)),
                "tag already exists, reconcile manually before resuming")
        existing = gh("api", "--paginate", f"repos/{REPO}/releases?per_page=100", "--jq", ".[].tag_name")
        require(tag not in existing.decode().splitlines(), "existing release or draft, inspect before retry")
        print("Verified", REPO, sha, tag, digest(c / BUNDLE), flush=True)
        if not publish:
            print("Dry run only. No remote changes.")
            return
        check_head(branch, sha)
        checksums = folder / "SHA256SUMS.txt"
        checksums.write_text(digest(c / BUNDLE) + "  " + BUNDLE + "\n", encoding="ascii")
        files = {BUNDLE: c / BUNDLE, checksums.name: checksums}
        draft = api("releases", "POST", {"tag_name": tag, "target_commitish": sha, "name": tag,
                                         "body": notes, "draft": True, "prerelease": preview})
        path = f"releases/{int(draft['id'])}"
        print("Draft", draft["id"], flush=True)
        require(draft["draft"] and draft["tag_name"] == tag and draft["target_commitish"] == sha,
                "wrong draft target")
        gh("release", "upload", tag, *(str(p) for p in files.values()))
        draft = api(path)
        require(draft["draft"] and draft["tag_name"] == tag and draft["target_commitish"] == sha and
                draft["body"].replace("\r\n", "\n").strip() == notes, "draft changed")
        verify_assets(draft, files)
        check_head(branch, sha)
        if any(r["ref"] == "refs/tags/" + tag for r in api("git/matching-refs/tags/" + tag)):
            require(api("commits/" + tag)["sha"] == sha, "conflicting tag before publication")
        recheck_reviews(record)
        api(path, "PATCH", {"draft": False, "prerelease": preview, "target_commitish": sha,
                             "make_latest": "false" if preview else "true"})
        public = api("releases/tags/" + tag)
        require(public["id"] == draft["id"] and not public["draft"] and public["prerelease"] == preview
                and api("commits/" + tag)["sha"] == sha, "published metadata mismatch")
        verify_assets(public, files)
        print("Verified release", public["html_url"])


if __name__ == "__main__":
    main()
