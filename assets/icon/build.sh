#!/usr/bin/env bash
# Regenerates every app icon from cell.txt. Needs a C++17 compiler, pkg-config, Cairo,
# ImageMagick and DejaVu Sans Mono Bold.
set -euo pipefail
cd "$(dirname "$0")"
here="$PWD"
res="$here/../../app/android/res"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

c++ -O2 -std=c++17 render.cpp $(pkg-config --cflags --libs cairo) -o "$work/render"
cp cell.txt "$work/"
(cd "$work" && ./render)

convert "$work/icon.png" -resize 1024x1024 -strip "$here/../icon-1024.png"
while read -r density legacy adaptive; do
  dir="$res/mipmap-$density"
  mkdir -p "$dir"
  convert "$work/bleed.png" -resize "${adaptive}x${adaptive}" -alpha off -strip "$dir/ic_launcher_foreground.png"
  # The legacy icon is the central 72dp of the 108dp adaptive canvas.
  convert "$work/bleed.png" -gravity center -crop 1366x1366+0+0 +repage \
    -resize "${legacy}x${legacy}" -alpha off -strip "$dir/ic_launcher.png"
done <<'SIZES'
mdpi 48 108
hdpi 72 162
xhdpi 96 216
xxhdpi 144 324
xxxhdpi 192 432
SIZES
