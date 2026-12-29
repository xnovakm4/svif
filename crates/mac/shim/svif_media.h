/*
 * svif_media.h - a small C layer over FFmpeg (libavformat/libavcodec/libswscale/
 * libswresample) for Svif. Nothing from FFmpeg appears in this header, so the
 * Rust side needs only these declarations.
 *
 * Threading: there is no global state in the shim. A handle may be used by one
 * thread at a time (in Rust terms: Send, not Sync). The only function that may
 * be called from another thread while a call is running is svif_abort().
 * Different handles are fully independent.
 *
 * All times are seconds as double, relative to the start of the file (the
 * container start time is subtracted), so the first frame is at about 0.
 *
 * Pull model, bounded memory: svif_next() returns the next decoded item, video
 * or audio, in presentation order. Internally one decoded video frame and one
 * decoded audio frame are held as "heads" and the earlier one is returned.
 * Compressed packets read ahead for the other stream wait in two fixed-size
 * queues (SVIF_VQ_PACKETS / SVIF_AQ_PACKETS packets, SVIF_VQ_BYTES /
 * SVIF_AQ_BYTES bytes). When a queue is full and the other stream has nothing
 * to show yet (badly interleaved file), strict ordering is given up and the
 * full stream's item is returned instead of reading further. Nothing grows
 * without limit; nothing is decoded ahead of what the caller asks for.
 */
#ifndef SVIF_MEDIA_H
#define SVIF_MEDIA_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Return codes. */
#define SVIF_OK              0
#define SVIF_EOF             1   /* end of file, no item returned */
#define SVIF_ERR            -1   /* other failure, see svif_last_error() */
#define SVIF_ERR_ARG        -2   /* bad argument, or call not valid now */
#define SVIF_ERR_OPEN       -3   /* cannot open or not a recognised/allowed container */
#define SVIF_ERR_NO_VIDEO   -4   /* no usable video stream or no decoder for it */
#define SVIF_ERR_LIMIT      -5   /* dimensions or sizes over the limits */
#define SVIF_ERR_NOMEM      -6
#define SVIF_ERR_DECODE     -7   /* too many consecutive decode errors */
#define SVIF_ERR_ABORTED    -8   /* svif_abort() was called */
#define SVIF_ERR_SEEK       -9   /* the container could not seek; position unchanged */
#define SVIF_ERR_BUFFER    -10   /* caller buffer too small or stride too small */

/* Hard limits, also the defaults. */
#define SVIF_MAX_SIDE       16384
#define SVIF_MAX_PIXELS     (8192LL * 8192LL)
#define SVIF_VQ_PACKETS     512
#define SVIF_AQ_PACKETS     512
#define SVIF_VQ_BYTES       (64u << 20)
#define SVIF_AQ_BYTES       (8u << 20)

/* Pixel formats for output. */
#define SVIF_PIX_BGRA 0  /* 1 plane, 4 bytes B,G,R,A per pixel; A = 255 unless the video has alpha */
#define SVIF_PIX_NV12 1  /* plane 0: Y, plane 1: interleaved CbCr at half size, 8 bit */

/* Open flags. */
#define SVIF_OPEN_NO_AUDIO   1u  /* ignore audio completely */
#define SVIF_OPEN_HWACCEL    2u  /* try VideoToolbox; falls back to software by itself */
#define SVIF_OPEN_SLICE_ONLY 4u  /* no frame threading (lowest latency to the first frame) */
#define SVIF_OPEN_AUDIO_ONLY 8u  /* a file with sound only: no video is looked for, a cover is not a video */

/* Seek flags. */
#define SVIF_SEEK_KEYFRAME   0u  /* stop at the keyframe at or before the time */
#define SVIF_SEEK_EXACT      1u  /* then decode forward to the frame shown at the time */

/* Item kinds. */
#define SVIF_KIND_VIDEO 1
#define SVIF_KIND_AUDIO 2
#define SVIF_KIND_TEXT  3   /* a line of subtitles, see svif_text_choose */

/* Subtitles kept as text: how many tracks are listed and how many lines wait. */
#define SVIF_MAX_TEXTS 32
#define SVIF_MAX_SOUNDS 32
#define SVIF_CUES      64
#define SVIF_CUE_BYTES 4096

