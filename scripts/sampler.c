/* A CPU-time sampling profiler for a process that cannot be run under perf,
 * loaded with LD_PRELOAD. At exit it writes one line per sample to the file
 * SAMPLE_OUT names: the mapped file the sample fell in and the offset there.
 * Used by scripts/bsimcmg-profile.sh. Linux x86_64 only. */
#define _GNU_SOURCE
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/time.h>
#include <ucontext.h>

#define CAPACITY 2000000

static unsigned long samples[CAPACITY];
static volatile long taken;

static void sample(int signal, siginfo_t *info, void *context) {
    long at = __sync_fetch_and_add(&taken, 1);
    (void)signal;
    (void)info;
    if (at < CAPACITY)
        samples[at] = ((ucontext_t *)context)->uc_mcontext.gregs[REG_RIP];
}

/* A library must stay mapped until its samples are placed. */
int dlclose(void *handle) {
    (void)handle;
    return 0;
}

static void dump(void) {
    struct itimerval off = {{0, 0}, {0, 0}};
    FILE *out, *maps;
    char line[4096], path[4096];
    unsigned long start, end, offset;
    long at;

    setitimer(ITIMER_PROF, &off, 0);
    out = fopen(getenv("SAMPLE_OUT"), "w");
    maps = fopen("/proc/self/maps", "r");
    if (!out || !maps)
        return;
    while (fgets(line, sizeof line, maps)) {
        if (sscanf(line, "%lx-%lx %*s %lx %*s %*s %4095s", &start, &end, &offset, path) != 4)
            continue;
        for (at = 0; at < taken && at < CAPACITY; at++)
            if (samples[at] >= start && samples[at] < end)
                fprintf(out, "%s 0x%lx\n", path, samples[at] - start + offset);
    }
    fclose(maps);
    fclose(out);
}

__attribute__((constructor)) static void begin(void) {
    struct sigaction action = {0};
    struct itimerval every = {{0, 1000}, {0, 1000}};

    if (!getenv("SAMPLE_OUT"))
        return;
    action.sa_sigaction = sample;
    action.sa_flags = SA_SIGINFO | SA_RESTART;
    sigaction(SIGPROF, &action, 0);
    setitimer(ITIMER_PROF, &every, 0);
    atexit(dump);
}
