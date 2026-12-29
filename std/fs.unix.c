#define _DARWIN_C_SOURCE 1
#define _GNU_SOURCE 1

// POSIX ABI adapter. Keep platform macros, variadic open and opaque libc
// layouts on this side. Capture errno before returning to Sloppy.
#define _POSIX_C_SOURCE 200809L
#include <dirent.h>
#include <stdio.h>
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

int32_t sl_create(const char *p, size_t n) {
    if (strlen(p) != n) return -EINVAL;
    int fd;
    do { fd = open(p, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0666); }
    while (fd < 0 && errno == EINTR);
    return fd < 0 ? -errno : fd;
}

int64_t sl_read(int32_t fd, uint8_t *data, size_t length, uint64_t offset) {
    if (offset >= length) return -EINVAL;
    ssize_t n;
    do { n = read(fd, data + offset, length - offset); } while (n < 0 && errno == EINTR);
    return n < 0 ? -errno : n;
}

int32_t sl_close(int32_t fd) { return close(fd) ? -errno : 0; }

int32_t sl_lstat(const uint8_t *path, size_t length) {
    (void)length;
    struct stat s;
    if (lstat((const char *)path, &s) != 0) return -errno;
    return S_ISREG(s.st_mode) ? 1 : S_ISDIR(s.st_mode) ? 2 : S_ISLNK(s.st_mode) ? 4 : 0;
}

int32_t sl_enoent(void) { return -ENOENT; }

int32_t sl_same_entry(const char *p, size_t n, const char *q, size_t m) {
    if (strlen(p) != n || strlen(q) != m) return -EINVAL;
    struct stat a, b;
    if (lstat(p, &a) || lstat(q, &b)) return -errno;
    return a.st_dev == b.st_dev && a.st_ino == b.st_ino;
}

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

int32_t sl_mkdir(const char *p, size_t n) {
    if (strlen(p) != n) return -EINVAL;
    return mkdir(p, 0755) ? -errno : 0;
}

int32_t sl_rename_new(const char *p, size_t n, const char *q, size_t m) {
    if (strlen(p) != n || strlen(q) != m) return -EINVAL;
#ifdef __APPLE__
    return renamex_np(p, q, RENAME_EXCL) ? -errno : 0;
#elif defined(__linux__)
    return renameat2(AT_FDCWD, p, AT_FDCWD, q, RENAME_NOREPLACE) ? -errno : 0;
#else
    return -ENOTSUP;
#endif
}

int32_t sl_remove(const char *p, size_t n) {
    if (strlen(p) != n) return -EINVAL;
    return remove(p) ? -errno : 0;
}

int32_t sl_executable(const char *p, size_t n) {
    struct stat s;
    if (strlen(p) != n) return -EINVAL;
    if (lstat(p, &s)) return -errno;
    return (s.st_mode & 0111) != 0;
}

int32_t sl_open_write(const char *p, size_t n, int32_t exclusive) {
    if (strlen(p) != n) return -EINVAL;
    int fd = open(p, O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC | (exclusive ? O_EXCL : 0), 0600);
    return fd < 0 ? -errno : fd;
}

int32_t sl_fchmod(int32_t fd, int32_t mode) {
    if (mode < 0 || mode > 0777) return -EINVAL;
    return fchmod(fd, mode) ? -errno : 0;
}

int32_t sl_fs_write_all(int32_t fd, const uint8_t *p, size_t n) { return write_all(fd, p, n); }
int32_t sl_sync(int32_t fd) { return fsync(fd) ? -errno : 0; }
int64_t sl_size(int32_t fd) {
    struct stat s;
    return fstat(fd, &s) ? -errno : s.st_size;
}
int32_t sl_seek(int32_t fd, int64_t offset) {
    return lseek(fd, offset, SEEK_SET) < 0 ? -errno : 0;
}
int32_t sl_truncate(int32_t fd, int64_t size) {
    return ftruncate(fd, size) ? -errno : 0;
}

#include <sys/file.h>
int32_t sl_lock_dir(const char *p, size_t n) {
    if (strlen(p) != n) return -EINVAL;
    int fd = open(p, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return -errno;
    if (!flock(fd, LOCK_EX | LOCK_NB)) return fd;
    int error = errno;
    close(fd);
    return -error;
}

int32_t sl_rename_replace(const char *p, size_t n, const char *q, size_t m) {
    if (strlen(p) != n || strlen(q) != m) return -EINVAL;
    return rename(p, q) ? -errno : 0;
}