/* Track flags. */
#define SVIF_TEXT_DEFAULT 1u
#define SVIF_TEXT_FORCED  2u

/* Item flags. */
#define SVIF_ITEM_KEYFRAME 1u
#define SVIF_ITEM_HW       2u   /* frame came from VideoToolbox */
#define SVIF_ITEM_CORRUPT  4u   /* decoder flagged the frame as damaged */

typedef struct SvifMedia SvifMedia;

typedef struct SvifOpenOptions {
    uint32_t struct_size;     /* sizeof(SvifOpenOptions) */
    uint32_t flags;           /* SVIF_OPEN_* */
    int32_t  audio_rate;      /* output sample rate, 0 = 48000; 8000..192000 */
    int32_t  threads;         /* decoder threads, 0 = automatic (one per core) */
    int32_t  max_side;        /* 0 = SVIF_MAX_SIDE; cannot be raised above it */
    int32_t  reserved;
    /* Comma separated list of allowed demuxer names, NULL = built-in list of
     * video containers (of sound files with SVIF_OPEN_AUDIO_ONLY), "*" = everything FFmpeg can probe (not advised). */
    const char *format_allowlist;
} SvifOpenOptions;

typedef struct SvifInfo {
    double  duration;         /* seconds, 0 if unknown */
    double  start_time;       /* container start time that is subtracted from all times */
    double  frame_rate;       /* average frames per second, 0 if unknown */
    int32_t width, height;    /* display size: after pixel aspect ratio and rotation */
    int32_t coded_width, coded_height; /* size of decoded frames as svif_next reports them */
    int32_t rotation;         /* 0, 90, 180, 270: clockwise turn needed to show upright */
    int32_t sar_num, sar_den; /* pixel aspect ratio, 1:1 if unknown */
    int32_t has_audio;        /* 1 if audio will be delivered */
    int32_t audio_rate;       /* output rate of delivered audio (always stereo float32) */
    int32_t src_sample_rate;  /* rate in the file */
    int32_t src_channels;     /* channels in the file */
    int32_t bit_depth;        /* bits per component of the video pixel format */
    int32_t color_matrix;     /* ITU-T H.273 MatrixCoefficients (1 = BT.709, 2 = unspecified, 5/6 = BT.601, 9 = BT.2020) */
    int32_t color_primaries;  /* H.273 ColourPrimaries */
    int32_t color_transfer;   /* H.273 TransferCharacteristics (16 = PQ, 18 = HLG) */
    int32_t full_range;       /* 1 = full range, 0 = limited */
    int32_t seekable;         /* 0 if the input cannot seek */
    int32_t audio_dropped;    /* 1 if the file has audio but it could not be opened */
    int32_t bit_rate;         /* bits per second of the whole file, 0 if unknown */
    char    format_name[32];  /* e.g. "mov,mp4,m4a,3gp,3g2,mj2" (may be cut) */
    char    video_codec[32];  /* e.g. "h264" */
    char    audio_codec[32];  /* e.g. "aac", empty if none */
    char    pix_fmt[32];      /* e.g. "yuv420p10le" */
} SvifInfo;

typedef struct SvifItem {
    int32_t  kind;            /* SVIF_KIND_* */
    uint32_t flags;           /* SVIF_ITEM_* */
    double   pts;             /* presentation time of the frame / of the first sample */
    double   duration;        /* seconds; 0 if unknown (video) */
    int32_t  width, height;   /* video: size of this decoded frame (before rotation) */
    int32_t  nb_frames;       /* audio: sample frames (each = 2 floats: left, right) */
    int32_t  reserved;
    const float *samples;     /* audio: shim-owned, valid until the next svif_next/svif_seek/svif_close */
    const char *text;         /* text: one event as the decoder gives it, an ASS "Dialogue" line without
                               * its times (ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text);
                               * zero-terminated, valid until the next svif_next/svif_seek/svif_text_choose/svif_close */
} SvifItem;

