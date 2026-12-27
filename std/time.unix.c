#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <stdint.h>
#include <time.h>

int64_t sl_time_monotonic_ns(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) < 0) return -errno;
    return (int64_t)now.tv_sec * 1000000000 + now.tv_nsec;
}

int64_t sl_time_monotonic_ms(void) {
    int64_t ns = sl_time_monotonic_ns();
    return ns < 0 ? ns : ns / 1000000;
}

int32_t sl_time_sleep(uint64_t ms) {
    // Keep each interval representable even with a 32-bit time_t.
    while (ms > 0) {
        uint64_t part = ms > 86400000 ? 86400000 : ms;
        struct timespec left = {(time_t)(part / 1000), (long)(part % 1000) * 1000000};
        while (nanosleep(&left, &left) < 0)
            if (errno != EINTR) return -errno;
        ms -= part;
    }
    return 0;
}
