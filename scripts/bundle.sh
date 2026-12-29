#!/bin/zsh
# Builds dist/Svif.app, or Svif.app in the folder from $SVIF_DIST. Nothing outside of this project is touched.
#
# Signing: a certificate named "Svif Local Signing" (or $SVIF_SIGN_IDENTITY) from the Keychain
# when there is one, otherwise an ad-hoc signature with a requirement that stays the same.
set -euo pipefail
cd "${0:A:h}/.."
id=$(plutil -extract CFBundleIdentifier raw scripts/Info.plist)
version=$(awk -F'"' '/^version/ { print $2; exit }' Cargo.toml)

# Without this the program would contain paths from the computer it was built on.
export RUSTFLAGS="--remap-path-prefix=$HOME=/build"
# The libraries that play videos, see docs/ffmpeg.md.
scripts/ffmpeg.sh
ffmpeg=$PWD/target/ffmpeg/prefix
cargo build --release -p svif

app=${SVIF_DIST:-$PWD/dist}/Svif.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/Frameworks"
cp target/release/svif "$app/Contents/MacOS/svif"
# A build for this computer also looks for the libraries where they were built.
install_name_tool -delete_rpath "$ffmpeg/lib" "$app/Contents/MacOS/svif" 2> /dev/null
if grep -qaF "$HOME" "$app/Contents/MacOS/svif"; then
  print -u2 "The program contains paths from this computer."
  exit 1
fi

