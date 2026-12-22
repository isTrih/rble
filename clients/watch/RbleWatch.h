#ifndef RBLE_WATCH_H
#define RBLE_WATCH_H
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

typedef struct RbleWatchCall RbleWatchCall;
typedef bool (*RbleWatchSend)(uintptr_t, bool, const uint8_t *, size_t);
typedef void (*RbleWatchChanged)(uintptr_t, uint32_t, uint32_t, bool, bool);
typedef void (*RbleWatchLink)(uintptr_t, size_t, size_t, const uint8_t *, size_t);

// Synchronous only. Ranges index the source UTF-8, not the normalized URL.
void rble_watch_links(uintptr_t, const uint8_t *, size_t, bool, RbleWatchLink);
void rble_watch_invite(uintptr_t, const uint8_t *, size_t, RbleWatchLink);
void rble_watch_table(uintptr_t, const uint8_t *, size_t, const uint8_t *, size_t,
                      const uint8_t *, size_t, RbleWatchLink);

// Calls are independent. Only the host owns the Network.framework transports.
RbleWatchCall *rble_watch_start(uintptr_t, const uint8_t *, size_t,
    const uint8_t *, size_t, uint32_t, RbleWatchSend, RbleWatchChanged);
bool rble_watch_receive(const RbleWatchCall *, bool, const uint8_t *, size_t);
void rble_watch_configure(const RbleWatchCall *, uint32_t, bool, bool, size_t);
uint64_t rble_watch_short_reads(const RbleWatchCall *);
size_t rble_watch_output_frames(const RbleWatchCall *);
void rble_watch_capture(const RbleWatchCall *, const float *, size_t, size_t);
void rble_watch_render(const RbleWatchCall *, float *, size_t);
void rble_watch_close(RbleWatchCall *);
#endif
