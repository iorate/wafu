#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.9"
# dependencies = []
# ///
"""Writes THIRD-PARTY-LICENSES.txt for the wafu binary of one target: an index
of the third-party crates, then one section for each with its license texts.

Needs cargo-about, which collects the crates and their texts under about.toml:

    uv run scripts/third-party-licenses.py --target TARGET -o FILE

cargo-about has a template engine of its own, but its data is one entry for
each distinct license text. A section for each crate, a crate with several
texts in one place, and a failure for a text that is not usable all need the
data regrouped, which a template cannot do.
"""

import argparse
import json
import re
import subprocess
import sys
import textwrap
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RULE = "=" * 80

# What cargo-about leaves in the standard text of a license when it finds no
# license file in a crate. A text with one of these names no copyright holder.
PLACEHOLDER = re.compile(r"<(year|copyright holders?|owner|organization)>", re.I)

# cargo-about takes a license file only under the names it knows, which leaves
# out the license-mit of the windows crates and the LICENSES/MIT.txt of vtable.
LICENSE_FILE = re.compile(r"^(licen[cs]e|copying)", re.I)

# cargo-about has no text for a license outside the SPDX list.
SLINT_LICENSE = "LicenseRef-Slint-Royalty-free-2.0"
SLINT_NOTICE = """\
wafu uses Slint (https://slint.dev) under the Slint Royalty-free Desktop,
Mobile, and Web Applications License, version 2.0:
https://github.com/slint-ui/slint/blob/master/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md"""

# The icons of the Slint widgets are compiled into the binary under a license
# of their own, which no crate declares.
EXTRA = [
    {
        "name": "Fluent UI System Icons",
        "url": "https://github.com/microsoft/fluentui-system-icons",
        "license": "MIT",
        "note": "The widgets of Slint include these icons.",
        "text": """\
MIT License

Copyright (c) 2020 Microsoft Corporation

Permission is hereby granted, free of charge, to any person obtaining a copy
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
SOFTWARE.""",
    },
]


def collect(target):
    result = subprocess.run(
        [
            "cargo", "about", "generate", "--locked", "--fail",
            "--target", target,
            "-c", str(ROOT / "about.toml"),
            "-m", str(ROOT / "crates/wafu/Cargo.toml"),
            "--format", "json",
        ],
        stdout=subprocess.PIPE,
        check=True,
    )
    return json.loads(result.stdout)


def clean(text):
    lines = [line.rstrip() for line in text.replace("\r\n", "\n").split("\n")]
    return textwrap.dedent("\n".join(lines)).strip("\n")


def shipped_text(package, license_id):
    """The license file of a crate that cargo-about did not recognize."""
    crate = Path(package["manifest_path"]).parent
    files = [p for p in crate.iterdir() if p.is_file() and LICENSE_FILE.match(p.name)]
    files += [p for p in crate.glob("LICENSES/*") if p.is_file()]
    named = [p for p in files if license_id.lower() in p.name.lower()]
    # A crate under several licenses may keep them all in one LICENSE file.
    whole = [p for p in files if p.stem.lower() in ("license", "licence", "copying")]
    for found in (named, whole):
        if len(found) == 1:
            return found[0].read_text(encoding="utf-8")
    return None


def license_texts(package, licenses):
    """The texts of a crate, each with the note that goes above it, if any."""
    texts = []
    for lic in licenses:
        text, note = lic["text"], None
        if PLACEHOLDER.search(text):
            shipped = shipped_text(package, lic["id"])
            # vtable ships the standard text, placeholders and all.
            if shipped is not None and not PLACEHOLDER.search(shipped):
                text = shipped
            else:
                # Nothing in the crate names a copyright holder, so the text
                # goes without that line, and the authors stand in for it.
                text = "\n".join(
                    line for line in text.split("\n") if not PLACEHOLDER.search(line)
                )
                text = re.sub(r"\n{3,}", "\n\n", text)
                note = "This crate comes without a license file. The standard text follows."
                authors = ", ".join(package["authors"])
                if authors:
                    note += f"\nAuthors: {authors}"
        texts.append((clean(text), note))
    return texts


def components(data):
    """Everything to list: the third-party crates, and what EXTRA adds."""
    by_crate = {}
    for lic in data["licenses"]:
        for used in lic["used_by"]:
            by_crate.setdefault(used["crate"]["id"], []).append(lic)

    result = [
        {**extra, "texts": [(extra["text"], extra["note"])]} for extra in EXTRA
    ]
    errors = []
    for crate in data["crates"]:
        package = crate["package"]
        # The crates of wafu itself have no source. Their licenses are the
        # LICENSE-MIT and LICENSE-APACHE next to the generated file.
        if package["source"] is None:
            continue
        name = f"{package['name']} {package['version']}"
        offered = " ".join(crate["license"].split())
        licenses = by_crate.get(package["id"], [])
        if licenses:
            used = " AND ".join(dict.fromkeys(lic["id"] for lic in licenses))
            texts = license_texts(package, licenses)
        elif SLINT_LICENSE in offered:
            used = SLINT_LICENSE
            texts = [(SLINT_NOTICE, None)]
        else:
            errors.append(f"{name}: no license text")
            continue
        for text, _ in texts:
            if PLACEHOLDER.search(text):
                errors.append(f"{name}: a license text names no copyright holder")
        result.append(
            {
                "name": name,
                "url": package["repository"] or package["homepage"],
                "license": used if used == offered else f"{used} (from {offered})",
                "texts": texts,
            }
        )
    if errors:
        sys.exit("\n".join(errors))
    return sorted(result, key=lambda c: c["name"].lower())


def render(items):
    out = [
        "THIRD-PARTY LICENSES",
        "",
        "wafu includes the third-party software listed here. The license and the",
        "notices of each follow the list, in the same order.",
        "",
    ]
    out += [f"- {item['name']}" for item in items]
    for item in items:
        out += ["", RULE, item["name"], RULE, ""]
        if item["url"]:
            out.append(item["url"])
        out.append(f"License: {item['license']}")
        for index, (text, note) in enumerate(item["texts"]):
            out += ["", "-" * 80, ""] if index else [""]
            if note:
                out += [note, ""]
            out.append(text)
    return "\n".join(out) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--target", required=True, help="target triple of the binary")
    parser.add_argument("-o", "--output", required=True, type=Path)
    args = parser.parse_args()
    text = render(components(collect(args.target)))
    # Bytes, so that the file has the same line endings from every platform.
    args.output.write_bytes(text.encode())


if __name__ == "__main__":
    main()
