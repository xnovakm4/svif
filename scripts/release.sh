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
# Also builds the application. Nothing waits for GitHub.
scripts/check.sh
rm -f dist/Svif.zip
ditto -c -k --keepParent dist/Svif.app dist/Svif.zip
gh release create "v$version" dist/Svif.zip --target "$(git rev-parse HEAD)" --title "Svif $version" --notes "$notes"
