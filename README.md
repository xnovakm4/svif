<p align="center"><img src="assets/icon.svg" width="112" alt="Svif icon"></p>
<h1 align="center">Svif</h1>
<p align="center">A fast, keyboard friendly image viewer for macOS, written in Rust.</p>
<p align="center">
  <a href="https://github.com/xnovakm4/svif/actions/workflows/ci.yml"><img src="https://github.com/xnovakm4/svif/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/xnovakm4/svif/releases/latest"><img src="https://img.shields.io/github/v/release/xnovakm4/svif" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

![Svif in full screen with all panels shown](docs/images/viewer.jpg)

Svif opens a photo over the whole screen at once, without the macOS full screen animation, and
prepares the neighbouring ones, so the next image is there when you press the key. Everything
else stays out of the way until you move the cursor to an edge.

## Features

- **Instant browsing.** Images are decoded ahead and drawn with Metal. The wheel, arrows or Space go on.
- **Panels at the edges.** Thumbnails, editing, photo information with a histogram, zoom. Pin those you like.
- **Browser.** Enter switches to a window with a folder tree, folders with previews and
  thumbnails of any size. Sort, filter and search there.
- **Editing.** Rotate, flip, straighten, crop (free, by ratio or to a common size in pixels) and resize. Light and colors
  with an instant preview: exposure, levels, curves, sharpness, noise and more. The result is saved as a copy.
- **History.** Changes and all their steps are remembered, also after a restart. A click goes back to any of them.
- **Retouching and drawing.** Healing and clone brushes, red eyes, pen, arrows, shapes, text, and space around the photo.
- **Sharing.** Slideshow, printing, copying the image and opening in another application.
- **Videos in photos.** Plays Live Photos with the video next to them and motion photos with the video inside.
- **Many formats.** JPEG, HEIC, PNG, WebP, AVIF, TIFF, RAW, PSD, SVG, PDF and more, see the [list](docs/usage.md#formats).
- **English and Czech.** Another language is [one text file](docs/translating.md).

| Browser | Crop |
|---|---|
| ![Folder tree and thumbnails](docs/images/browser.jpg) | ![Cropping to 4:3](docs/images/crop.jpg) |

## Install

You need a Mac with Apple silicon and macOS 14 or newer. So far Svif has been tested on macOS 26 only.

1. Download `Svif.zip` from the [latest release](https://github.com/xnovakm4/svif/releases/latest) and open it.
2. Open Svif. It is not notarized by Apple, so macOS blocks it the first time. Allow it in
   System Settings → Privacy & Security → Open Anyway.
3. In the Svif menu choose **Install…** (the menu is visible in the window, press Enter).

The same menu has **Check for Updates…** and **Open Files with Svif…**, where you choose the types
to open with a double click. Svif never changes these settings by itself.

Once a day an installed Svif asks GitHub whether there is a new version. It only offers it, nothing is downloaded or
installed until you agree. Turn it off in Settings → **Look for Updates Automatically**.

## The most useful keys

| Key | Action |
|---|---|
| ← →, wheel, Space | previous and next image |
| Click | whole image / 100% |
| Enter | full screen / window with thumbnails |
| C, R, L, M | crop, resize, rotate, flip |
| E | light and colors |
| J, N | retouch, draw |
| S, Shift+S | save a copy, copies of all changed photos |
| Z, U | discard changes, history of steps |
| P | play the video in the photo |
| Delete | move to Trash, asks first |
| ? | all keys |
| Esc | close a panel, then quit |

Everything else is in the [user guide](docs/usage.md).

## Build

```sh
git clone https://github.com/xnovakm4/svif.git
cd svif
scripts/bundle.sh     # creates dist/Svif.app
```

Rust and the Command Line Tools are enough, Xcode is not needed. More in [CONTRIBUTING.md](CONTRIBUTING.md)
and in the [description of the code](docs/architecture.md). What comes next is in [TODO.md](TODO.md).

## License

[MIT](LICENSE). The application contains the licenses of the libraries it uses in
`Contents/Resources/THIRD_PARTY_LICENSES.txt`.
