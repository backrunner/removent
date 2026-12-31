#ifndef REMOVENT_MOBILE_H
#define REMOVENT_MOBILE_H
#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

// Serialized calls (Swift MainActor). No callbacks or borrowed output buffers.
// Free every returned string/frame/audio object with its matching function.
typedef struct Engine RMEngine;
typedef struct {
    uint16_t buttons;
    uint8_t left_trigger, right_trigger;
    int16_t lx, ly, rx, ry;
} RMGamepad;
bool rm_gamepad_send(RMEngine *, uint64_t generation, const RMGamepad *state);
bool rm_gamepad_watch(RMEngine *, uint64_t generation, bool enabled);
// 1 = new local controller state, -1 = local device detached, 0 = unchanged.
int32_t rm_gamepad_read(const RMEngine *, uint64_t generation, RMGamepad *state);
typedef struct {
    uint8_t *data;
    size_t len;
    uint32_t width;
    uint32_t height;
    uint64_t generation;
    // Borrowed CVPixelBuffer until rm_frame_free. Retain for asynchronous GPU use.
    void *surface;
    int64_t pts_us;
} RMFrame;
typedef struct {
    // 0 = default OS cursor, 1 = RGBA8888 bitmap, 2 = hidden
    uint8_t kind;
    uint16_t width;
    uint16_t height;
    uint16_t hotspot_x;
    uint16_t hotspot_y;
    uint8_t *data;
    size_t len;
    uint64_t generation;
} RMCursor;
// Renderer is retained independently of RMEngine and exclusively used by the
// audio callback. Free only after releasing its AVAudioSourceNode callback.
typedef struct AudioRenderer RMAudioRenderer;
RMAudioRenderer *rm_audio_renderer_create(RMEngine *, uint64_t generation);
void rm_audio_render(RMAudioRenderer *, float *left, float *right, size_t frames, uint32_t rate);
void rm_audio_renderer_free(RMAudioRenderer *);
RMEngine *rm_create(const char *path, const char *name, char **error);
char *rm_call(RMEngine *, const char *command);
// Handle-independent, serialized by the Rust storage lock.
char *rm_sync(const char *path, const char *command);
// Handle-independent Keychain access; run off MainActor.
char *rm_native_credentials(const char *path, const char *command);
// Numeric Bonjour hosts only; shared local-interface filter. Null means hidden.
char *rm_discovery_host(const char *addresses);
char *rm_poll_event(RMEngine *);
RMFrame *rm_take_frame(RMEngine *);
RMCursor *rm_take_cursor(RMEngine *);
void rm_string_free(char *);
void rm_frame_free(RMFrame *);
void rm_cursor_free(RMCursor *);
void rm_destroy(RMEngine *);
#endif
