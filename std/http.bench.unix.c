#define _POSIX_C_SOURCE 200809L
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

// Only the benchmark process owns the control pipe. Its closure causes the
// server to exit even if the benchmark aborts or is killed.
static int control = -1;
static pid_t server = -1;

static void serve(int listener, int stop) {
    signal(SIGPIPE, SIG_IGN);
    close(STDIN_FILENO);
    close(STDOUT_FILENO);
    close(STDERR_FILENO);
    for (;;) {
        struct pollfd fds[2] = {{stop, POLLIN | POLLHUP, 0}, {listener, POLLIN, 0}};
        int n = poll(fds, 2, -1);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0 || fds[0].revents) break;
        if (!(fds[1].revents & POLLIN)) continue;
        int client = accept(listener, NULL, NULL);
        if (client < 0) continue;
        struct pollfd input = {client, POLLIN, 0};
        n = poll(&input, 1, 1000);
        if (n > 0 && (input.revents & POLLIN)) {
            char request[2048];
            if (read(client, request, sizeof(request)) > 0) {
                static const char reply[] = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nHi\0\xff";
                size_t offset = 0;
                while (offset < sizeof(reply) - 1) {
                    ssize_t sent = write(client, reply + offset, sizeof(reply) - 1 - offset);
                    if (sent < 0 && errno == EINTR) continue;
                    if (sent <= 0) break;
                    offset += (size_t)sent;
                }
            }
        }
        close(client);
    }
    close(listener);
    close(stop);
    _exit(0);
}

int32_t sl_http_bench_start(void) {
    int listener = socket(AF_INET, SOCK_STREAM, 0);
    if (listener < 0) return errno == EPERM || errno == EACCES ? 0 : -errno;
    struct sockaddr_in addr = {0};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(0x7f000001u);
    if (bind(listener, (struct sockaddr *)&addr, sizeof(addr)) < 0 || listen(listener, 16) < 0) {
        int error = errno; close(listener);
        return error == EPERM || error == EACCES ? 0 : -error;
    }
    socklen_t size = sizeof(addr);
    if (getsockname(listener, (struct sockaddr *)&addr, &size) < 0) {
        int error = errno; close(listener); return -error;
    }
    int fds[2];
    if (pipe(fds) < 0) { int error = errno; close(listener); return -error; }
    if (fcntl(fds[1], F_SETFD, FD_CLOEXEC) < 0 ||
        setenv("no_proxy", "127.0.0.1", 1) < 0 || setenv("NO_PROXY", "127.0.0.1", 1) < 0) {
        int error = errno; close(fds[0]); close(fds[1]); close(listener); return -error;
    }
    pid_t pid = fork();
    if (pid < 0) { int error = errno; close(fds[0]); close(fds[1]); close(listener); return -error; }
    if (pid == 0) { close(fds[1]); serve(listener, fds[0]); }
    close(fds[0]);
    close(listener);
    control = fds[1];
    server = pid;
    return ntohs(addr.sin_port);
}

int32_t sl_http_bench_stop(void) {
    if (control < 0 || server < 0) return -EINVAL;
    close(control);
    control = -1;
    int status;
    pid_t result;
    do { result = waitpid(server, &status, 0); } while (result < 0 && errno == EINTR);
    server = -1;
    if (result < 0) return -errno;
    return WIFEXITED(status) && WEXITSTATUS(status) == 0 ? 0 : -EIO;
}
