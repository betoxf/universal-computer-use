#!/bin/bash
# Cuts the notch pictures the README's pages use out of the notch app's own preview sheet.
#   ucu/assets/readme/src/notch-shots.sh
# It builds ucu-island from this checkout into a temporary folder and runs `render-preview`, which draws every
# state of the notch into a picture file and puts nothing on the screen. One sample text is changed in the copy
# it builds, so the account question names the same site as the touch prompt. The cuts go to shots/, which git
# ignores: run this before render.sh when shots/ is empty or the notch app's look has changed.
# It needs swiftc and ImageMagick's `magick`.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
source_file="$here/../../../native/ucu-island.swift"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

sed 's/badge: "app.company.test",/badge: "github.com",/' "$source_file" > "$work/ucu-island.swift"
grep -q 'title: "Which account?", badge: "github.com",' "$work/ucu-island.swift" \
  || { echo "the account question's sample text has moved: update the sed line" >&2; exit 1; }
swiftc -O "$work/ucu-island.swift" -o "$work/ucu-island" 2>/dev/null
UCU_ACCOUNTS_PATH="$work/accounts.json" "$work/ucu-island" render-preview "$work/sheet.png" >/dev/null

# The sheet is 948 points wide at two pixels a point. Each card starts with a 46-point caption, then the top of a
# screen with the notch in its middle. A cut is 582 points wide around the notch, which leaves out the menu bar's
# words, and starts at the screen's top edge.
#        name          card top  height
cuts="  cursors            24      60
        preview           166     358
        touch-ready      1298      74
        touch-signing    1442      74
        touch-done       1586      74
        approve          2018     114
        login            2346     302
        permissions      2714     280
        accounts         3072     212"

mkdir -p "$here/shots"
echo "$cuts" | while read -r name top height; do
  magick "$work/sheet.png" -crop "1164x$((height * 2))+366+$(((top + 46) * 2))" +repage "$here/shots/$name.png"
  echo "$here/shots/$name.png"
done
