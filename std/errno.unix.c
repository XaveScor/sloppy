#define _POSIX_C_SOURCE 200809L
#include <stdint.h>
#include <string.h>

int64_t sl_message(int64_t code, uint8_t *data, size_t capacity) {
    if (!capacity || code >= 0 || code < -INT32_MAX) return -1;
    if (strerror_r((int)-code, (char *)data, capacity) != 0) return -1;
    return (int64_t)strlen((char *)data);
}
