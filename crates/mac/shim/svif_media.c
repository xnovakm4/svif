/*
 * svif_media.c - see svif_media.h. Written against FFmpeg 9.1
 * (libavcodec 63, libavformat 63, libavutil 61, libswscale 10, libswresample 7).
 * Uses only: avcodec_send_packet/avcodec_receive_frame, AVChannelLayout,
 * swr_alloc_set_opts2, sws_alloc_context + sws_scale_frame (dynamic mode).
 * No global or static mutable state.
 */
#include "svif_media.h"

#include <limits.h>
#include <math.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/avstring.h>
#include <libavutil/avutil.h>
#include <libavutil/dict.h>
#include <libavutil/channel_layout.h>
#include <libavutil/display.h>
#include <libavutil/hwcontext.h>
#include <libavutil/imgutils.h>
#include <libavutil/log.h>
#include <libavutil/mathematics.h>
#include <libavutil/mem.h>
#include <libavutil/opt.h>
#include <libavutil/pixdesc.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>

/* crates/mac/src/media.rs declares the same structures and checks the same sizes. */
_Static_assert(sizeof(SvifOpenOptions) == 32, "SvifOpenOptions");
_Static_assert(sizeof(SvifInfo) == 232, "SvifInfo");
_Static_assert(sizeof(SvifItem) == 56, "SvifItem");
_Static_assert(sizeof(SvifThumb) == 32, "SvifThumb");

#define DEFAULT_FORMATS \
    "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpegts,mpeg,flv,asf,ogg,rm,mxf,dv,nut,wtv,ivf,gxf"

#define DEFAULT_SOUND_FORMATS \
    "mp3,flac,wav,aiff,aac,ogg,mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,asf"

#define MAX_CONSECUTIVE_ERRORS 500
#define MAX_AUDIO_FRAME_SAMPLES (1 << 20)
#define MAX_SAMPLE_RATE 768000
#define MAX_CHANNELS 64
#define MAX_SECONDS 1.0e9

/* fill_head results (positive, internal) */
#define FILL_READY   0
#define FILL_EOF     1
#define FILL_STARVED 2

typedef struct PktQ {
    AVPacket *p[SVIF_VQ_PACKETS > SVIF_AQ_PACKETS ? SVIF_VQ_PACKETS : SVIF_AQ_PACKETS];
    int cap, head, n, peak;
    size_t bytes, max_bytes;
} PktQ;

typedef struct Track {
    int idx;                 /* stream index, -1 = not used */
    AVCodecContext *dec;
    AVRational tb;
    PktQ q;
    int eof_sent, drained;
    AVFrame *head;           /* decoded, not yet handed out */
    int has_head;
    double head_pts, head_dur;
    double next_pts;         /* prediction for frames without a timestamp */
    double last_pkt_time;    /* time of the last packet given to the decoder, NAN if none */
    int errors;              /* decode errors in a row */
} Track;

struct SvifMedia {
    AVFormatContext *fmt;
    Track v, a;
    AVPacket *pkt;
    int demux_eof;
    double start;            /* seconds subtracted from every time */
    double fps;
    int max_side;
    int threads;

    /* current video frame (after svif_next returned video) */
    AVFrame *cur, *sw, *dst, *prev;
    int have_cur, sw_valid;
    SwsContext *sws;
    uint8_t *vbuf[2];
    size_t vbuf_size[2];

    /* audio conversion */
    SwrContext *swr;
    AVChannelLayout swr_in_layout;
    int swr_in_rate, swr_in_fmt;
    int out_rate;
    float *abuf;
    unsigned int abuf_size;  /* bytes */
    double a_clock;
    int a_clock_valid, a_tail_done;
    double a_trim;           /* drop audio before this time; NAN = off */

    /* tracks of sound that can be played, stream indexes */
    int sounds[SVIF_MAX_SOUNDS];
    int n_sounds;

    /* subtitles as text */
    int texts[SVIF_MAX_TEXTS]; /* stream indexes */
    int n_texts;
    int text_idx;            /* the stream being read, -1 = none */
    AVCodecContext *text_dec;
    struct {
        double pts, dur;
        char *text;
    } cue[SVIF_CUES];        /* read and not handed out yet, a ring */
    int cue_head, cue_n;
    char *cue_out;           /* the one handed out last */

    SvifStats st;
    SvifInfo info;
    atomic_int abort_flag;
    char err[256];
};

/* ---------- small helpers ---------- */

static void set_err(char *buf, size_t len, const char *fmt, ...)
{
    if (!buf || !len)
        return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, len, fmt, ap);
    va_end(ap);
}

#define MERR(m, ...) set_err((m)->err, sizeof((m)->err), __VA_ARGS__)

static const char *averr(int e, char *tmp, size_t n)
{
    if (av_strerror(e, tmp, n) < 0)
        snprintf(tmp, n, "error %d", e);
    return tmp;
}

static void copy_name(char *dst, size_t n, const char *src)
{
    if (!src)
        src = "";
    snprintf(dst, n, "%s", src);
}

static int interrupt_cb(void *opaque)
{
    SvifMedia *m = opaque;
    return atomic_load_explicit(&m->abort_flag, memory_order_relaxed);
}

static int aborted(SvifMedia *m)
{
    return atomic_load_explicit(&m->abort_flag, memory_order_relaxed);
}

/* ---------- packet queue ---------- */

static int q_full(const PktQ *q)
{
    return q->n >= q->cap || q->bytes >= q->max_bytes;
}

static void q_push(PktQ *q, AVPacket *p) /* caller checked q->n < array size */
{
    q->p[(q->head + q->n) % q->cap] = p;
    q->n++;
    q->bytes += (size_t)(p->size > 0 ? p->size : 0);
    if (q->n > q->peak)
        q->peak = q->n;
}

static AVPacket *q_pop(PktQ *q)
{
    if (!q->n)
        return NULL;
    AVPacket *p = q->p[q->head];
    q->p[q->head] = NULL;
    q->head = (q->head + 1) % q->cap;
    q->n--;
    size_t sz = (size_t)(p->size > 0 ? p->size : 0);
    q->bytes = q->bytes >= sz ? q->bytes - sz : 0;
    return p;
}

static void q_clear(PktQ *q)
{
    AVPacket *p;
    while ((p = q_pop(q)))
        av_packet_free(&p);
    q->head = 0;
    q->bytes = 0;
}

/* ---------- decode ---------- */

/* FILL_EOF: the sound cannot be decoded and is given up, the pictures go on. */
static int note_error(SvifMedia *m, Track *t)
{
    m->st.decode_errors++;
    if (++t->errors > MAX_CONSECUTIVE_ERRORS) {
        if (t == &m->a && m->v.idx >= 0) {
            q_clear(&t->q);
            m->fmt->streams[t->idx]->discard = AVDISCARD_ALL;
            t->idx = -1;
            t->has_head = 0;
            t->drained = 1;
            return FILL_EOF;
        }
        MERR(m, "too many consecutive decode errors (%d)", t->errors);
        return SVIF_ERR_DECODE;
    }
    return 0;
}

/* Validate a decoded frame and compute its time. 0 = accepted, 1 = rejected. */
static int accept_frame(SvifMedia *m, Track *t)
{
    AVFrame *f = t->head;
    double tb = av_q2d(t->tb);
    double dur = 0.0;

    if (t == &m->v) {
        if (f->width <= 0 || f->height <= 0 || f->width > m->max_side ||
            f->height > m->max_side ||
            (int64_t)f->width * f->height > SVIF_MAX_PIXELS || f->format < 0 ||
            !av_pix_fmt_desc_get(f->format))
            return 1;
        if (f->duration > 0)
            dur = (double)f->duration * tb;
        else if (m->fps > 0)
            dur = 1.0 / m->fps;
    } else {
        if (f->nb_samples <= 0 || f->nb_samples > MAX_AUDIO_FRAME_SAMPLES ||
            f->sample_rate <= 0 || f->sample_rate > MAX_SAMPLE_RATE ||
            f->ch_layout.nb_channels <= 0 || f->ch_layout.nb_channels > MAX_CHANNELS ||
            f->format < 0 || !av_get_sample_fmt_name(f->format))
            return 1;
        dur = (double)f->nb_samples / f->sample_rate;
    }
    if (!(dur >= 0.0) || dur > 3600.0)
        dur = 0.0;

    double pts = NAN;
    if (f->best_effort_timestamp != AV_NOPTS_VALUE)
        pts = (double)f->best_effort_timestamp * tb - m->start;
    if (!isfinite(pts) || fabs(pts) > MAX_SECONDS)
        pts = isfinite(t->next_pts) ? t->next_pts : isfinite(t->last_pkt_time) ? t->last_pkt_time : 0.0;
    t->head_pts = pts;
    t->head_dur = dur;
    t->next_pts = pts + dur;
    return 0;
}

/* ---------- subtitles ---------- */

static void cues_clear(SvifMedia *m)
{
    while (m->cue_n > 0) {
        av_freep(&m->cue[m->cue_head].text);
        m->cue_head = (m->cue_head + 1) % SVIF_CUES;
        m->cue_n--;
    }
    m->cue_head = 0;
    av_freep(&m->cue_out);
}

