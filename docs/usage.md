# User guide

## Opening

Use Open With in Finder, press Cmd+O, or drop an image or a folder on Svif. One image opens with its whole folder,
several images opened together make their own list.

## Browsing

| Input | Action |
|---|---|
| ← → | previous and next image, pan when zoomed in |
| Space, PgDn, PgUp | always next, previous |
| Home, End | first, last |
| Wheel | one notch is one image |
| Click | switches between the whole image and 100% at that place |
| Hold | 100% as long as you hold the button |
| Drag | pan |
| Cmd + wheel, or right button + wheel | zoom to the cursor |
| + − | zoom in and out |
| A, B, V | 100%, whole image, fill the screen |
| K | keeps zoom and position for the next images |
| D | details over the photo |
| I | information panel |

Images smaller than the screen are shown at 200% instead of 100%.

A trackpad zooms with a pinch, and a swipe goes to the next image.

## Panels

Move the cursor to an edge of the screen: thumbnails are at the top, editing on the left, information
on the right and controls at the bottom. Keys 1 to 4 pin them in this order, 0 hides or shows all.

## Window with folders

Enter switches between the full screen and a window, G switches the window between thumbnails and one
photo. The slider, + and −, Cmd + wheel or a pinch change the size of thumbnails. Arrows move
among them, PgDn and PgUp by a page. Enter, Space or a double click opens the photo in full screen.

## Editing

Svif never changes the original, unless you choose its name when saving. Changes that are not saved are
listed in orange over the photo.

| Key | Action |
|---|---|
| L, Shift+L | rotate left, right |
| C | crop |
| R | resize |
| S | save a copy, `photo_edit.jpg` is offered |
| Z | discard changes |

While cropping, keys 1 to 8 choose the ratio (1 is free) and 9 opens a menu of common sizes, such as
1920 × 1080 pixels. X turns the rectangle, arrows
move it (with Shift faster), Enter crops and Esc cancels.

Copies can be saved as JPEG, PNG, HEIC and TIFF. The date, camera and place are kept.

## Files

Delete moves the photo to the Trash, after a question. Cmd+Z brings it back while Svif is running.
Cmd+C copies it and Cmd+Shift+R shows it in Finder.

F and Cmd+W only hide Svif, the next photo then opens faster. Esc closes a panel and then quits.

## Formats

- **Images:** JPEG, PNG, HEIC, HEIF, AVIF, TIFF, WebP, GIF (first frame), BMP, JPEG XL, JPEG 2000, MPO, PSD, TGA, ICO,
  ICNS, EXR, HDR
- **RAW:** DNG, CR2, CR3, CRW, NEF, NRW, ARW, SRF, SR2, RAF, ORF, RW2, PEF, SRW, RWL, 3FR, FFF, IIQ, ERF, MRW, DCR,
  MOS. macOS has to know the camera.
- **Drawings:** SVG, SVGZ, PDF (first page) and AI saved with a PDF inside. They are drawn on white.
- **Videos in photos:** a `.mov` or `.mp4` of the same name next to the photo, Google Motion Photos and Samsung
  motion photos.

## Settings

The most common ones, including the language, are in the menu under the right mouse button and in the Svif menu.
All of them except the language are in `~/Library/Application Support/Svif/settings.txt`, most with a
description. Svif reads the file when it starts, a new language also applies after a restart.

## Privacy

Svif goes to the network only when you choose **Check for Updates…**. It asks GitHub for the latest release and
sends nothing about you or your photos.
