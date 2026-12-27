# How Svif works

## Two crates

- **`crates/core`** decides and knows nothing about macOS: the list of files, zoom, panels, mouse, memory and
  prefetching, cropping, settings, languages. It is tested without a window.
- **`crates/mac`** does the work with AppKit, Metal and ImageIO through [objc2](https://github.com/madsmtm/objc2).

## The way of an image to the screen

1. `loader.rs` has worker threads. `core/store.rs` tells them what to decode next: the current image, then its
   neighbours in the direction of browsing. It also watches the memory limit.
2. `decode.rs` decodes with ImageIO, or with `zune-png` for PNG. Large images are first decoded reduced. `vector.rs`
   draws SVG with `resvg` and PDF with Core Graphics.
3. `gpu.rs` uploads the pixels, converts colors to Display P3 and draws with Metal. When the image rests, it is
   resampled once more in full quality.
4. `canvas.rs` presents frames only when something changes.

## The application

- `app.rs` holds the state and reacts to input. The model is in one `RefCell`, which must not stay borrowed during an
  AppKit call that may come back to the application.
- `app/edits.rs` changes photos, saves copies and plays videos. `app/browse.rs` is the window with folders,
  `app/setup.rs` installs, updates and assigns file types.
- `preview.rs` decodes the video that moves in its thumbnail, on a thread of its own, and writes what it showed as a
  small video into the cache of thumbnails (`thumbcache.rs`), which plays the next time. `app/browse.rs` decides which
  video that is and hands its pictures to `ui/grid.rs`.
- `core/update.rs` decides when to ask for a new version and when to offer it. `app/setup.rs` asks, remembers and shows it.
- `core/history.rs` has the steps of one photo and their text format. `app/history.rs` goes back and forth and decides
  what belongs to which file, `memory.rs` reads and writes the records. `Model::edits` always hold the present
  states of `Model::history`, so both change only together. `app/batch.rs` saves all changed photos.
- `app/launch.rs` chooses the folder for a start without a photo.
- `ui/` contains views. They show the state and send a `Command`, they do not decide.
- `app/studio.rs` retouches and draws. Strokes and marks are part of the `Edit` and are kept in pixels of the file, so
  turning and cropping never touches them; `Edit::placement` says where they are in the result.
- `core/retouch.rs` paints strokes into pixels in memory. `retouch.rs` does it for the photo on screen and sends only the
  changed part to the graphics card, `save.rs` for the file. `marks.rs` draws marks for both.
- `save.rs` renders an edited copy from the original file and swaps it in at once.
- `thumbs.rs` makes thumbnails and reads EXIF data, `files.rs` watches folders and moves files to the Trash.

## Rules worth keeping

- Nothing slow happens on the main thread. A network disk may take seconds to answer.
- The original file is written only when the user chooses its name.
- Files are not trusted. Sizes, nesting and memory are limited before decoding.
- Texts go to `locales`, never to the code.
