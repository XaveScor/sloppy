#define _DARWIN_C_SOURCE 1
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <unistd.h>
#ifdef __APPLE__
#include <mach-o/dyld.h>
#endif

// At -O0 LLVM spills large AST values in each frame. Leave room for all
// 256 predicate nodes, without changing the hard limit or child processes.
uint64_t sl_host_stack(void) {
    struct rlimit limit;
    if (getrlimit(RLIMIT_STACK, &limit)) return 0;
    const rlim_t want = 48 * 1024 * 1024;
    rlim_t old = limit.rlim_cur;
    if (old >= want || old == limit.rlim_max) return 0;
    limit.rlim_cur = limit.rlim_max < want ? limit.rlim_max : want;
    return setrlimit(RLIMIT_STACK, &limit) ? 0 : old;
}

void sl_host_restore_stack(uint64_t previous) {
    struct rlimit limit;
    if (!previous || getrlimit(RLIMIT_STACK, &limit)) return;
    limit.rlim_cur = previous;
    setrlimit(RLIMIT_STACK, &limit);
}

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
