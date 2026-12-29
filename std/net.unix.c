#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

static int configure(int fd) {
    if (fd < 0) return -errno;
    int flags = fcntl(fd, F_GETFL);
    if (flags < 0 || fcntl(fd, F_SETFL, flags | O_NONBLOCK) < 0 ||
        fcntl(fd, F_SETFD, FD_CLOEXEC) < 0) {
        int error = errno;
        close(fd);
        return -error;
    }
    return fd;
}

// The deadline uses the same monotonic millisecond clock as std.time.
// poll accepts only a signed int. Split long waits and recompute after signals.
static int remaining(uint64_t until, int *ms) {
    if (until == UINT64_MAX || until == 0) {
        *ms = until == 0 ? 0 : -1;
        return 0;
    }
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) < 0) return -errno;
    uint64_t now = (uint64_t)ts.tv_sec * 1000 + (uint64_t)ts.tv_nsec / 1000000;
    if (now >= until) return -ETIMEDOUT;
    *ms = until - now > INT_MAX ? INT_MAX : (int)(until - now);
    return 0;
}

static int wait_ready(struct pollfd *items, nfds_t count, uint64_t until) {
    for (;;) {
        int ms;
        int error = remaining(until, &ms);
        if (error) return error;
        int rc = poll(items, count, ms);
        // Let the next socket operation distinguish EOF from a pending error.
        if (rc > 0) return 0;
        if (rc < 0 && errno != EINTR) return -errno;
        if (!ms) return -ETIMEDOUT;
    }
}

static int ready(int fd, short events, uint64_t until) {
    struct pollfd p = {fd, events, 0};
    return wait_ready(&p, 1, until);
}

static int connect_to(int fd, const struct sockaddr *addr, socklen_t size, uint64_t until) {
    if (connect(fd, addr, size) == 0) return 0;
    if (errno != EINPROGRESS && errno != EINTR) return -errno;
    int error = ready(fd, POLLOUT, until);
    if (error) return error;
    socklen_t n = sizeof(error);
    if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &n) < 0) return -errno;
    return -error;
}

static int open_stream(const struct sockaddr *addr, socklen_t size, int server, uint64_t until) {
    int fd = configure(socket(addr->sa_family, SOCK_STREAM, 0));
    if (fd < 0) return fd;
    int error = 0;
    if (server) {
        if (bind(fd, addr, size) < 0 || listen(fd, SOMAXCONN) < 0) error = -errno;
    } else {
        error = connect_to(fd, addr, size, until);
    }
    if (!error) return fd;
    close(fd);
    return error;
}

static int open_tcp(const uint8_t *host, uint16_t port, int server, uint64_t until) {
    char service[6];
    snprintf(service, sizeof(service), "%u", (unsigned)port);
    struct addrinfo hints = {0}, *list;
    hints.ai_socktype = SOCK_STREAM;
    hints.ai_flags = AI_NUMERICSERV;
    if (server || until != UINT64_MAX) hints.ai_flags |= AI_NUMERICHOST;
    int rc = getaddrinfo((const char *)host, service, &hints, &list);
    if (rc != 0) return rc == EAI_SYSTEM ? -errno : -EHOSTUNREACH;
    int result = -EHOSTUNREACH;
    for (struct addrinfo *a = list; a; a = a->ai_next) {
        result = open_stream(a->ai_addr, a->ai_addrlen, server, until);
        if (result >= 0 || result == -ETIMEDOUT) break;
    }
    freeaddrinfo(list);
    return result;
}

int32_t sl_net_listen(const uint8_t *host, size_t length, uint16_t port) {
    (void)length;
    return open_tcp(host, port, 1, UINT64_MAX);
}

int32_t sl_net_connect(const uint8_t *host, size_t length, uint16_t port, uint64_t until) {
    (void)length;
    return open_tcp(host, port, 0, until);
}

static int open_unix(const uint8_t *path, size_t length, int server, uint64_t until) {
    struct sockaddr_un addr = {0};
    if (!length || memchr(path, 0, length)) return -EINVAL;
    if (length >= sizeof(addr.sun_path)) return -ENAMETOOLONG;
    addr.sun_family = AF_UNIX;
    memcpy(addr.sun_path, path, length);
    socklen_t size = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + length + 1);
#ifdef __APPLE__
    addr.sun_len = (uint8_t)size;
#endif
    return open_stream((const struct sockaddr *)&addr, size, server, until);
}

int32_t sl_net_unix_listen(const uint8_t *path, size_t length) {
    return open_unix(path, length, 1, UINT64_MAX);
}

int32_t sl_net_unix_connect(const uint8_t *path, size_t length, uint64_t until) {
    return open_unix(path, length, 0, until);
}

