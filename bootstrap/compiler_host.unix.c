#define _DARWIN_C_SOURCE 1
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#ifdef __APPLE__
#include <mach-o/dyld.h>
#endif

// The native bootstrap has no Rust host. Keep canonicalization and creation
// of private temporary directories at this narrow POSIX boundary.
int64_t sl_host_canonical(const char *name, size_t n, uint8_t *dst, size_t cap) {
    if (strlen(name) != n) return -EINVAL;
    if (!n) {
#ifdef __APPLE__
        uint32_t size = 0;
        _NSGetExecutablePath(NULL, &size);
        if (!size) return -ENOENT;
        char *exe = malloc(size);
        if (!exe) return -ENOMEM;
        if (_NSGetExecutablePath(exe, &size)) { free(exe); return -ENOENT; }
        name = exe;
#else
        name = "/proc/self/exe";
#endif
    }
    char *absolute = realpath(name, NULL);
    int saved = errno;
#ifdef __APPLE__
    if (!n) free((void *)name);
#endif
    if (!absolute) return -saved;
    size_t length = strlen(absolute);
    if (length <= cap) memcpy(dst, absolute, length);
    free(absolute);
    return (int64_t)length;
}

int64_t sl_host_temp(uint8_t *dst, size_t cap) {
    char pattern[] = "/tmp/sloppy-XXXXXXXX";
    if (cap < sizeof pattern) return -ERANGE;
    if (!mkdtemp(pattern)) return -errno;
    memcpy(dst, pattern, sizeof pattern - 1);
    return sizeof pattern - 1;
}
