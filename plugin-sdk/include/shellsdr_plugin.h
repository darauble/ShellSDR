/*
 * shellsdr_plugin.h: the ShellSDR plugin interface, ABI 1.1
 * (ShellSDR SPECIFICATION.md section 47).
 *
 * Copyright (C) 2026 the ShellSDR authors.
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * A plugin is a shared library (lib<name>.so, <name>.dll) in one of
 * ShellSDR's plugin folders that exports `shellsdr_plugin_v1`. It describes
 * one VFO type. ShellSDR asks it which channels it wants (`plan`), cuts them
 * out of the band and decimates them, and calls its DSP half (`proc_*`) on
 * each VFO's own thread. The service half (`svc_*`, one per type, on the UI
 * thread) turns what the procs found into records and a view model that
 * ShellSDR draws.
 *
 * Rules (47.12):
 *  - Strings and buffers ShellSDR passes are borrowed for the call.
 *  - Strings the plugin returns are freed by ShellSDR with `free_str`;
 *    frames returned by `proc_take` stay valid until `free_frames`.
 *  - Nothing may unwind or throw across this interface.
 *  - A failure (NULL where a result is required, SSDR_ERROR, a negative
 *    int) disables the plugin for the rest of the run; ShellSDR asks
 *    `last_error` for the reason. After the service calls that return
 *    nothing (`svc_input`, `svc_tick`) or may return NULL without failing
 *    (`svc_view`, `svc_command`), a `last_error` that is not NULL is a
 *    failure: each call clears the calling thread's error first.
 *  - The type functions (`normalize`, `facts`, `plan`) may be called from
 *    any thread at any time: they keep no state.
 *  - One proc's calls come from one thread at a time; two procs (two VFOs
 *    of the type) run at the same time on different threads.
 *
 * Every JSON value is UTF-8 text without a byte order mark.
 */
#ifndef SHELLSDR_PLUGIN_H
#define SHELLSDR_PLUGIN_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SSDR_ABI_MAJOR 1
#define SSDR_ABI_MINOR 1

/* What `proc_process` returns on a failure. */
#define SSDR_ERROR ((size_t)-1)

/* A complex sample (as std::complex<float>, Rust's Complex32). */
typedef struct { float re, im; } ssdr_cf32;

/* ssdr_block.flags */
enum { SSDR_GAP = 1 }; /* samples were lost before this block: resynchronize */

enum ssdr_frame_kind {
    SSDR_FRAME_DATA = 0,   /* bytes for the plugin's own service */
    SSDR_FRAME_PLOT = 1,   /* a row of floats (dB, native byte order) for a
                              declared plot; drawn by ShellSDR, not given to
                              the service */
    SSDR_FRAME_STATUS = 2  /* JSON {"channels": [{key, label, hz, state,
                              level_db, snr_db}]}: the channels tab */
};

/* One granted channel's samples; all blocks of a call cover the same time. */
typedef struct {
    const char *key;        /* the channel's key from the plan */
    double hz;              /* its center now (absolute Hz) */
    double rate_hz;         /* the granted rate */
    const ssdr_cf32 *iq;    /* complex samples, DC at `hz` */
    size_t n;
    double t0;              /* UTC seconds of the first sample (a file's own time in playback) */
    uint32_t flags;         /* SSDR_GAP */
} ssdr_block;

typedef struct {
    uint32_t kind;          /* enum ssdr_frame_kind */
    const char *id;         /* PLOT: the plot's id; else NULL or a tag */
    const uint8_t *data;    /* the bytes; PLOT: `len / 4` floats */
    size_t len;
    double t;               /* UTC seconds it refers to */
} ssdr_frame;

typedef struct {
    float level_db;         /* channel power, dBFS */
    float agc_gain_db;      /* NaN: no AGC */
    float decoder_level;    /* 0..1, or -1: no decoder */
    int   decoding;         /* a message is being read */
} ssdr_meters;

typedef struct ssdr_proc ssdr_proc;
typedef struct ssdr_svc ssdr_svc;

/* ShellSDR's services to the plugin's service half (47.10). Valid while the
 * plugin is loaded; callable from `svc_*` calls on the UI thread (`log`
 * from any thread). */
