#!/usr/bin/env bash
# Takes the screenshots of the README on macOS. For each scene it starts wafu
# in the sample home, types the keys of the scene, saves a picture of the
# window to docs/images, and quits.
# Usage: [ROOT=dir] [KEY_DELAY=seconds] [SETTLE=seconds] shoot.sh [SCENE...]
#   SCENE:     main | rename | preview (default: all of them)
#   ROOT:      the sample home made by setup.sh (default: /Users/iorate)
#   KEY_DELAY: the pause after each key (default: 0.3)
#   SETTLE:    the pause before the picture is taken (default: 2)
# The application that runs this script needs the permissions to control the
# computer (Accessibility) and to record the screen. Keep your hands off the
# keyboard while it runs. The pictures show the version of the working tree.
# Those in the README are twice the size of the window in pixels because they
# come from a Retina display.
set -euo pipefail

die() { echo "shoot.sh: $*" >&2; exit 1; }

kit=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$kit/../.." && pwd)
root=${ROOT:-/Users/iorate}
case $root in
  /*) ;;
  *) root=$(pwd)/$root ;;
esac
root=${root%/}
key_delay=${KEY_DELAY:-0.3}
settle=${SETTLE:-2}

enter='key code 36'
esc='key code 53'
# Key code 102 is the Eisu key, which puts a Japanese input method into its
# Latin mode. wafu turns the input method on only while a text field is open,
# and the mode has been seen to go back to Japanese between two fields, so the
# key follows every key that opens a field. Without it the text typed into the
# field turns into a composition.
eisu='key code 102'
find='keystroke "f"'
# Space by its key code: with a Japanese input method, keystroke " " switched
# the input mode and never reached wafu, so nothing got marked.
mark='key code 49'
# Shift and Ctrl sent by System Events do not reach wafu, neither given with
# "using" nor held down as keys of their own: Shift+I arrived as I and
# Ctrl+Shift+R as R, which run other commands. So a step that starts with
# "chord" goes through chord.swift instead: a key code, then the modifiers.
calculate_size='chord 34 shift'
rename_template='chord 15 control shift'
quit='chord 12 shift'

scenes=("$@")
[ $# -gt 0 ] || scenes=(main rename preview)
for scene in "${scenes[@]}"; do
  case $scene in
    main|rename|preview) ;;
    *) die "usage: shoot.sh [main|rename|preview]..." ;;
  esac
done

[ -f "$root/.wafu-readme-demo" ] || die "$root has no sample home; run setup.sh first"

cargo build --release --quiet -p wafu --manifest-path "$repo/Cargo.toml"
bin=${CARGO_TARGET_DIR:-$repo/target}/release/wafu
[ -x "$bin" ] || die "no binary at $bin"

pid=
light_before=
work=$(mktemp -d "${TMPDIR:-/tmp}/wafu-readme.XXXXXX")
cleanup() {
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
    kill "$pid"
  fi
  if [ -n "$light_before" ]; then
    dark_mode false || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT

dark_mode() {
  osascript -e "tell application \"System Events\" to tell appearance preferences to set dark mode to $1"
}

# The pictures are dark, and the title bar follows the appearance of the OS,
# not a setting of wafu. Setting it back to light afterwards is enough for an
# appearance of Auto too: the switch leaves that setting on.
if [ "$(osascript -e 'tell application "System Events" to tell appearance preferences to get dark mode')" = false ]; then
  light_before=1
  dark_mode true
fi

# An empty configuration of its own keeps the settings of the user out of the
# pictures.
: > "$work/config.toml"

# Each key goes to whatever application is in front, so a window that takes
# the focus halfway would be typed into. The check before every key stops that.
send() {
  local step words script=
  for step in "$@"; do
    case $step in
      chord\ *)
        flush "$script"
        script=
        read -r -a words <<<"${step#chord }"
        swift "$kit/chord.swift" "$pid" "${words[@]}"
        sleep "$key_delay"
        ;;
      *)
        script+="
if unix id of (first process whose frontmost is true) is not $pid then error \"the wafu window is not in front\"
$step
delay $key_delay"
        ;;
    esac
  done
  flush "$script"
}

flush() {
  if [ -n "$1" ]; then
    osascript -e "tell application \"System Events\"$1
end tell" >/dev/null
  fi
}

shoot() {
  local scene=$1 left right window
  local -a keys leave
  case $scene in
    main)
      left=$root/garden-planner
      right=$root/Downloads
      keys=(
        "$find" "$eisu" 'keystroke "docs"' "$enter" "$calculate_size"
        "$find" "$eisu" 'keystroke "src"' "$enter" "$calculate_size"
        "$find" "$eisu" 'keystroke "cargo.t"' "$enter" "$mark"
        "$find" "$eisu" 'keystroke "changelog"' "$enter" "$mark"
        "$find" "$eisu" 'keystroke "license"' "$enter" "$mark"
        "$find" "$eisu" 'keystroke "readme"' "$enter"
      )
      leave=("$quit")
      ;;
    rename)
      left=$root/Pictures
      right=$root/backup/Pictures
      keys=(
        'keystroke "@"' "$eisu" 'keystroke "*.jpg"' "$enter"
        "$rename_template" "$eisu" 'keystroke "kyoto_{001}"'
      )
      leave=("$esc" "$quit")
      ;;
    preview)
      left=$root/Pictures/IMG_0412.jpg
      right=$root/backup/Pictures
      keys=("$enter")
      leave=("$esc" "$quit")
      ;;
  esac

  # The size of the window comes from a state file. --inherit reads one without
  # touching the state file of the user, and deletes it, so each scene gets a
  # new one.
  cat > "$work/state.toml" <<'EOF'
[window]
width = 960
height = 640
EOF

  (cd "$root" && exec "$bin" --config "$work/config.toml" --inherit "$work/state.toml" "$left" "$right") &
  pid=$!
  window=$(swift "$kit/window-id.swift" "$pid") || die "wafu ended without showing a window"

  # Started from a terminal, wafu opens behind it, and a window that is not in
  # front has a dimmed title bar.
  osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $pid) to true"
  sleep "$settle"
  send "${keys[@]}"
  sleep "$settle"

  screencapture -o -x -l"$window" "$repo/docs/images/$scene.png"

  send "${leave[@]}"
  wait "$pid"
  pid=
  echo "Saved docs/images/$scene.png"
}

for scene in "${scenes[@]}"; do
  shoot "$scene"
done
