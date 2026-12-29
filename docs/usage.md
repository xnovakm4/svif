# User guide

## Opening

Use Open With in Finder, press Cmd+O, or drop an image or a folder on Svif. One image opens with its whole folder,
several images opened together make their own list.

Started without a photo, Svif opens the browser in the folder where you were the last time. Settings → **Open When Started
Without a Photo** can change it to Pictures, to a folder you choose, or to nothing, an empty screen that waits for a file. When the
folder is not available, for example on a disconnected disk, Pictures opens instead.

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
| X, Y | as wide as the screen, as high as the screen; a small image is enlarged |
| K | keeps zoom and position for the next images |
| D | details over the photo |
| I | information panel |

Images smaller than the screen are shown at 200% instead of 100%.

A trackpad zooms with a pinch, and a swipe goes to the next image.

## Panels

Move the cursor to an edge of the screen: thumbnails are at the top, editing on the left, information
on the right and controls at the bottom. Keys 1 to 4 pin them in this order, 0 hides or shows all.

With displays side by side the cursor does not stop at the shared edge. Slow down near it and the panel opens, or move
past its middle part: the panel then waits a second for you to come back. `shared_return = 0` in the settings file turns
the waiting off.

The panel with thumbnails is as wide as they need, up to the whole screen. Hold the cursor over a button to see what it does
and its key.

## Photos that move

Some phones save a few seconds of video with a photo. Such a photo has a round button in the upper right corner. Click
it or press P to play the video with its sound. At the end, or after another click, the photo comes back.

## Videos

Videos are among the photos, with a picture from their first tenth. A video starts to play a moment after it comes on
screen. Settings → **Play Videos and Sounds at Once** turns this off; then the button in its bar or P starts
it. The bar at the bottom of the video shows where it is. It stays while the video stands and hides while it plays and
the mouse rests. At its right end are the sizes:
the whole video, its real size with the present zoom as a number, as wide as the screen and as high as the screen.

| Key | What it does |
| --- | --- |
| P | play, and pause |
| Space | pause and go on, at the end play again |
| ← → | 5 seconds back and forward, with Shift 30 seconds |
| ↑ ↓ | louder and quieter |
| M | sound off and on |
| T | the next subtitles, and none after the last ones |
| Shift+T | the next track of sound |
| A, B | real size, whole video |
| X, Y | as wide as the screen, as high as the screen |
| + − | larger and smaller |
| Esc | quit, as with a photo |

Subtitles are shown when the video has them: in a file next to it with the same name (`film.srt` or `film.cs.srt`
for `film.mkv`; SubRip, WebVTT, SubStation Alpha and MicroDVD, that is `.srt`, `.vtt`, `.ass`, `.ssa` and `.sub`), or
kept inside it as text, as Matroska and MP4 files have them. A file next to the video comes first, then the language
that the system is read in. T or the button in the bar goes to the next ones and after the last ones turns them off;
Settings → **Show Subtitles** turns them on or off for all videos. Old files written in Windows-1250 are read right when
Czech or another language of Central Europe is among the first languages of the system. Subtitles stored as pictures,
as on DVD and Blu-ray discs, are not shown, and neither are the colours and places that a file asks for.

A video with more than one track of sound has a button for them in its bar, and the button of the subtitles opens
a list of them too. A video longer than a minute goes on from where it was left the last time, a sound longer than
twenty minutes too; one that was played to its end starts from the beginning. Settings → **Continue Videos Where They
Were Left** turns that off and forgets the places. They are kept in `places.txt` next to the settings.

While a video or a sound is on screen, the panels of photos at the left, right and lower edge stay away. The bar of the
video stays while the mouse is on it or at the lower edge under it.

While a video is open the arrows belong to it. Page Up and Page Down and the wheel go to
another file. A video can be made larger and
moved like a photo, and the size chosen with X, Y or V holds for the next files. It cannot be edited. The view menu of
the window with folders can show only videos. A short `.mov` or `.mp4` that belongs to a photo of the same name is not listed,
it is the video of that photo. One over 64 MB is a film of its own and is listed.

In the window with folders a video moves in its thumbnail while it is marked, or while the mouse is over it: six short
parts from different places of the video, one after another and then again, without sound. A video shorter than twelve
seconds plays whole. The video under the mouse comes before the marked one. Nothing moves while Svif is in the
background.

After a video has moved through all its parts once, they are kept as one small video (640 pixels, about a megabyte)
together with the thumbnails. From then on only the small one plays. It is removed with the thumbnails: when not used
for 90 days, when there are too many, or when keeping thumbnails on the disk is turned off.