typedef struct SvifPicture {
    const uint8_t *plane[2];  /* BGRA uses plane[0] only */
    int32_t stride[2];
    int32_t width, height;
    int32_t format;           /* SVIF_PIX_* */
    int32_t color_matrix;     /* NV12: H.273 matrix of the data (taken from the frame) */
    int32_t full_range;       /* NV12: 1 = full range */
    int32_t reserved;
} SvifPicture;

typedef struct SvifStats {
    uint64_t video_frames;    /* video frames returned by svif_next since open */
    uint64_t audio_frames;    /* audio sample frames returned */
    uint64_t decode_errors;   /* packets/frames the decoders rejected */
    uint64_t dropped_packets; /* packets thrown away because a queue was full during a seek */
    uint64_t order_breaks;    /* times strict presentation order was given up (queue full) */
    int32_t  demux_error;     /* 1 if reading stopped on an error rather than a clean end */
    int32_t  hw_active;       /* 1 if the last video frame came from VideoToolbox */
    int32_t  vq_peak, aq_peak;/* highest number of queued packets seen */
} SvifStats;

typedef struct SvifThumb {
    uint8_t *bgra;            /* owned by the shim; release with svif_thumbnail_free */
    int32_t  width, height, stride;
    int32_t  reserved;
    double   pts;             /* time of the frame used */
} SvifThumb;

/* Open a file. On success *out is a handle and SVIF_OK is returned. On failure
 * *out is NULL, a negative code is returned and err (if not NULL, errlen > 0)
 * receives a zero-terminated English message. opts may be NULL for defaults.
 * Only the local file protocol exists in the bundled FFmpeg build. */
int svif_open(const char *path, const SvifOpenOptions *opts, SvifMedia **out,
              char *err, size_t errlen);

/* Free everything. NULL is accepted. */
void svif_close(SvifMedia *m);

/* Fill *info (static facts found at open). */
int svif_info(const SvifMedia *m, SvifInfo *info);

/* Advance to the next item in presentation order. SVIF_OK: *item is filled.
 * SVIF_EOF: nothing left (a later svif_seek makes the handle usable again).
 * After a video item, the frame stays "current" until the next svif_next or
 * svif_seek; convert it with svif_video_convert or svif_video_picture, or do
 * not convert it at all (late frame) - skipping costs nothing. */
int svif_next(SvifMedia *m, SvifItem *item);

/* Convert the current video frame into caller memory, scaled to dst_w x dst_h
 * (0, 0 = the frame's own size). planes/strides/caps have 2 entries; BGRA uses
 * entry 0 only. Needed: BGRA stride >= 4*dst_w, cap >= stride*dst_h; NV12
 * stride[0] >= dst_w, cap[0] >= stride[0]*dst_h, stride[1] >= 2*ceil(dst_w/2),
 * cap[1] >= stride[1]*ceil(dst_h/2). Nothing is written outside
 * stride*rows of each plane. The frame is not rotated.
 * Fast path: if every stride is at least the minimum rounded up to a multiple
 * of 64, the scaler writes straight into the caller's memory (bytes between
 * the row width and the stride may then be overwritten). With tighter strides
 * the picture is converted into the handle's own buffer and copied row by row
 * (one extra copy; this also invalidates pointers from svif_video_picture). */
int svif_video_convert(SvifMedia *m, int32_t pix, int32_t dst_w, int32_t dst_h,
                       uint8_t *const planes[2], const int32_t strides[2],
                       const size_t caps[2]);

/* Same, into a buffer owned by the handle (strides padded to 64); pointers stay
 * valid until the next svif_video_picture, svif_video_convert or svif_close on
 * this handle. */
int svif_video_picture(SvifMedia *m, int32_t pix, int32_t dst_w, int32_t dst_h,
                       SvifPicture *out);

/* If the current video frame is a VideoToolbox frame, return its
 * CVPixelBufferRef (not retained; valid until the next svif_next/svif_seek/
 * svif_close - CFRetain it to keep it). Otherwise NULL. */
void *svif_video_cvpixelbuffer(SvifMedia *m);

