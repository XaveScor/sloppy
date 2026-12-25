#define _POSIX_C_SOURCE 200809L
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

static uint64_t start, counters[13];

static uint64_t now(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) abort();
    return (uint64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

static uint64_t parameter(const char *name) {
    const char *value = getenv(name);
    if (!value) abort();
    return strtoull(value, NULL, 10);
}

uint64_t bench_size(void) { return parameter("SIZE"); }
uint64_t bench_loops(void) { return parameter("LOOPS"); }
uint64_t bench_operation(void) { return parameter("OP"); }

void bench_start(void) { start = now(); }

void bench_event(uint64_t id, uint64_t amount) {
    if (id >= sizeof counters / sizeof *counters) abort();
    if (start) counters[id] += amount;
}

void bench_end(uint64_t value) {
    uint64_t elapsed = now() - start;
    start = 0;
    printf("%" PRIu64 " %" PRIu64, elapsed, value);
    for (unsigned i = 0; i < sizeof counters / sizeof *counters; ++i)
        printf(" %" PRIu64, counters[i]);
    putchar('\n');
}

// Opaque between passes, never called inside the element loop.
void bench_barrier(void) { __asm__ volatile("" ::: "memory"); }

#ifdef REFERENCE
int main(void) {
    uint64_t n = bench_size(), loops = bench_loops(), total = 0;
    uint64_t *xs = malloc(n * sizeof *xs);
    if (!xs) abort();
    for (uint64_t i = 0; i < n; ++i) xs[i] = (40503 * i + 17) & 65535;
    bench_start();
    for (uint64_t r = 0; r < loops; ++r) {
        __asm__ volatile("" : : "r"(xs) : "memory");
        for (uint64_t i = 0; i < n; ++i) total += xs[i];
    }
    bench_end(total);
    free(xs);
}
#endif
