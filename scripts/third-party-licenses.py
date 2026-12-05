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
each distinct license text. A section for each crate, with all of its texts
in one place, needs the data regrouped, which a template cannot do.
"""

import argparse
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RULE = "=" * 80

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
        "text": """\
The widgets of Slint include these icons.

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


def components(data):
    by_crate = {}
    for lic in data["licenses"]:
        for used in lic["used_by"]:
            by_crate.setdefault(used["crate"]["id"], []).append(lic)

    result = [{**extra, "texts": [extra["text"]]} for extra in EXTRA]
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
            texts = [
                lic["text"].replace("\r\n", "\n").strip("\n") for lic in licenses
            ]
        elif SLINT_LICENSE in offered:
            used = SLINT_LICENSE
            texts = [SLINT_NOTICE]
        else:
            errors.append(f"{name}: no license text")
            continue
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
        for index, text in enumerate(item["texts"]):
            out += ["", "-" * 80, ""] if index else [""]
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
