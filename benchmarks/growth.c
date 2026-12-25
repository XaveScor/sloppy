// Linked only into the instrumented executable. An absent probe produces
// no report, so a broken measurement cannot masquerade as zero work.
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>

static uint64_t growths, copied;

static void report(void) {
    fprintf(stderr, "%" PRIu64 "\n%" PRIu64 "\n", growths, copied);
}

void count_growth(uint64_t prefix) {
    if (!growths && atexit(report)) abort();
    growths++;
    copied += prefix;
}