# FFmpeg under the LGPL: its libraries stay separate files that anybody can replace, with
# their license and the way they were built next to them.
needed=($(otool -L "$app/Contents/MacOS/svif" | awk '$1 ~ /^@rpath\/lib/ { sub("@rpath/", "", $1); print $1 }'))
if (( $#needed != 5 )); then
  print -u2 "The program should use five libraries of FFmpeg, it uses: $needed"
  exit 1
fi
for f in $needed; do
  cp "$ffmpeg/lib/$f" "$app/Contents/Frameworks/$f"
  if ! grep -qaF "license: LGPL version 2.1 or later" "$app/Contents/Frameworks/$f"; then
    print -u2 "$f is not under the LGPL v2.1 or later."
    exit 1
  fi
done
notes=$app/Contents/Resources/FFmpeg
mkdir -p "$notes"
cp "$ffmpeg/COPYING.LGPLv2.1" "$ffmpeg/LICENSE.md" ffmpeg/lgpl.patch scripts/ffmpeg.sh "$notes/"
{
  print -r -- "Svif plays videos with libraries of the FFmpeg project (https://ffmpeg.org), which are"
  print -r -- "licensed under the GNU Lesser General Public License, version 2.1 or later. Its text"
  print -r -- "is in COPYING.LGPLv2.1 next to this file, more about the licenses of FFmpeg in LICENSE.md."
  print -r -- "Svif itself is under the MIT license and only calls these libraries."
  print
  print -r -- "The libraries are in Contents/Frameworks of the application:"
  print -r -- "  $needed"
  print
  print -r -- "Source: $(scripts/ffmpeg.sh --source-name)"
  print -r -- "SHA-256: $(scripts/ffmpeg.sh --sha)"
  print -r -- "from https://ffmpeg.org/releases/, changed by Svif with lgpl.patch (next to this file,"
  print -r -- "it leaves out three files of FFmpeg that are under the GPL). The same source, the patch"
  print -r -- "and the script that builds them (ffmpeg.sh) are attached to every release at"
  print -r -- "https://github.com/xnovakm4/svif/releases"
  print -r -- "To build them, put ffmpeg.sh and lgpl.patch into an empty folder and run: zsh ffmpeg.sh"
  print -r -- "The libraries are then in target/ffmpeg/prefix/lib of that folder."
  print
  print -r -- "Built with:"
  print -r -- "  $(scripts/ffmpeg.sh --configure)"
  print
  print -r -- "You may replace the libraries with your own build of the same version of FFmpeg: put"
  print -r -- "files of the same names into Contents/Frameworks and sign them and the application again,"
  print -r -- "  codesign --force --sign - Svif.app/Contents/Frameworks/*.dylib"
  print -r -- "  codesign --force --sign - Svif.app"
  print -r -- "An update of Svif brings its own libraries again."
  print
  print -r -- "FFmpeg contains code of the Independent JPEG Group: this software is based in part on"
  print -r -- "the work of the Independent JPEG Group."
} > "$notes/README.txt"
sed -e "s/@VERSION@/$version/" -e "s/@BUILD@/$(date +%Y%m%d%H%M)/" scripts/Info.plist > "$app/Contents/Info.plist"
# Languages: questions of the system in each of them, and a list for System Settings.
plutil -remove CFBundleLocalizations "$app/Contents/Info.plist"
plutil -insert CFBundleLocalizations -array "$app/Contents/Info.plist"
for f in locales/*.txt; do
  code=${f:t:r}
  plutil -insert CFBundleLocalizations -string "$code" -append "$app/Contents/Info.plist"
  mkdir -p "$app/Contents/Resources/$code.lproj"
  sed -nE 's/"/\\"/g; s/^(NS[A-Za-z]+) *= *(.*)$/"\1" = "\2";/p' "$f" > "$app/Contents/Resources/$code.lproj/InfoPlist.strings"
  plutil -lint -s "$app/Contents/Resources/$code.lproj/InfoPlist.strings"
done
plutil -lint -s "$app/Contents/Info.plist"
cp LICENSE "$app/Contents/Resources/LICENSE.txt"
{
  scripts/licenses.py
  print "\n================================================================================"
  print "FFmpeg $(scripts/ffmpeg.sh --version)\n"
  print "The libraries in Contents/Frameworks are from the FFmpeg project, under the GNU Lesser"
  print "General Public License, version 2.1 or later. Its text, the source and the way they"
  print "were built are in Contents/Resources/FFmpeg of the application.\n"
  print "This software is based in part on the work of the Independent JPEG Group."
} > "$app/Contents/Resources/THIRD_PARTY_LICENSES.txt"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
set=$tmp/Svif.iconset
mkdir "$set"
for n in 16 32 128 256 512; do
  sips -s format png -z $n $n assets/icon.svg --out "$set/icon_${n}x${n}.png" > /dev/null
  sips -s format png -z $((n * 2)) $((n * 2)) assets/icon.svg --out "$set/icon_${n}x${n}@2x.png" > /dev/null
done
iconutil -c icns "$set" -o "$app/Contents/Resources/Svif.icns"

name=${SVIF_SIGN_IDENTITY:-Svif Local Signing}
hash=$(security find-identity -p codesigning | awk -v n="\"$name\"" 'index($0, n) { print $2; exit }')
# The libraries first, the application seals them. The hardened runtime keeps libraries named in
# the environment out of the application. Libraries signed by somebody else stay allowed, the
# LGPL lets everybody replace FFmpeg.
if [[ -n $hash ]]; then
  codesign --force --sign "$hash" --options runtime --timestamp=none "$app"/Contents/Frameworks/*.dylib
  codesign --force --sign "$hash" --options runtime --entitlements scripts/entitlements.plist \
    --identifier "$id" --timestamp=none "$app"
else
  print "There is no certificate \"$name\" in the Keychain, using an ad-hoc signature."
  codesign --force --sign - --options runtime "$app"/Contents/Frameworks/*.dylib
  codesign --force --sign - --options runtime --entitlements scripts/entitlements.plist \
    --identifier "$id" -r="designated => identifier \"$id\"" "$app"
fi
codesign --verify --strict --deep "$app"
# It starts with the libraries from the bundle and they are the ones under the LGPL.
if [[ $("$app/Contents/MacOS/svif" --ffmpeg) != *"LGPL version 2.1 or later"* ]]; then
  print -u2 "The application does not find its FFmpeg libraries."
  exit 1
fi
print "Done: $app"
