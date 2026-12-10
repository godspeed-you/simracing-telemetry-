#!/usr/bin/env python3
"""Collect license notices of everything linked into the `simtel` binary.

Usage: third-party-licenses.py OUTPUT.txt

Walks the normal (non-dev, non-build) dependency graph of `telemetry-cli`
for the host target, as resolved by `cargo metadata --locked`, and writes the
license expression plus every license/notice file shipped in each crate
package. Bundled C libraries (SQLite in libsqlite3-sys, zstd in zstd-sys) are
covered by their crate directories. Run from the repository root after the
dependencies have been fetched (e.g. after a build).
"""

import json
import os
import subprocess
import sys

ROOT_PKG = "telemetry-cli"
NOTICE_PREFIXES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")
# Bundled C sources with their own license files below the crate root.
EXTRA_DIRS = {"zstd-sys": ["zstd"], "libsqlite3-sys": ["sqlite3"]}


def host_triple():
    out = subprocess.run(["rustc", "-vV"], check=True, capture_output=True, text=True).stdout
    for line in out.splitlines():
        if line.startswith("host: "):
            return line.split(" ", 1)[1].strip()
    raise SystemExit("cannot determine host triple")


def notice_files(directory):
    try:
        names = sorted(os.listdir(directory))
    except OSError:
        return []
    return [
        os.path.join(directory, n)
        for n in names
        if n.upper().startswith(NOTICE_PREFIXES) and os.path.isfile(os.path.join(directory, n))
    ]


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    target = host_triple()
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    pkgs = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    workspace = set(meta["workspace_members"])
    root = next(i for i in workspace if pkgs[i]["name"] == ROOT_PKG)

    seen, stack = set(), [root]
    while stack:
        pid = stack.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    third = sorted(
        (pkgs[i] for i in seen if i not in workspace), key=lambda p: (p["name"], p["version"])
    )

    missing = []
    with open(sys.argv[1], "w", encoding="utf-8", newline="\n") as f:
        f.write("Third-party software linked into simtel\n")
        f.write("=======================================\n\n")
        f.write(f"Target: {target}. simtel itself is licensed under Apache-2.0 (see LICENSE).\n")
        f.write(f"{len(third)} third-party packages, generated from Cargo.lock by\n")
        f.write("scripts/third-party-licenses.py. SQLite (bundled by libsqlite3-sys) is in the\n")
        f.write("public domain.\n\n")
        for p in third:
            f.write(f"  {p['name']} {p['version']}  ({p.get('license') or 'no license field'})\n")
        for p in third:
            d = os.path.dirname(p["manifest_path"])
            files = notice_files(d)
            for sub in EXTRA_DIRS.get(p["name"], []):
                files += notice_files(os.path.join(d, sub))
            f.write("\n" + "=" * 78 + "\n")
            f.write(f"{p['name']} {p['version']}\n")
            f.write(f"License: {p.get('license') or 'not declared'}\n")
            if p.get("repository"):
                f.write(f"Source: {p['repository']}\n")
            if not files:
                missing.append(f"{p['name']} {p['version']}")
                f.write("(the crate package ships no license file; see its source repository)\n")
            for path in files:
                rel = os.path.relpath(path, d).replace(os.sep, "/")
                f.write(f"\n--- {rel} ---\n\n")
                with open(path, encoding="utf-8", errors="replace") as lf:
                    f.write(lf.read().rstrip() + "\n")
        # SPEC-002: JavaScript bundled into the embedded dashboard.
        js = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "web", "THIRD-PARTY-JS.txt")
        if os.path.isfile(js):
            f.write("\n\n")
            with open(js, encoding="utf-8") as jf:
                f.write(jf.read())
        else:
            missing.append("web/THIRD-PARTY-JS.txt (run `npm run licenses` in web/)")
    print(f"{len(third)} packages written to {sys.argv[1]}")
    if missing:
        print("without license file: " + ", ".join(missing))


if __name__ == "__main__":
    main()
