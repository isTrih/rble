#ifndef RBLE_DESKTOP_H
#define RBLE_DESKTOP_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// Process-wide SwiftUI application bridge. The callback runs on a background
// thread. Copy bytes synchronously before returning. None of these functions
// retains the caller's buffers. Events carry UTF-8 JSON and no session tokens.
typedef void (*RbleEvent)(const uint8_t * _Nonnull bytes, size_t length);
bool rble_start(const char * _Nonnull directory, RbleEvent _Nonnull callback);
bool rble_start_with_cache(const char * _Nonnull directory, const char * _Nullable caches,
                           uint32_t build, RbleEvent _Nonnull callback);
bool rble_send(const uint8_t * _Nonnull bytes, size_t length);
void rble_close(void);
#if defined(__APPLE__) && !defined(__ENVIRONMENT_IPHONE_OS_VERSION_MIN_REQUIRED__)
// Premultiplied RGBA output. An unsupported grapheme returns false.
bool rble_emoji(const uint8_t * _Nonnull bytes, size_t length, size_t side,
                uint8_t * _Nonnull pixels, size_t capacity);
void rble_discard_images(void);
#endif
#endif
