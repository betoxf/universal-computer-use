#!/bin/bash
# Draws the README's pictures from the pages in this folder, once light and once dark, at two pixels per point.
#   ucu/assets/readme/src/render.sh            every picture
#   ucu/assets/readme/src/render.sh hero       one of them
# The sign-in and notch pages show cuts of the notch app's own preview: run notch-shots.sh first when shots/ is empty.
# It needs Google Chrome, which it runs headless with a profile of its own.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="$(dirname "$here")"
chrome="${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
profile="$(mktemp -d)"
trap 'rm -rf "$profile"' EXIT

size() {
  case "$1" in
    hero) echo "1100,560" ;;
    how-it-works) echo "1100,470" ;;
    sign-in) echo "1100,620" ;;
    notch) echo "1100,772" ;;
    *) echo "unknown picture: $1" >&2; exit 1 ;;
  esac
}

names=("$@")
[ ${#names[@]} -gt 0 ] || names=(hero how-it-works sign-in notch)
for name in "${names[@]}"; do
  for theme in light dark; do
    "$chrome" --headless=new --disable-gpu --hide-scrollbars --user-data-dir="$profile" \
      --force-device-scale-factor=2 --default-background-color=00000000 --window-size="$(size "$name")" \
      --screenshot="$out/$name-$theme.png" "file://$here/$name.html?$theme" >/dev/null 2>&1
    echo "$out/$name-$theme.png"
  done
done
