#include <errno.h>
#include <stdint.h>
#include <unistd.h>

// Keep the same borrowed byte slice across short writes and interruptions.
static int32_t write_all(int32_t fd, const uint8_t *data, size_t length) {
    while (length > 0) {
        size_t count = length > INT32_MAX ? INT32_MAX : length;
        ssize_t n = write(fd, data, count);
        if (n < 0) {
            if (errno == EINTR) continue;
            return -errno;
        }
        if (n == 0) return -EIO;
        data += n;
        length -= n;
    }
    return 0;
}
