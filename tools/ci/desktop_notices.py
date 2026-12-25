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


# Some workspaces keep notices only at the repository root. The following
# terms were checked against each published crate's .cargo_vcs_info revision.
# Deduplicate the identical MIT grant (line wrapping varies upstream).
MIT = '''Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
'''
CHROMIUM = '''// Copyright 2015 The Chromium Authors. All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are
// met:
//
//    * Redistributions of source code must retain the above copyright
// notice, this list of conditions and the following disclaimer.
//    * Redistributions in binary form must reproduce the above
// copyright notice, this list of conditions and the following disclaimer
// in the documentation and/or other materials provided with the
// distribution.
//    * Neither the name of Google Inc. nor the names of its
// contributors may be used to endorse or promote products derived from
// this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
// "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
// LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
// A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
// OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
// SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
// LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
// DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
// THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
'''
ACCESSKIT = (
    "Copyright 2021 The AccessKit Authors. All rights reserved.\n"
    "Copyright 2022 The AccessKit Authors. All rights reserved.\n"
    "Copyright 2023 The AccessKit Authors. All rights reserved.\n"
    "Copyright 2024 The AccessKit Authors. All rights reserved.\n"
    "Copyright 2018 The kurbo Authors.\n"
    "Copyright 2018 The Chromium Authors. All rights reserved.\n"
    "Copyright 2021 The Chromium Authors. All rights reserved."
)
ROOT_MIT = {
    "a55d3e1a18bb9ef0e4bccc9083fb13c3e0ad8969": ACCESSKIT,
    "f3026222559c7f5f46d8f25cb7404de68eb149f0": ACCESSKIT,
    "c88605b96d04431f9c3c792464a0f2f253480e94": ACCESSKIT,
    "6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8": ACCESSKIT,
    "db98d26a1a90076a7a894262dcb51117eef643c8": "Copyright (c) 2013 Nicolas Silva",
    "56219c95c658d4f39de7b190d98e57d5773ba241": "Copyright (c) 2013 Nicolas Silva",
    "93f414cd572b5c2781df93dbdc068ed13443d05a": "Copyright (c) 2019 Nicolas Silva",
    "8271551172eb6fa4cba47369aedd93790c623df9": "Copyright (c) 2020 Philip Degarmo and other contributors",
    "5f3ea5ba03395f2f2908e3587e01788cfdfd3555": "Copyright (c) 2021 Longbridge",
    "d0ab9cf7344d702d2d24774d31e5237bde989c14": "Copyright (c) 2018 Visly Inc.\nCopyright (c) 2026 Taffy Authors",
}


def local_notice(filename, checksum):
    # Windows checkouts may convert LF to CRLF. Never download texts at build time.
    text = Path(__file__).with_name("licenses").joinpath(filename).read_text(encoding="utf-8")
    if hashlib.sha256(text.encode()).hexdigest() != checksum:
        raise ValueError(f"Unexpected supplemental license text in {filename}")
    return text