Videos with high dynamic range are shown without it. AV1 plays only on a Mac that decodes it by itself (M3 and
newer).

At the end of a video the left and right arrows go to the neighbouring files again.

## Sounds

Svif plays music and recordings too: MP3, M4A, AAC, FLAC, WAV, AIFF, Ogg, Opus, WMA and MKA. They are not among the
photos, so that the wheel does not stop at every song that lies next to them. Choose **Sounds** in the view menu of the
window with folders, or under Show Only in the menu, and the folder lists its sounds and nothing else; **All Supported
Files** lists them together with the photos and videos. A sound opened
from Finder or with Open switches to this choice by itself, and a photo opened later switches back.

A sound shows its cover when the file has one, otherwise a drawn note. The details over the picture and the
information panel name the title, the artist, the album and the year, when the file says them, and the length and the
format. It plays like a video, with the same bar and the same keys; the bar stays on screen and has no buttons for
the size. When a sound ends, the next sound of the folder plays. Settings → **Play the Next Sound at the End** turns
this off. Sounds cannot be edited and nothing moves in their thumbnails.

## Window with folders

Enter switches between the full screen and a window, G switches the window between thumbnails and one
photo. The slider, + and −, Cmd + wheel or a pinch change the size of thumbnails.

Thumbnails are kept in `~/Library/Caches/Svif/thumbnails`, so a folder you have seen before shows at once, also after a
restart. They are small copies of your photos, readable only by you, and they stay there also for photos on a disk that
is not connected. Those not used for 90 days are removed, and the oldest ones when they take more than 2 GiB
(`thumbnail_cache_gib` in the settings file). Settings → **Keep Thumbnails on the Disk** turns this off and removes them.

Folders come first and show a few pictures from them. The very first one, with an arrow, is the enclosing
folder. Svif does not look into Desktop, Documents, Downloads and other disks before you open them, because macOS
would ask about them.

| Input | Action |
|---|---|
| Arrows | move among folders and photos, PgDn and PgUp by a page |
| Enter, Space, double click | open the folder, or the photo in full screen |
| Cmd+↑ | enclosing folder |
| Cmd+F | search |

Over the thumbnails you choose the order (name, date modified, size, type), its direction and the kind of images. The
search looks for all the words in names in this folder, without regard to case and accents. Enter returns to the photos and
Esc also clears the search. Browsing in full screen goes through the same photos in the same order. The order is
remembered, the filter lasts until Svif quits.

The bar below shows details of what is marked: the size, date, camera and exposure of a photo, or the number of images
and folders inside a folder. When some photos of the folder have changes that are not saved, it also says how many, and
**Save All** saves copies of all of them, next to the photos or to a folder you choose. Existing files are never replaced.
When you quit meanwhile, Svif offers to finish the copies first or to stop after the present one.

## Editing