/* One packet of the chosen track. It is decoded at once and its lines wait for
 * svif_next. A full ring loses its oldest line. Errors only lose the line. */
static void read_text(SvifMedia *m, const AVPacket *p)
{
    AVSubtitle sub;
    int got = 0;
    if (!m->text_dec || p->size <= 0 || p->size > (1 << 20))
        return;
    memset(&sub, 0, sizeof(sub));
    if (avcodec_decode_subtitle2(m->text_dec, &sub, &got, p) < 0 || !got)
        return;
    AVRational tb = m->fmt->streams[m->text_idx]->time_base;
    int64_t pt = p->pts != AV_NOPTS_VALUE ? p->pts : p->dts;
    double at = pt != AV_NOPTS_VALUE ? (double)pt * av_q2d(tb) - m->start : NAN;
    double dur = p->duration > 0 ? (double)p->duration * av_q2d(tb) : 0;
    if (sub.end_display_time != UINT32_MAX && sub.end_display_time > sub.start_display_time)
        dur = (double)(sub.end_display_time - sub.start_display_time) / 1000.0;
    at += (double)sub.start_display_time / 1000.0;
    if (isfinite(at) && fabs(at) <= MAX_SECONDS && isfinite(dur) && dur >= 0) {
        for (unsigned i = 0; i < sub.num_rects; i++) {
            const AVSubtitleRect *r = sub.rects[i];
            if (!r || r->type != SUBTITLE_ASS || !r->ass)
                continue;
            char *text = av_strndup(r->ass, SVIF_CUE_BYTES - 1);
            if (!text)
                break;
            if (m->cue_n == SVIF_CUES) {
                av_freep(&m->cue[m->cue_head].text);
                m->cue_head = (m->cue_head + 1) % SVIF_CUES;
                m->cue_n--;
            }
            int at_i = (m->cue_head + m->cue_n) % SVIF_CUES;
            m->cue[at_i].pts = at;
            m->cue[at_i].dur = dur > 86400.0 ? 0 : dur;
            m->cue[at_i].text = text;
            m->cue_n++;
        }
    }
    avsubtitle_free(&sub);
}

static int is_text_stream(const AVStream *s)
{
    if (s->codecpar->codec_type != AVMEDIA_TYPE_SUBTITLE)
        return 0;
    const AVCodecDescriptor *d = avcodec_descriptor_get(s->codecpar->codec_id);
    return d && (d->props & AV_CODEC_PROP_TEXT_SUB) && avcodec_find_decoder(s->codecpar->codec_id);
}

int svif_texts(const SvifMedia *m)
{
    return m ? m->n_texts : 0;
}

int svif_text_info(const SvifMedia *m, int32_t i, char *lang, size_t langlen,
                   char *title, size_t titlelen, uint32_t *flags)
{
    if (!m || i < 0 || i >= m->n_texts || !lang || !langlen || !title || !titlelen)
        return SVIF_ERR_ARG;
    const AVStream *s = m->fmt->streams[m->texts[i]];
    const AVDictionaryEntry *e = av_dict_get(s->metadata, "language", NULL, 0);
    copy_name(lang, langlen, e && e->value ? e->value : "");
    e = av_dict_get(s->metadata, "title", NULL, 0);
    copy_name(title, titlelen, e && e->value ? e->value : "");
    if (flags)
        *flags = (s->disposition & AV_DISPOSITION_DEFAULT ? SVIF_TEXT_DEFAULT : 0) |
                 (s->disposition & AV_DISPOSITION_FORCED ? SVIF_TEXT_FORCED : 0);
    return SVIF_OK;
}

int svif_text_choose(SvifMedia *m, int32_t i)
{
    if (!m || i >= m->n_texts)
        return SVIF_ERR_ARG;
    m->err[0] = 0;
    if (m->text_idx >= 0)
        m->fmt->streams[m->text_idx]->discard = AVDISCARD_ALL;
    m->text_idx = -1;
    avcodec_free_context(&m->text_dec);
    cues_clear(m);
    if (i < 0)
        return SVIF_OK;
    AVStream *s = m->fmt->streams[m->texts[i]];
    const AVCodec *codec = avcodec_find_decoder(s->codecpar->codec_id);
    AVCodecContext *c = codec ? avcodec_alloc_context3(codec) : NULL;
    if (!c) {
        MERR(m, "no decoder for the subtitles");
        return SVIF_ERR;
    }
    c->pkt_timebase = s->time_base;
    /* Old tracks are in Windows-1250 and the like. The decoder would throw such lines away;
     * the caller finds out what they are written in. */
    c->sub_charenc_mode = FF_SUB_CHARENC_MODE_IGNORE;
    if (avcodec_parameters_to_context(c, s->codecpar) < 0 || avcodec_open2(c, codec, NULL) < 0) {
        avcodec_free_context(&c);
        MERR(m, "the subtitles cannot be read");
        return SVIF_ERR;
    }
    m->text_dec = c;
    m->text_idx = m->texts[i];
    s->discard = AVDISCARD_DEFAULT;
    return SVIF_OK;
}

/*
 * Make sure track t has a decoded head frame.
 * FILL_READY / FILL_EOF / FILL_STARVED (the other track's packet queue is full
 * and we refuse to read further) or a negative SVIF_ERR_*.
 * seeking != 0: instead of starving, throw away the other track's oldest packet.
 */
static int fill_head(SvifMedia *m, Track *t, int seeking)
{
    Track *o = (t == &m->v) ? &m->a : &m->v;
    int eagain_reads = 0;
    char tmp[96];

    if (t->idx < 0)
        return FILL_EOF;
    if (t->has_head)
        return FILL_READY;
    if (t->drained)
        return FILL_EOF;

    for (;;) {
        if (aborted(m)) {
            MERR(m, "aborted");
            return SVIF_ERR_ABORTED;
        }
        int r = avcodec_receive_frame(t->dec, t->head);
        if (r == 0) {
            if (accept_frame(m, t) == 0) {
                t->has_head = 1;
                t->errors = 0;
                return FILL_READY;
            }
            av_frame_unref(t->head);
            if ((r = note_error(m, t)) != 0)
                return r;
            continue;
        }
        if (r == AVERROR_EOF) {
            t->drained = 1;
            return FILL_EOF;
        }
        if (r != AVERROR(EAGAIN)) {
            /* a decode error reported on output; the decoder stays usable */
            if ((r = note_error(m, t)) != 0)
                return r;
            continue;
        }

        /* decoder wants input */
        AVPacket *p = q_pop(&t->q);
        if (p) {
            int64_t pt = p->pts != AV_NOPTS_VALUE ? p->pts : p->dts;
            if (pt != AV_NOPTS_VALUE) {
                double x = (double)pt * av_q2d(t->tb) - m->start;
                if (isfinite(x) && fabs(x) <= MAX_SECONDS)
                    t->last_pkt_time = x;
            }
            r = avcodec_send_packet(t->dec, p);
            av_packet_free(&p);
            if (r < 0 && r != AVERROR_EOF) {
                if (r == AVERROR(ENOMEM)) {
                    MERR(m, "out of memory in decoder");
                    return SVIF_ERR_NOMEM;
                }
                if ((r = note_error(m, t)) != 0)
                    return r;
            }
            continue;
        }
        if (m->demux_eof) {
            if (!t->eof_sent) {
                t->eof_sent = 1;
                r = avcodec_send_packet(t->dec, NULL);
                if (r < 0 && r != AVERROR_EOF) {
                    t->drained = 1;
                    return FILL_EOF;
                }
                continue;
            }
            t->drained = 1; /* EAGAIN after flush: nothing more will come */
            return FILL_EOF;
        }

        /* read one more packet from the file */
        if (o->idx >= 0 && q_full(&o->q)) {
            if (!seeking)
                return FILL_STARVED;
            AVPacket *old = q_pop(&o->q);
            av_packet_free(&old);
            m->st.dropped_packets++;
        }
        r = av_read_frame(m->fmt, m->pkt);
        if (r < 0) {
            if (aborted(m)) {
                MERR(m, "aborted");
                return SVIF_ERR_ABORTED;
            }
            if (r == AVERROR(EAGAIN) && ++eagain_reads < 100)
                continue;
            m->demux_eof = 1;
            if (r != AVERROR_EOF) {
                m->st.demux_error = 1;
                MERR(m, "read stopped: %s", averr(r, tmp, sizeof(tmp)));
            }
            continue;
        }
        if (m->text_idx >= 0 && m->pkt->stream_index == m->text_idx) {
            read_text(m, m->pkt);
            av_packet_unref(m->pkt);
            continue;
        }
        Track *dst = NULL;
        if (m->pkt->stream_index == t->idx)
            dst = t;
        else if (o->idx >= 0 && m->pkt->stream_index == o->idx)
            dst = o;
        if (!dst || dst->q.n >= dst->q.cap) {
            av_packet_unref(m->pkt);
            continue;
        }
        AVPacket *np = av_packet_alloc();
        if (!np) {
            av_packet_unref(m->pkt);
            MERR(m, "out of memory");
            return SVIF_ERR_NOMEM;
        }
        av_packet_move_ref(np, m->pkt);
        q_push(&dst->q, np);
    }
}

