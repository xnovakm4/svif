#!/bin/zsh
# Builds the version from Cargo.toml and publishes it as a GitHub release for the updates.
set -euo pipefail
cd "${0:A:h}/.."
version=$(awk -F'"' '/^version/ { print $2; exit }' Cargo.toml)
if [[ -n $(git status --porcelain) ]]; then
  print -u2 "Commit your changes first."
  exit 1
fi
git fetch -q origin
if [[ $(git rev-parse HEAD) != $(git rev-parse origin/main) ]]; then
  print -u2 "Push your changes to GitHub first."
  exit 1
fi
# The part of the changelog that belongs to this version.
notes=$(awk -v v="## $version" 'index($0, v) == 1 { on = 1; next } /^## / { on = 0 } on' CHANGELOG.md)
if [[ -z ${notes//[[:space:]]/} ]]; then
  print -u2 "Describe version $version in CHANGELOG.md first."
  exit 1
fi
# Everything happens on this computer, nothing waits for GitHub.
head=$(git rev-parse HEAD)
scripts/check.sh
scripts/bundle.sh
# Installed copies refuse an update that somebody else signed, or nobody.
if ! codesign --verify --strict --deep -R="$(<scripts/publisher.txt)" dist/Svif.app; then
  print -u2 "The application is not signed with the certificate of releases, see CONTRIBUTING.md."
  exit 1
fi
if [[ -n $(git status --porcelain) || $(git rev-parse HEAD) != $head ]]; then
  print -u2 "The files changed during the checks. Run it again."
  exit 1
fi
rm -f dist/Svif.zip
ditto -c -k --keepParent dist/Svif.app dist/Svif.zip
# The LGPL: whoever gets the libraries of FFmpeg gets their exact source from the same place.
source=$(scripts/ffmpeg.sh --source)
if [[ $(shasum -a 256 "$source" | cut -d' ' -f1) != $(scripts/ffmpeg.sh --sha) ]]; then
  print -u2 "The source of FFmpeg is not the one the libraries were built from."
  exit 1
fi
mkdir -p dist
cp ffmpeg/lgpl.patch dist/ffmpeg-lgpl.patch
cp scripts/ffmpeg.sh dist/ffmpeg-build.sh
notes+=$'\n\n'"Svif uses libraries of the [FFmpeg](https://ffmpeg.org) project under the LGPLv2.1. Their source (\`${source:t}\`), the change made to it (\`ffmpeg-lgpl.patch\`) and the script that builds them (\`ffmpeg-build.sh\`; put it with the patch into an empty folder and run \`zsh ffmpeg-build.sh\`) are attached below, more in [docs/ffmpeg.md](https://github.com/xnovakm4/svif/blob/main/docs/ffmpeg.md)."
gh release create "v$version" dist/Svif.zip "$source" dist/ffmpeg-lgpl.patch dist/ffmpeg-build.sh --target "$head" --title "Svif $version" --notes "$notes"
