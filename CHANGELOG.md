# Changelog

## 0.10.0

- The track of sound of a video can be chosen: a button in the bar lists them, Shift+T goes to the next one. The
  button of the subtitles lists them too.
- A video goes on from where it was left the last time. Settings > Continue Videos Where They Were Left.
- Esc quits from a video file at once, as from a photo. It no longer stops the video first.
- With a video or a sound on screen the panels at the left, right and lower edge stay away, and the bar of the
  video stays while the mouse is at the lower edge.

## 0.9.2

- A picture opened from the data of another application, such as an attachment in Outlook, is shown alone. Its folder,
  for which macOS asked for access again and again, is not read and not remembered for the next start.

## 0.9.1

Fixes after a review of the whole application.

- Copy, paste, select all and undo work in the texts of the dialogs for saving, opening and sizes.
- Subtitles kept inside a video in Windows-1250 show their lines with accents too.
- A picture that stands for long while the sound goes on no longer puts pictures ahead of the sound.
- A video keeps playing when Enter changes between the window and the whole screen.
- A track of sound that cannot be played is passed over when the file has another one that can.
- A long video that only shares its name with a picture is listed as a file of its own, over 64 MB.
- Files hidden in Finder are not listed. The photo on screen stays on screen when it is renamed elsewhere.
- Esc is not spent on panels that are not on screen. Undo while cropping only takes the rectangle away. The keys
  for pinning panels do nothing among thumbnails. A second panel for opening does not come up over the first one.
- A copy is written to a new file only and never through a link prepared in the folder.
- Quitting is possible while a copy hangs on a disk that went away, and waits while a new version is installed.
- A settings file with damaged letters no longer stops settings from being saved.
- Limits for files made to do harm: huge pictures get no thumbnail, drawings nested deep have a larger stack,
  values in remembered changes are brought into their ranges, photos with a video are searched within bounds.
- The application is signed with the hardened runtime. Libraries of FFmpeg can still be replaced.
- Install tells when the version in the Applications folder is newer.

## 0.9.0

- Subtitles of videos: from a file next to the video (.srt, .vtt, .ass, .ssa, .sub) or kept inside it as text
  (Matroska, MP4). T or a button in the bar goes through them and turns them off, Settings > Show Subtitles is for
  all videos. Old files in Windows-1250 are read right. Subtitles stored as pictures are not shown.

## 0.8.1

- A video or a sound that does not play has its bar on screen, to be started from. The round button in the upper
  right corner is for photos with a video only.
- The view menu of the window with folders has All Supported Files: photos, videos and sounds together.
- Names of songs written in Windows-1250 without saying so are read right, "tři" and not "tøi", when Czech or
  another language of Central Europe is among the first languages of the system.

## 0.8.0

- Sounds: MP3, M4A, AAC, FLAC, WAV, AIFF, Ogg, Opus, WMA and MKA play like videos, with their cover or a drawn note
  for a picture, and with the title, artist and album among the details. They are listed only when Sounds are chosen
  in the view menu, or when one of them is opened, so that they are not in the way among photos. When a sound ends
  the next one plays; Settings > Play the Next Sound at the End turns this off. The question about kinds of files
  has the sounds too, with a button for all of them.
- A video or a sound starts to play by itself a moment after it comes on screen. Settings > Play Videos and Sounds at
  Once turns this off. At the end of a video the arrows go to the other files again.
- Sizes for videos and photos: X makes the picture as wide as the screen and Y as high, also a small one. The bar of
  a video has buttons for the whole video, 100 %, the width and the height.

## 0.7.1

- What a video shows in its thumbnail is kept as a small video next to the kept thumbnails, after it played once. The
  next time only that small one plays: it starts at once and takes little of the processor, also for a 4K video and on
  a slow disk. Turning off Settings > Keep Thumbnails on the Disk turns this off too.

## 0.7.0

- Videos: MP4, MOV, MKV, AVI, WebM, WMV, FLV, MPEG and others are listed among the photos with a picture and a
  thumbnail, and play with sound after P or a click on the round button. A bar shows the place and the loudness; Space
  pauses, the arrows jump by 5 seconds and change the loudness, M turns the sound off. The window with folders can show
  only videos. Videos cannot be edited.
- In the window with folders a video moves in its thumbnail while it is marked or the mouse is over it: short parts
  from several places of the video, without sound.
- Svif > File Types offers videos too, and has buttons that turn on all pictures, all videos, or turn everything off.
  A video that is turned off goes to QuickTime Player, or to another player when QuickTime Player
  cannot play it.
- A `.mov` or `.mp4` that is the video of a photo of the same name is no longer listed as a file of its own.
- Svif now contains libraries of the FFmpeg project under the LGPLv2.1, as separate files that can be replaced. Their
  license and the way they were built are in the application, their source is attached to the release. See
  `docs/ffmpeg.md`. The application is about 9 MB larger.