/* ---------- audio conversion ---------- */

static int ensure_abuf(SvifMedia *m, int frames)
{
    if (frames < 0 || frames > (1 << 24)) {
        MERR(m, "audio block too large");
        return SVIF_ERR_LIMIT;
    }
    size_t need = (size_t)(frames > 0 ? frames : 1) * 2 * sizeof(float);
    av_fast_malloc(&m->abuf, &m->abuf_size, need);
    if (!m->abuf) {
        m->abuf_size = 0;
        MERR(m, "out of memory");
        return SVIF_ERR_NOMEM;
    }
    return 0;
}

/* Convert the audio head into m->abuf. Returns frames (>= 0) or negative. */
static int convert_audio(SvifMedia *m, double *pts_out)
{
    AVFrame *f = m->a.head;
    AVChannelLayout in = {0};
    char tmp[96];
    int r;

    if (f->ch_layout.order == AV_CHANNEL_ORDER_UNSPEC || !av_channel_layout_check(&f->ch_layout)) {
        av_channel_layout_default(&in, f->ch_layout.nb_channels);
    } else if ((r = av_channel_layout_copy(&in, &f->ch_layout)) < 0) {
        MERR(m, "channel layout: %s", averr(r, tmp, sizeof(tmp)));
        return SVIF_ERR_NOMEM;
    }

    if (!m->swr || m->swr_in_rate != f->sample_rate || m->swr_in_fmt != f->format ||
        av_channel_layout_compare(&m->swr_in_layout, &in) != 0) {
        AVChannelLayout out = AV_CHANNEL_LAYOUT_STEREO;
        swr_free(&m->swr);
        av_channel_layout_uninit(&m->swr_in_layout);
        r = swr_alloc_set_opts2(&m->swr, &out, AV_SAMPLE_FMT_FLT, m->out_rate,
                                &in, f->format, f->sample_rate, 0, NULL);
        if (r >= 0)
            r = swr_init(m->swr);
        if (r < 0) {
            swr_free(&m->swr);
            av_channel_layout_uninit(&in);
            m->st.decode_errors++;
            return 0; /* cannot convert this layout/format: deliver nothing */
        }
        m->swr_in_layout = in; /* ownership moves */
        memset(&in, 0, sizeof(in));
        m->swr_in_rate = f->sample_rate;
        m->swr_in_fmt = f->format;
        m->a_clock_valid = 0;
    }
    av_channel_layout_uninit(&in);

    double delay = (double)swr_get_delay(m->swr, m->out_rate) / m->out_rate;
    int cap = swr_get_out_samples(m->swr, f->nb_samples);
    if (cap < 0) {
        m->st.decode_errors++;
        return 0;
    }
    cap += 32;
    if ((r = ensure_abuf(m, cap)) < 0) {
        /* one block out of all bounds is left out like any other bad one */
        if (r != SVIF_ERR_LIMIT)
            return r;
        m->st.decode_errors++;
        return 0;
    }
    uint8_t *outp[1] = { (uint8_t *)m->abuf };
    int n = swr_convert(m->swr, outp, cap, (const uint8_t *const *)f->extended_data, f->nb_samples);
    if (n < 0) {
        m->st.decode_errors++;
        return 0;
    }
    double in_pts = m->a.head_pts - delay;
    if (!m->a_clock_valid || fabs(in_pts - m->a_clock) > 0.08) {
        m->a_clock = in_pts;
        m->a_clock_valid = 1;
    }
    *pts_out = m->a_clock;
    m->a_clock += (double)n / m->out_rate;
    return n;
}

/* ---------- reset ---------- */

static void reset_track(Track *t)
{
    if (t->idx < 0)
        return;
    q_clear(&t->q);
    if (t->dec)
        avcodec_flush_buffers(t->dec);
    av_frame_unref(t->head);
    t->has_head = 0;
    t->eof_sent = t->drained = 0;
    t->next_pts = NAN;
    t->last_pkt_time = NAN;
}

static void reset_state(SvifMedia *m)
{
    reset_track(&m->v);
    reset_track(&m->a);
    cues_clear(m);
    if (m->text_dec)
        avcodec_flush_buffers(m->text_dec);
    m->demux_eof = 0;
    av_frame_unref(m->cur);
    av_frame_unref(m->sw);
    av_frame_unref(m->prev);
    m->have_cur = m->sw_valid = 0;
    swr_free(&m->swr);
    m->a_clock_valid = 0;
    m->a_tail_done = 0;
    m->a_trim = NAN;
    m->v.errors = m->a.errors = 0;
}

/* ---------- open / close ---------- */

static enum AVPixelFormat pick_format(AVCodecContext *c, const enum AVPixelFormat *list)
{
    (void)c;
    for (const enum AVPixelFormat *p = list; *p != AV_PIX_FMT_NONE; p++)
        if (*p == AV_PIX_FMT_VIDEOTOOLBOX)
            return *p;
    for (const enum AVPixelFormat *p = list; *p != AV_PIX_FMT_NONE; p++) {
        const AVPixFmtDescriptor *d = av_pix_fmt_desc_get(*p);
        if (d && !(d->flags & AV_PIX_FMT_FLAG_HWACCEL))
            return *p;
    }
    return AV_PIX_FMT_NONE;
}

static int rotation_of(const AVCodecParameters *par)
{
    const AVPacketSideData *sd = av_packet_side_data_get(par->coded_side_data,
                                                         par->nb_coded_side_data,
                                                         AV_PKT_DATA_DISPLAYMATRIX);
    if (!sd || sd->size < 9 * sizeof(int32_t))
        return 0;
    double a = av_display_rotation_get((const int32_t *)sd->data); /* counter-clockwise */
    if (!isfinite(a))
        return 0;
    long q = lrint(-a / 90.0);
    int rot = (int)(((q % 4) + 4) % 4) * 90;
    return rot;
}

static void display_size(int w, int h, AVRational sar, int rot, int *dw, int *dh)
{
    double ww = w, hh = h;
    if (sar.num > 0 && sar.den > 0 && sar.num != sar.den) {
        double r = (double)sar.num / sar.den;
        if (r >= 0.1 && r <= 10.0) {
            if (r > 1.0)
                ww = w * r;
            else
                hh = h / r;
        }
    }
    int iw = (int)lrint(ww), ih = (int)lrint(hh);
    if (iw < 1) iw = 1;
    if (ih < 1) ih = 1;
    if (rot == 90 || rot == 270) {
        *dw = ih;
        *dh = iw;
    } else {
        *dw = iw;
        *dh = ih;
    }
}

static int open_decoder(AVFormatContext *fmt, int idx, int threads, int thread_type,
                        int want_hw, AVCodecContext **out, char *err, size_t errlen)
{
    AVStream *st = fmt->streams[idx];
    char tmp[96];
    const AVCodec *codec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!codec) {
        set_err(err, errlen, "no decoder for codec '%s'", avcodec_get_name(st->codecpar->codec_id));
        return SVIF_ERR_NO_VIDEO;
    }
    AVCodecContext *c = avcodec_alloc_context3(codec);
    if (!c) {
        set_err(err, errlen, "out of memory");
        return SVIF_ERR_NOMEM;
    }
    int r = avcodec_parameters_to_context(c, st->codecpar);
    if (r < 0) {
        set_err(err, errlen, "codec parameters: %s", averr(r, tmp, sizeof(tmp)));
        avcodec_free_context(&c);
        return SVIF_ERR;
    }
    c->pkt_timebase = st->time_base;
    c->thread_count = threads; /* 0 = automatic */
    if (thread_type)
        c->thread_type = thread_type;
    c->max_pixels = SVIF_MAX_PIXELS;
    if (want_hw) {
        AVBufferRef *dev = NULL;
        if (av_hwdevice_ctx_create(&dev, AV_HWDEVICE_TYPE_VIDEOTOOLBOX, NULL, NULL, 0) >= 0) {
            c->hw_device_ctx = dev; /* owned by the codec context from here */
            c->get_format = pick_format;
        }
    }
    r = avcodec_open2(c, codec, NULL);
    if (r < 0) {
        set_err(err, errlen, "cannot open decoder '%s': %s", codec->name, averr(r, tmp, sizeof(tmp)));
        avcodec_free_context(&c);
        return SVIF_ERR;
    }
    *out = c;
    return SVIF_OK;
}

static int sound_usable(const AVStream *s)
{
    const AVCodecParameters *p = s->codecpar;
    return p->codec_type == AVMEDIA_TYPE_AUDIO && s->time_base.num > 0 && s->time_base.den > 0 &&
           p->sample_rate > 0 && p->sample_rate <= MAX_SAMPLE_RATE && p->ch_layout.nb_channels > 0 &&
           p->ch_layout.nb_channels <= MAX_CHANNELS && avcodec_find_decoder(p->codec_id);
}

