# FFmpeg in Svif

Svif plays videos with libraries of the [FFmpeg](https://ffmpeg.org) project. This software uses libraries from the
FFmpeg project under the [LGPLv2.1](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html) (GNU Lesser General Public
License, version 2.1 or later). Svif itself stays under the MIT license: it only calls the libraries, they are not
built into its program.

## What is in the application

| Where | What |
| --- | --- |
| `Contents/Frameworks/libav*.dylib`, `libsw*.dylib` | the five libraries: avformat, avcodec, avutil, swscale, swresample |
| `Contents/Resources/FFmpeg/COPYING.LGPLv2.1` | the license |
| `Contents/Resources/FFmpeg/LICENSE.md` | what FFmpeg says about its licenses |
| `Contents/Resources/FFmpeg/README.txt` | the version, the source and its checksum, how it was built |
| `Contents/Resources/FFmpeg/lgpl.patch`, `ffmpeg.sh` | the change made to the source and the script that builds it |

Every [release](https://github.com/xnovakm4/svif/releases) has the exact source the libraries were built from
attached (`ffmpeg-N.tar.xz`, as downloaded from ffmpeg.org), with `ffmpeg-lgpl.patch` and `ffmpeg-build.sh`. To build
the libraries from them, put the script and the patch into an empty folder and run `zsh ffmpeg-build.sh`; they are
then in `target/ffmpeg/prefix/lib` of that folder.

## How it is built

`scripts/ffmpeg.sh` downloads the source from ffmpeg.org, checks its SHA-256, applies `ffmpeg/lgpl.patch` and builds
shared libraries into `target/ffmpeg/prefix`. `scripts/bundle.sh` and `scripts/check.sh` run it; it does nothing when
the libraries are there. `scripts/ffmpeg.sh --configure` prints the options.

- No GPL and no nonfree parts (`--enable-gpl`, `--enable-nonfree` and `--enable-version3` are not used), no outside
  libraries. The script fails if the configuration or a finished library says anything else than "LGPL version 2.1 or
  later".
- Only decoders, and only the formats listed at the top of the script. No network, no programs, no filters, no
  encoders. Less code reads files that come from strangers.
- H.264, HEVC, VP9, AV1, MPEG-2, MPEG-4 and ProRes are decoded by the Mac (VideoToolbox) when it can. AV1 has no other
  decoder here.

### The change made to FFmpeg

`ffmpeg/lgpl.patch` (made by the authors of Svif in December 2026 for FFmpeg 9.1): three files of FFmpeg for Apple
silicon carry a GPL header although the rest of the build is LGPL: `libavutil/aarch64/crc.S`,
`libavcodec/aarch64/ac3dsp_neon.S` and `libavcodec/aarch64/ac3dsp_init_aarch64.c`. The patch and the options
`--disable-arm-crc --disable-pmull --disable-eor3` leave them out, the same work is done by the plain C code of FFmpeg.
Nothing else is changed.

## Replacing the libraries

You may use your own build of FFmpeg, of the same major versions of the libraries (the numbers in their names):

```sh
cp your/lib/libavcodec.63.dylib …  Svif.app/Contents/Frameworks/
codesign --force --sign - Svif.app/Contents/Frameworks/*.dylib
codesign --force --sign - Svif.app
```

Svif is signed with the hardened runtime and with the right to load libraries signed by anybody
(`com.apple.security.cs.disable-library-validation`), so macOS loads yours as well. After the application is signed
again by you it no longer updates itself, and an update installed by hand brings the libraries of Svif again.

## Updating FFmpeg

Change `version` and `sha` in `scripts/ffmpeg.sh`, check that `ffmpeg/lgpl.patch` still applies and that no other file
with a GPL header is compiled (the sources of everything listed with `CC` or `AS` in `target/ffmpeg/build.log`, searched
for "GNU General Public"), run
`SVIF_CLIPS=folder cargo test -p svif clips -- --ignored` over a folder of videos and the checks.

## Patents

The LGPL is about copyright. Some formats (H.264, HEVC, AAC and others) are also covered by patents in some countries.
Svif decodes most of them with the decoders of macOS; the decoders of FFmpeg are used for the rest and when the Mac
cannot. Who distributes Svif commercially should look at this themselves.

FFmpeg contains code of the Independent JPEG Group: this software is based in part on the work of the Independent
JPEG Group.
