"""Check the embedded DLL's Windows dependencies against the exact desktop notices."""

import json
from pathlib import Path
import re
import subprocess
import sys
import tomllib


HERE = Path(__file__).resolve().parent
TARGET = "x86_64-pc-windows-msvc"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def locked(path):
    with path.open("rb") as stream:
        return {(p["name"], p["version"]): p["checksum"]
                for p in tomllib.load(stream)["package"] if p.get("source") == REGISTRY}


def dependencies():
    data = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version", "1", "--locked", "--offline",
        "--manifest-path", str(HERE / "guard/Cargo.toml"), "--filter-platform", TARGET,
    ]))
    packages = {p["id"]: p for p in data["packages"]}
    graph = {n["id"]: n["deps"] for n in data["resolve"]["nodes"]}
    root = data["resolve"]["root"]
    if packages[root]["name"] != "neko-msi-guard":
        raise ValueError("Unexpected installer guard package")
    pending, seen = [root], set()
    while pending:
        current = pending.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in graph[current]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                pending.append(dep["pkg"])
    result = []
    for key in seen - {root}:
        package = packages[key]
        if package["source"] != REGISTRY:
            raise ValueError("Review non-registry guard dependency")
        result.append((package["name"], package["version"]))
    if not result:
        raise ValueError("Missing guard dependency graph")
    return sorted(result)


def check(text):
    # Read only the generator's index. A name mentioned inside a license is insufficient.
    parts = re.split(r"^===== \[([1-9][0-9]*)\] =====$", text, flags=re.MULTILINE)
    entries = parts[0].split("\n\n")
    bodies = {n for n, body in zip(parts[1::2], parts[2::2]) if body.strip()}
    installer = locked(HERE / "Cargo.lock")
    desktop = locked(HERE.parents[1] / "desktop/Cargo.lock")
    for name, version in dependencies():
        digest = installer[name, version]
        if desktop.get((name, version)) != digest:
            raise ValueError(f"Review desktop coverage of {name} {version}")
        reference = f"https://crates.io/crates/{name}/{version}    SHA-256 {digest}"
        rows = [entry for entry in entries if entry.startswith(f"{name} {version}    ")]
        if len(rows) != 1 or reference not in rows[0].splitlines():
            raise ValueError(f"Missing notice or checksum for {name} {version}")
        refs = re.findall(r"^    \[([1-9][0-9]*)\] ", rows[0], re.MULTILINE)
        if not refs or not bodies.issuperset(refs):
            raise ValueError(f"Missing license text for {name} {version}")
        print(name, version, digest)


if __name__ == "__main__":
    check(Path(sys.argv[1]).read_text(encoding="utf-8"))
