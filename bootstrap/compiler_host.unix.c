#define _DARWIN_C_SOURCE 1
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <signal.h>
#include <fcntl.h>
#include <stdio.h>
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

static volatile sig_atomic_t stopped;

static void stop(int signal_number) {
    (void)signal_number;
    stopped = 1;
}

int32_t sl_daemon_setup(void) {
    struct sigaction action = {0};
    action.sa_handler = stop;
    sigemptyset(&action.sa_mask);
    umask(0177);
    if (sigaction(SIGINT, &action, NULL) || sigaction(SIGTERM, &action, NULL)) return -errno;
    return 0;
}

int32_t sl_daemon_stopped(void) { return stopped; }
uint64_t sl_host_uid(void) { return geteuid(); }

// Reject symlinks, foreign owners and group/world permissions. An empty
// directory lock and a live socket have distinct, checked file types.
int32_t sl_private(const char *path, size_t n, int32_t directory, int32_t create) {
    if (!n || strlen(path) != n) return -EINVAL;
    if (create && mkdir(path, 0700) && errno != EEXIST) return -errno;
    struct stat s;
    if (lstat(path, &s)) return errno == ENOENT ? 0 : -errno;
    if (s.st_uid != geteuid() || (s.st_mode & 077) ||
        (directory ? !S_ISDIR(s.st_mode) : !S_ISSOCK(s.st_mode))) return -EPERM;
    return 1;
}

int64_t sl_identity(const char *path, size_t n, uint8_t *out, size_t cap) {
    struct stat s;
    if (!n || strlen(path) != n) return -EINVAL;
    if (lstat(path, &s)) return -errno;
    if (!S_ISDIR(s.st_mode) && !S_ISSOCK(s.st_mode)) return -EINVAL;
    int len = snprintf((char *)out, cap, "%llu:%llu", (unsigned long long)s.st_dev,
                       (unsigned long long)s.st_ino);
    return len > 0 && (size_t)len < cap ? len : -ERANGE;
}

// The Sloppy client holds a close-on-exec startup lock. The detached
// compiler inherits only the chosen standard library and its project cwd.
int32_t sl_background(const char *exe, size_t ne, const char *root, size_t nr,
                      const char *standard, size_t ns, const char *idle, size_t ni) {
    if (strlen(exe) != ne || strlen(root) != nr || strlen(standard) != ns ||
        strlen(idle) != ni || ns > SIZE_MAX - 12) return -EINVAL;
    char *env = malloc(12 + ns);
    if (!env) return -ENOMEM;
    memcpy(env, "SLOPPY_STD=", 11);
    memcpy(env + 11, standard, ns + 1);
    char *const vars[] = {env, NULL};
    pid_t pid = fork();
    if (pid == 0) {
        if (setsid() < 0 || chdir(root)) _exit(126);
        int fd = open("/dev/null", O_RDWR);
        if (fd < 0) _exit(126);
        for (int i = 0; i < 3; ++i) if (dup2(fd, i) < 0) _exit(126);
        if (fd > 2) close(fd);
        char *const args[] = {(char *)exe, "daemon", "__run", (char *)idle, NULL};
        execve(exe, args, vars);
        _exit(127);
    }
    int result = pid < 0 ? -errno : pid;
    free(env);
    return result;
}

int32_t sl_background_exited(int32_t pid) {
    int status;
    pid_t rc = waitpid(pid, &status, WNOHANG);
    return rc == pid || (rc < 0 && errno != EINTR);
}