static void sound_facts(SvifMedia *m)
{
    SvifInfo *in = &m->info;
    AVCodecParameters *ap = m->fmt->streams[m->a.idx]->codecpar;
    in->src_sample_rate = ap->sample_rate;
    in->src_channels = ap->ch_layout.nb_channels;
    copy_name(in->audio_codec, sizeof(in->audio_codec), avcodec_get_name(ap->codec_id));
}

int svif_sounds(const SvifMedia *m)
{
    return m ? m->n_sounds : 0;
}

int svif_sound_info(const SvifMedia *m, int32_t i, char *lang, size_t langlen,
                    char *title, size_t titlelen, char *codec, size_t codeclen, int32_t *channels)
{
    if (!m || i < 0 || i >= m->n_sounds || !lang || !langlen || !title || !titlelen || !codec || !codeclen)
        return SVIF_ERR_ARG;
    const AVStream *s = m->fmt->streams[m->sounds[i]];
    const AVDictionaryEntry *e = av_dict_get(s->metadata, "language", NULL, 0);
    copy_name(lang, langlen, e && e->value ? e->value : "");
    e = av_dict_get(s->metadata, "title", NULL, 0);
    copy_name(title, titlelen, e && e->value ? e->value : "");
    copy_name(codec, codeclen, avcodec_get_name(s->codecpar->codec_id));
    if (channels)
        *channels = s->codecpar->ch_layout.nb_channels;
    return SVIF_OK;
}

int svif_sound_current(const SvifMedia *m)
{
    for (int i = 0; m && i < m->n_sounds; i++)
        if (m->sounds[i] == m->a.idx)
            return i;
    return -1;
}

int svif_sound_choose(SvifMedia *m, int32_t i)
{
    /* a sound that was given up for its errors has no index, and another track may be fine */
    if (!m || i < 0 || i >= m->n_sounds)
        return SVIF_ERR_ARG;
    m->err[0] = 0;
    int idx = m->sounds[i];
    if (idx == m->a.idx)
        return SVIF_OK;
    AVStream *s = m->fmt->streams[idx];
    AVCodecContext *dec = NULL;
    /* the old track plays on when the new one cannot */
    if (open_decoder(m->fmt, idx, 1, 0, 0, &dec, m->err, sizeof(m->err)) != SVIF_OK)
        return SVIF_ERR;
    if (m->a.idx >= 0)
        m->fmt->streams[m->a.idx]->discard = AVDISCARD_ALL;
    q_clear(&m->a.q);
    avcodec_free_context(&m->a.dec);
    av_frame_unref(m->a.head);
    m->a.has_head = 0;
    m->a.eof_sent = m->a.drained = 0;
    m->a.next_pts = NAN;
    m->a.last_pkt_time = NAN;
    m->a.errors = 0;
    m->a.dec = dec;
    m->a.idx = idx;
    m->a.tb = s->time_base;
    s->discard = AVDISCARD_DEFAULT;
    swr_free(&m->swr);
    m->a_clock_valid = 0;
    m->a_tail_done = 0;
    sound_facts(m);
    return SVIF_OK;
}

void svif_close(SvifMedia *m)
{
    if (!m)
        return;
    q_clear(&m->v.q);
    q_clear(&m->a.q);
    avcodec_free_context(&m->v.dec);
    avcodec_free_context(&m->a.dec);
    avcodec_free_context(&m->text_dec);
    cues_clear(m);
    av_frame_free(&m->v.head);
    av_frame_free(&m->a.head);
    av_frame_free(&m->cur);
    av_frame_free(&m->sw);
    av_frame_free(&m->prev);
    if (m->dst) {
        /* dst never owns its planes */
        memset(m->dst->data, 0, sizeof(m->dst->data));
        av_frame_free(&m->dst);
    }
    av_packet_free(&m->pkt);
    sws_free_context(&m->sws);
    swr_free(&m->swr);
    av_channel_layout_uninit(&m->swr_in_layout);
    av_freep(&m->vbuf[0]);
    av_freep(&m->vbuf[1]);
    av_freep(&m->abuf);
    avformat_close_input(&m->fmt);
    av_free(m);
}

