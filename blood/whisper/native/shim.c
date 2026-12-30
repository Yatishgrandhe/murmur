/* The only C Murmur calls for speech. One model at a time, held here behind a lock, so the Blood
 * side never holds a pointer that could go stale. Every size is checked before it is used. */
#include <limits.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "whisper.h"

enum { OK = 0, BAD_ARG = -1, NO_MODEL = -2, NO_MEMORY = -3, DECODE = -4, TOO_LONG = -5 };

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static struct whisper_context *ctx;

static void quiet(enum ggml_log_level level, const char *text, void *data) {
    (void)level, (void)text, (void)data;
}

/* A NUL-terminated copy, or NULL when the text holds a NUL or there is no memory. */
static char *c_string(const uint8_t *s, size_t n) {
    if (n > (1u << 20) || (n && memchr(s, 0, n))) return NULL;
    char *out = malloc(n + 1);
    if (!out) return NULL;
    if (n) memcpy(out, s, n);
    out[n] = 0;
    return out;
}

int32_t murmur_whisper_load(const uint8_t *path, size_t path_len, uint32_t gpu) {
    char *p = c_string(path, path_len);
    if (!p || !path_len) { free(p); return BAD_ARG; }
    whisper_log_set(quiet, NULL);
    struct whisper_context_params cp = whisper_context_default_params();
    cp.use_gpu = gpu != 0;
    cp.flash_attn = false; /* as the accuracy numbers were measured */
    pthread_mutex_lock(&lock);
    if (ctx) whisper_free(ctx);
    ctx = whisper_init_from_file_with_params_no_state(p, cp);
    int32_t rc = ctx ? OK : NO_MODEL;
    pthread_mutex_unlock(&lock);
    free(p);
    return rc;
}

/* Must run before exit: ggml's Metal device asserts that every buffer was released. */
void murmur_whisper_unload(void) {
    pthread_mutex_lock(&lock);
    if (ctx) whisper_free(ctx);
    ctx = NULL;
    pthread_mutex_unlock(&lock);
}

int32_t murmur_whisper_hear(const float *audio, size_t n, const uint8_t *prompt, size_t prompt_len,
                            uint32_t threads, uint32_t audio_ctx, uint32_t max_tokens, float temperature_inc,
                            uint8_t *out, size_t cap, uint64_t *out_len) {
    *out_len = 0;
    if (!n || n > INT_MAX || audio_ctx > 1500 || max_tokens > 100000 || !threads || threads > 64) return BAD_ARG;
    char *p = c_string(prompt, prompt_len);
    if (!p) return BAD_ARG;
    struct whisper_full_params fp = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
    fp.greedy.best_of = 1;
    fp.language = "en";
    fp.n_threads = (int)threads;
    fp.print_progress = fp.print_realtime = fp.print_special = fp.print_timestamps = false;
    fp.no_timestamps = fp.single_segment = fp.no_context = true;
    fp.suppress_blank = fp.suppress_nst = true;
    fp.temperature_inc = temperature_inc;
    fp.entropy_thold = 2.4f;
    fp.logprob_thold = -1.0f;
    fp.no_speech_thold = 0.6f;
    fp.audio_ctx = (int)audio_ctx;
    fp.max_tokens = (int)max_tokens;
    fp.initial_prompt = prompt_len ? p : NULL;

    int32_t rc = OK;
    struct whisper_state *st = NULL;
    pthread_mutex_lock(&lock);
    if (!ctx) rc = NO_MODEL;
    else if (!(st = whisper_init_state(ctx))) rc = NO_MEMORY;
    else if (whisper_full_with_state(ctx, st, fp, audio, (int)n) != 0) rc = DECODE;
    else {
        size_t used = 0;
        int segments = whisper_full_n_segments_from_state(st);
        for (int i = 0; i < segments; i++) {
            const char *t = whisper_full_get_segment_text_from_state(st, i);
            size_t len = t ? strlen(t) : 0;
            if (len > cap - used) { rc = TOO_LONG; break; }
            if (len) memcpy(out + used, t, len);
            used += len;
        }
        if (rc == OK) *out_len = used;
    }
    if (st) whisper_free_state(st);
    pthread_mutex_unlock(&lock);
    free(p);
    return rc;
}
