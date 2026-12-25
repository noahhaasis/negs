/* The film engine in-process: the same JSON-lines protocol as the
 * spektrafilm-native helper, without the process. Calls on one engine must
 * not overlap; make them from one serial queue. */
#ifndef SPEKTRAFILM_FFI_H
#define SPEKTRAFILM_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct NegsEngine NegsEngine;

/* Receives one protocol line (UTF-8 JSON, no newline): progress updates,
 * then the response. The bytes are valid only during the call. */
typedef void (*negs_engine_emit)(void *context, const uint8_t *json, size_t len);

/* data_dir: the engine's data folder (NUL-terminated UTF-8). NULL on bad input. */
NegsEngine *negs_engine_open(const char *data_dir);

/* One request line; emit runs on the calling thread before this returns. */
void negs_engine_call(NegsEngine *engine, const uint8_t *json, size_t len,
                      negs_engine_emit emit, void *context);

/* Drops every cache, as the helper does at EOF (memory warning, background). */
void negs_engine_release_caches(NegsEngine *engine);

void negs_engine_close(NegsEngine *engine);

#ifdef __cplusplus
}
#endif

#endif
