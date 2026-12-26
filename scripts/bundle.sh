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
cargo build --release -p svif
if grep -qaF "$HOME" target/release/svif; then
  print -u2 "The program contains paths from this computer."
  exit 1
fi

app=${SVIF_DIST:-$PWD/dist}/Svif.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/svif "$app/Contents/MacOS/svif"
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
scripts/licenses.py > "$app/Contents/Resources/THIRD_PARTY_LICENSES.txt"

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
if [[ -n $hash ]]; then
  codesign --force --sign "$hash" --identifier "$id" --timestamp=none "$app"
else
  print "There is no certificate \"$name\" in the Keychain, using an ad-hoc signature."
  codesign --force --sign - --identifier "$id" -r="designated => identifier \"$id\"" "$app"
fi
codesign --verify --strict "$app"
print "Done: $app"