def embedded_notices(name, revision, records, entries):
    # The crates' Apache files alone do not cover these adapted MIT snippets.
    if name not in {"gpui", "gpui_renderer_d3d11"}:
        return
    if revision != "531fd5df2f7fb9c6f8406f885c5254dfa5755ba9":
        raise ValueError(f"Recheck embedded rendering notices for {name}")
    shader = name == "gpui_renderer_d3d11"
    location = "shaders.hlsl#L1291" if shader else "platform.rs#L1838"
    source = f"https://github.com/zed-industries/gpui/blob/{revision}/crates/{name}/src/"
    records.extend([
        source + location,
        "https://github.com/microsoft/terminal/blob/1283c0f5b99a2961673249fa77c6b986efb5086c/LICENSE",
    ])
    entries["Microsoft Terminal (MIT)"] = local_notice(
        "Terminal-LICENSE.txt", "ad0cf28f3381ca9bb0bf101d127402d44c17bfa0991e1a00bff7ae6679e9dada"
    )
    if shader:
        slug = "https://github.com/EricLengyel/Slug/blob/be3c13eb7d63f9e8aa5c583e42d92c374cb91d98/"
        records.extend([source + "shaders.hlsl#L1085", slug + "LICENSE-MIT", slug + "NOTICE"])
        entries["Slug LICENSE-MIT"] = local_notice(
            "Slug-LICENSE-MIT.txt", "8b284b866415649e107444b72f35f6931ba2adcddef2febb83b25ed99b10f0f0"
        )
        entries["Slug NOTICE"] = local_notice(
            "Slug-NOTICE.txt", "37d1aff22dfd8feae3ec59fe279ede7f3309c4078ddc1f48662c7be48f26c628"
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
            result, revision = {}, None
            for member in crate:
                path = PurePosixPath(member.name).relative_to(name)
                if not member.isfile() or path.suffix.lower() == ".svg":
                    continue
                if str(path) == ".cargo_vcs_info.json" and member.size < 4096:
                    revision = json.load(crate.extractfile(member)).get("git", {}).get("sha1")
                if not (NOTICE.fullmatch(path.name) or str(path) == package["license_file"]):
                    continue
                if member.size > 2_000_000:
                    raise ValueError(f"Oversized notice in {name}")
                result[str(path)] = crate.extractfile(member).read().decode("utf-8")
            return result, revision


def supplement(package, checksum, revision, records, entries):
    """Return true only when the missing notice has been verified for this release."""
    key = package["name"], package["version"]
    records.extend(package["authors"])
    if key == ("mac", "0.1.1"):
        # No .cargo_vcs_info in this release. All 12 archived files matched
        # the complete release tree, including the license declaration.
        if (checksum != "c41e0c4fef86961ac6d6f8a82609f55f31b05e4fce149ac5710e439df7619ba4"
                or revision is not None or package["license"] != "MIT/Apache-2.0"):
            raise ValueError("Recheck mac 0.1.1 license declaration")
        upstream = "https://github.com/reem/rust-mac/blob/66afc663b68a65633ea165c742b5a9c6734581c2"
        apache = "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"
        records.extend([
            "本包选用 Apache-2.0。以下为 0.1.1 发行提交的许可声明与 ASF 原文来源。",
            f"{upstream}/Cargo.toml",
            f"{upstream}/README.md#license",
            "MIT/Apache-2.0, like rust itself",
            f"https://www.apache.org/licenses/LICENSE-2.0.txt    SHA-256 {apache}",
        ])
        entries["Apache License 2.0 (ASF)"] = local_notice("Apache-2.0.txt", apache)
        return True

    records.append("No notice file in crate. Review upstream attribution before distribution.")
    if key == ("seahash", "4.1.0"):
        if (checksum != "1c107b6f4780854c8b126e228ea8869f4d7b71260f962fefb57b996b8959ba6b"
                or revision != "94b632aeac099031c373599313d5b5f0acbbaec0" or package["license"] != "MIT"):
            raise ValueError("Recheck seahash 4.1.0 license declaration")
        # All nine files under tfs/seahash matched the initial import. The
        # locked release descends from that import. Its 14 Git blobs match
        # the crate after excluding Cargo-generated files and using Cargo.toml.orig.
        tfs = "9b23b7f1f719ae7596df07215f082bd78c2da3ae"
        first = "88cb7851dcfde2926ba0b0354ac11633ddff5eae"
        merged = "74c02182146d1edd7c91a9e6eddefc7390682a70"
        mirror = "https://github.com/redox-unofficial-mirrors/seahash"
        original = "6252f0c8d4a0df9b2dc0c6464cb2489dbe8859b0eb727e19c14e6af1ee432394"
        added = "23f18e03dc49df91622fe2a76176497404e46ced8a715d9d2b67a7446571cca3"
        debian = "268296361f3ec03e3dfb8a893c35318226119c818f5e8b7866d209e24beda60f"
        records.extend([
            "4.1.0 发布清单声明 MIT，以上作者取自清单。",
            "https://docs.rs/crate/seahash/4.1.0/source/Cargo.toml.orig",
            f"https://gitlab.redox-os.org/redox-os/seahash/-/tree/{revision}",
            "原项目 TFS 的署名适用于迁入代码。以下为原始声明、首次导入及版本沿革。",
            f"https://github.com/redox-os/tfs/blob/{tfs}/LICENSE    SHA-256 {original}",
            f"https://github.com/redox-os/tfs/tree/{tfs}/seahash",
            f"{mirror}/compare/{first}...{revision}",
            "后续合并 !8 仅补入 MIT 正文。两份镜像一致，未列版权人。",
            "同一原包的 Debian 发行归属与 MIT 正文作为补充。年份由下游维护者整理，仍需独立核对。",
            "https://deb.debian.org/debian/pool/main/r/rust-seahash/rust-seahash_4.1.0-1.dsc",
            "https://metadata.ftp-master.debian.org/changelogs/main/r/rust-seahash/"
            f"rust-seahash_4.1.0-1_copyright    SHA-256 {debian}",
            "https://gitlab.redox-os.org/redox-os/seahash/-/merge_requests/8",
            f"{mirror}/blob/{merged}/LICENSE    SHA-256 {added}",
            f"https://github.com/aleksa2808/seahash/blob/{merged}/LICENSE",
        ])
        entries["Debian rust-seahash 4.1.0-1 (downstream attribution)"] = local_notice(
            "SeaHash-Debian-copyright.txt", debian
        )
        entries["TFS LICENSE (original SeaHash sources)"] = local_notice("SeaHash-TFS-LICENSE.txt", original)
        entries["SeaHash LICENSE (post-release, via mirrors)"] = local_notice("SeaHash-LICENSE.txt", added)
    elif "MIT" in (package["license"] or ""):
        entries["MIT terms (copyright notice not verified)"] = MIT
    return False


def main(destination):
    with open("desktop/Cargo.lock", "rb") as file:
        checksums = {(p["name"], p["version"]): p["checksum"]
                     for p in tomllib.load(file)["package"] if p.get("source") == REGISTRY}
    packages = dependencies()
    records, documents, unresolved = [], {}, []
    # The Kit root and its sibling gpui-base carry the same LICENSE-APACHE.
    # Reuse only that exact file and revision when the facade omits the text.
    by_id = {(p["name"], p["version"]): p for p in packages}
    for package in packages:
        name, version = package["name"], package["version"]
        if package["source"] != REGISTRY:
            raise ValueError(f"Review non-registry dependency {name} before packaging")
        checksum = checksums[name, version]
        entries, revision = texts(package, checksum)
        records.append(f"\n{name} {version}    {package['license'] or 'SEE LICENSE FILE'}\n"
                       f"https://crates.io/crates/{name}/{version}    SHA-256 {checksum}")
        if not entries and revision in ROOT_MIT:
            attribution = ROOT_MIT[revision]
            entries["MIT (workspace)"] = f"MIT License\n\n{attribution}\n\n{MIT}"
            if attribution == ACCESSKIT:
                entries["LICENSE.chromium"] = CHROMIUM
            records.append(f"{package['repository']}/tree/{revision}")
        if name in {"gpui-kit", "gpui-kit-assets"} and "LICENSE-APACHE" not in entries and revision == "69b14e8f8481e4e675b179c38dfff33e29b304f5":
            key = "gpui-base", version
            sibling, commit = texts(by_id[key], checksums[key])
            apache = sibling["LICENSE-APACHE"]
            if commit == revision and hashlib.sha256(apache.encode()).hexdigest() == (
                "d1b0449e5478c574ba4f686c2656df7fe77d66821a61f8b6ed3378a58ed9a811"
            ):
                entries["LICENSE-APACHE (workspace)"] = apache
                records.append(f"{package['repository']}/tree/{revision}")
        if not entries and not supplement(package, checksum, revision, records, entries):
            unresolved.append(f"{name} {version}")
        embedded_notices(name, revision, records, entries)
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
