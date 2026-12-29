#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>
#include "write_all.h"
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

struct child {
    pid_t pid;
    int done, status;
    int fd[2];
    int next;
};

static void close_pair(int fd[2]) {
    for (int i = 0; i < 2; ++i)
        if (fd[i] >= 0) close(fd[i]);
}

// Keep pipe endpoints out of 0..2 even if the parent closed a stdio fd.
// Only the child's dup2 copies should survive exec.
static int capture_pipe(int *reader, int *writer) {
    int fd[2];
    if (pipe(fd) < 0) return errno;
    int error;
    for (int i = 0; i < 2; ++i) {
        if (fd[i] < 3) {
            int high = fcntl(fd[i], F_DUPFD_CLOEXEC, 3);
            if (high < 0) goto fail;
            close(fd[i]);
            fd[i] = high;
        } else if (fcntl(fd[i], F_SETFD, FD_CLOEXEC) < 0) {
            goto fail;
        }
    }
    *reader = fd[0];
    *writer = fd[1];
    return 0;
fail:
    error = errno;
    close_pair(fd);
    return error;
}

// Both vectors are packed with NUL separators and a final terminator
// supplied by the ABI. Empty arguments (including the last) are valid.
static char **vector(const char *data, size_t len) {
    size_t count = 1;
    for (size_t i = 0; i < len; i++) if (!data[i]) count++;
    char **v = calloc(count + 1, sizeof(*v));
    if (!v) return NULL;
    v[0] = (char *)data;
    size_t j = 1;
    for (size_t i = 0; i < len; i++) if (!data[i]) v[j++] = (char *)data + i + 1;
    return v;
}

int64_t sl_process_environ(uint8_t *out, size_t cap) {
    size_t used = 0;
    for (char **p = environ; *p; p++) {
        size_t n = strlen(*p) + 1;
        if (used + n <= cap) memcpy(out + used, *p, n);
        used += n;
    }
    return (int64_t)used;
}

int32_t sl_process_tmp(void) {
    FILE *file = tmpfile();
    if (!file) return -errno;
    int fd = fcntl(fileno(file), F_DUPFD_CLOEXEC, 3);
    int error = errno;
    fclose(file);
    return fd < 0 ? -error : fd;
}

int32_t sl_process_write_all(int32_t fd, const uint8_t *p, size_t n) { return write_all(fd, p, n); }
int32_t sl_process_rewind(int32_t fd) { return lseek(fd, 0, SEEK_SET) < 0 ? -errno : 0; }
void sl_process_close(int32_t fd) { close(fd); }

int32_t sl_process_retry(int64_t code) {
    if (code == -EACCES) return 2;
    return code == -ENOENT || code == -ENOTDIR;
}

static int launch(struct child *child, const char *file, char **argv, int capture, int input, char **env) {
    posix_spawn_file_actions_t actions;
    int error = posix_spawn_file_actions_init(&actions);
    if (error) return error;
    int writers[2] = {-1, -1};
    if (capture) {
        if (input >= 0) error = posix_spawn_file_actions_adddup2(&actions, input, STDIN_FILENO);
        else error = posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0);
        for (int i = 0; !error && i < 2; ++i) {
            error = capture_pipe(&child->fd[i], &writers[i]);
            if (!error) error = posix_spawn_file_actions_adddup2(&actions, writers[i], i + 1);
        }
    }

    // The runtime ignores SIGPIPE for its own writes. Restore the normal
    // pipeline behavior of an external command.
    posix_spawnattr_t attr;
    if (!error) error = posix_spawnattr_init(&attr);
    if (!error) {
        sigset_t defaults;
        sigemptyset(&defaults);
        sigaddset(&defaults, SIGPIPE);
        error = posix_spawnattr_setsigdefault(&attr, &defaults);
        if (!error) error = posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETSIGDEF);
        if (!error) error = posix_spawn(&child->pid, file, &actions, &attr, argv, env);
        posix_spawnattr_destroy(&attr);
    }
    posix_spawn_file_actions_destroy(&actions);
    close_pair(writers);
    return error;
}

