#include <errno.h>
#include <stdint.h>
#include <unistd.h>

// The ABI copies a bytes argument for its trailing NUL. Keep every retry
// inside this call so a short write never copies the remaining suffix.
static inline int32_t write_all_with(int32_t fd, const uint8_t *data, size_t length,
                                     ssize_t (*send)(int, const void *, size_t)) {
    while (length) {
        size_t count = length > INT32_MAX ? INT32_MAX : length;
        ssize_t n = send(fd, data, count);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) return -errno;
        if (!n) return -EIO;
        data += n;
        length -= (size_t)n;
    }
    return 0;
}

static inline int32_t write_all(int32_t fd, const uint8_t *data, size_t length) {
    return write_all_with(fd, data, length, write);
}
