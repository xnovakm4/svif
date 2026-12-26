# Contributing

Bug reports, ideas, translations and code are welcome. For a bigger change, please open an issue first, so we can agree
on it before you spend time.

## Translations

One text file, no programming. See [docs/translating.md](docs/translating.md).

## Code

You need a Mac with Apple silicon, the Command Line Tools (`xcode-select --install`) and a current stable
[Rust](https://rustup.rs).

```sh
cargo run --release -p svif -- photo.jpg   # run
cargo test --workspace                     # test
cargo clippy --workspace --all-targets --features svif/selftest
cargo fmt --all
scripts/check.sh                           # all checks and the application
scripts/bundle.sh                          # create dist/Svif.app
scripts/install.sh                         # the same and move it to ~/Applications
```

The first build needs `scripts/ffmpeg.sh` (the scripts above run it): it downloads the source of FFmpeg and builds the
libraries that play videos, see [docs/ffmpeg.md](docs/ffmpeg.md). Code of Svif must not be copied from FFmpeg, and
FFmpeg must stay a set of separate libraries built without GPL parts.

Please run `scripts/check.sh` before a pull request. To have it run by itself before every push:

```sh
git config core.hooksPath .githooks
```

[docs/architecture.md](docs/architecture.md) explains
where things are.

### Test of the whole application

The self test controls the real application with synthetic events. It never moves the real cursor. With
`SVIF_HIDDEN` it runs under the desktop, so you can work meanwhile. `SVIF_OUT` gets screenshots.

```sh
cargo build --profile selftest -p svif --features selftest
SVIF_HIDDEN=1 SVIF_PART=grid SVIF_SELFTEST=/path/photo.jpg SVIF_CONFIG=/tmp/svif.txt SVIF_OUT=/tmp target/selftest/svif
```

Parts: `panels`, `browse`, `zoom`, `formats`, `many`, `window`, `grid`, `folders` (needs subfolders), `video`, `dialogs`, `edit` (saves a file next to
the photo) and `files` (**deletes files in the folder**, use a copy). `formats` goes
through `SVIF_COUNT` files of the folder, one by default. `SVIF_LANGUAGE=cs` chooses the language.

The pictures in the README come from the part `pictures`. `scripts/pictures.sh` takes them again from a folder of photos made
for it, never from private ones.

### Signing

Without a certificate the application gets an ad-hoc signature. macOS may then ask for access to folders again after
each build. To avoid it, create a code signing certificate named `Svif Local Signing` in Keychain Access, the
script finds it.

Releases are signed with the certificate in `scripts/publisher.txt`. `scripts/release.sh` stops without it, and installed
copies refuse updates signed by anybody else. Without its key nobody can publish an update that they accept, so it has to be
backed up. A fork needs its own certificate, and its hash in that file.

## Releasing

1. Raise `version` in `Cargo.toml` and describe the changes in `CHANGELOG.md`.
2. Commit and push.
3. Run `scripts/release.sh`. It checks and builds everything on your computer and uploads the result. Installed copies find the new version with **Check for Updates…**.
