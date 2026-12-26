#!/bin/zsh
# Takes the pictures for the README again, without showing anything on the screen.
# Usage: scripts/pictures.sh /path/Pictures/Mountains/03\ Sunset.jpg
# SVIF_SCREEN chooses the display, 0 is the first one. Use a display with common proportions.
# Use only pictures made for this. They will be public, and so will the names of the folders.
set -euo pipefail
file=${1:?a photo in a folder with at least nine}
file=${file:A}
cd "${0:A:h}/.."
cargo build -q --locked --profile selftest -p svif --features selftest
out=$(mktemp -d)
out=${out:A}
trap 'rm -rf $out' EXIT
# A copy in a home folder of its own, so that no real path is in the pictures.
mkdir $out/home
cp -Rp ${file:h:h} $out/home/Pictures
file=$out/home/Pictures/${file:h:t}/${file:t}
CFFIXED_USER_HOME=$out/home HOME=$out/home \
SVIF_HIDDEN=1 SVIF_LANGUAGE=en SVIF_PART=pictures SVIF_SELFTEST=$file SVIF_ROOT=$out/home/Pictures \
  SVIF_SCREEN=${SVIF_SCREEN:-0} SVIF_CONFIG=$out/config/settings.txt SVIF_OUT=$out target/selftest/svif
for name in viewer browser light crop drawing; do
  sips -s format jpeg -s formatOptions 82 -m "/System/Library/ColorSync/Profiles/sRGB Profile.icc" \
    --resampleWidth 1300 $out/$name.png --out docs/images/$name.jpg >/dev/null
done
