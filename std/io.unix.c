#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <stdint.h>
#include <sys/stat.h>
#include <unistd.h>

int32_t sl_piped(void) {
    struct stat s;
    int rc;
    do { rc = fstat(STDIN_FILENO, &s); } while (rc < 0 && errno == EINTR);
    return rc == 0 && (S_ISREG(s.st_mode) || S_ISFIFO(s.st_mode) || S_ISSOCK(s.st_mode));
}

int64_t sl_stdin(uint8_t *data, size_t length) {
    ssize_t n;
    do { n = read(STDIN_FILENO, data, length); } while (n < 0 && errno == EINTR);
    return n < 0 ? -errno : n;
}

// Keep the same borrowed byte slice across short writes and interruptions.
int32_t sl_write_all(int32_t fd, const uint8_t *data, size_t length) {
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
