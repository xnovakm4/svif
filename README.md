<p align="center"><img src="assets/icon.svg" width="112" alt="Svif icon"></p>
<h1 align="center">Svif</h1>
<p align="center">A fast image viewer, browser and light photo editor for macOS, written in Rust.</p>
<p align="center">
  <a href="https://github.com/xnovakm4/svif/actions/workflows/ci.yml"><img src="https://github.com/xnovakm4/svif/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/xnovakm4/svif/releases/latest"><img src="https://img.shields.io/github/v/release/xnovakm4/svif" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

![Svif in full screen with all panels shown](docs/images/viewer.jpg)

Svif opens a photo over the whole screen at once, without the macOS full screen animation, and
prepares the neighbouring ones, so the next image is there when you press the key. Everything
else stays out of the way until you move the cursor to an edge.

It is made for going through folders of photos: look, compare, delete, crop, fix the light, remove a spot, add an arrow, and
save a copy. Editing leaves the original as it was unless you choose to save over it, and your changes can be taken back,
even after a restart.

## Features

**Viewing**

- Neighbouring images are decoded ahead and drawn with Metal
- Wheel, arrows, Space or a swipe to browse, zoom to the cursor, one click for 100%
- Zoom and position can be kept for the next images, to compare details
- Panels at the edges of the screen: thumbnails, editing, information, zoom. Any of them can be pinned
- Details over the photo, and a panel with a histogram, camera, exposure, lens and place
- Slideshow
- Videos in photos with sound: Live Photos, Google and Samsung motion photos
- Videos among the photos: MP4, MOV, MKV, AVI, WebM, WMV and others, played with FFmpeg
- Music and recordings: MP3, M4A, FLAC, WAV, AIFF, Ogg, Opus, WMA, with covers, shown when asked for

**Browsing folders**

- Window with a folder tree, folders with previews and thumbnails with adjustable size
- Thumbnails are kept on the disk, a folder seen before shows at once
- Sorting by name, date, size or type, filter by kind, search by name
- Starts in the last folder, in Pictures or in a folder you choose
- Dots mark photos with unsaved changes, and one command saves copies of all of them
- Moving photos to the Trash, with a confirmation first and undo while Svif is running

**Editing**

- Crop freely, by ratio or to a common size in pixels, resize, rotate, flip, straighten
- Exposure, contrast, highlights, shadows, temperature, tint, saturation, vibrance, levels and curves
- Sharpness, blur, noise reduction, black and white, sepia, negative and automatic improvement
- Healing brush, clone brush and red-eye removal
- Pen, lines, arrows, shapes and text that stay movable until a copy is saved
- Space around the photo in a chosen color
- History of the last 500 steps of every photo, click any of them to go back to it. Unsaved changes are remembered after quitting,
  also when the photo is renamed, moved to another disk or restored from a backup
- Copies as JPEG, PNG, HEIC or TIFF, with the date, camera and place kept

**Working with the rest of the Mac**

- JPEG, HEIC, PNG, WebP, AVIF, JPEG XL, TIFF, GIF, PSD, RAW of most cameras, SVG, PDF and more, see
  [all formats](docs/usage.md#formats)
- Printing, copying the file or the image itself, opening in another application
- Installs and updates itself, only when you agree
- No account and no tracking. The network is used [only for updates](docs/usage.md#privacy)
- English and Czech, another language is [one text file](docs/translating.md)

| Browser with changed photos marked | Light and colors, history of steps |
|---|---|
| ![Folder tree and thumbnails, four photos have an orange dot](docs/images/browser.jpg) | ![Panel with sliders and a curve, list of steps on the left](docs/images/light.jpg) |
| **Crop** | **Drawing** |
| ![Cropping to 4:3](docs/images/crop.jpg) | ![An arrow, a circle and a text over the photo](docs/images/drawing.jpg) |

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

Rust and the Command Line Tools are enough, Xcode is not needed. The first build downloads the source of FFmpeg from
ffmpeg.org and builds its libraries, which takes about a minute. More in [CONTRIBUTING.md](CONTRIBUTING.md)
and in the [description of the code](docs/architecture.md). What comes next is in [TODO.md](TODO.md).

## License

[MIT](LICENSE). The application contains the licenses of the libraries it uses in
`Contents/Resources/THIRD_PARTY_LICENSES.txt`.

Svif uses libraries of the [FFmpeg](https://ffmpeg.org) project under the
[LGPLv2.1](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html). They are separate files in the application, their
source is attached to every [release](https://github.com/xnovakm4/svif/releases), and you can replace them with your
own build: [docs/ffmpeg.md](docs/ffmpeg.md).