/* Seek. The container is positioned at the keyframe at or before t, decoders
 * are flushed and the first frame is decoded. With SVIF_SEEK_EXACT frames are
 * then decoded and discarded up to the frame that is on screen at t. *reached
 * (may be NULL) gets the time of the video frame that the next svif_next will
 * return first. Audio before that time is discarded (to the sample).
 * t is clamped to >= 0. Seeking past the end yields the last frame (exact) or
 * the last keyframe. On SVIF_ERR_SEEK the position is unchanged. */
int svif_seek(SvifMedia *m, double t, uint32_t flags, double *reached);

/* The picture stored in the file (cover of an album), as the bytes of a JPEG
 * or PNG file. *data is owned by the handle and valid until svif_close. The
 * front cover is preferred. SVIF_EOF if there is none. */
int svif_cover(const SvifMedia *m, const uint8_t **data, size_t *len);

/* A text the file says about itself: "title", "artist", "album", "date",
 * "genre", "track"... Zero-terminated UTF-8 as stored, cut to outlen - 1
 * bytes. SVIF_EOF (and an empty string) if the file does not say. */
int svif_tag(const SvifMedia *m, const char *key, char *out, size_t outlen);

/* Subtitles stored in the file as text (SubRip, ASS, WebVTT, MPEG-4 timed
 * text). Pictures of subtitles (DVD, Blu-ray) are not listed. */
int svif_texts(const SvifMedia *m);

/* Language ("cze", "en") and title of track i as the file says, empty if it
 * does not. *flags (may be NULL) gets SVIF_TEXT_*. */
int svif_text_info(const SvifMedia *m, int32_t i, char *lang, size_t langlen,
                   char *title, size_t titlelen, uint32_t *flags);

/* Read track i from now on: its lines come from svif_next as SVIF_KIND_TEXT
 * items as soon as they are read from the file, which is before their time.
 * Lines read already are forgotten, and those of the place where the file is
 * being read are missed; seek to get them. i < 0 reads none. */
int svif_text_choose(SvifMedia *m, int32_t i);

/* Tracks of sound that can be played, the one that plays among them. Zero
 * when the file was opened without sound. */
int svif_sounds(const SvifMedia *m);

/* Language and title of track i as the file says, empty if it does not, the
 * name of its codec and the number of channels (may be NULL). */
int svif_sound_info(const SvifMedia *m, int32_t i, char *lang, size_t langlen,
                    char *title, size_t titlelen, char *codec, size_t codeclen, int32_t *channels);

/* Which of them plays, -1 for none. */
int svif_sound_current(const SvifMedia *m);

/* Play track i from now on. What was read of the old one is thrown away and
 * the new one starts where the file is being read, which is ahead of what was
 * handed out: seek to keep it with the pictures. On failure the old track
 * stays. */
int svif_sound_choose(SvifMedia *m, int32_t i);

/* Make a running or future call on this handle return SVIF_ERR_ABORTED as soon
 * as possible. Safe from any thread. Sticky: afterwards only svif_close is
 * useful. */
void svif_abort(SvifMedia *m);

/* Message for the last failed call on this handle; valid until the next call. */
const char *svif_last_error(const SvifMedia *m);

int svif_stats(const SvifMedia *m, SvifStats *st);

/* One-shot thumbnail: opens the file on its own (no audio), seeks to the
 * keyframe at or before t (t < 0: one tenth of the duration; flags may be
 * SVIF_SEEK_EXACT), scales so that the longer display side is at most max_side
 * (never enlarges), applies pixel aspect ratio and rotation, and returns BGRA.
 * max_side: 16..4096. */
int svif_thumbnail(const char *path, double t, int32_t max_side, uint32_t flags,
                   SvifThumb *out, char *err, size_t errlen);
void svif_thumbnail_free(SvifThumb *t);

/* FFmpeg prints its own diagnostics to stderr. This sets FFmpeg's log level
 * (-8 quiet, 16 errors, 24 warnings, 32 info). It is the one process-wide
 * setting, it lives inside libavutil, and it is the only thing in this API
 * that is not per handle. Never called by the shim itself. */
void svif_set_ffmpeg_log_level(int level);

/* "9.1" etc. and the licence string of the linked libavcodec (static strings). */
const char *svif_ffmpeg_version(void);
const char *svif_ffmpeg_license(void);

#ifdef __cplusplus
}
#endif
#endif
