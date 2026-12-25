"""Collect locked Windows desktop notices for a development build (Python 3.11+)."""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import tarfile
import tomllib

TARGET = "x86_64-pc-windows-msvc"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
NOTICE = re.compile(
    r"^(?:licen[cs]e|unlicense|notice|copying|copyright|authors|third.party.notices)"
    r"(?:[-_.].*)?$", re.IGNORECASE
)


def dependencies():
    data = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version", "1", "--locked",
        "--manifest-path", "desktop/Cargo.toml", "--filter-platform", TARGET,
    ]))
    root = data["resolve"]["root"]
    graph = {node["id"]: node["deps"] for node in data["resolve"]["nodes"]}
    pending, seen = [root], set()
    while pending:
        current = pending.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in graph[current]:
            if any(kind["kind"] != "dev" for kind in dep["dep_kinds"]):
                pending.append(dep["pkg"])
    return sorted(
        (p for p in data["packages"] if p["id"] in seen and p["id"] != root),
        key=lambda p: (p["name"], p["version"]),
    )


def texts(package, checksum):
    # Read only text entries from the locked .crate, without extracting paths
    # or trusting the contents of previously built dependency directories.
    base = Path(package["manifest_path"]).parent
    name = f'{package["name"]}-{package["version"]}'
    archive = base.parents[2] / "cache" / base.parent.name / f"{name}.crate"
    with archive.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != checksum:
            raise ValueError(f"Checksum mismatch for {name}")
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode="r:gz") as crate:
            result = {}
            for member in crate:
                path = PurePosixPath(member.name).relative_to(name)
                if not member.isfile() or path.suffix.lower() == ".svg":
                    continue
                if not (NOTICE.fullmatch(path.name) or str(path) == package["license_file"]):
                    continue
                if member.size > 2_000_000:
                    raise ValueError(f"Oversized notice in {name}")
                result[str(path)] = crate.extractfile(member).read().decode("utf-8")
            return result


def main(destination):
    with open("desktop/Cargo.lock", "rb") as file:
        checksums = {(p["name"], p["version"]): p["checksum"]
                     for p in tomllib.load(file)["package"] if p.get("source") == REGISTRY}
    packages = dependencies()
    records, documents, unresolved = [], {}, []
    for package in packages:
        name, version = package["name"], package["version"]
        if package["source"] != REGISTRY:
            raise ValueError(f"Review non-registry dependency {name} before packaging")
        checksum = checksums[name, version]
        entries = texts(package, checksum)
        records.append(f"\n{name} {version}    {package['license'] or 'SEE LICENSE FILE'}\n"
                       f"https://crates.io/crates/{name}/{version}    SHA-256 {checksum}")
        if not entries:
            unresolved.append(f"{name} {version}")
            records.append("No notice file in crate. Review upstream attribution before distribution.")
            records.extend(package["authors"])
        for filename, content in sorted(entries.items()):
            number = documents.setdefault(content, len(documents) + 1)
            records.append(f"    [{number}] {filename}")

    if not documents:
        raise ValueError("No dependency license texts found")
    header = [
        "Neko Desktop / 第三方声明 / 仅供开发验证，未经公开分发审核",
        f"Cargo {TARGET}，含构建依赖。相同原文仅附一次，编号见各依赖。",
        "未附单独声明的包列出 Cargo 作者供追溯，发布前须核对原始版权和使用条件。",
        "代码内声明、工具链、系统运行库及品牌资产需另审。Bell 另见 PulsoIcon-LICENSE.txt。",
        "", "缺少独立许可文件，需回查上游", *unresolved,
        "", "依赖索引",
    ]
    destination.parent.mkdir(parents=True, exist_ok=True)
    with destination.open("x", encoding="utf-8", newline="\n") as out:
        out.write("\n".join(header + records))
        for content, number in documents.items():
            out.write(f"\n\n===== [{number}] =====\n{content}")
    print(f"{len(packages)} crates; {len(documents)} texts; {len(unresolved)} require review")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    main(parser.parse_args().output)
