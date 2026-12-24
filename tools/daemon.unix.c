#define _POSIX_C_SOURCE 200809L
#include <signal.h>
#include <errno.h>
#include <poll.h>
#include <stddef.h>
#include <sys/stat.h>

// Only the daemon process uses these settings. Poll the flag between socket
// operations so cleanup never runs from a signal handler.
static volatile sig_atomic_t stopped;

static void stop(int sig) {
    (void)sig;
    stopped = 1;
}

int sl_daemon_setup(void) {
    struct sigaction action = {0};
    action.sa_handler = stop;
    sigemptyset(&action.sa_mask);
    umask(0177);
    if (sigaction(SIGINT, &action, NULL) || sigaction(SIGTERM, &action, NULL)) return -1;
    return 0;
}

int sl_daemon_stopped(void) {
    return stopped;
}

// std.net performs all socket operations. Only the wait spans several borrowed
// descriptors. Mark unready entries in the snapshot, never touch ownership.
int sl_daemon_poll(int *fds, size_t count, int timeout_ms) {
    struct pollfd sockets[64];
    if (count > sizeof(sockets) / sizeof(sockets[0])) {
        errno = EINVAL;
        return -1;
    }
    for (size_t i = 0; i < count; ++i) {
        sockets[i] = (struct pollfd){fds[i], POLLIN, 0};
    }
    int rc = poll(sockets, count, timeout_ms);
    if (rc < 0 && errno != EINTR) return -1;
    for (size_t i = 0; i < count; ++i) {
        if (rc <= 0 || !sockets[i].revents) fds[i] = -1;
    }
    return 0;
}
