// Filesystem and digest primitives missing from std.fs.
#define _DARWIN_C_SOURCE 1
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include "write_all.h"
#ifdef __APPLE__
#include <CommonCrypto/CommonDigest.h>
#else
#include <dlfcn.h>
#endif

int32_t ak_digest(const uint8_t *p, size_t n, uint8_t *out, size_t cap) {
    uint8_t hash[32];
    if (cap < 64) return -1;
#ifdef __APPLE__
    if (n > UINT32_MAX || !CC_SHA256(p, (CC_LONG)n, hash)) return -1;
#else
    static unsigned char *(*sha)(const unsigned char *, size_t, unsigned char *);
    if (!sha) {
        void *lib = dlopen("libcrypto.so.3", RTLD_NOW);
        if (!lib) return -1;
        sha = dlsym(lib, "SHA256");
    }
    if (!sha || !sha(p, n, hash)) return -1;
#endif
    const char *hex = "0123456789abcdef";
    for (int i = 0; i < 32; i++) {
        out[2*i] = hex[hash[i] >> 4];
        out[2*i+1] = hex[hash[i] & 15];
    }
    return 0;
}

int32_t ak_random(uint8_t *out, size_t cap) {
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd < 0) return -1;
    ssize_t n = read(fd, out, cap);
    close(fd);
    return n == (ssize_t)cap ? 0 : -1;
}

int32_t ak_dir(const char *p, size_t n) {
    return strlen(p) == n ? mkdir(p, 0755) : -1;
}

// Hold the lock for the lifetime of this single-command process.
int32_t ak_lock(void) {
    int fd = open(".astik", O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    return fd < 0 ? -1 : flock(fd, LOCK_EX | LOCK_NB);
}

int32_t ak_move(const char *p, size_t n, const char *q, size_t m) {
    return strlen(p) == n && strlen(q) == m ? rename(p, q) : -1;
}

int32_t ak_write(const char *p, size_t n, const uint8_t *data, size_t count) {
    if (strlen(p) != n) return -1;
    char *tmp = malloc(n + 8);
    if (!tmp) return -1;
    sprintf(tmp, "%s.XXXXXX", p);
    int fd = mkstemp(tmp);
    int result = -1;
    if (fd >= 0) {
        int ok = !write_all(fd, data, count) && !fsync(fd);
        if (!close(fd) && ok) result = rename(tmp, p);
        if (result) unlink(tmp);
    }
    free(tmp);
    return result;
}