int64_t sl_process_spawn(const char *file, size_t n, const char *args, size_t length,
                         int32_t capture, int32_t input, const char *vars, size_t len) {
    if (strlen(file) != n) return -EINVAL;
    char **argv = vector(args, length);
    char **env = len ? vector(vars, len) : environ;
    struct child *child = calloc(1, sizeof(*child));
    int error = ENOMEM;
    if (child) {
        child->fd[0] = child->fd[1] = -1;
        if (argv && env) error = launch(child, file, argv, capture, input, env);
        if (error) {
            close_pair(child->fd);
            free(child);
        }
    }
    if (len) free(env);
    free(argv);
    return error ? -error : (intptr_t)child;
}

static struct child *get_child(int64_t handle) {
    return (struct child *)(intptr_t)handle;
}

int32_t sl_process_current_pid(void) { return getpid(); }

int64_t sl_process_env(const uint8_t *name, size_t length, uint8_t *data, size_t capacity) {
    (void)length;
    const char *value = getenv((const char *)name);
    if (!value) return -ENOENT;
    size_t n = strlen(value);
    if (n && n <= capacity) memcpy(data, value, n);
    return (int64_t)n;
}

int32_t sl_process_pid(int64_t handle) { return get_child(handle)->pid; }

// A nonblocking probe can reap the child. Cache its status and never use
// the pid for another wait or signal once it can have been recycled.
int32_t sl_process_wait(int64_t handle, int32_t block) {
    struct child *child = get_child(handle);
    if (child->done) return 1;
    pid_t rc;
    do {
        rc = waitpid(child->pid, &child->status, block ? 0 : WNOHANG);
    } while (rc < 0 && errno == EINTR);
    if (rc < 0) return -errno;
    child->done = rc != 0;
    return child->done;
}

int32_t sl_process_code(int64_t handle) {
    int status = get_child(handle)->status;
    return WIFEXITED(status) ? WEXITSTATUS(status) : -1;
}

int32_t sl_process_signal(int64_t handle) {
    int status = get_child(handle)->status;
    return WIFSIGNALED(status) ? WTERMSIG(status) : 0;
}

int32_t sl_process_stop(int64_t handle, int32_t force) {
    if (get_child(handle)->done) return -ESRCH;
    return kill(get_child(handle)->pid, force ? SIGKILL : SIGTERM) < 0 ? -errno : 0;
}

int32_t sl_process_gone(void) { return -ESRCH; }

void sl_process_dispose(int64_t handle) {
    struct child *child = get_child(handle);
    close_pair(child->fd);
    free(child);
}

// Return one ready stream (1 or 2), alternating when both are ready.
// A hangup still needs a read to drain any buffered bytes before EOF.
int32_t sl_process_ready(int64_t handle) {
    struct child *child = get_child(handle);
    if (child->fd[0] < 0 && child->fd[1] < 0) return 0;
    struct pollfd fds[2] = {
        {child->fd[0], POLLIN, 0}, {child->fd[1], POLLIN, 0}
    };
    int rc;
    do { rc = poll(fds, 2, -1); } while (rc < 0 && errno == EINTR);
    if (rc < 0) return -errno;
    int i = child->next;
    if (!fds[i].revents) i = 1 - i;
    child->next = 1 - i;
    return i + 1;
}

int64_t sl_process_read(int64_t handle, int32_t stream, uint8_t *data, size_t length) {
    if (stream != 1 && stream != 2) return -EINVAL;
    int *fd = &get_child(handle)->fd[stream - 1];
    ssize_t n;
    do { n = read(*fd, data, length); } while (n < 0 && errno == EINTR);
    if (n < 0) return -errno;
    if (n == 0) {
        close(*fd);
        *fd = -1;
    }
    return n;
}

// The driver invokes these waits only after the calling procedure suspends.
int32_t sl_process_wait_async(int64_t handle) {
    return sl_process_wait(handle, 1);
}

int32_t sl_process_ready_async(int64_t handle) {
    return sl_process_ready(handle);
}
