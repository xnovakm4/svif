#!/bin/zsh
# Everything that has to pass before the code leaves this computer: formatting, Clippy, tests
# and the finished application. GitHub Actions runs the same script.
set -euo pipefail
cd "${0:A:h}/.."
step() { print -P "%B==> $1%b" }

step "Formatting"
cargo fmt --all --check
step "Paths of this computer"
if git grep -nF "$HOME/"; then
  print -u2 "Remove the paths above, the repository is public."
  exit 1
fi
step "FFmpeg"
scripts/ffmpeg.sh
step "Clippy"
cargo clippy --locked --workspace --all-targets --features svif/selftest -- -D warnings
cargo clippy --locked --workspace --all-targets -- -D warnings
step "Tests"
cargo test --locked --workspace
step "Application"
# Not into dist: Finder would offer a second Svif next to the installed one.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# Nobody uses this one, so macOS does not have to ask for the key of the certificate.
SVIF_DIST=$tmp SVIF_SIGN_IDENTITY=none scripts/bundle.sh
print -P "%BAll checks passed.%b"
