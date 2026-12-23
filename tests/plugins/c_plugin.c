/*
 * A minimal ShellSDR plugin in C, built from the header by tests/plugins.rs:
 * it proves the header compiles and matches the Rust mirror, and, built with
 * -DFUTURE_ABI, that a plugin for a newer ABI is refused with the reason.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "shellsdr_plugin.h"

#ifdef FUTURE_ABI
#define MAJOR (SSDR_ABI_MAJOR + 1)
#define ID "CFUTURE"
#else
#define MAJOR SSDR_ABI_MAJOR
#define ID "CMIN"
#endif

static char *dup(const char *s) {
    char *d = malloc(strlen(s) + 1);
    strcpy(d, s);
    return d;
}

static char *normalize(const char *settings, const char *changed) {
    (void)changed;
    return dup(settings);
}

static char *facts(const char *settings) {
    (void)settings;
    return dup("{\"bandwidth_hz\":2000,\"snap_hz\":100,\"mode_label\":\"CMIN\","
               "\"summary\":\"CMIN 2 kHz\",\"min_baseband_hz\":8000}");
}

static char *plan(const char *settings, double vfo_hz, double center_hz,
                  double source_rate_hz, double band_hz) {
    (void)settings; (void)center_hz; (void)source_rate_hz; (void)band_hz;
    char *s = malloc(256);
    snprintf(s, 256,
             "{\"channels\":[{\"key\":\"c\",\"hz\":%.1f,\"rate_hz\":8000,"
             "\"min_rate_hz\":6000,\"max_rate_hz\":16000,\"bandwidth_hz\":2000}],"
             "\"audio\":false}", vfo_hz);
    return s;
}

struct ssdr_proc { size_t samples; double t0; uint32_t flags; float level; };

static ssdr_proc *proc_create(const char *settings, const char *grant) {
    (void)settings; (void)grant;
    return calloc(1, sizeof(ssdr_proc));
}

/* Counts the samples; the level (dB) is the block count, so the test can
   see the blocks arrive; remembers the last block's time and flags. */
static size_t proc_process(ssdr_proc *p, const ssdr_block *b, size_t nb, float *audio, size_t cap) {
    (void)audio; (void)cap;
    for (size_t i = 0; i < nb; i++) {
        p->samples += b[i].n;
        p->t0 = b[i].t0;
        p->flags = b[i].flags;
    }
    p->level += 1.0f;
    return 0;
}

static void proc_meters(const ssdr_proc *p, ssdr_meters *m) {
    m->level_db = p->level;
    m->agc_gain_db = (float)p->t0;      /* a test hook: the last t0 (float) */
    m->decoder_level = (float)(p->flags & SSDR_GAP);
    m->decoding = (int)(p->samples > 0);
}

static void proc_finish(ssdr_proc *p) { (void)p; }
static void proc_destroy(ssdr_proc *p) { free(p); }
static void free_str(char *s) { free(s); }

static const ssdr_plugin TABLE = {
    MAJOR, SSDR_ABI_MINOR, ID,
    "{\"name\":\"C minimal\",\"version\":\"1.0\",\"native\":\"records\",\"schema\":[]}",
    normalize, facts, plan,
    proc_create, NULL, proc_process, NULL, NULL, proc_meters, proc_finish, proc_destroy,
    NULL, NULL, NULL, NULL, NULL, NULL,
    free_str, NULL,
};

const ssdr_plugin *shellsdr_plugin_v1(void) { return &TABLE; }

/* The layouts as C sees them, for the Rust mirror's test. */
void ssdr_test_layout(size_t out[8]) {
    out[0] = sizeof(ssdr_block);
    out[1] = sizeof(ssdr_frame);
    out[2] = sizeof(ssdr_meters);
    out[3] = sizeof(ssdr_host);
    out[4] = sizeof(ssdr_plugin);
    out[5] = offsetof(ssdr_block, flags);
    out[6] = offsetof(ssdr_plugin, svc_create);
    out[7] = offsetof(ssdr_plugin, last_error);
}
