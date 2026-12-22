// POSIX ABI adapter. Keep platform macros, variadic open and opaque libc
// layouts on this side. Capture errno before returning to Sloppy.
#define _POSIX_C_SOURCE 200809L
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include "write_all.h"

int32_t sl_open(const uint8_t *path, size_t length) {
    (void)length;
    int fd;
    do { fd = open((const char *)path, O_RDONLY | O_CLOEXEC); }
    while (fd < 0 && errno == EINTR);
    return fd < 0 ? -errno : fd;
}

int32_t sl_write_file(const uint8_t *path, size_t length, uint8_t *data, size_t count) {
    (void)length;
    int fd;
    do {
        fd = open((const char *)path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0666);
    } while (fd < 0 && errno == EINTR);
    if (fd < 0) return -errno;
    int32_t result = write_all(fd, data, count);
    if (close(fd) < 0 && !result) return -errno;
    return result;
}

int64_t sl_read(int32_t fd, uint8_t *data, size_t length) {
    ssize_t n;
    do { n = read(fd, data, length); } while (n < 0 && errno == EINTR);
    return n < 0 ? -errno : n;
}

void sl_close(int32_t fd) { close(fd); }

int32_t sl_lstat(const uint8_t *path, size_t length) {
    (void)length;
    struct stat s;
    if (lstat((const char *)path, &s) != 0) return -errno;
    return S_ISREG(s.st_mode) ? 1 : S_ISDIR(s.st_mode) ? 2 : S_ISLNK(s.st_mode) ? 4 : 0;
}

int32_t sl_enoent(void) { return -ENOENT; }

int64_t sl_opendir(const uint8_t *path, size_t length) {
    (void)length;
    DIR *dir = opendir((const char *)path);
    return dir ? (intptr_t)dir : -errno;
}

int64_t sl_readdir(int64_t handle, uint8_t *data, size_t capacity) {
    errno = 0;
    struct dirent *entry = readdir((DIR *)(intptr_t)handle);
    if (!entry) return -errno;
    size_t n = strlen(entry->d_name);
    if (n > capacity) return -ENAMETOOLONG;
    memcpy(data, entry->d_name, n);
    return (int64_t)n;
}

void sl_closedir(int64_t handle) { closedir((DIR *)(intptr_t)handle); }