int32_t sl_net_port(int32_t fd) {
    struct sockaddr_storage addr;
    socklen_t len = sizeof(addr);
    if (getsockname(fd, (struct sockaddr *)&addr, &len) < 0) return -errno;
    if (addr.ss_family == AF_INET)
        return ntohs(((struct sockaddr_in *)&addr)->sin_port);
    if (addr.ss_family == AF_INET6)
        return ntohs(((struct sockaddr_in6 *)&addr)->sin6_port);
    return -EAFNOSUPPORT;
}

void sl_net_close(int32_t fd) { close(fd); }

int32_t sl_net_accept(int32_t fd, uint64_t until) {
    for (;;) {
        int client = accept(fd, NULL, NULL);
        if (client >= 0) return configure(client);
        if (errno != EINTR && errno != EAGAIN && errno != EWOULDBLOCK) return -errno;
        if (!until) return -ETIMEDOUT;
        int rc = ready(fd, POLLIN, until);
        if (rc < 0) return rc;
    }
}

int32_t sl_net_readable(int32_t fd, uint64_t until) {
    return until ? ready(fd, POLLIN, until) : -ETIMEDOUT;
}

int32_t sl_net_again(void) { return -EAGAIN; }

int32_t sl_net_timed_out(void) { return -ETIMEDOUT; }

int32_t sl_net_read(int32_t fd, uint8_t *data, size_t capacity) {
    ssize_t n = recv(fd, data, capacity, 0);
    if (n < 0) return errno == EWOULDBLOCK || errno == EINTR ? -EAGAIN : -errno;
    return (int32_t)n;
}

int32_t sl_net_write(int32_t fd, const uint8_t *data, size_t length, uint64_t until) {
    while (length) {
        // A stream can keep making partial progress without ever blocking.
        int ms;
        int error = remaining(until, &ms);
        if (error) return error;
        ssize_t n = send(fd, data, length > 65536 ? 65536 : length, 0);
        if (n < 0) {
            if (errno != EINTR && errno != EAGAIN && errno != EWOULDBLOCK) return -errno;
            if (!ms) return -ETIMEDOUT;
            if (errno == EINTR) continue;
            int rc = ready(fd, POLLOUT, until);
            if (rc < 0) return rc;
            continue;
        }
        if (!n) return -EPIPE;
        data += n;
        length -= (size_t)n;
    }
    return 0;
}

// A linear UnixPool owns the non-copyable descriptors, including the
// listener at slot zero. Only occupied client slots are exposed to I/O.
enum { SLOTS = 64 };
struct pool { int fd[SLOTS]; };
static struct pool *pool_of(int64_t handle) { return (struct pool *)(intptr_t)handle; }

int64_t sl_pool_new(int32_t fd) {
    struct pool *pool = malloc(sizeof *pool);
    if (!pool) return 0;
    pool->fd[0] = fd;
    for (int i = 1; i < SLOTS; ++i) pool->fd[i] = -1;
    return (int64_t)(intptr_t)pool;
}

void sl_pool_dispose(int64_t handle) {
    struct pool *pool = pool_of(handle);
    for (int i = 0; i < SLOTS; ++i) if (pool->fd[i] >= 0) close(pool->fd[i]);
    free(pool);
}

int32_t sl_pool_get(int64_t handle, uint64_t slot) {
    if (!slot || slot >= SLOTS || pool_of(handle)->fd[slot] < 0) return -EBADF;
    return pool_of(handle)->fd[slot];
}

int32_t sl_pool_remove(int64_t handle, uint64_t slot) {
    int fd = sl_pool_get(handle, slot);
    if (fd < 0) return fd;
    pool_of(handle)->fd[slot] = -1;
    close(fd);
    return 0;
}

int32_t sl_pool_add(int64_t handle) {
    struct pool *pool = pool_of(handle);
    for (int i = 1; i < SLOTS; ++i) {
        if (pool->fd[i] >= 0) continue;
        int fd = sl_net_accept(pool->fd[0], 0);
        if (fd < 0) return fd;
        pool->fd[i] = fd;
        return i;
    }
    return -ENOSPC;
}

int32_t sl_pool_poll(int64_t handle, uint64_t until, uint8_t *ready_bits, size_t count) {
    struct pollfd items[SLOTS];
    if (count != SLOTS) return -EINVAL;
    int full = 1;
    for (int i = 0; i < SLOTS; ++i) {
        int fd = pool_of(handle)->fd[i];
        if (fd < 0) full = 0;
        items[i] = (struct pollfd){fd, POLLIN, 0};
    }
    if (full) items[0].fd = -1;
    int rc = wait_ready(items, SLOTS, until);
    if (rc < 0 && rc != -ETIMEDOUT) return rc;
    for (int i = 0; i < SLOTS; ++i)
        ready_bits[i] = rc == 0 && items[i].revents != 0;
    return 0;
}
