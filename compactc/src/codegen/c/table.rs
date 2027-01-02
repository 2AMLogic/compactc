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

/// The algorithm of `ad::table`, in C.
pub(super) const HELPERS: &str = r#"
/* Accellera VAMS-2023 §9.21. Each isoline has its own inner grid. */
typedef struct {
    size_t lines;
    const double *outer, *inner, *values;
    const size_t *offsets;
    char ends[2][2];
} CompactcTable;

typedef struct { size_t lo, hi; } CompactcInterval;

/* A value at a knot reads that sample alone. Its slope takes the right
   segment, or the left one at the final point. Equal indices select one
   sample, as for a constant extension. E returns false outside the range. */
COMPACTC_INLINE bool compactc_interval(const double *xs, size_t n, double x,
                                      const char ends[2], bool slope, CompactcInterval *s) {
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
    if (!slope && x == xs[lo]) hi = lo;
    else if (!slope && x == xs[hi]) lo = hi;
    s->lo = lo;
    s->hi = hi;
    return true;
}

/* (p - q) / (r - s), in halves where a difference overflows. */
COMPACTC_INLINE double compactc_quotient(double p, double q, double r, double s) {
    double n = p - q, d = r - s;
    if (isfinite(n) && isfinite(d)) return n / d;
    return (0.5 * p - 0.5 * q) / (0.5 * r - 0.5 * s);
}

/* y + k * (p - q), in halves where an intermediate overflows. */
COMPACTC_INLINE double compactc_extend(double y, double k, double p, double q) {
    double value = y + k * (p - q);
    return isfinite(value) ? value : 2.0 * (0.5 * y + k * (0.5 * p - 0.5 * q));
}

/* Start from the nearer sample, as the other could round a small one away.
   Weight by position within the segment, where a slope could overflow. */
COMPACTC_INLINE double compactc_linear(const double *xs, CompactcInterval s,
                                      double a, double b, double x, bool slope) {
    if (s.lo == s.hi) return slope ? 0.0 : a;
    double x0 = xs[s.lo], x1 = xs[s.hi];
    double m = compactc_quotient(b, a, x1, x0);
    if (slope) return m;
    bool left = x - x0 <= x1 - x;
    double near_x = left ? x0 : x1, near_y = left ? a : b;
    if ((x >= x0 && x <= x1) || !isfinite(m)) {
        double weight = compactc_quotient(x, near_x, left ? x1 : x0, near_x);
        return compactc_extend(near_y, weight, left ? b : a, near_y);
    }
    return compactc_extend(near_y, m, x, near_x);
}

/* False, leaving *y alone, where E forbids the extrapolation. */
COMPACTC_INLINE bool compactc_isoline(const CompactcTable *t, size_t line,
                                     double x, bool slope, double *y) {
    size_t start = t->offsets[line], n = t->offsets[line + 1] - start;
    const double *xs = t->inner + start, *ys = t->values + start;
    CompactcInterval s;
    if (!compactc_interval(xs, n, x, t->ends[t->lines != 0], slope, &s)) return false;
    *y = compactc_linear(xs, s, ys[s.lo], ys[s.hi], x, slope);
    return true;
}

COMPACTC_INLINE bool compactc_table_lookup(const CompactcTable *t, double first, double second,
                                          bool d1, bool d2, double *y) {
    if (isnan(first)) return true;
    if (!t->lines) return compactc_isoline(t, 0, first, d1, y);
    CompactcInterval s;
    if (!compactc_interval(t->outer, t->lines, first, t->ends[0], d1, &s)) return false;
    /* An inner NaN cannot hide an outer coordinate that is out of range. */
    if (isnan(second)) return true;
    double a, b;
    /* The right segment of a knot may need a forbidden inner extrapolation
       where the left one does not. */
    if (d1 && s.lo > 0 && first == t->outer[s.lo] &&
        !compactc_isoline(t, s.hi, second, false, &b)) {
        s.hi = s.lo;
        s.lo--;
    }
    if (!compactc_isoline(t, s.lo, second, d2, &a) ||
        !compactc_isoline(t, s.hi, second, d2, &b)) return false;
    *y = compactc_linear(t->outer, s, a, b, first, d1);
    return true;
}

COMPACTC_INLINE double compactc_table_model(const CompactcTable *t, double first,
                                           double second, bool d1, bool d2) {
    double y = NAN;
    (void)compactc_table_lookup(t, first, second, d1, d2, &y);
    return y;
}

/* NAN only for a forbidden extrapolation, whatever the value would be. */
COMPACTC_INLINE double compactc_table_range(const CompactcTable *t, double first,
                                           double second, bool slope) {
    double y;
    return compactc_table_lookup(t, first, second, slope, false, &y) ? 0.0 : NAN;
}

COMPACTC_INLINE void compactc_table_error(void *handle) {
    const char *msg = "$table_model input outside the table range where extrapolation is disabled (E)\n";
    compactc_log(handle, compactc_text(msg), OSDI_LOG_LVL_FATAL, msg);
}

"#;
