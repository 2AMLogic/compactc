//! Descriptor-local, immutable $table_model columns and their C99 evaluator.
//! The file-scope compound literals have static storage duration (C99 §6.5.2.5).

use super::literal;
use crate::sema::{Extrapolation, Table};
use std::fmt::Write;

pub(super) fn write(table: &Table, prefix: &str, id: usize, out: &mut String) {
    let _ = writeln!(out, "\nstatic const CompactcTable {prefix}table_{id} = {{");
    let _ = writeln!(out, "    .lines = {},", table.outer.len());
    for (name, column) in [
        ("outer", &table.outer),
        ("inner", &table.inner),
        ("values", &table.values),
    ] {
        if column.is_empty() {
            continue;
        }
        let _ = writeln!(out, "    .{name} = (const double[]){{");
        for value in column {
            let _ = writeln!(out, "        {},", literal(*value));
        }
        let _ = writeln!(out, "    }},");
    }
    let _ = writeln!(out, "    .offsets = (const size_t[]){{");
    for start in &table.offsets {
        let _ = writeln!(out, "        {start},");
    }
    let _ = writeln!(out, "    }},");
    let _ = writeln!(out, "    .ends = {{");
    let code = |end| match end {
        Extrapolation::Constant => 'C',
        Extrapolation::Linear => 'L',
        Extrapolation::Error => 'E',
    };
    for [low, high] in table.ends {
        let _ = writeln!(out, "        {{ '{}', '{}' }},", code(low), code(high));
    }
    let _ = writeln!(out, "    }}\n}};");
}

pub(super) const HELPERS: &str = r#"
/* Accellera VAMS-2023 §9.21. Each isoline has its own inner grid. */
typedef struct {
    size_t lines;
    const double *outer, *inner, *values;
    const size_t *offsets;
    char ends[2][2];
} CompactcTable;

typedef struct { size_t lo, hi; } CompactcInterval;

/* Right segment at a knot, left segment at the final point. Equal indices
   select a constant extension. E returns false only outside the closed range. */
COMPACTC_INLINE bool compactc_interval(const double *xs, size_t n, double x,
                                      const char ends[2], CompactcInterval *s) {
    size_t lo = 0, hi = n - 1;
    bool high = x > xs[hi];
    if (x < xs[0] || high) {
        char mode = ends[high ? 1 : 0];
        if (mode == 'E') return false;
        if (mode == 'C') {
            s->lo = s->hi = high ? hi : 0;
            return true;
        }
    }
    while (hi - lo > 1) {
        size_t mid = lo + (hi - lo) / 2;
        if (x < xs[mid]) hi = mid;
        else lo = mid;
    }
    s->lo = lo;
    s->hi = hi;
    return true;
}

COMPACTC_INLINE double compactc_linear(const double *xs, CompactcInterval s,
                                      double a, double b, double x, bool slope) {
    if (s.lo == s.hi) return slope ? 0.0 : a;
    if (!slope && x == xs[s.lo]) return a;
    if (!slope && x == xs[s.hi]) return b;
    double m = (b - a) / (xs[s.hi] - xs[s.lo]);
    return slope ? m : a + (x - xs[s.lo]) * m;
}

COMPACTC_INLINE double compactc_isoline(const CompactcTable *t, size_t line,
                                       double x, bool slope) {
    size_t start = t->offsets[line], n = t->offsets[line + 1] - start;
    const double *xs = t->inner + start, *ys = t->values + start;
    CompactcInterval s;
    if (!compactc_interval(xs, n, x, t->ends[t->lines != 0], &s)) return NAN;
    return compactc_linear(xs, s, ys[s.lo], ys[s.hi], x, slope);
}

COMPACTC_INLINE double compactc_table_model(const CompactcTable *t, double first,
                                           double second, bool d1, bool d2) {
    if (!t->lines) return compactc_isoline(t, 0, first, d1);
    CompactcInterval s;
    if (!compactc_interval(t->outer, t->lines, first, t->ends[0], &s)) return NAN;
    double a = compactc_isoline(t, s.lo, second, d2);
    double b = s.hi == s.lo ? a : compactc_isoline(t, s.hi, second, d2);
    if (isnan(a) || isnan(b)) return NAN;
    return compactc_linear(t->outer, s, a, b, first, d1);
}

COMPACTC_INLINE void compactc_table_error(void *handle) {
    const char *msg = "$table_model input outside the table range where extrapolation is disabled (E)\n";
    compactc_log(handle, compactc_text(msg), OSDI_LOG_LVL_FATAL, msg);
}

"#;
