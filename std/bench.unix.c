#include <stdint.h>
#include <stdlib.h>
#include <string.h>

// The Sloppy runtime runs on one thread. This adapter is a separate
// translation unit, so even a pure callback receives an opaque index.
uint64_t sl_bench_index(uint64_t index) { return index; }

static int active;
static uint64_t counters[7];

void sl_bench_begin(void) {
    if (active) abort();
    memset(counters, 0, sizeof counters);
    active = 1;
}

void sl_bench_end(void) { active = 0; }

uint64_t sl_bench_read(uint64_t slot) {
    if (active || slot >= sizeof counters / sizeof *counters) abort();
    return counters[slot];
}

// Events describe runtime operations, including storage headers. A realloc
// of the deferred-release stack is separate from user storage allocations.
void sl_bench_event(uint64_t event, uint64_t bytes) {
    if (!active) return;
    switch (event) {
    case 0: ++counters[0]; counters[1] += bytes; break;
    case 1: if (bytes) { ++counters[2]; counters[3] += bytes; } break;
    case 2: ++counters[4]; break;
    case 3: ++counters[5]; break;
    case 4: ++counters[6]; break;
    default: abort();
    }
}
