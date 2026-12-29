/* A CPU-time sampling profiler for a process that cannot be run under perf,
 * loaded with LD_PRELOAD. At exit it writes one line per sample to the file
 * SAMPLE_OUT names: the ELF virtual address, a tab, and the object name.
 * Used by scripts/bsimcmg-profile.sh. Linux x86_64 only. */
#define _GNU_SOURCE
#include <link.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <ucontext.h>

#define CAPACITY 2000000

static unsigned long samples[CAPACITY];
static volatile long taken;
static timer_t cpu_timer;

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

/* Program headers describe the ELF addresses addr2line expects. Resolve the
 * loader's name once per object, including relative spellings like ././x. */
static int dump_object(struct dl_phdr_info *object, size_t size, void *output) {
    const char *name = object->dlpi_name;
    if (!name || !*name)
        name = "/proc/self/exe";
    char *path = realpath(name, NULL);
    (void)size;
    for (size_t i = 0; i < object->dlpi_phnum; i++) {
        const ElfW(Phdr) *segment = &object->dlpi_phdr[i];
        if (segment->p_type != PT_LOAD || !(segment->p_flags & PF_X))
            continue;
        for (long at = 0; at < taken && at < CAPACITY; at++) {
            unsigned long pc = samples[at];
            unsigned long addr = pc - object->dlpi_addr;
            if (pc && addr >= segment->p_vaddr && addr - segment->p_vaddr < segment->p_memsz) {
                fprintf(output, "0x%lx\t%s\n", addr, path ? path : name);
                samples[at] = 0;
            }
        }
    }
    free(path);
    return 0;
}

static void dump(void) {
    timer_delete(cpu_timer);
    FILE *out = fopen(getenv("SAMPLE_OUT"), "w");
    if (!out)
        return;
    dl_iterate_phdr(dump_object, out);
    for (long at = 0; at < taken && at < CAPACITY; at++)
        if (samples[at])
            fprintf(out, "0x%lx\t[unknown]\n", samples[at]);
    fclose(out);
}

__attribute__((constructor)) static void begin(void) {
    struct sigaction action = {0};
    struct sigevent event = {.sigev_notify = SIGEV_SIGNAL, .sigev_signo = SIGPROF};
    struct itimerspec every = {{0, 1000000}, {0, 1000000}};

    if (!getenv("SAMPLE_OUT"))
        return;
    action.sa_sigaction = sample;
    action.sa_flags = SA_SIGINFO | SA_RESTART;
    /* A POSIX timer is discarded on exec. A simulator launcher can safely
     * replace itself before the new process installs its own handler. */
    if (sigaction(SIGPROF, &action, NULL) ||
        timer_create(CLOCK_PROCESS_CPUTIME_ID, &event, &cpu_timer)) {
        perror("sampler: setting up CPU timer");
        return;
    }
    if (timer_settime(cpu_timer, 0, &every, NULL)) {
        perror("sampler: starting CPU timer");
        timer_delete(cpu_timer);
        return;
    }
    atexit(dump);
}
