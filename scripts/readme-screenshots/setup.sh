#!/usr/bin/env bash
# Builds the sample home that the README screenshots are taken in.
# Usage: [ROOT=dir] setup.sh   (default: /Users/iorate)
set -euo pipefail

ROOT=${ROOT-/Users/iorate}
MARKER=.wafu-readme-demo
ENTRIES=(garden-planner Pictures Downloads backup)

die() { echo "setup.sh: $*" >&2; exit 1; }

[ -n "$ROOT" ] || die "ROOT must not be empty"

case $ROOT in
  /*) ;;
  *) ROOT=$(pwd)/$ROOT ;;
esac
ROOT=${ROOT%/}
[ -n "$ROOT" ] || die "refusing to use / as ROOT"

if [ -e "$ROOT" ] && [ ! -d "$ROOT" ]; then
  die "$ROOT exists and is not a directory"
fi
if [ -d "$ROOT" ]; then
  if [ -f "$ROOT/$MARKER" ]; then
    :
  elif ! listing=$(ls -A "$ROOT"); then
    die "cannot read $ROOT"
  elif [ -n "$listing" ]; then
    die "$ROOT is not empty and was not made by this script; refusing to touch it"
  fi
  [ -w "$ROOT" ] || die "$ROOT is not writable by $(id -un); make it yours first, e.g. sudo chown $(id -un) '$ROOT'"
else
  parent=$(dirname "$ROOT")
  [ -d "$parent" ] && [ -w "$parent" ] || die "cannot create $ROOT: $parent is missing or not writable; make it first, e.g. sudo mkdir '$ROOT' && sudo chown $(id -un) '$ROOT'"
  mkdir "$ROOT"
fi

command -v python3 >/dev/null || die "python3 is required"
command -v zip >/dev/null || die "zip is required"
command -v tar >/dev/null || die "tar is required"
command -v sips >/dev/null || command -v magick >/dev/null || command -v convert >/dev/null || python3 -I -c 'import PIL' 2>/dev/null \
  || die "no PNG to JPEG converter found (sips, ImageMagick, or Python Pillow)"

to_jpeg() {
  if command -v sips >/dev/null; then
    sips -s format jpeg -s formatOptions 88 "$1" --out "$2" >/dev/null
  elif command -v magick >/dev/null; then
    magick "$1" -quality 88 "$2"
  elif command -v convert >/dev/null; then
    convert "$1" -quality 88 "$2"
  elif python3 -I -c 'import PIL' 2>/dev/null; then
    python3 -I -c 'import sys; from PIL import Image; Image.open(sys.argv[1]).convert("RGB").save(sys.argv[2], quality=88)' "$1" "$2"
  else
    die "no PNG to JPEG converter found (sips, ImageMagick, or Python Pillow)"
  fi
}

for entry in "${ENTRIES[@]}"; do
  rm -rf "${ROOT:?}/$entry"
done
touch "$ROOT/$MARKER"

work=$(mktemp -d "${TMPDIR:-/tmp}/wafu-readme-setup.XXXXXX")
trap 'rm -rf "$work"' EXIT

python3 -I - "$ROOT" "$work" <<'PY'
import math
import os
import random
import struct
import sys
import zlib

root, work = sys.argv[1], sys.argv[2]


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)


def png(path, width, height, rows):
    raw = b"".join(b"\x00" + bytes(row) for row in rows)

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    data = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)


def mix(a, b, t):
    return (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t)


def hexc(s):
    return (int(s[1:3], 16), int(s[3:5], 16), int(s[5:7], 16))


PALETTES = {
    "dawn": dict(top="#3b4f8a", horizon="#f6c6a0", sun="#fff2d6", glow="#ffd9a8", haze="#e9c3b4",
                 hills=["#9b8aa8", "#76708f", "#4f5a73", "#2f3b4f"]),
    "noon": dict(top="#2f7fd0", horizon="#bfe3ff", sun="#ffffff", glow="#eaf6ff", haze="#cfe6f5",
                 hills=["#8fb7a4", "#5f9a6e", "#3f7d47", "#2a5e30"]),
    "sunset": dict(top="#41306b", horizon="#ff9a5a", sun="#fff0b8", glow="#ffb36b", haze="#e38a6e",
                   hills=["#a5587a", "#7a3f68", "#532e55", "#2e1c38"]),
    "dusk": dict(top="#101a3a", horizon="#5c6fa8", sun="#f4f1e0", glow="#9aa8d6", haze="#4d5c8c",
                 hills=["#3d4a78", "#2c3862", "#1f294c", "#141c36"]),
    "autumn": dict(top="#5b8fc7", horizon="#f3e1b8", sun="#fffbe6", glow="#ffe9b0", haze="#e6d2ad",
                   hills=["#c9a26b", "#c07a3c", "#9c4f25", "#6b3218"]),
    "winter": dict(top="#7c9bbd", horizon="#e8eef4", sun="#ffffff", glow="#f2f6fa", haze="#dfe6ee",
                   hills=["#c4cfdb", "#a3b2c4", "#7b8ea5", "#566a82"]),
    "spring": dict(top="#58a3df", horizon="#e6f4d8", sun="#fffde8", glow="#f4fbdc", haze="#d6ead0",
                   hills=["#a9cf8e", "#7fbd5c", "#56a03f", "#357a2c"]),
    "mist": dict(top="#8fa3a8", horizon="#dfe4df", sun="#f7f7ef", glow="#eceee6", haze="#d3dad5",
                 hills=["#b2bfb9", "#8fa39b", "#6a8279", "#46605a"]),
}


def landscape(path, width, height, palette, seed, water=False):
    rng = random.Random(seed)
    p = PALETTES[palette]
    top, horizon = hexc(p["top"]), hexc(p["horizon"])
    sun, glow, haze = hexc(p["sun"]), hexc(p["glow"]), hexc(p["haze"])
    hills = [hexc(c) for c in p["hills"]]
    horizon_y = height * rng.uniform(0.48, 0.6)
    sx, sy = width * rng.uniform(0.2, 0.8), horizon_y - height * rng.uniform(0.05, 0.3)
    sr = height * rng.uniform(0.045, 0.07)
    gr = sr * 5
    layers = []
    for i, color in enumerate(hills):
        base = horizon_y - height * 0.12 + i * height * 0.11
        waves = [(rng.uniform(0.01, 0.05) * height / (k + 1), rng.uniform(0.6, 1.6) * (k + 1) * math.tau / width,
                  rng.uniform(0, math.tau)) for k in range(4)]
        ridge = [base - sum(a * math.sin(f * x + ph) for a, f, ph in waves) for x in range(width)]
        far = (len(hills) - 1 - i) / (len(hills) - 1)
        layers.append((ridge, mix(color, haze, 0.45 * far), mix(color, haze, 0.15 * far)))
    water_y = height * 0.86 if water else None
    noise = [rng.uniform(-1.6, 1.6) for _ in range(997)]
    rows = []
    n = 0
    for y in range(height):
        sky_t = min(1.0, max(0.0, y / horizon_y))
        sky_row = mix(top, horizon, sky_t ** 1.3)
        row = bytearray(width * 3)
        for x in range(width):
            yy, reflected = y, False
            if water_y is not None and y > water_y:
                yy, reflected = 2 * water_y - y, True
            color = None
            for ridge, light, dark in reversed(layers):
                r = ridge[x]
                if yy >= r:
                    t = min(1.0, (yy - r) / (height * 0.25))
                    color = mix(light, dark, t)
                    color = mix(color, (0, 0, 0), 0.25 * t)
                    break
            if color is None:
                color = sky_row if not reflected else mix(top, horizon, min(1.0, max(0.0, yy / horizon_y)) ** 1.3)
                d = math.hypot(x - sx, yy - sy)
                if d < sr:
                    color = sun
                elif d < gr:
                    g = (1 - (d - sr) / (gr - sr)) ** 2
                    color = mix(color, glow, 0.7 * g)
            if reflected:
                color = mix(color, (30, 60, 90), 0.35)
                ripple = 0.08 * math.sin(y * 0.9 + math.sin(x * 0.02) * 3)
                color = mix(color, (255, 255, 255), max(0.0, ripple))
            e = noise[n % 997]
            n += 1
            i = x * 3
            row[i] = max(0, min(255, int(color[0] + e)))
            row[i + 1] = max(0, min(255, int(color[1] + e)))
            row[i + 2] = max(0, min(255, int(color[2] + e)))
        rows.append(row)
    png(path, width, height, rows)


def street_map(path, width, height, seed):
    rng = random.Random(seed)
    land, park, water, road, edge, pin = (241, 236, 222), (196, 222, 176), (162, 199, 230), (255, 255, 255), (214, 206, 190), (214, 69, 65)
    parks = [(rng.randrange(width), rng.randrange(height), rng.randrange(60, 180), rng.randrange(50, 140)) for _ in range(5)]
    pins = [(rng.randrange(80, width - 80), rng.randrange(80, height - 80)) for _ in range(4)]
    step = max(40, width // 14)
    rows = []
    for y in range(height):
        river = height * 0.55 + math.sin(y * 0.0) * 0
        row = bytearray(width * 3)
        for x in range(width):
            c = land
            for px, py, pw, ph in parks:
                if px <= x < px + pw and py <= y < py + ph:
                    c = park
            cy = height * 0.55 + height * 0.12 * math.sin(x * math.tau / width * 1.3)
            if abs(y - cy) < height * 0.035:
                c = water
            else:
                gx, gy = (x + 7) % step, (y + 13) % step
                if gx < 6 or gy < 6:
                    c = road
                elif gx < 8 or gy < 8:
                    c = edge
            for qx, qy in pins:
                d = math.hypot(x - qx, y - qy + 10)
                if d < 9 or (abs(x - qx) < 10 - (y - qy + 10) * 0.5 and qy - 10 < y < qy + 10):
                    c = pin
                if math.hypot(x - qx, y - qy + 10) < 3.5:
                    c = (255, 255, 255)
            i = x * 3
            row[i:i + 3] = bytes(c)
        rows.append(row)
    png(path, width, height, rows)


photos = [
    ("IMG_0408", "dawn", False), ("IMG_0409", "spring", True), ("IMG_0410", "noon", False),
    ("IMG_0411", "autumn", True), ("IMG_0412", "sunset", True), ("IMG_0413", "mist", False),
    ("IMG_0414", "winter", False), ("IMG_0415", "dusk", True), ("IMG_0416", "noon", True),
    ("IMG_0417", "spring", False), ("IMG_0418", "sunset", False), ("IMG_0419", "autumn", False),
]
for i, (name, palette, water) in enumerate(photos):
    landscape(os.path.join(work, "png", name + ".png"), 1200, 800, palette, 400 + i, water)
street_map(os.path.join(root, "Pictures", "map.png"), 1000, 700, 7)
street_map(os.path.join(work, "extras", "route.png"), 600, 400, 11)
landscape(os.path.join(work, "extras", "sketch.png"), 600, 400, "mist", 77, True)
write(os.path.join(work, "extras", "notes.txt"),
      "Trip notes\n\nDay 1: arrived late, walked along the river.\nDay 2: hills to the north, clear sky after noon.\n"
      "Day 3: market in the morning, train back at 16:40.\n")
write(os.path.join(work, "extras", "packing-list.txt"),
      "- rain jacket\n- spare batteries\n- charger and cable\n- notebook\n- water bottle\n")

gp = os.path.join(root, "garden-planner")
write(os.path.join(gp, ".gitignore"), "/target\n*.swp\n")
write(os.path.join(gp, "Cargo.toml"), """[package]
name = "garden-planner"
version = "1.2.0"
edition = "2021"
description = "Plan what to sow, where, and when"
license = "MIT"

[dependencies]
chrono = "0.4"
serde = { version = "1", features = ["derive"] }
toml = "0.8"
""")
write(os.path.join(gp, "Cargo.lock"), "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 3\n\n"
      + "".join('[[package]]\nname = "%s"\nversion = "%s"\n\n' % pkg for pkg in
                [("chrono", "0.4.38"), ("garden-planner", "1.2.0"), ("serde", "1.0.210"), ("toml", "0.8.19")]))
write(os.path.join(gp, "CHANGELOG.md"), """# Changelog

## 1.2.0

- Add a frost-date table for the northern hemisphere.
- Show companion plants next to each bed.

## 1.1.0

- Read beds from `beds.toml`.

## 1.0.0

- First release.
""")
write(os.path.join(gp, "LICENSE"), """MIT License

Copyright (c) 2025 The garden-planner contributors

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
SOFTWARE.
""")
write(os.path.join(gp, "build.sh"), "#!/bin/sh\nset -e\ncargo build --release\ncp target/release/garden-planner dist/\n")

plants = ["Basil", "Beans", "Beetroot", "Broccoli", "Cabbage", "Carrot", "Chard", "Chives", "Coriander", "Courgette",
          "Cucumber", "Dill", "Garlic", "Kale", "Leek", "Lettuce", "Mint", "Onion", "Parsley", "Parsnip", "Peas",
          "Pepper", "Potato", "Pumpkin", "Radish", "Rocket", "Shallot", "Spinach", "Squash", "Strawberry",
          "Sweetcorn", "Thyme", "Tomato", "Turnip"]
rng = random.Random(3)
readme = ["# garden-planner", "",
          "garden-planner reads a description of your beds and prints what to sow in each of them, week by week, from the last frost in spring to the first frost in autumn, taking crop rotation and companion planting into account.",
          "", "## Installation", "", "```sh", "cargo install garden-planner", "```", "",
          "## Usage", "", "```sh", "garden-planner --beds beds.toml --from 2025-03-01 --weeks 30", "```", "",
          "Each bed is a table in `beds.toml` with its size, how much sun it gets, and what grew there in the last three seasons; garden-planner never plants the same family in a bed two years running.",
          "", "```toml", "[[bed]]", 'name = "north"', "width_cm = 120", "length_cm = 300", 'sun = "partial"',
          'history = ["brassicas", "legumes", "roots"]', "```", "",
          "## Sowing table", "", "| Plant | Sow indoors | Sow outdoors | Days to harvest | Spacing (cm) |",
          "|---|---|---|---|---|"]
months = ["Feb", "Mar", "Apr", "May", "Jun", "Jul"]
for plant in plants:
    a = rng.randrange(4)
    readme.append("| %s | %s | %s | %d | %d |" % (plant, months[a], months[a + 2], rng.randrange(30, 120), rng.choice([10, 15, 20, 30, 45, 60])))
readme += ["", "## Frost dates", "",
           "The frost-date table in `src/frost.rs` covers the northern hemisphere between 35 and 60 degrees of latitude; pass `--last-frost` and `--first-frost` to override it for your garden, which is a good idea in a valley or near the coast.",
           ""]
for week in range(1, 43):
    readme.append("- Week %d: %s" % (week, ", ".join(rng.sample(plants, 3))))
readme += ["", "## Contributing", "", "See [CONTRIBUTING.md](CONTRIBUTING.md).", "",
           "## License", "", "MIT. See [LICENSE](LICENSE)."]
write(os.path.join(gp, "README.md"), "\n".join(readme) + "\n")

write(os.path.join(gp, "docs", "contributing.md"), "# Contributing\n\nRun `cargo test` before sending a change.\nKeep the sowing table sorted by plant name.\n")
write(os.path.join(gp, "docs", "guide.md"), "# Guide\n\n## Describing beds\n\nA bed has a name, a size, and a history.\n\n## Reading the plan\n\nEach week lists what to sow and what to harvest.\n")
write(os.path.join(gp, "docs", "rotation.md"), "# Crop rotation\n\n1. Legumes\n2. Brassicas\n3. Roots\n4. Potatoes\n")
write(os.path.join(gp, "src", "main.rs"), """mod beds;
mod frost;
mod plan;
mod plants;

use std::process::ExitCode;

struct Args {
    beds: String,
    latitude: f64,
    weeks: u32,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args { beds: "beds.toml".into(), latitude: 50.0, weeks: 30 };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--beds" => parsed.beds = value()?,
            "--latitude" => parsed.latitude = value()?.parse().map_err(|_| "bad latitude".to_string())?,
            "--weeks" => parsed.weeks = value()?.parse().map_err(|_| "bad week count".to_string())?,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(parsed)
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("garden-planner: {message}");
            return ExitCode::from(2);
        }
    };
    let beds = beds::load(&args.beds);
    let frost = frost::for_latitude(args.latitude);
    for week in plan::weeks(&beds, frost, args.weeks) {
        print!("{week}");
    }
    ExitCode::SUCCESS
}
""")
write(os.path.join(gp, "src", "beds.rs"), "use serde::Deserialize;\n\n#[derive(Deserialize)]\npub struct Bed {\n    pub name: String,\n    pub width_cm: u32,\n    pub length_cm: u32,\n}\n\npub fn load(path: &str) -> Vec<Bed> {\n    let text = std::fs::read_to_string(path).unwrap_or_default();\n    toml::from_str::<Beds>(&text).map(|beds| beds.bed).unwrap_or_default()\n}\n\n#[derive(Deserialize)]\nstruct Beds {\n    bed: Vec<Bed>,\n}\n")
write(os.path.join(gp, "src", "frost.rs"), "pub const LAST_FROST: (u32, u32) = (4, 20);\npub const FIRST_FROST: (u32, u32) = (10, 25);\n")
write(os.path.join(gp, "src", "plan.rs"), "use crate::beds::Bed;\n\npub fn weeks(beds: &[Bed]) -> Vec<String> {\n    beds.iter().map(|bed| format!(\"{}: {} cm x {} cm\", bed.name, bed.width_cm, bed.length_cm)).collect()\n}\n")
write(os.path.join(gp, "examples", "beds.toml"), '[[bed]]\nname = "north"\nwidth_cm = 120\nlength_cm = 300\n\n[[bed]]\nname = "south"\nwidth_cm = 90\nlength_cm = 240\n')

write(os.path.join(root, "Downloads", "soil-test-2025.csv"),
      "bed,ph,nitrogen,phosphorus,potassium\nnorth,6.4,medium,high,medium\nsouth,6.9,low,medium,high\nherbs,7.1,low,low,medium\n")
rng = random.Random(11)
crates = ["android-tzdata", "android_system_properties", "autocfg", "bumpalo", "cc", "cfg-if", "chrono",
          "core-foundation-sys", "equivalent", "garden-planner", "hashbrown", "iana-time-zone",
          "iana-time-zone-haiku", "indexmap", "js-sys", "libc", "log", "memchr", "num-traits", "once_cell",
          "proc-macro2", "quote", "serde", "serde_derive", "serde_spanned", "shlex", "syn", "toml",
          "toml_datetime", "toml_edit", "unicode-ident", "wasm-bindgen", "wasm-bindgen-backend",
          "wasm-bindgen-macro", "wasm-bindgen-macro-support", "wasm-bindgen-shared", "windows-core",
          "windows-targets", "windows_aarch64_gnullvm", "windows_aarch64_msvc", "windows_i686_gnu",
          "windows_i686_gnullvm", "windows_i686_msvc", "windows_x86_64_gnu", "windows_x86_64_gnullvm",
          "windows_x86_64_msvc", "winnow"]
lock = ["# This file is automatically @generated by Cargo.", "# It is not intended for manual editing.", "version = 3", ""]
for i, crate in enumerate(crates):
    lock += ["[[package]]", 'name = "%s"' % crate]
    if crate == "garden-planner":
        lock += ['version = "1.2.0"', "dependencies = [", ' "chrono",', ' "serde",', ' "toml",', "]", ""]
        continue
    lock += ['version = "%d.%d.%d"' % (rng.randrange(3), rng.randrange(1, 60), rng.randrange(30)),
             'source = "registry+https://github.com/rust-lang/crates.io-index"',
             'checksum = "%064x"' % rng.getrandbits(256)]
    deps = [d for d in sorted(rng.sample(crates[:i], min(i, rng.randrange(4)))) if d != "garden-planner"]
    if deps:
        lock += ["dependencies = ["] + [' "%s",' % d for d in deps] + ["]"]
    lock.append("")
write(os.path.join(gp, "Cargo.lock"), "\n".join(lock))

families = ["Alliums", "Brassicas", "Cucurbits", "Herbs", "Legumes", "Nightshades", "Roots", "Leaves"]
table = ["use crate::frost::Month;", "", "#[derive(Clone, Copy, Debug, PartialEq, Eq)]", "pub enum Family {"]
table += ["    %s," % f for f in families]
table += ["}", "", "pub struct Plant {", "    pub name: &'static str,", "    pub family: Family,",
          "    pub sow_indoors: Option<Month>,", "    pub sow_outdoors: Month,", "    pub days_to_harvest: u16,",
          "    pub spacing_cm: u16,", "    pub companions: &'static [&'static str],", "}", "",
          "pub const PLANTS: &[Plant] = &["]
for plant in plants:
    a = rng.randrange(4)
    table += ["    Plant {", '        name: "%s",' % plant, "        family: Family::%s," % rng.choice(families),
              "        sow_indoors: %s," % ("Some(Month::%s)" % months[a] if rng.random() < 0.6 else "None"),
              "        sow_outdoors: Month::%s," % months[a + 2],
              "        days_to_harvest: %d," % rng.randrange(30, 120),
              "        spacing_cm: %d," % rng.choice([10, 15, 20, 30, 45, 60]),
              "        companions: &[%s]," % ", ".join('"%s"' % c for c in rng.sample(plants, 2)), "    },"]
table += ["];", "", "pub fn find(name: &str) -> Option<&'static Plant> {",
          "    PLANTS.iter().find(|plant| plant.name.eq_ignore_ascii_case(name))", "}", ""]
write(os.path.join(gp, "src", "plants.rs"), "\n".join(table))

frost = ["#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]", "pub enum Month {",
         "    Jan,", "    Feb,", "    Mar,", "    Apr,", "    May,", "    Jun,", "    Jul,", "    Aug,", "    Sep,",
         "    Oct,", "    Nov,", "    Dec,", "}", "", "pub struct FrostDates {", "    pub latitude: u8,",
         "    pub last_frost: (Month, u8),", "    pub first_frost: (Month, u8),", "}", "",
         "pub const TABLE: &[FrostDates] = &["]
for lat in range(35, 61):
    spring = (lat - 35) * 3
    autumn = 86 - (lat - 35) * 3
    frost.append("    FrostDates { latitude: %d, last_frost: (Month::%s, %d), first_frost: (Month::%s, %d) },"
                 % (lat, ["Mar", "Apr", "May"][spring // 30], spring % 30 + 1,
                    ["Sep", "Oct", "Nov"][autumn // 30], autumn % 30 + 1))
frost += ["];", "", "pub fn for_latitude(latitude: f64) -> &'static FrostDates {",
          "    let rounded = latitude.round().clamp(35.0, 60.0) as u8;",
          "    TABLE.iter().find(|dates| dates.latitude == rounded).unwrap_or(&TABLE[0])", "}", ""]
write(os.path.join(gp, "src", "frost.rs"), "\n".join(frost))

write(os.path.join(gp, "src", "plan.rs"), """use std::collections::BTreeMap;

use crate::beds::Bed;
use crate::frost::{FrostDates, Month};
use crate::plants::{Family, Plant, PLANTS};

pub struct Week {
    pub number: u32,
    pub sowings: Vec<Sowing>,
}

pub struct Sowing {
    pub bed: String,
    pub plant: &'static str,
    pub rows: u32,
}

impl std::fmt::Display for Week {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Week {}", self.number)?;
        for sowing in &self.sowings {
            writeln!(f, "  {:<12} {:<12} {} rows", sowing.bed, sowing.plant, sowing.rows)?;
        }
        Ok(())
    }
}

pub fn weeks(beds: &[Bed], frost: &FrostDates, count: u32) -> Vec<Week> {
    let mut used: BTreeMap<&str, Vec<Family>> = BTreeMap::new();
    for bed in beds {
        used.insert(&bed.name, bed.history.iter().filter_map(|name| family(name)).collect());
    }
    (1..=count)
        .map(|number| Week {
            number,
            sowings: beds
                .iter()
                .filter_map(|bed| {
                    let plant = candidate(&used[bed.name.as_str()], frost, number)?;
                    Some(Sowing {
                        bed: bed.name.clone(),
                        plant: plant.name,
                        rows: bed.width_cm / u32::from(plant.spacing_cm).max(1),
                    })
                })
                .collect(),
        })
        .collect()
}

fn candidate(used: &[Family], frost: &FrostDates, week: u32) -> Option<&'static Plant> {
    let month = month_of(frost.last_frost.0, week);
    PLANTS
        .iter()
        .filter(|plant| !used.contains(&plant.family))
        .filter(|plant| plant.sow_outdoors == month)
        .min_by_key(|plant| plant.days_to_harvest)
}

fn month_of(start: Month, week: u32) -> Month {
    const MONTHS: [Month; 12] = [
        Month::Jan, Month::Feb, Month::Mar, Month::Apr, Month::May, Month::Jun,
        Month::Jul, Month::Aug, Month::Sep, Month::Oct, Month::Nov, Month::Dec,
    ];
    let first = MONTHS.iter().position(|month| *month == start).unwrap_or(0);
    MONTHS[(first + (week as usize * 7) / 30) % 12]
}

fn family(name: &str) -> Option<Family> {
    match name {
        "alliums" => Some(Family::Alliums),
        "brassicas" => Some(Family::Brassicas),
        "cucurbits" => Some(Family::Cucurbits),
        "herbs" => Some(Family::Herbs),
        "legumes" => Some(Family::Legumes),
        "nightshades" => Some(Family::Nightshades),
        "roots" => Some(Family::Roots),
        "leaves" => Some(Family::Leaves),
        _ => None,
    }
}
""")

write(os.path.join(gp, "src", "beds.rs"), """use serde::Deserialize;

#[derive(Deserialize)]
pub struct Bed {
    pub name: String,
    pub width_cm: u32,
    pub length_cm: u32,
    #[serde(default)]
    pub sun: Sun,
    #[serde(default)]
    pub history: Vec<String>,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Sun {
    #[default]
    Full,
    Partial,
    Shade,
}

#[derive(Deserialize)]
struct Beds {
    #[serde(default)]
    bed: Vec<Bed>,
}

pub fn load(path: &str) -> Vec<Bed> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("garden-planner: cannot read {path}: {error}");
            return Vec::new();
        }
    };
    match toml::from_str::<Beds>(&text) {
        Ok(beds) => beds.bed,
        Err(error) => {
            eprintln!("garden-planner: {path}: {error}");
            Vec::new()
        }
    }
}
""")

guide = ["# Guide", "", "## Describing beds", "",
         "A bed has a name, a size, how much sun it gets, and a history of what grew there. The history lists plant families, oldest first, and is what crop rotation works from.",
         "", "## Reading the plan", "",
         "Each week lists what to sow in each bed and in how many rows. Weeks count from the last frost for your latitude.",
         "", "## Plants", ""]
for plant in plants:
    guide += ["### %s" % plant, "",
              "Sow %s from %s, %d cm apart. Good next to %s; keep away from %s." % (
                  plant.lower(), rng.choice(months), rng.choice([10, 15, 20, 30, 45, 60]),
                  rng.choice(plants).lower(), rng.choice(plants).lower()), ""]
write(os.path.join(gp, "docs", "guide.md"), "\n".join(guide))

changes = ["# Changelog", ""]
for version, items in [
        ("1.2.0", ["Add a frost-date table for the northern hemisphere.", "Show companion plants next to each bed.",
                   "Fix the row count of beds narrower than the plant spacing."]),
        ("1.1.2", ["Fix weeks being numbered from zero.", "Accept `sun = \"Full\"` in any case."]),
        ("1.1.1", ["Stop planting the same family in a bed two years running when the history is shorter than three seasons."]),
        ("1.1.0", ["Read beds from `beds.toml`.", "Add `--weeks` to limit the length of the plan.",
                   "Add courgette, pumpkin, and squash."]),
        ("1.0.1", ["Fix the spacing of leeks.", "Print the plan in the order of the beds in the file."]),
        ("1.0.0", ["First release."])]:
    changes += ["## %s" % version, ""] + ["- %s" % item for item in items] + [""]
write(os.path.join(gp, "CHANGELOG.md"), "\n".join(changes))

soil = ["date,bed,ph,nitrogen,phosphorus,potassium,organic_matter_pct"]
for month in range(3, 10):
    for bed in ["north", "south", "east", "herbs", "greenhouse"]:
        soil.append("2025-%02d-%02d,%s,%.1f,%s,%s,%s,%.1f" % (
            month, rng.randrange(1, 28), bed, rng.uniform(6.0, 7.4), rng.choice(["low", "medium", "high"]),
            rng.choice(["low", "medium", "high"]), rng.choice(["low", "medium", "high"]), rng.uniform(2.5, 6.5)))
write(os.path.join(root, "Downloads", "soil-test-2025.csv"), "\n".join(soil) + "\n")


def blob(path, head, size, seed):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(head + random.Random(seed).randbytes(size - len(head)))


blob(os.path.join(root, "Downloads", "seed-catalogue-2025.pdf"), b"%PDF-1.7\n", 6843127, 1)
blob(os.path.join(root, "Downloads", "allotment-rules.pdf"), b"%PDF-1.4\n", 187342, 2)
blob(os.path.join(root, "Downloads", "greenhouse-assembly.pdf"), b"%PDF-1.6\n", 2310588, 3)
blob(os.path.join(root, "Downloads", "frost-dates.xlsx"), b"PK\x03\x04", 48219, 4)
write(os.path.join(root, "Downloads", "bed-layout.svg"),
      '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 400">\n'
      + "".join('  <rect x="%d" y="%d" width="%d" height="%d" fill="none" stroke="#3a6b35"/>\n'
                % (rng.randrange(560), rng.randrange(360), rng.randrange(20, 120), rng.randrange(20, 90))
                for _ in range(60))
      + "</svg>\n")
PY

gp=$ROOT/garden-planner
chmod 755 "$gp/build.sh"
ln -s docs/contributing.md "$gp/CONTRIBUTING.md"

mkdir -p "$ROOT/Pictures" "$ROOT/backup/Pictures" "$ROOT/Downloads"
for png in "$work"/png/*.png; do
  name=$(basename "$png" .png)
  to_jpeg "$png" "$ROOT/Pictures/$name.jpg"
done

python3 -I - "$ROOT/Pictures" <<'PY'
import os
import random
import struct
import sys

folder = sys.argv[1]
rng = random.Random(5)
for name in sorted(os.listdir(folder)):
    if not name.endswith(".jpg"):
        continue
    path = os.path.join(folder, name)
    with open(path, "rb") as f:
        data = f.read()
    if data[:2] != b"\xff\xd8":
        sys.exit("%s is not a JPEG" % path)
    at = 2
    while data[at:at + 2] in (b"\xff\xe0", b"\xff\xe1"):
        at += 2 + struct.unpack(">H", data[at + 2:at + 4])[0]
    left = rng.randrange(1_700_000, 4_900_000) - len(data)
    pad = []
    while left > 4:
        size = min(65533, left - 4)
        pad.append(b"\xff\xfe" + struct.pack(">H", size + 2) + rng.randbytes(size))
        left -= size + 4
    with open(path, "wb") as f:
        f.write(data[:at] + b"".join(pad) + data[at:])
PY

stamp() { touch -h -t "$1" "${@:2}"; }

if tar --version 2>/dev/null | grep -q bsdtar; then
  tgz() { local out=$1; shift; COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata --uid 0 --gid 0 --uname root --gname root -czf "$out" "$@"; }
  tar_rename() { echo "-s|^$1|$2|"; }
else
  tgz() { local out=$1; shift; tar --owner=root:0 --group=root:0 -czf "$out" "$@"; }
  tar_rename() { echo "--transform=s|^$1|$2|"; }
fi

for pair in 08:07190942.17 09:07190943.02 10:07191115.48 11:07191756.31 12:07191852.09 13:07200621.40 \
  14:07201008.55 15:07201009.13 16:07201437.26 17:07210803.51 18:07211244.07 19:07211920.34; do
  stamp "2025${pair#*:}" "$ROOT/Pictures/IMG_04${pair%%:*}.jpg"
done
stamp 202508021930.05 "$ROOT/Pictures/map.png"

for n in 08 09 10 11 12 13; do
  cp -p "$ROOT/Pictures/IMG_04$n.jpg" "$ROOT/backup/Pictures/"
done
stamp 202508031015.42 "$ROOT/Pictures/IMG_0411.jpg"

stamp 202503021012.44 "$gp/.gitignore" "$gp/LICENSE"
stamp 202509141805.12 "$gp/Cargo.toml" "$gp/Cargo.lock"
stamp 202509141803.37 "$gp/CHANGELOG.md"
stamp 202509131147.09 "$gp/README.md"
stamp 202505110931.58 "$gp/build.sh"
stamp 202504060822.30 "$gp/docs/contributing.md" "$gp/docs/rotation.md"
stamp 202509121620.03 "$gp/docs/guide.md"
stamp 202509141758.40 "$gp/src/main.rs" "$gp/src/plan.rs"
stamp 202508301102.15 "$gp/src/beds.rs" "$gp/src/frost.rs"
stamp 202509061934.26 "$gp/src/plants.rs"
stamp 202506200915.27 "$gp/examples/beds.toml"
stamp 202504060822.30 "$gp/CONTRIBUTING.md"

stamp 202508021945.00 "$work"/extras/*
mkdir -p "$work/zip/2025/spring" "$work/zip/2025/summer"
i=1
for n in 08 09 10 11; do
  cp -p "$ROOT/Pictures/IMG_04$n.jpg" "$work/zip/2025/spring/IMG_030$i.jpg"
  i=$((i + 1))
done
i=2
for n in 12 14 16 17 19; do
  cp -p "$ROOT/Pictures/IMG_04$n.jpg" "$work/zip/2025/summer/IMG_035$i.jpg"
  i=$((i + 1))
done
(cd "$work/extras" && tgz "$work/zip/2025/extras.tar.gz" notes.txt packing-list.txt route.png sketch.png)
stamp 202508021950.00 "$work/zip/2025/extras.tar.gz"
stamp 202508021951.00 "$work/zip/2025/spring" "$work/zip/2025/summer" "$work/zip/2025"
(cd "$work/zip" && rm -f "$ROOT/Downloads/photos-2025.zip" && zip -q -X -r "$ROOT/Downloads/photos-2025.zip" 2025)

stamp 202509141758.40 "$gp/src" "$gp"
stamp 202509121620.03 "$gp/docs"
stamp 202506200915.27 "$gp/examples"
(cd "$ROOT" && tgz "$work/garden-planner-1.2.0.tar.gz" --exclude .gitignore \
  "$(tar_rename garden-planner garden-planner-1.2.0)" garden-planner)
mv "$work/garden-planner-1.2.0.tar.gz" "$ROOT/Downloads/"

stamp 202509141812.20 "$ROOT/Downloads/garden-planner-1.2.0.tar.gz"
stamp 202508042107.48 "$ROOT/Downloads/photos-2025.zip"
stamp 202509010844.02 "$ROOT/Downloads/soil-test-2025.csv"
stamp 202502181221.37 "$ROOT/Downloads/seed-catalogue-2025.pdf"
stamp 202411031609.50 "$ROOT/Downloads/allotment-rules.pdf"
stamp 202506281013.06 "$ROOT/Downloads/greenhouse-assembly.pdf"
stamp 202509081745.19 "$ROOT/Downloads/frost-dates.xlsx"
stamp 202503150902.44 "$ROOT/Downloads/bed-layout.svg"
stamp 202509010844.02 "$ROOT/Downloads/soil-test-2025.csv"
stamp 202508031015.00 "$ROOT/Pictures"
stamp 202507241210.00 "$ROOT/backup/Pictures" "$ROOT/backup"
stamp 202509141812.20 "$ROOT/Downloads"

echo "Sample home ready in $ROOT"