int svif_open(const char *path, const SvifOpenOptions *opts, SvifMedia **out,
              char *err, size_t errlen)
{
    SvifOpenOptions o = {0};
    char tmp[96];
    int r, code = SVIF_ERR;

    if (err && errlen)
        err[0] = 0;
    if (out)
        *out = NULL;
    if (!path || !out || !path[0]) {
        set_err(err, errlen, "bad argument");
        return SVIF_ERR_ARG;
    }
    if (opts) {
        if (opts->struct_size < sizeof(uint32_t) * 2) {
            set_err(err, errlen, "bad options size");
            return SVIF_ERR_ARG;
        }
        memcpy(&o, opts, opts->struct_size < sizeof(o) ? opts->struct_size : sizeof(o));
    }
    if (o.audio_rate == 0)
        o.audio_rate = 48000;
    if (o.audio_rate < 8000 || o.audio_rate > 192000 || o.threads < 0 || o.threads > 64 ||
        o.max_side < 0) {
        set_err(err, errlen, "bad option value");
        return SVIF_ERR_ARG;
    }
    if (o.max_side == 0 || o.max_side > SVIF_MAX_SIDE)
        o.max_side = SVIF_MAX_SIDE;
    int audio_only = (o.flags & SVIF_OPEN_AUDIO_ONLY) != 0;
    if (audio_only && (o.flags & SVIF_OPEN_NO_AUDIO)) {
        set_err(err, errlen, "bad option value");
        return SVIF_ERR_ARG;
    }

    size_t plen = strlen(path);
    if (plen > 16384) {
        set_err(err, errlen, "path too long");
        return SVIF_ERR_ARG;
    }

    SvifMedia *m = av_mallocz(sizeof(*m));
    if (!m) {
        set_err(err, errlen, "out of memory");
        return SVIF_ERR_NOMEM;
    }
    atomic_init(&m->abort_flag, 0);
    m->v.idx = m->a.idx = m->text_idx = -1;
#ifdef SVIF_TEST_QUEUE_CAP /* test builds only: tiny queues to exercise starvation */
    m->v.q.cap = SVIF_TEST_QUEUE_CAP;
    m->a.q.cap = SVIF_TEST_QUEUE_CAP;
#else
    m->v.q.cap = SVIF_VQ_PACKETS;
    m->a.q.cap = SVIF_AQ_PACKETS;
#endif
    m->v.q.max_bytes = SVIF_VQ_BYTES;
    m->a.q.max_bytes = SVIF_AQ_BYTES;
    m->v.next_pts = m->a.next_pts = NAN;
    m->v.last_pkt_time = m->a.last_pkt_time = NAN;
    m->a_trim = NAN;
    m->max_side = o.max_side;
    m->out_rate = o.audio_rate;
    m->threads = o.threads;

    m->v.head = av_frame_alloc();
    m->a.head = av_frame_alloc();
    m->cur = av_frame_alloc();
    m->sw = av_frame_alloc();
    m->dst = av_frame_alloc();
    m->prev = av_frame_alloc();
    m->pkt = av_packet_alloc();
    m->sws = sws_alloc_context();
    m->fmt = avformat_alloc_context();
    /* "file:" in front stops libavformat from reading "name:rest" in a
     * relative path as a protocol name */
    char *url = av_malloc(plen + 6);
    if (!m->v.head || !m->a.head || !m->cur || !m->sw || !m->dst || !m->prev || !m->pkt ||
        !m->sws || !m->fmt || !url) {
        av_free(url);
        set_err(err, errlen, "out of memory");
        code = SVIF_ERR_NOMEM;
        goto fail;
    }
    memcpy(url, "file:", 5);
    memcpy(url + 5, path, plen + 1);

    m->fmt->interrupt_callback.callback = interrupt_cb;
    m->fmt->interrupt_callback.opaque = m;
    const char *allow = o.format_allowlist ? o.format_allowlist
                      : audio_only ? DEFAULT_SOUND_FORMATS : DEFAULT_FORMATS;
    r = 0;
    if (strcmp(allow, "*") != 0)
        r = av_opt_set(m->fmt, "format_whitelist", allow, 0);
    if (r >= 0)
        r = av_opt_set(m->fmt, "protocol_whitelist", "file", 0);
    if (r >= 0)
        r = av_opt_set_int(m->fmt, "max_streams", 128, 0);
    if (r < 0) {
        av_free(url);
        set_err(err, errlen, "cannot set demuxer options: %s", averr(r, tmp, sizeof(tmp)));
        goto fail;
    }

    r = avformat_open_input(&m->fmt, url, NULL, NULL); /* frees m->fmt on failure */
    av_free(url);
    if (r < 0) {
        set_err(err, errlen, "cannot open: %s", averr(r, tmp, sizeof(tmp)));
        code = SVIF_ERR_OPEN;
        goto fail;
    }
    r = avformat_find_stream_info(m->fmt, NULL);
    if (r < 0) {
        set_err(err, errlen, "cannot read stream information: %s", averr(r, tmp, sizeof(tmp)));
        code = SVIF_ERR_OPEN;
        goto fail;
    }

    /* a file with sound only has no video track at all: vi, vs and vp stay empty */
    /* A track that this build can decode comes first. With none, the best one is taken, to
     * say what is wrong with it. */
    const AVCodec *can = NULL;
    int vi = audio_only ? -1 : av_find_best_stream(m->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, &can, 0);
    if (!audio_only && (vi < 0 || (m->fmt->streams[vi]->disposition & AV_DISPOSITION_ATTACHED_PIC)))
        vi = av_find_best_stream(m->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    if (!audio_only && (vi < 0 || (unsigned)vi >= m->fmt->nb_streams ||
        (m->fmt->streams[vi]->disposition & AV_DISPOSITION_ATTACHED_PIC))) {
        set_err(err, errlen, "no video stream");
        code = SVIF_ERR_NO_VIDEO;
        goto fail;
    }
    AVStream *vs = audio_only ? NULL : m->fmt->streams[vi];
    AVCodecParameters *vp = vs ? vs->codecpar : NULL;
    if (!vp)
        goto sound;
    if (vp->width <= 0 || vp->height <= 0) {
        set_err(err, errlen, "video size unknown");
        code = SVIF_ERR_NO_VIDEO;
        goto fail;
    }
    if (vp->width > m->max_side || vp->height > m->max_side ||
        (int64_t)vp->width * vp->height > SVIF_MAX_PIXELS) {
        set_err(err, errlen, "video size %dx%d is over the limit", vp->width, vp->height);
        code = SVIF_ERR_LIMIT;
        goto fail;
    }
    if (vs->time_base.num <= 0 || vs->time_base.den <= 0) {
        set_err(err, errlen, "bad video time base");
        code = SVIF_ERR_NO_VIDEO;
        goto fail;
    }

    /* AV1 has no software decoder in the bundled build: always try hardware */
    int want_hw = (o.flags & SVIF_OPEN_HWACCEL) || vp->codec_id == AV_CODEC_ID_AV1;
    int ttype = (o.flags & SVIF_OPEN_SLICE_ONLY) ? FF_THREAD_SLICE : 0;
    code = open_decoder(m->fmt, vi, o.threads, ttype, want_hw, &m->v.dec, err, errlen);
    if (code != SVIF_OK)
        goto fail;
    m->v.idx = vi;
    m->v.tb = vs->time_base;

sound:;
    int ai = -1;
    int audio_dropped = 0;
    if (!(o.flags & SVIF_OPEN_NO_AUDIO)) {
        ai = av_find_best_stream(m->fmt, AVMEDIA_TYPE_AUDIO, -1, vi, &can, 0);
        if (ai < 0)
            ai = av_find_best_stream(m->fmt, AVMEDIA_TYPE_AUDIO, -1, vi, NULL, 0);
        if (ai >= 0 && (unsigned)ai < m->fmt->nb_streams) {
            AVStream *as = m->fmt->streams[ai];
            AVCodecParameters *ap = as->codecpar;
            if (as->time_base.num <= 0 || as->time_base.den <= 0 || ap->sample_rate <= 0 ||
                ap->sample_rate > MAX_SAMPLE_RATE || ap->ch_layout.nb_channels <= 0 ||
                ap->ch_layout.nb_channels > MAX_CHANNELS ||
                open_decoder(m->fmt, ai, 1, 0, 0, &m->a.dec, NULL, 0) != SVIF_OK) {
                audio_dropped = 1;
                ai = -1;
            } else {
                m->a.idx = ai;
                m->a.tb = as->time_base;
            }
        } else {
            ai = -1;
            for (unsigned i = 0; i < m->fmt->nb_streams; i++)
                if (m->fmt->streams[i]->codecpar->codec_type == AVMEDIA_TYPE_AUDIO)
                    audio_dropped = 1; /* audio exists but no decoder */
        }
        /* the one that was found best cannot be played: any other that can */
        for (unsigned i = 0; i < m->fmt->nb_streams && m->a.idx < 0 && audio_dropped; i++)
            if (sound_usable(m->fmt->streams[i]) &&
                open_decoder(m->fmt, (int)i, 1, 0, 0, &m->a.dec, NULL, 0) == SVIF_OK) {
                m->a.idx = (int)i;
                m->a.tb = m->fmt->streams[i]->time_base;
                audio_dropped = 0;
            }
        /* the last place is kept for the one that plays, until it is in */
        for (unsigned i = 0; i < m->fmt->nb_streams && m->a.idx >= 0 && m->n_sounds < SVIF_MAX_SOUNDS; i++)
            if ((int)i == m->a.idx ||
                (sound_usable(m->fmt->streams[i]) &&
                 (m->n_sounds < SVIF_MAX_SOUNDS - 1 || (int)i > m->a.idx)))
                m->sounds[m->n_sounds++] = (int)i;
    }
    if (audio_only && m->a.idx < 0) {
        set_err(err, errlen, audio_dropped ? "no decoder for the sound" : "no sound in the file");
        code = SVIF_ERR_NO_VIDEO;
        goto fail;
    }
    for (unsigned i = 0; i < m->fmt->nb_streams; i++)
        if ((int)i != m->v.idx && (int)i != m->a.idx)
            m->fmt->streams[i]->discard = AVDISCARD_ALL;
    m->text_idx = -1;
    for (unsigned i = 0; i < m->fmt->nb_streams && m->n_texts < SVIF_MAX_TEXTS && m->v.idx >= 0; i++)
        if (is_text_stream(m->fmt->streams[i]))
            m->texts[m->n_texts++] = (int)i;

    /* static information */
    SvifInfo *in = &m->info;
    if (m->fmt->start_time != AV_NOPTS_VALUE)
        m->start = (double)m->fmt->start_time / AV_TIME_BASE;
    if (!isfinite(m->start) || fabs(m->start) > MAX_SECONDS)
        m->start = 0.0;
    in->start_time = m->start;
    double dur = 0.0;
    if (m->fmt->duration != AV_NOPTS_VALUE && m->fmt->duration > 0)
        dur = (double)m->fmt->duration / AV_TIME_BASE;
    else if (vs && vs->duration != AV_NOPTS_VALUE && vs->duration > 0)
        dur = (double)vs->duration * av_q2d(vs->time_base);
    else if (!vs && m->fmt->streams[m->a.idx]->duration != AV_NOPTS_VALUE &&
             m->fmt->streams[m->a.idx]->duration > 0)
        dur = (double)m->fmt->streams[m->a.idx]->duration * av_q2d(m->a.tb);
    if (!isfinite(dur) || dur < 0 || dur > MAX_SECONDS)
        dur = 0.0;
    in->duration = dur;
    in->sar_num = in->sar_den = 1;
    if (vs) {
        AVRational fr = av_guess_frame_rate(m->fmt, vs, NULL);
        m->fps = (fr.num > 0 && fr.den > 0) ? av_q2d(fr) : 0.0;
        if (!isfinite(m->fps) || m->fps > 1000.0)
            m->fps = 0.0;
        in->frame_rate = m->fps;
        AVRational sar = av_guess_sample_aspect_ratio(m->fmt, vs, NULL);
        if (sar.num <= 0 || sar.den <= 0)
            sar = (AVRational){1, 1};
        in->sar_num = sar.num;
        in->sar_den = sar.den;
        in->rotation = rotation_of(vp);
        in->coded_width = vp->width;
        in->coded_height = vp->height;
        display_size(vp->width, vp->height, sar, in->rotation, &in->width, &in->height);
        const AVPixFmtDescriptor *pd = av_pix_fmt_desc_get(vp->format);
        in->bit_depth = pd ? pd->comp[0].depth : 0;
        in->color_matrix = vp->color_space;
        in->color_primaries = vp->color_primaries;
        in->color_transfer = vp->color_trc;
        in->full_range = vp->color_range == AVCOL_RANGE_JPEG;
        copy_name(in->video_codec, sizeof(in->video_codec), avcodec_get_name(vp->codec_id));
        copy_name(in->pix_fmt, sizeof(in->pix_fmt), pd ? pd->name : "");
    }
    if (m->fmt->bit_rate > 0 && m->fmt->bit_rate <= INT32_MAX)
        in->bit_rate = (int32_t)m->fmt->bit_rate;
    in->seekable = m->fmt->pb ? !!(m->fmt->pb->seekable & AVIO_SEEKABLE_NORMAL) : 0;
    in->audio_dropped = audio_dropped;
    in->has_audio = m->a.idx >= 0;
    in->audio_rate = in->has_audio ? m->out_rate : 0;
    if (in->has_audio)
        sound_facts(m);
    copy_name(in->format_name, sizeof(in->format_name), m->fmt->iformat ? m->fmt->iformat->name : "");

    *out = m;
    return SVIF_OK;

fail:
    svif_close(m);
    return code < 0 ? code : SVIF_ERR;
}

int svif_info(const SvifMedia *m, SvifInfo *info)
{
    if (!m || !info)
        return SVIF_ERR_ARG;
    *info = m->info;
    return SVIF_OK;
}

const char *svif_last_error(const SvifMedia *m)
{
    return m ? m->err : "no handle";
}

void svif_abort(SvifMedia *m)
{
    if (m)
        atomic_store_explicit(&m->abort_flag, 1, memory_order_relaxed);
}

int svif_stats(const SvifMedia *m, SvifStats *st)
{
    if (!m || !st)
        return SVIF_ERR_ARG;
    *st = m->st;
    st->vq_peak = m->v.q.peak;
    st->aq_peak = m->a.q.peak;
    return SVIF_OK;
}

/* ---------- next ---------- */

/* The time the audio head will be reported with: the running sample clock
 * while it agrees with the container timestamp (which may be rounded to 1 ms),
 * else the container timestamp. Keeps the ordering decision and the reported
 * times consistent. */
static double audio_head_time(SvifMedia *m)
{
    double p = m->a.head_pts;
    if (m->swr && m->a_clock_valid) {
        double delay = (double)swr_get_delay(m->swr, m->out_rate) / m->out_rate;
        if (fabs(p - delay - m->a_clock) <= 0.08)
            return m->a_clock;
    }
    return p;
}

int svif_next(SvifMedia *m, SvifItem *item)
{
    if (!m || !item)
        return SVIF_ERR_ARG;
    memset(item, 0, sizeof(*item));
    m->err[0] = 0;
    if (aborted(m)) {
        MERR(m, "aborted");
        return SVIF_ERR_ABORTED;
    }

    for (int guard = 0; guard < 1000000; guard++) {
        if (m->cue_n > 0) {
            av_freep(&m->cue_out);
            m->cue_out = m->cue[m->cue_head].text;
            m->cue[m->cue_head].text = NULL;
            item->kind = SVIF_KIND_TEXT;
            item->pts = m->cue[m->cue_head].pts;
            item->duration = m->cue[m->cue_head].dur;
            item->text = m->cue_out;
            m->cue_head = (m->cue_head + 1) % SVIF_CUES;
            m->cue_n--;
            return SVIF_OK;
        }
        int rv = fill_head(m, &m->v, 0);
        if (rv < 0)
            return rv;
        int ra = fill_head(m, &m->a, 0);
        if (ra < 0)
            return ra;

        /* audio decoder is finished: hand out what is left inside the
         * resampler before any later video (skipped if a seek landed past
         * the end of the audio) */
        if (ra == FILL_EOF && m->swr && !m->a_tail_done &&
            (rv != FILL_READY || !m->a_clock_valid || m->a_clock < m->v.head_pts)) {
            m->a_tail_done = 1;
            int cap = swr_get_out_samples(m->swr, 0);
            if (cap > 0 && isnan(m->a_trim) && m->a_clock_valid) {
                int e = ensure_abuf(m, cap);
                if (e < 0)
                    return e;
                uint8_t *outp[1] = { (uint8_t *)m->abuf };
                int n = swr_convert(m->swr, outp, cap, NULL, 0);
                if (n > 0) {
                    item->kind = SVIF_KIND_AUDIO;
                    item->pts = m->a_clock;
                    item->duration = (double)n / m->out_rate;
                    item->nb_frames = n;
                    item->samples = m->abuf;
                    m->a_clock += item->duration;
                    m->st.audio_frames += (uint64_t)n;
                    return SVIF_OK;
                }
            }
        }

        int pick_video;
        if (rv == FILL_READY && ra == FILL_READY) {
            pick_video = m->v.head_pts <= audio_head_time(m);
        } else if (rv == FILL_READY) {
            pick_video = 1;
            if (ra == FILL_STARVED)
                m->st.order_breaks++;
        } else if (ra == FILL_READY) {
            pick_video = 0;
            if (rv == FILL_STARVED)
                m->st.order_breaks++;
        } else if (rv == FILL_EOF && ra == FILL_EOF) {
            if (m->cue_n > 0)
                continue; /* lines read with the last packets of the file */
            return SVIF_EOF;
        } else {
            continue; /* one side starved, the other just made room: try again */
        }

        if (pick_video) {
            AVFrame *f = m->v.head;
            av_frame_unref(m->cur);
            av_frame_unref(m->sw);
            m->sw_valid = 0;
            av_frame_move_ref(m->cur, f);
            m->v.has_head = 0;
            m->have_cur = 1;
            item->kind = SVIF_KIND_VIDEO;
            item->pts = m->v.head_pts;
            item->duration = m->v.head_dur;
            item->width = m->cur->width;
            item->height = m->cur->height;
            if (m->cur->flags & AV_FRAME_FLAG_KEY)
                item->flags |= SVIF_ITEM_KEYFRAME;
            if (m->cur->flags & AV_FRAME_FLAG_CORRUPT)
                item->flags |= SVIF_ITEM_CORRUPT;
            m->st.hw_active = m->cur->format == AV_PIX_FMT_VIDEOTOOLBOX;
            if (m->st.hw_active)
                item->flags |= SVIF_ITEM_HW;
            m->st.video_frames++;
            return SVIF_OK;
        }

        double pts = 0.0;
        int n = convert_audio(m, &pts);
        av_frame_unref(m->a.head);
        m->a.has_head = 0;
        if (n < 0)
            return n;
        const float *s = m->abuf;
        if (!isnan(m->a_trim)) {
            double end = pts + (double)n / m->out_rate;
            if (end <= m->a_trim)
                continue; /* wholly before the seek point */
            if (pts < m->a_trim) {
                int k = (int)lrint((m->a_trim - pts) * m->out_rate);
                if (k < 0) k = 0;
                if (k > n) k = n;
                s += (size_t)k * 2;
                n -= k;
                pts += (double)k / m->out_rate;
            }
            m->a_trim = NAN;
        }
        if (n <= 0)
            continue;
        item->kind = SVIF_KIND_AUDIO;
        item->pts = pts;
        item->duration = (double)n / m->out_rate;
        item->nb_frames = n;
        item->samples = s;
        m->st.audio_frames += (uint64_t)n;
        return SVIF_OK;
    }
    MERR(m, "internal: no progress");
    return SVIF_ERR;
}

/* ---------- video conversion ---------- */

static int source_frame(SvifMedia *m, AVFrame **src)
{
    char tmp[96];
    if (!m->have_cur) {
        MERR(m, "no current video frame");
        return SVIF_ERR_ARG;
    }
    const AVPixFmtDescriptor *d = av_pix_fmt_desc_get(m->cur->format);
    if (!d) {
        MERR(m, "unknown pixel format");
        return SVIF_ERR;
    }
    if (!(d->flags & AV_PIX_FMT_FLAG_HWACCEL)) {
        *src = m->cur;
        return 0;
    }
    if (!m->sw_valid) {
        av_frame_unref(m->sw);
        int r = av_hwframe_transfer_data(m->sw, m->cur, 0);
        if (r >= 0)
            r = av_frame_copy_props(m->sw, m->cur);
        if (r < 0) {
            av_frame_unref(m->sw);
            MERR(m, "cannot read hardware frame: %s", averr(r, tmp, sizeof(tmp)));
            return SVIF_ERR;
        }
        m->sw_valid = 1;
    }
    *src = m->sw;
    return 0;
}

static int check_dst_size(SvifMedia *m, const AVFrame *src, int32_t *w, int32_t *h)
{
    if (*w == 0 && *h == 0) {
        *w = src->width;
        *h = src->height;
    }
    if (*w <= 0 || *h <= 0 || *w > m->max_side || *h > m->max_side ||
        (int64_t)*w * *h > SVIF_MAX_PIXELS) {
        MERR(m, "bad output size %dx%d", *w, *h);
        return SVIF_ERR_LIMIT;
    }
    return 0;
}

static int plane_needs(int pix, int w, int h, int min_stride[2], int rows[2])
{
    if (pix == SVIF_PIX_BGRA) {
        min_stride[0] = w * 4; /* w <= 16384, no overflow */
        rows[0] = h;
        min_stride[1] = rows[1] = 0;
        return 1;
    }
    if (pix == SVIF_PIX_NV12) {
        min_stride[0] = w;
        rows[0] = h;
        min_stride[1] = ((w + 1) / 2) * 2;
        rows[1] = (h + 1) / 2;
        return 2;
    }
    return 0;
}

static int scale_into(SvifMedia *m, AVFrame *src, int pix, int w, int h,
                      uint8_t *const planes[2], const int strides[2], unsigned sws_flags)
{
    char tmp[96];
    AVFrame *d = m->dst;
    memset(d->data, 0, sizeof(d->data));
    av_frame_unref(d);
    d->width = w;
    d->height = h;
    if (pix == SVIF_PIX_BGRA) {
        d->format = AV_PIX_FMT_BGRA;
        d->color_range = AVCOL_RANGE_JPEG;
        d->data[0] = planes[0];
        d->linesize[0] = strides[0];
    } else {
        d->format = AV_PIX_FMT_NV12;
        d->colorspace = src->colorspace;
        d->color_primaries = src->color_primaries;
        d->color_trc = src->color_trc;
        d->chroma_location = src->chroma_location; /* no chroma re-siting */
        d->color_range = src->color_range == AVCOL_RANGE_JPEG ? AVCOL_RANGE_JPEG : AVCOL_RANGE_MPEG;
        d->data[0] = planes[0];
        d->linesize[0] = strides[0];
        d->data[1] = planes[1];
        d->linesize[1] = strides[1];
    }
    if (src->format == d->format && src->width == w && src->height == h) {
        /* Same format and size: copy the planes here. FFmpeg 9.1's threaded
         * sws_scale_frame() leaves chroma rows unwritten at slice boundaries
         * for the NV12 -> NV12 pass-through (seen with VideoToolbox frames). */
        int ms[2], rows[2];
        int np = plane_needs(pix, w, h, ms, rows);
        int ok = 1;
        for (int i = 0; i < np; i++)
            if (!src->data[i] || abs(src->linesize[i]) < ms[i])
                ok = 0;
        if (ok) {
            for (int i = 0; i < np; i++)
                av_image_copy_plane(d->data[i], d->linesize[i], src->data[i], src->linesize[i],
                                    ms[i], rows[i]);
            memset(d->data, 0, sizeof(d->data));
            memset(d->linesize, 0, sizeof(d->linesize));
            return 0;
        }
    }
    m->sws->flags = sws_flags;
    m->sws->threads = m->threads; /* 0 = automatic */
    /* swscale refuses to make a progressive picture from an interlaced one. The lines are
     * converted as they lie, which is what a screen shows anyway. */
    int interlaced = src->flags & (AV_FRAME_FLAG_INTERLACED | AV_FRAME_FLAG_TOP_FIELD_FIRST);
    src->flags &= ~interlaced;
    int r = sws_scale_frame(m->sws, d, src);
    src->flags |= interlaced;
    memset(d->data, 0, sizeof(d->data));
    memset(d->linesize, 0, sizeof(d->linesize));
    if (r < 0) {
        MERR(m, "pixel conversion failed: %s", averr(r, tmp, sizeof(tmp)));
        return SVIF_ERR;
    }
    return 0;
}

static int picture_internal(SvifMedia *m, int32_t pix, int32_t dst_w, int32_t dst_h,
                            unsigned sws_flags, SvifPicture *out);

int svif_video_convert(SvifMedia *m, int32_t pix, int32_t dst_w, int32_t dst_h,
                       uint8_t *const planes[2], const int32_t strides[2],
                       const size_t caps[2])
{
    AVFrame *src;
    int r, min_stride[2], rows[2];
    if (!m || !planes || !strides || !caps)
        return SVIF_ERR_ARG;
    m->err[0] = 0;
    if ((r = source_frame(m, &src)) < 0)
        return r;
    if ((r = check_dst_size(m, src, &dst_w, &dst_h)) < 0)
        return r;
    int np = plane_needs(pix, dst_w, dst_h, min_stride, rows);
    if (!np) {
        MERR(m, "unknown pixel format %d", pix);
        return SVIF_ERR_ARG;
    }
    for (int i = 0; i < np; i++) {
        if (!planes[i] || strides[i] < min_stride[i] ||
            caps[i] / (size_t)rows[i] < (size_t)strides[i]) {
            MERR(m, "plane %d: buffer or stride too small (need stride >= %d, %d rows)",
                 i, min_stride[i], rows[i]);
            return SVIF_ERR_BUFFER;
        }
    }
    /* libswscale may write a few bytes past the row width (SIMD rounding).
     * That is harmless inside a padded stride, but with a tight stride it
     * lands in the next row, and with slice threads the next row belongs to
     * another thread (seen: wrong bytes at slice boundaries for NV12 with an
     * odd width). So write directly only into strides padded to 64 bytes;
     * otherwise convert into the handle's own padded buffer and copy rows. */
    int direct = 1;
    for (int i = 0; i < np; i++)
        if (strides[i] < FFALIGN(min_stride[i], 64))
            direct = 0;
    if (direct) {
        unsigned fl = (dst_w == src->width && dst_h == src->height) ? SWS_FAST_BILINEAR : SWS_BILINEAR;
        return scale_into(m, src, pix, dst_w, dst_h, planes, strides, fl);
    }
    SvifPicture tmp;
    if ((r = picture_internal(m, pix, dst_w, dst_h, 0, &tmp)) < 0)
        return r;
    for (int i = 0; i < np; i++)
        av_image_copy_plane(planes[i], strides[i], tmp.plane[i], tmp.stride[i], min_stride[i], rows[i]);
    return SVIF_OK;
}

static int picture_internal(SvifMedia *m, int32_t pix, int32_t dst_w, int32_t dst_h,
                            unsigned sws_flags, SvifPicture *out)
{
    AVFrame *src;
    int r, min_stride[2], rows[2], strides[2] = {0, 0};
    if ((r = source_frame(m, &src)) < 0)
        return r;
    if ((r = check_dst_size(m, src, &dst_w, &dst_h)) < 0)
        return r;
    int np = plane_needs(pix, dst_w, dst_h, min_stride, rows);
    if (!np) {
        MERR(m, "unknown pixel format %d", pix);
        return SVIF_ERR_ARG;
    }
    for (int i = 0; i < np; i++) {
        strides[i] = FFALIGN(min_stride[i], 64);
        size_t need = (size_t)strides[i] * (size_t)rows[i] + 64;
        if (m->vbuf_size[i] < need) {
            av_freep(&m->vbuf[i]);
            m->vbuf_size[i] = 0;
            m->vbuf[i] = av_malloc(need);
            if (!m->vbuf[i]) {
                MERR(m, "out of memory");
                return SVIF_ERR_NOMEM;
            }
            m->vbuf_size[i] = need;
        }
    }
    if (!sws_flags)
        sws_flags = (dst_w == src->width && dst_h == src->height) ? SWS_FAST_BILINEAR : SWS_BILINEAR;
    if ((r = scale_into(m, src, pix, dst_w, dst_h, m->vbuf, strides, sws_flags)) < 0)
        return r;
    memset(out, 0, sizeof(*out));
    out->plane[0] = m->vbuf[0];
    out->stride[0] = strides[0];
    if (np == 2) {
        out->plane[1] = m->vbuf[1];
        out->stride[1] = strides[1];
    }
    out->width = dst_w;
    out->height = dst_h;
    out->format = pix;
    out->color_matrix = src->colorspace;
    out->full_range = src->color_range == AVCOL_RANGE_JPEG;
    return SVIF_OK;
}

int svif_video_picture(SvifMedia *m, int32_t pix, int32_t dst_w, int32_t dst_h, SvifPicture *out)
{
    if (!m || !out)
        return SVIF_ERR_ARG;
    m->err[0] = 0;
    return picture_internal(m, pix, dst_w, dst_h, 0, out);
}

void *svif_video_cvpixelbuffer(SvifMedia *m)
{
    if (!m || !m->have_cur || m->cur->format != AV_PIX_FMT_VIDEOTOOLBOX)
        return NULL;
    return m->cur->data[3];
}

/* ---------- seek ---------- */

int svif_seek(SvifMedia *m, double t, uint32_t flags, double *reached)
{
    char tmp[96];
    if (!m || !isfinite(t))
        return SVIF_ERR_ARG;
    m->err[0] = 0;
    if (aborted(m)) {
        MERR(m, "aborted");
        return SVIF_ERR_ABORTED;
    }
    if (t < 0)
        t = 0;
    if (t > MAX_SECONDS)
        t = MAX_SECONDS;

    if (m->v.idx < 0) {
        /* sound only: to the packet at or before t, sound before t is dropped */
        if (m->a.idx < 0)
            return SVIF_ERR_ARG;
        double s = t;
        if (m->info.duration > 0 && s > m->info.duration)
            s = m->info.duration;
        int64_t us = llrint((s + m->start) * (double)AV_TIME_BASE);
        int64_t ts = av_rescale_q(us, AV_TIME_BASE_Q, m->a.tb);
        int e = av_seek_frame(m->fmt, m->a.idx, ts, AVSEEK_FLAG_BACKWARD);
        if (e < 0)
            e = avformat_seek_file(m->fmt, m->a.idx, INT64_MIN, ts, INT64_MAX, 0);
        if (e < 0) {
            MERR(m, "seek failed: %s", averr(e, tmp, sizeof(tmp)));
            return aborted(m) ? SVIF_ERR_ABORTED : SVIF_ERR_SEEK;
        }
        reset_state(m);
        e = fill_head(m, &m->a, 1);
        if (e < 0)
            return e;
        if (e != FILL_READY) {
            if (reached)
                *reached = m->info.duration;
            return SVIF_EOF;
        }
        m->a_trim = t;
        if (reached)
            *reached = m->a.head_pts > t ? m->a.head_pts : t;
        return SVIF_OK;
    }

    /* Some containers (MPEG-TS, MPEG-PS) land after the requested time or
     * find nothing near the end. Step the request back a few times until the
     * first decoded frame is at or before t (or we are at the start). */
    static const double back[] = { 0.0, 0.5, 1.5, 4.0, 10.0, 30.0 };
    const double eps = 0.0005;
    int r = 0, did_seek = 0;
    double base = t;
    if (m->info.duration > 0 && base > m->info.duration)
        base = m->info.duration; /* only the request; exact mode still aims at t */
    for (size_t i = 0; i < sizeof(back) / sizeof(back[0]); i++) {
        double s = base - back[i];
        if (s < 0)
            s = 0;
        int64_t us = llrint((s + m->start) * (double)AV_TIME_BASE);
        int64_t ts = av_rescale_q(us, AV_TIME_BASE_Q, m->v.tb);
        r = av_seek_frame(m->fmt, m->v.idx, ts, AVSEEK_FLAG_BACKWARD);
        if (r < 0)
            r = avformat_seek_file(m->fmt, m->v.idx, INT64_MIN, ts, INT64_MAX, 0);
        if (r < 0) {
            if (did_seek)
                break; /* keep what the previous attempt found */
            MERR(m, "seek failed: %s", averr(r, tmp, sizeof(tmp)));
            return aborted(m) ? SVIF_ERR_ABORTED : SVIF_ERR_SEEK;
        }
        did_seek = 1;
        reset_state(m);
        r = fill_head(m, &m->v, 1);
        if (r < 0)
            return r;
        if (r == FILL_READY && m->v.head_pts <= t + eps)
            break;
        if (s <= 0)
            break;
    }
    if (r < 0) {
        /* a later, earlier-placed attempt failed after one had worked: the
         * demuxer position is unknown, so start cleanly from what it gives */
        reset_state(m);
        r = fill_head(m, &m->v, 1);
        if (r < 0)
            return r;
    }
    if (r != FILL_READY) {
        if (reached)
            *reached = m->info.duration;
        return SVIF_EOF;
    }
    if (flags & SVIF_SEEK_EXACT) {
        for (;;) {
            double pts = m->v.head_pts, dur = m->v.head_dur;
            int before = dur > 0 ? (pts + dur <= t + eps) : (pts < t - eps);
            if (!before)
                break;
            /* keep it in case it turns out to be the last frame */
            av_frame_unref(m->prev);
            av_frame_move_ref(m->prev, m->v.head);
            m->v.has_head = 0;
            r = fill_head(m, &m->v, 1);
            if (r < 0)
                return r;
            if (r != FILL_READY) {
                av_frame_move_ref(m->v.head, m->prev);
                m->v.has_head = 1;
                m->v.head_pts = pts;
                m->v.head_dur = dur;
                break;
            }
        }
        av_frame_unref(m->prev);
    }
    /* normally the frame time; if video only starts after t, keep audio from t */
    m->a_trim = m->v.head_pts < t ? m->v.head_pts : t;
    if (reached)
        *reached = m->v.head_pts;
    return SVIF_OK;
}

/* ---------- what a sound file says about itself ---------- */

int svif_cover(const SvifMedia *m, const uint8_t **data, size_t *len)
{
    if (!m || !data || !len)
        return SVIF_ERR_ARG;
    *data = NULL;
    *len = 0;
    const AVStream *best = NULL;
    for (unsigned i = 0; i < m->fmt->nb_streams; i++) {
        const AVStream *s = m->fmt->streams[i];
        if (!(s->disposition & AV_DISPOSITION_ATTACHED_PIC) || !s->attached_pic.data ||
            s->attached_pic.size <= 0)
            continue;
        const AVDictionaryEntry *e = av_dict_get(s->metadata, "comment", NULL, 0);
        int front = e && e->value && !av_strcasecmp(e->value, "Cover (front)");
        if (!best || front)
            best = s;
        if (front)
            break;
    }
    if (!best)
        return SVIF_EOF;
    *data = best->attached_pic.data;
    *len = (size_t)best->attached_pic.size;
    return SVIF_OK;
}

int svif_tag(const SvifMedia *m, const char *key, char *out, size_t outlen)
{
    if (!m || !key || !out || !outlen)
        return SVIF_ERR_ARG;
    out[0] = 0;
    const AVDictionaryEntry *e = av_dict_get(m->fmt->metadata, key, NULL, 0);
    /* Ogg keeps them with the track */
    if ((!e || !e->value || !e->value[0]) && m->a.idx >= 0)
        e = av_dict_get(m->fmt->streams[m->a.idx]->metadata, key, NULL, 0);
    if (!e || !e->value || !e->value[0])
        return SVIF_EOF;
    copy_name(out, outlen, e->value);
    return SVIF_OK;
}

/* ---------- thumbnail ---------- */

void svif_thumbnail_free(SvifThumb *t)
{
    if (!t)
        return;
    free(t->bgra);
    memset(t, 0, sizeof(*t));
}

int svif_thumbnail(const char *path, double t, int32_t max_side, uint32_t flags,
                   SvifThumb *out, char *err, size_t errlen)
{
    SvifMedia *m = NULL;
    SvifOpenOptions o = {0};
    SvifItem it;
    SvifPicture pic;
    int r;

    if (err && errlen)
        err[0] = 0;
    if (!out || max_side < 16 || max_side > 4096 || isnan(t)) {
        set_err(err, errlen, "bad argument");
        return SVIF_ERR_ARG;
    }
    memset(out, 0, sizeof(*out));
    o.struct_size = sizeof(o);
    o.flags = SVIF_OPEN_NO_AUDIO | SVIF_OPEN_SLICE_ONLY;
    if ((r = svif_open(path, &o, &m, err, errlen)) != SVIF_OK)
        return r;

    if (t < 0)
        t = m->info.duration > 0 ? m->info.duration / 10.0 : 0.0;
    if (m->info.duration > 0 && t > m->info.duration)
        t = m->info.duration;
    if (t > 0) {
        r = svif_seek(m, t, flags & SVIF_SEEK_EXACT, NULL);
        if (r == SVIF_ERR_ABORTED || r == SVIF_ERR_NOMEM)
            goto fail;
        if (r == SVIF_EOF) {
            r = svif_seek(m, 0.0, 0, NULL); /* nothing at t: take the first frame */
            if (r == SVIF_ERR_SEEK) {
                /* it stands at the end and cannot go back: only a new start reads the beginning */
                svif_close(m);
                m = NULL;
                if ((r = svif_open(path, &o, &m, err, errlen)) != SVIF_OK)
                    return r;
            }
        }
        if (r != SVIF_OK && r != SVIF_ERR_SEEK && r != SVIF_EOF)
            goto fail;
        /* SVIF_ERR_SEEK: position unchanged, i.e. still at the start */
    }
    r = svif_next(m, &it);
    if (r == SVIF_EOF) {
        MERR(m, "no video frame could be decoded");
        r = SVIF_ERR_DECODE;
    }
    if (r != SVIF_OK)
        goto fail;

    /* size before rotation, with pixel aspect ratio applied */
    int dw, dh;
    AVRational sar = { m->info.sar_num, m->info.sar_den };
    display_size(it.width, it.height, sar, 0, &dw, &dh);
    int longer = dw > dh ? dw : dh;
    if (longer > max_side) {
        double k = (double)max_side / longer;
        dw = (int)lrint(dw * k);
        dh = (int)lrint(dh * k);
        if (dw < 1) dw = 1;
        if (dh < 1) dh = 1;
    }
    if ((r = picture_internal(m, SVIF_PIX_BGRA, dw, dh, SWS_BICUBIC, &pic)) != SVIF_OK)
        goto fail;

    int rot = m->info.rotation;
    int ow = (rot == 90 || rot == 270) ? dh : dw;
    int oh = (rot == 90 || rot == 270) ? dw : dh;
    uint8_t *buf = malloc((size_t)ow * 4 * (size_t)oh);
    if (!buf) {
        MERR(m, "out of memory");
        r = SVIF_ERR_NOMEM;
        goto fail;
    }
    for (int y = 0; y < oh; y++) {
        uint32_t *drow = (uint32_t *)(void *)(buf + (size_t)y * ow * 4);
        if (rot == 0) {
            memcpy(drow, pic.plane[0] + (size_t)y * pic.stride[0], (size_t)ow * 4);
            continue;
        }
        for (int x = 0; x < ow; x++) {
            int sx, sy;
            if (rot == 90) {          /* turned clockwise by 90 */
                sx = y;
                sy = dh - 1 - x;
            } else if (rot == 180) {
                sx = dw - 1 - x;
                sy = dh - 1 - y;
            } else {                  /* 270 */
                sx = dw - 1 - y;
                sy = x;
            }
            uint32_t px;
            memcpy(&px, pic.plane[0] + (size_t)sy * pic.stride[0] + (size_t)sx * 4, 4);
            drow[x] = px;
        }
    }
    out->bgra = buf;
    out->width = ow;
    out->height = oh;
    out->stride = ow * 4;
    out->pts = it.pts;
    svif_close(m);
    return SVIF_OK;

fail:
    if (err && errlen && !err[0])
        set_err(err, errlen, "%s", m->err[0] ? m->err : "thumbnail failed");
    svif_close(m);
    return r < 0 ? r : SVIF_ERR;
}

/* ---------- misc ---------- */

void svif_set_ffmpeg_log_level(int level)
{
    av_log_set_level(level);
}

const char *svif_ffmpeg_version(void)
{
    return av_version_info();
}

const char *svif_ffmpeg_license(void)
{
    return avcodec_license();
}
