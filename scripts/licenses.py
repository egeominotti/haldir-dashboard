#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES.txt: the licenses of everything inside the released program.

    python3 scripts/licenses.py          write the file
    python3 scripts/licenses.py --check  fail if the file is out of date

Needs `cargo` and an installed `ui/node_modules`.
"""
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD-PARTY-LICENSES.txt"
TARGETS = [f"{cpu}-{system}" for cpu in ("aarch64", "x86_64") for system in ("apple-darwin", "unknown-linux-musl")]
NAMES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT")


def crates():
    """Crates compiled into the program, for any of the released targets."""
    found = {}
    for target in TARGETS:
        command = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target]
        data = json.loads(subprocess.run(command, cwd=ROOT, check=True, capture_output=True).stdout)
        packages = {p["id"]: p for p in data["packages"]}
        nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
        todo, seen = [data["resolve"]["root"]], set()
        while todo:
            here = todo.pop()
            if here in seen:
                continue
            seen.add(here)
            for dep in nodes[here]["deps"]:
                if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                    todo.append(dep["pkg"])
        for here in seen - {data["resolve"]["root"]}:
            p = packages[here]
            found[f"{p['name']} {p['version']}"] = (p["license"], pathlib.Path(p["manifest_path"]).parent)
    return found


def texts(folder):
    files = [f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(NAMES)]
    return [f.read_text(errors="replace").strip() for f in sorted(files)]


def main():
    parts = {name: (license, texts(folder)) for name, (license, folder) in crates().items()}
    svelte = ROOT / "ui/node_modules/svelte"
    parts[f"svelte {json.loads((svelte / 'package.json').read_text())['version']}"] = ("MIT", texts(svelte))
    for font in ("DepartureMono", "JetBrainsMono"):
        parts[f"{font} (font)"] = ("OFL-1.1", [(ROOT / f"ui/src/fonts/LICENSE-{font}").read_text().strip()])

    # Linked into every program by the compiler. No crate names them.
    parts["Rust standard library"] = ("MIT OR Apache-2.0", [(ROOT / "scripts/licenses/rust").read_text().strip()])
    parts["musl 1.2.5 (Linux builds)"] = ("MIT", [(ROOT / "scripts/licenses/musl").read_text().strip()])

    out = ["haldir-dashboard contains the following software and fonts.", ""]
    out += [f"  {name}: {license or 'see below'}" for name, (license, _) in sorted(parts.items())]
    users = {}
    for name, (_, found) in sorted(parts.items()):
        for text in found:
            users.setdefault(text, []).append(name)
    for text, names in users.items():
        out += ["", "=" * 80, ", ".join(names), "=" * 80, "", text]
    missing = [name for name, (_, found) in sorted(parts.items()) if not found]
    if missing:
        out += ["", "=" * 80, "Published without a license file, under the license named above: " + ", ".join(missing)]
    new = "\n".join(out) + "\n"
    if "--check" in sys.argv:
        if not OUT.exists() or OUT.read_text() != new:
            sys.exit("THIRD-PARTY-LICENSES.txt is out of date. Run scripts/licenses.py")
    else:
        OUT.write_text(new)
        print(f"{len(parts)} parts, {len(users)} texts, {len(new) // 1024} KB. Without a file: {', '.join(missing) or 'none'}")


main()