- Svif > Licenses opens the licenses of everything inside.
- Thumbnails are kept on the disk, in `~/Library/Caches/Svif/thumbnails`. A folder you have seen before shows at once, also
  after a restart, and smaller sizes are made from larger ones without reading the photo again. A photo is known by its
  name, size, time and the start of its content, so its thumbnails stay good after it was moved. Thumbnails not used for 90 days are removed, and
  the oldest ones when they take more than 2 GiB (`thumbnail_cache_gib`). Settings > Keep Thumbnails on the Disk turns it
  off and removes them.

## 0.6.3

- Photos of the same size and time keep their own changes after they exchange their names.
- A copy, print or clipboard picture is made only from the version of the photo that you saw. When another program has
  changed it meanwhile, your changes stay and you decide.
- A changed photo is recognized by its content too: after it was moved to another disk, after it came back from a backup, or
  when only its time is new. Whole files are read in the background, and only when the name, size and time are not enough.
- Photos renamed since you changed them are recognized also when you open several of them at once.
- Quitting during Save All does not drop the remaining copies without asking.
- Copying and printing always use the photo they were started with, also when it is still being retouched.
- Moving to the Trash checks that the file is still the one you were asked about.
- Updates have to be signed with the certificate of Svif.
- Opening many photos at once does not wait for a slow disk, and saving and printing share the memory with browsing.
- A drawing (SVG) made to use up all the memory is refused: names standing for long texts, and huge photos inside.
- A file that you agree to replace keeps its permissions. Photos with very long names can be saved.
- The browser stays where you scrolled it while another program writes to the folder.
- Clicking a folder of a sleeping network disk does not block the window. Several folders opened at once show the first one.
- A slow pinch changes the size of thumbnails. A click on a photo is not taken over by folders found a moment later.
- The panel with thumbnails gets as narrow as the photos need also while the mouse is over it, and stays under the
  mouse.
- Smaller fixes: an older reading of a folder cannot replace a newer one, a photo saved in the background does not reset
  the zoom of another one, a copy named like a photo in the Trash does not get its history, undoing the Trash after
  opening other photos, a click in the curve that adds no point.

## 0.6.2

- Svif is signed with a certificate of its own, the same for all following versions. macOS may ask for access to folders
  once more after this update, and should not ask again after the next ones.

## 0.6.1

- The dot of a changed photo shows in the thumbnails right after a change of light and colors.

## 0.6.0

- Changes that were not saved are remembered. Svif quits without asking, and the photo is as you left it after the next
  start, even after a crash. A renamed or moved photo keeps them. Settings → Remember Unsaved Changes turns it off.
- History of every photo (U): all steps, a click goes back to any of them or forward again, also after a restart and after
  a copy was saved.
- The browser and the thumbnails mark changed photos with a dot. The bar below shows how many of them are in the folder.
- Started without a photo, Svif opens the browser in the last folder. Settings → Open When Started Without a Photo offers
  also Pictures, a folder you choose, or nothing.
- Save All (Shift+S) saves copies of all changed photos of the folder at once, next to them or to a folder you choose.

## 0.5.0

- Retouching: a healing brush that removes spots and scratches by itself, a clone brush and red eyes.
- Drawing over the photo: pen, line, arrow, rectangle, ellipse and text. Everything stays movable until a copy is saved.
- Size of the canvas: space around the photo in a chosen color.
- Svif looks for a new version once a day and offers it with a short message. Nothing is downloaded or installed without
  your agreement, a version can be skipped, and Settings → Look for Updates Automatically turns it off.

## 0.4.0

- The browser shows folders before the photos, with pictures from them, and the enclosing folder first.
- Photos can be sorted by name, date, size and type, filtered by kind, and searched by name.
- The bar under the thumbnails shows details of the marked photo or folder.
- Light and colors with an instant preview: exposure, contrast, highlights, shadows, temperature, tint, saturation, vibrance,
  levels, curves, sharpness, blur, noise reduction, black and white, sepia, negative, and an automatic improvement.
- Flipping and straightening.
- Undo and redo for all changes.
- Slideshow, printing, copying the image itself and opening in another application.
- Installing, updating, file types and the list of controls are in the menu even without a photo.
- Information about the photo has more details: exposure program, metering, flash, place, software, resolution, kind
  and folder.
- Photos with a video have a button that plays it, with a smooth change there and back. New Samsung phones save two
  videos in a photo, Svif now plays the whole one with sound instead of the short silent sample.
- Buttons and sliders show what they do and their key.
- The panel with thumbnails uses the whole width of the screen when there are enough photos.
- Panels open right after switching from the window to the full screen.
- With displays side by side, moving past the shared edge opens its panel for a second, so there is time to come back.

## 0.3.0

- The application is in English and Czech, by the system or by the choice in Settings → Language.
- New languages are added with one text file.
- Settings are in `settings.txt`.
- The application contains the licenses of the libraries it uses.

## 0.2.0

The first public version.

- Viewing in full screen, panels at the edges, prepared neighbours.
- Window with a folder tree and thumbnails.
- Rotating, cropping, resizing and saving copies.
- Videos in photos.
- RAW, SVG, PDF and other formats.
- Installing, updating and choosing which files Svif opens.