typedef struct {
    uint32_t abi_major, abi_minor;
    void *ctx;
    void   (*log)(void *ctx, int level, const char *text);  /* 1 error .. 5 trace */
    void   (*report)(void *ctx, int level, const char *text);
    void   (*count)(void *ctx, const char *counter, int64_t n);
    void   (*notify)(void *ctx, const char *title, const char *body, int urgent);
    void   (*bell)(void *ctx);
    void   (*wake)(void *ctx);
    int    (*append_line)(void *ctx, const char *file, const char *line);
    int    (*emit_record)(void *ctx, const char *record_json);
    double (*clock)(void *ctx);
    char  *(*location)(void *ctx);   /* JSON {lat, lon} or NULL; free with host_free */
    char  *(*dirs)(void *ctx);       /* JSON; free with host_free */
    void   (*host_free)(void *ctx, char *s);
    /* pictures (0.6.3-b): format "gray8" or "rgb24", width 1..8192; rows
       in whole rows (count is in bytes); the end saves a PNG */
    int    (*picture_begin)(void *ctx, const char *id, uint32_t width, const char *format, const char *title);
    int    (*picture_rows)(void *ctx, const char *id, const uint8_t *rows, size_t count);
    int    (*picture_end)(void *ctx, const char *id);
    /* ABI 1.1 (0.6.13-b): effects outside a command (a scan retunes from
       svc_tick), a JSON list as svc_command answers; 0 taken. Only when the
       host's abi_minor >= 1: an older host's table ends before this. */
    int    (*post_effects)(void *ctx, const char *effects_json);
} ssdr_host;

typedef struct {
    uint32_t abi_major, abi_minor;   /* SSDR_ABI_MAJOR, SSDR_ABI_MINOR */
    const char *id;            /* the persisted type id, e.g. "TONE" */
    const char *describe;      /* JSON: name, version, author, url, schema
                                  (the settings' fields), native ("audio" |
                                  "records" | "picture" | "text"), token,
                                  help, plots, record layout */

    /* the type (any thread, no state); NULL result = failure */
    char *(*normalize)(const char *settings, const char *changed_key); /* key or NULL */
    char *(*facts)(const char *settings);  /* JSON: bandwidth_hz, snap_hz, mode_label,
                                              summary, min_baseband_hz, native_always_on */
    char *(*plan)(const char *settings, double vfo_hz, double center_hz,
                  double source_rate_hz, double band_hz);

    /* the DSP half: one per VFO, on its thread */
    ssdr_proc *(*proc_create)(const char *settings, const char *grant); /* NULL = failure */
    int    (*proc_update)(ssdr_proc *, const char *settings);   /* 1 taken, 0 rebuild, <0 failure; may be NULL */
    size_t (*proc_process)(ssdr_proc *, const ssdr_block *blocks, size_t nblocks,
                           float *audio, size_t audio_cap);     /* audio samples, or SSDR_ERROR */
    size_t (*proc_take)(ssdr_proc *, const ssdr_frame **frames); /* valid until free_frames; may be NULL */
    void   (*free_frames)(ssdr_proc *);                         /* may be NULL */
    void   (*proc_meters)(const ssdr_proc *, ssdr_meters *out);
    void   (*proc_finish)(ssdr_proc *);
    void   (*proc_destroy)(ssdr_proc *);

    /* the service half: one per type, on the UI thread; all NULL for a type
       without one (a demodulator) */
    ssdr_svc *(*svc_create)(const ssdr_host *host);
    void  (*svc_input)(ssdr_svc *, const char *vfo, const ssdr_frame *frame); /* vfo: JSON */
    void  (*svc_tick)(ssdr_svc *);
    char *(*svc_view)(ssdr_svc *, uint64_t have_rev, const char *viewport); /* NULL: unchanged */
    char *(*svc_command)(ssdr_svc *, const char *command);  /* effects JSON or NULL */
    void  (*svc_destroy)(ssdr_svc *);

    void  (*free_str)(char *);
    char *(*last_error)(void);  /* the calling thread's last failure, or NULL; free with free_str */
} ssdr_plugin;

/* The one exported symbol. */
#ifdef _WIN32
__declspec(dllexport)
#endif
const ssdr_plugin *shellsdr_plugin_v1(void);

#ifdef __cplusplus
}
#endif

#endif /* SHELLSDR_PLUGIN_H */