Svif never changes the original, unless you choose its name when saving. Changes that are not saved are
listed in orange over the photo, and the photo has an orange dot in the thumbnails. They are remembered, so you can go on
to other photos or quit, and the photo is as you left it the next time. See [History](#history).

| Key | Action |
|---|---|
| L, Shift+L | rotate left, right |
| M, Shift+M | flip horizontally, vertically |
| C | crop |
| R | resize |
| Shift+R | size of the canvas |
| J | retouch |
| N | draw |
| E | light and colors |
| Shift+E | improve automatically |
| Cmd+Z, Shift+Cmd+Z | undo, redo |
| U | history, all steps of the photo |
| S | save a copy, `photo_edit.jpg` is offered |
| Shift+S, Shift+Cmd+S | save copies of all changed photos of the folder |
| Z | discard changes |

While cropping, keys 1 to 8 choose the ratio (1 is free) and 9 opens a menu of common sizes, such as
1920 × 1080 pixels. X turns the rectangle, arrows
move it (with Shift faster), Enter crops and Esc cancels.

### Retouching and drawing

J opens the brushes and N the tools for drawing, both are in one bar at the bottom. Keys 1 to 9 and 0 choose a tool in
the order of the bar, [ and ] or the slider change its size, the wheel zooms, and Enter or Esc puts the tools away.

- **Healing brush.** Paint over a spot or a scratch. When you let go, Svif takes the texture from a similar place nearby
  and the colors from around. Several short strokes work better than a long one over different things.
- **Clone brush.** Option+click where to copy from, then paint. The distance stays the same until the next Option+click.
- **Red eyes.** Click a pupil with a brush a little larger than it. Only red places change.
- **Pen, line, arrow, rectangle, ellipse.** Drag. With Shift lines go in steps of 45° and shapes have equal sides.
- **Text.** Click and write. Enter or a click elsewhere finishes it, Shift+Enter starts a new line, Esc drops it.
  A click on a text with this tool changes it.

Brushes have the same size on the screen at any zoom, so on a photo zoomed in they are finer. Drawings can be chosen with
the first tool, moved, changed by their corners, colored and removed with Delete, until a copy is saved. They
belong to the photo: turning and cropping takes them along.

**Canvas size** (Shift+R) adds space around the photo in a chosen color, for example a border or a square.

### Light and colors

E opens a panel with exposure, contrast, highlights and shadows, temperature, tint, saturation and vibrance, levels, a curve
for all channels or for one of them, sharpness (to the left it blurs), noise reduction and straightening. Below the
colors are black and white, sepia and negative. The photo changes while you drag.

A click on a number puts its slider back. In the curve a click adds a point and a double click removes it. While you
straighten, lines help to find the horizon, and the photo is cut so that no corner stays empty. Look at sharpness and noise at
100% (A), they are hardly visible in a reduced photo.

You can browse with the panel open, every photo keeps its own changes.

### History

U shows all steps of the photo on screen. A click goes back to any of them, and forward again until you change something
else. Svif keeps the last 500 steps of every photo.

Undo first goes back through what you did since the start of Svif, in all photos of the folder and including files moved to
the Trash, and returns to the photo it belongs to. Then it goes on with the earlier steps of the photo on screen.

After you save a copy or discard the changes, the photo is as it was, but its steps stay in the history for 90 days.

Changes belong to a file. Svif knows it after it was renamed or moved, but a copy of the file starts without them. A photo
that came from another disk or from a backup is recognized by its content, which takes a moment longer. For that it needs to
have its earlier name or time, the original has to be gone (also from the Trash), and there must not be two such copies in
the folder. When another program changes the photo, your changes are not used until you agree. When you
change the photo anew instead, the earlier steps stay in its history. Changes are lost with
`~/Library/Application Support/Svif/edits`, and other computers and programs do not see them, so save a copy of what
matters.

Settings → **Remember Unsaved Changes** turns this off. Svif then asks about unsaved changes before it quits. A photo that was
only turned or flipped does not count, that is often done just to look at it.

## Slideshow, printing and other applications

| Key | Action |
|---|---|
| T | slideshow in full screen, Esc or a click ends it |
| Cmd+C | copy the file, for pasting in Finder |
| Shift+Cmd+C | copy the image itself, with changes |
| Cmd+P | print with changes, on one page |
| W | open in another application |

`slideshow_time` in the settings file sets the seconds for one photo. Another application always gets the original
file, so save a copy first when you want it to see your changes.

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
  motion photos, with sound.
- **Videos:** MP4, M4V, MOV, MKV, WebM, AVI, WMV, ASF, FLV, MPG, MPEG, M2TS, MTS, VOB, 3GP, OGV, MXF, DV and others,
  with H.264, HEVC, VP8, VP9, AV1, MPEG-1, 2 and 4, DivX and Xvid, WMV, ProRes, DNxHD, Theora, MJPEG and the usual
  kinds of sound. FFmpeg plays them, see [ffmpeg.md](ffmpeg.md).
- **Sounds:** MP3, M4A, M4B, AAC, FLAC, WAV, AIFF, OGG, OGA, Opus, WMA and MKA, shown only when Sounds are chosen.

## Settings

The most common ones, including the language, are in the menu under the right mouse button and in the Svif menu.
All of them except the language are in `~/Library/Application Support/Svif/settings.txt`, most with a
description. Svif reads the file when it starts, a new language also applies after a restart.

## Privacy

Svif goes to the network only for its own updates:

- An installed Svif asks GitHub for the latest release once a day, shortly after you open or return to it. Without an
  answer it tries again when you return, after ten minutes at the earliest.
  When there is a new one, a short message offers it, and again after a week. Settings → **Look for Updates
  Automatically** turns this off.
- **Check for Updates…** asks right away.
- The new version is downloaded only after you choose **Update**.

The request says nothing about you, your photos or your version of Svif. As with any web page, GitHub sees the IP address of
your network. What Svif remembers about its updates is in `~/Library/Application Support/Svif/updates.txt`.

The last folder is in `folder.txt` in the same place, unless you choose another start.

Changes that you have not saved, with their steps, are in `~/Library/Application Support/Svif/edits`. These files contain
the paths of the photos and the texts you wrote into them, and stay on your Mac. Delete the folder while Svif is not running
to forget all of them.
