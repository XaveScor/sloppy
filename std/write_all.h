#include <errno.h>
#include <stdint.h>
#include <unistd.h>

// One write, retrying only interrupted calls. Sloppy advances the slice.
static int32_t write_once(int32_t fd, const uint8_t *data, size_t length) {
    size_t count = length > INT32_MAX ? INT32_MAX : length;
    ssize_t n;
    do { n = write(fd, data, count); } while (n < 0 && errno == EINTR);
    return n < 0 ? -errno : n == 0 ? -EIO : (int32_t)n;
}
