#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stddef.h>
#include <unistd.h>
#include "write_all.h"

// The benchmark child is single threaded. Check every suffix at the ABI
// boundary and simulate one interruption followed by short writes.
static const uint8_t *cursor;
static size_t remaining;
static int interrupted;

static ssize_t short_write(int fd, const void *data, size_t n) {
    if (fd != 1 || data != cursor || n != remaining) {
        errno = EINVAL;
        return -1;
    }
    if (!interrupted) {
        interrupted = 1;
        errno = EINTR;
        return -1;
    }
    size_t written = n > 16 ? 16 : n;
    cursor += written;
    remaining -= written;
    return (ssize_t)written;
}

int32_t sl_io_bench_short_writes(const uint8_t *data, size_t length) {
    cursor = data;
    remaining = length;
    interrupted = 0;
    int32_t code = write_all_with(1, data, length, short_write);
    cursor = NULL;
    return code || remaining || !interrupted ? -1 : 0;
}

// The benchmark child owns its descriptors. Keep the protocol's original
// descriptor so it can be restored before std.bench writes a result.
int32_t sl_io_bench_redirect(int32_t target) {
    int sink = open("/dev/null", O_WRONLY | O_CLOEXEC);
    if (sink < 0) return -errno;
    int saved = dup(target);
    if (saved < 0) {
        int error = errno;
        close(sink);
        return -error;
    }
    int result;
    do { result = dup2(sink, target); } while (result < 0 && errno == EINTR);
    int error = errno;
    int closed = close(sink);
    int close_error = errno;
    if (result < 0) {
        close(saved);
        return -error;
    }
    if (closed < 0) {
        do { result = dup2(saved, target); } while (result < 0 && errno == EINTR);
        close(saved);
        return -close_error;
    }
    return saved;
}

int32_t sl_io_bench_restore(int32_t target, int32_t saved) {
    int result;
    do { result = dup2(saved, target); } while (result < 0 && errno == EINTR);
    int error = errno;
    int closed = close(saved);
    if (result < 0) return -error;
    if (closed < 0) return -errno;
    return 0;
}

// Prepare a finite pipe entirely before exposing it as stdin. POSIX permits
// at least 512 bytes in a pipe; bounding input avoids a blocking writer.
int32_t sl_io_bench_input(const uint8_t *data, size_t length) {
    if (length > 512) return -EINVAL;
    int saved = dup(STDIN_FILENO);
    if (saved < 0) return -errno;
    int fds[2];
    if (pipe(fds) < 0) {
        int error = errno;
        close(saved);
        return -error;
    }
    size_t offset = 0;
    while (offset < length) {
        ssize_t n = write(fds[1], data + offset, length - offset);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) {
            int error = n == 0 ? EIO : errno;
            close(fds[0]);
            close(fds[1]);
            close(saved);
            return -error;
        }
        offset += (size_t)n;
    }
    if (close(fds[1]) < 0) {
        int error = errno;
        close(fds[0]);
        close(saved);
        return -error;
    }
    int result;
    do { result = dup2(fds[0], STDIN_FILENO); } while (result < 0 && errno == EINTR);
    int error = errno;
    int closed = close(fds[0]);
    int close_error = errno;
    if (result < 0) {
        close(saved);
        return -error;
    }
    if (closed < 0) {
        do { result = dup2(saved, STDIN_FILENO); } while (result < 0 && errno == EINTR);
        close(saved);
        return -close_error;
    }
    return saved;
}
