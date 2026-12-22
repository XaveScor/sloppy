#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/socket.h>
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

static int ready(int fd, short events) {
    struct pollfd p = {fd, events, 0};
    int rc;
    do { rc = poll(&p, 1, -1); } while (rc < 0 && errno == EINTR);
    // Let the next socket operation distinguish EOF from a pending error.
    return rc < 0 ? -errno : 0;
}

static int connect_to(int fd, const struct addrinfo *addr) {
    if (connect(fd, addr->ai_addr, addr->ai_addrlen) == 0) return 0;
    if (errno != EINPROGRESS && errno != EINTR) return -errno;
    int error = ready(fd, POLLOUT);
    if (error) return error;
    socklen_t n = sizeof(error);
    if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &n) < 0) return -errno;
    return -error;
}

static int open_tcp(const uint8_t *host, uint16_t port, int server) {
    char service[6];
    snprintf(service, sizeof(service), "%u", (unsigned)port);
    struct addrinfo hints = {0}, *list;
    hints.ai_socktype = SOCK_STREAM;
    hints.ai_flags = AI_NUMERICSERV | (server ? AI_NUMERICHOST : 0);
    int rc = getaddrinfo((const char *)host, service, &hints, &list);
    if (rc != 0) return rc == EAI_SYSTEM ? -errno : -EHOSTUNREACH;
    int result = -EHOSTUNREACH;
    for (struct addrinfo *a = list; a; a = a->ai_next) {
        int fd = configure(socket(a->ai_family, a->ai_socktype, a->ai_protocol));
        if (fd < 0) {
            result = fd;
            continue;
        }
        if (server) {
            result = 0;
            if (bind(fd, a->ai_addr, a->ai_addrlen) < 0 || listen(fd, SOMAXCONN) < 0)
                result = -errno;
        } else {
            result = connect_to(fd, a);
        }
        if (!result) {
            result = fd;
            break;
        }
        close(fd);
    }
    freeaddrinfo(list);
    return result;
}

int32_t sl_net_listen(const uint8_t *host, size_t length, uint16_t port) {
    (void)length;
    return open_tcp(host, port, 1);
}

int32_t sl_net_connect(const uint8_t *host, size_t length, uint16_t port) {
    (void)length;
    return open_tcp(host, port, 0);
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

int32_t sl_net_accept(int32_t fd) {
    for (;;) {
        int rc = ready(fd, POLLIN);
        if (rc < 0) return rc;
        int client = accept(fd, NULL, NULL);
        if (client >= 0) return configure(client);
        if (errno != EINTR && errno != EAGAIN && errno != EWOULDBLOCK) return -errno;
    }
}

int32_t sl_net_readable(int32_t fd) { return ready(fd, POLLIN); }

int32_t sl_net_again(void) { return -EAGAIN; }

int32_t sl_net_read(int32_t fd, uint8_t *data, size_t capacity) {
    ssize_t n;
    do { n = recv(fd, data, capacity, 0); } while (n < 0 && errno == EINTR);
    if (n < 0) return errno == EWOULDBLOCK ? -EAGAIN : -errno;
    return (int32_t)n;
}

int32_t sl_net_write(int32_t fd, const uint8_t *data, size_t length) {
    while (length) {
        ssize_t n = send(fd, data, length > 65536 ? 65536 : length, 0);
        if (n < 0) {
            if (errno == EINTR) continue;
            if (errno != EAGAIN && errno != EWOULDBLOCK) return -errno;
            int rc = ready(fd, POLLOUT);
            if (rc < 0) return rc;
            continue;
        }
        if (!n) return -EPIPE;
        data += n;
        length -= n;
    }
    return 0;
}
