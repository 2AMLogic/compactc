/* Compiled after the emitted C so this experiment uses the generator's
   OSDI declarations and the platform's floating-point exception macros. */
#include <fenv.h>
#include <stdbool.h>

typedef uint32_t (*BatchEval)(size_t, const double *, const double *,
                              const OsdiSimParas *, double *);

typedef struct {
    size_t n;
    const double *setup;
    const double *bias;
    double *dst;
    void *const *instances;
    void *const *models;
} Workload;

typedef struct {
    uint32_t status;
    bool invalid;
    bool div_by_zero;
} CheckedEval;

static CheckedEval read_exceptions(uint32_t status) {
    const int flags = fetestexcept(FE_INVALID | FE_DIVBYZERO);
    return (CheckedEval){status, (flags & FE_INVALID) != 0, (flags & FE_DIVBYZERO) != 0};
}

int checked_batch(BatchEval eval, const Workload *w, CheckedEval *result) {
    if (feclearexcept(FE_ALL_EXCEPT) != 0) return -1;
    const uint32_t status = eval(w->n, w->setup, w->bias, NULL, w->dst);
    *result = read_exceptions(status);
    return 0;
}

uint32_t repeat_batch(BatchEval eval, const Workload *w, size_t repeats) {
    uint32_t flags = 0;
    for (size_t i = 0; i < repeats; ++i) {
        flags |= eval(w->n, w->setup, w->bias, NULL, w->dst);
    }
    return flags;
}

/* Give each scalar Jacobian load its own destination in the same SoA output
   used by the batch evaluator. Wiring a device happens outside the timer. */
void connect_matrix(const OsdiDescriptor *d, const Workload *w) {
    const size_t n = w->n, nodes = d->num_nodes, entries = d->num_jacobian_entries;
    for (size_t lane = 0; lane < n; ++lane) {
        char *in = w->instances[lane];
        for (size_t j = 0; j < entries; ++j) {
            double **resist = (double **)(in + d->jacobian_ptr_resist_offset);
            resist[j] = &w->dst[(2 * nodes + j) * n + lane];
            uint32_t off = d->jacobian_entries[j].react_ptr_off;
            if (off != OSDI_NO_OFFSET) {
                *(double **)(in + off) = &w->dst[(2 * nodes + entries + j) * n + lane];
            }
        }
    }
}

/* One ordinary scalar OSDI eval and four loads per lane. All benchmark
   fixtures have independent nodes. Keep the gather, scatter and clearing of
   the additive load destinations inside the measurement. */
uint32_t repeat_scalar(const OsdiDescriptor *d, const Workload *w, size_t repeats) {
    const size_t n = w->n, nodes = d->num_nodes, entries = d->num_jacobian_entries;
    double bias[nodes + 1], r[nodes + 1], q[nodes + 1];
    bias[nodes] = 0.0;
    OsdiSimInfo info = {0};
    info.prev_solve = bias;
    info.flags = OSDI_CALC_RESIST_RESIDUAL | OSDI_CALC_REACT_RESIDUAL |
        OSDI_CALC_RESIST_JACOBIAN | OSDI_CALC_REACT_JACOBIAN | 2048u | 32768u; /* DC, static */
    uint32_t flags = 0;
    for (size_t i = 0; i < repeats; ++i) {
        memset(w->dst + 2 * nodes * n, 0, 2 * entries * n * sizeof(double));
        for (size_t lane = 0; lane < n; ++lane) {
            for (size_t j = 0; j < nodes; ++j) bias[j] = w->bias[j * n + lane];
            void *in = w->instances[lane], *m = w->models[lane];
            flags |= d->eval(NULL, in, m, &info);
            memset(r, 0, sizeof(r));
            memset(q, 0, sizeof(q));
            d->load_residual_resist(in, m, r);
            d->load_residual_react(in, m, q);
            for (size_t j = 0; j < nodes; ++j) {
                w->dst[j * n + lane] = r[j];
                w->dst[(nodes + j) * n + lane] = q[j];
            }
            d->load_jacobian_resist(in, m);
            d->load_jacobian_react(in, m, 1.0);
        }
    }
    return flags;
}

int checked_scalar(const OsdiDescriptor *d, const Workload *w, CheckedEval *result) {
    if (feclearexcept(FE_ALL_EXCEPT) != 0) return -1;
    const uint32_t status = repeat_scalar(d, w, 1);
    *result = read_exceptions(status);
    return 0;
}
