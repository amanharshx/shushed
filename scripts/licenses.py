#!/usr/bin/env python3
"""Collects the licenses of everything inside the app: the Rust packages, Rust itself, ONNX Runtime and the two networks.
Most of them ask for their text to come with every copy. `bundle.sh` puts the result in the app, under Licenses in its menu.

usage: licenses.py OUTPUT
"""

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# What `ort` brings along. Its licenses come from the same version, see fetch-models.sh.
ONNX_RUNTIME = "1.31.0"
# Packages that come without their license. It is in their repository.
ELSEWHERE = {"https://github.com/madsmtm/objc2": ROOT / "assets/licenses/objc2.txt"}


def run(*command):
    return subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True).stdout


def license_files(folder):
    names = ("license", "licence", "copying", "copyright", "notice", "unlicense")
    return sorted(file for file in folder.iterdir() if file.is_file() and file.name.lower().startswith(names))


def packages():
    """What ends up in the app. Packages that only help to build or test it do not."""
    tree = run("cargo", "tree", "--locked", "--edges=normal", "--target=aarch64-apple-darwin", "--prefix=none", "--format={p}")
    inside = {tuple(line.split()[:2]) for line in tree.splitlines()}
    found = json.loads(run("cargo", "metadata", "--locked", "--format-version=1"))["packages"]
    return [package for package in found if package["source"] and (package["name"], "v" + package["version"]) in inside]


# The text of each license, and what it belongs to. Many packages share the same one.
texts = {}
for package in packages():
    if package["name"] == "ort-sys":
        if f"@{ONNX_RUNTIME}/" not in (Path(package["manifest_path"]).parent / "build/download/dist.tsv").read_text():
            sys.exit(f"ort now brings another ONNX Runtime than {ONNX_RUNTIME}. Update it here and in fetch-models.sh.")
    files = license_files(Path(package["manifest_path"]).parent)
    if not files and package["repository"] in ELSEWHERE:
        files = [ELSEWHERE[package["repository"]]]
    if not files:
        sys.exit(f"{package['name']} {package['version']} ({package['license']}) comes without its license.")
    for file in files:
        texts.setdefault(file.read_text(errors="replace").strip(), []).append(f"{package['name']} {package['version']}")
for name, owner in (
    ("assets/licenses/rust.txt", "the Rust standard library"),
    ("vendor/dpdfnet/LICENSE", "the voice network, DPDFNet8 by Ceva, and its engine"),
    ("models/LICENSE", "the speaker model, VoxLock Attunz"),
    ("models/NOTICE", "the speaker model, VoxLock Attunz"),
    ("models/onnxruntime-LICENSE", "ONNX Runtime"),
    ("models/onnxruntime-ThirdPartyNotices.txt", "ONNX Runtime"),
):
    texts.setdefault((ROOT / name).read_text(errors="replace").strip(), []).append(owner)

line = "\n\n" + "=" * 100 + "\n"
parts = ["Shushed\n\n" + (ROOT / "LICENSE").read_text().strip() + "\n\n\nIt contains the work of others, under these licenses:"]
parts += [", ".join(dict.fromkeys(owners)) + "\n\n" + text for text, owners in texts.items()]
Path(sys.argv[1]).write_text(line.join(parts) + "\n")
print(f"{len(texts)} licenses of {len({owner for owners in texts.values() for owner in owners})} works")
