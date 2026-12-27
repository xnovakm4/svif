#!/bin/zsh
# Builds the FFmpeg libraries that play videos, into target/ffmpeg/prefix. Does nothing when
# they are there already. Nothing outside of this project is touched.
#
# FFmpeg is used under the LGPL v2.1 or later: no GPL or nonfree parts, no outside libraries,
# shared libraries only. Whoever gives the application to others has to give them this exact
# source, ffmpeg/lgpl.patch and this script too, see docs/ffmpeg.md.
set -euo pipefail
cd "${0:A:h}/.."

version=9.1
url=https://ffmpeg.org/releases/ffmpeg-$version.tar.xz
sha=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433

# Only what a viewer of photos and videos needs. Less code that reads files of strangers.
demuxers=mov,matroska,avi,mpegts,mpegps,flv,asf,ogg,rm,mxf,dv,nut,wtv,ivf
# Files with sound only. MP3 and AAC are among the probes below.
sounds=flac,wav,aiff
# Not opened as files: MPEG program streams (.mpg, .vob) are recognised from inside with these.
probes=mpegvideo,m4v,h264,hevc,mp3,ac3,eac3,aac,dts,loas,truehd
video=h264,hevc,vp8,vp9,av1,mpeg4,mpeg2video,mpeg1video,msmpeg4v1,msmpeg4v2,msmpeg4v3,wmv1,wmv2,wmv3,vc1,h263,h263p,flv,mjpeg,prores,dnxhd,theora,dvvideo,vp6,vp6f,vp6a,svq1,svq3,cinepak,indeo3,indeo5,rv10,rv20,rv30,rv40,huffyuv,ffvhuff,ffv1,utvideo,rawvideo,qtrle,png,hap,cfhd
audio=aac,aac_latm,mp3,mp3float,mp2,mp1,ac3,eac3,dca,truehd,mlp,opus,vorbis,flac,alac,wmav1,wmav2,wmapro,wmalossless,cook,amrnb,amrwb,adpcm_ms,adpcm_ima_wav,adpcm_ima_qt,pcm_s16le,pcm_s16be,pcm_s24le,pcm_s24be,pcm_s32le,pcm_s32be,pcm_f32le,pcm_f32be,pcm_f64le,pcm_u8,pcm_s8,pcm_alaw,pcm_mulaw,pcm_bluray,pcm_dvd
# Subtitles kept as text inside a video. Pictures of subtitles are not read.
texts=ass,ssa,subrip,srt,movtext,webvtt,text
parsers=h264,hevc,vp8,vp9,av1,mpeg4video,mpegvideo,mpegaudio,aac,aac_latm,ac3,dca,flac,opus,vorbis,vc1,h263,mjpeg,dnxhd,mlp
hwaccels=h264_videotoolbox,hevc_videotoolbox,vp9_videotoolbox,av1_videotoolbox,mpeg2_videotoolbox,mpeg4_videotoolbox,prores_videotoolbox,mpeg1_videotoolbox,h263_videotoolbox

# The lines below are what docs/ffmpeg.md and the application show as "how it was built".
configure=(
  --install-name-dir=@rpath
  --enable-shared --disable-static --disable-programs --disable-doc
  --disable-debug --disable-autodetect
  --enable-videotoolbox --enable-audiotoolbox --enable-zlib
  --disable-avdevice --disable-avfilter --disable-network
  --disable-encoders --disable-muxers --disable-filters
  --disable-indevs --disable-outdevs
  --disable-protocols --enable-protocol=file
  --disable-decoders --disable-demuxers --disable-parsers --disable-bsfs --disable-hwaccels
  --enable-demuxer=$demuxers
  --enable-demuxer=$sounds
  --enable-demuxer=$probes
  --enable-decoder=$video
  --enable-decoder=$audio
  --enable-decoder=$texts
  --enable-parser=$parsers
  --enable-hwaccel=$hwaccels
  # Three files for arm64 say GPL in their headers. They are left out, see ffmpeg/lgpl.patch.
  --disable-arm-crc --disable-pmull --disable-eor3
  --extra-cflags=-mmacosx-version-min=14.0 --extra-ldflags=-mmacosx-version-min=14.0
)

dir=$PWD/target/ffmpeg
prefix=$dir/prefix
# A change of anything here builds it again.
# The patch lies in the repository, or next to this script when both came from a release.
patch=$PWD/ffmpeg/lgpl.patch
for f in "${0:A:h}/lgpl.patch" "${0:A:h}/ffmpeg-lgpl.patch"; do
  if [[ ! -f $patch && -f $f ]]; then
    patch=$f
    cd "${0:A:h}"
    dir=$PWD/target/ffmpeg
    prefix=$dir/prefix
  fi
done
stamp="$version $sha $(shasum -a 256 "$patch" | cut -d' ' -f1) ${configure[*]}"
if [[ ${1:-} == --configure ]]; then
  print -r -- "./configure ${configure[*]}"
  exit
fi
case ${1:-} in
  --version) print -r -- "$version"; exit ;;
  --sha) print -r -- "$sha"; exit ;;
  --source-name) print -r -- "ffmpeg-$version.tar.xz"; exit ;;
esac
if [[ ${1:-} == --source ]]; then
  print -r -- "$dir/ffmpeg-$version.tar.xz"
  exit
fi
if [[ -f $prefix/svif-build.txt && $(<$prefix/svif-build.txt) == $stamp ]]; then
  exit
fi

mkdir -p "$dir"
tar=$dir/ffmpeg-$version.tar.xz
check() { [[ -f $tar && $(shasum -a 256 "$tar" | cut -d' ' -f1) == $sha ]] }
if ! check; then
  print "Downloading $url"
  curl --fail --location --silent --show-error --proto '=https' -o "$tar.part" "$url"
  mv "$tar.part" "$tar"
  if ! check; then
    print -u2 "$tar is not the file that this script was written for."
    exit 1
  fi
fi

print "Building FFmpeg $version, about a minute"
rm -rf "$dir/src" "$dir/obj" "$prefix"
mkdir -p "$dir/src" "$dir/obj"
tar -xf "$tar" -C "$dir/src" --strip-components 1
patch -s -p0 -d "$dir/src" < "$patch"
log=$dir/build.log
(
  cd "$dir/obj"
  # Paths of this computer must not get into the libraries.
  ../src/configure --prefix=/svif-ffmpeg "${configure[@]}"
  make -j"$(sysctl -n hw.ncpu)"
  make install DESTDIR="$dir/stage"
) > "$log" 2>&1 || { tail -30 "$log" >&2; exit 1 }
if grep -E "define CONFIG_(GPL|NONFREE|VERSION3|GPLV3|LGPLV3) 1" "$dir/obj/config.h"; then
  print -u2 "FFmpeg was configured with parts that are not under the LGPL v2.1."
  exit 1
fi
mv "$dir/stage/svif-ffmpeg" "$prefix"
rm -rf "$dir/stage" "$dir/obj" "$prefix/share" "$prefix/lib/pkgconfig"

# The license that the libraries themselves report decides.
for f in "$prefix"/lib/lib*.dylib(.); do
  if ! grep -qaF "license: LGPL version 2.1 or later" "$f"; then
    print -u2 "$f is not under the LGPL v2.1 or later."
    exit 1
  fi
done
if grep -qaF "$HOME" "$prefix"/lib/lib*.dylib(.); then
  print -u2 "The libraries contain paths from this computer."
  exit 1
fi
cp "$dir/src/COPYING.LGPLv2.1" "$dir/src/LICENSE.md" "$prefix/"
print -r -- "$stamp" > "$prefix/svif-build.txt"
print "Done: $prefix"
