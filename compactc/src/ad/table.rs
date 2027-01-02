//! Piecewise partials of the linear interpolant (VAMS-2023 §9.21).
//! In two dimensions, interpolate the inner values (or slopes) first.
//! Their outer slope gives the first partial (or the mixed partial).
//! `codegen::c::table` holds the same algorithm in C.

use super::{Lowered, NodeKind};
use crate::sema::{Extrapolation, Table};

/// The samples a lookup reads on one axis. Equal indices select one sample:
/// an exact knot, or the endpoint a constant extension holds.
type Segment = (usize, usize);

impl Table {
    /// `None` when the lookup needs an extrapolation its controls forbid.
    /// A coordinate that is not a number gives `nan`, and is in no range.
    pub(super) fn lookup(
        &self,
        first: f64,
        second: Option<f64>,
        partial: [bool; 2],
    ) -> Option<f64> {
        if first.is_nan() || second.is_some_and(f64::is_nan) {
            return Some(f64::NAN);
        }
        let Some(second) = second else {
            return self.isoline(0, first, partial[0]);
        };
        let (mut lo, mut hi) = segment(&self.outer, first, self.ends[0], partial[0])?;
        // The segment on the right of a knot may need a forbidden inner
        // extrapolation where the one on the left does not.
        if partial[0]
            && lo > 0
            && first == self.outer[lo]
            && self.isoline(hi, second, false).is_none()
        {
            (lo, hi) = (lo - 1, lo);
        }
        let a = self.isoline(lo, second, partial[1])?;
        let b = self.isoline(hi, second, partial[1])?;
        Some(linear(&self.outer, (lo, hi), [a, b], first, partial[0]))
    }

    fn isoline(&self, line: usize, x: f64, slope: bool) -> Option<f64> {
        let range = self.offsets[line]..self.offsets[line + 1];
        let (xs, ys) = (&self.inner[range.clone()], &self.values[range]);
        let (lo, hi) = segment(xs, x, self.ends[self.dimensions() - 1], slope)?;
        Some(linear(xs, (lo, hi), [ys[lo], ys[hi]], x, slope))
    }
}

/// A value at a knot needs that sample alone. Its slope takes the segment
/// on the right, except at the highest point. Constant extrapolation needs
/// only the endpoint isoline, which can have a different inner domain from
/// its neighbour.
fn segment(xs: &[f64], x: f64, ends: [Extrapolation; 2], slope: bool) -> Option<Segment> {
    let last = xs.len() - 1;
    let high = x > xs[last];
    if x < xs[0] || high {
        match ends[usize::from(high)] {
            Extrapolation::Error => return None,
            Extrapolation::Constant => {
                let end = if high { last } else { 0 };
                return Some((end, end));
            }
            Extrapolation::Linear => {}
        }
    }
    let hi = xs.partition_point(|&v| v <= x).clamp(1, last);
    let lo = hi - 1;
    Some(match slope {
        false if x == xs[lo] => (lo, lo),
        false if x == xs[hi] => (hi, hi),
        _ => (lo, hi),
    })
}

/// The line through two samples, or its slope. Within the segment the value
/// is weighted by the position, which stays finite where a slope does not.
/// Outside it, extend from the nearer end.
fn linear(xs: &[f64], (lo, hi): Segment, [a, b]: [f64; 2], x: f64, slope: bool) -> f64 {
    if lo == hi {
        return if slope { 0.0 } else { a };
    }
    let (x0, x1) = (xs[lo], xs[hi]);
    let m = quotient([b, a], [x1, x0]);
    if slope {
        m
    } else if (x0..=x1).contains(&x) || !m.is_finite() {
        extend(a, quotient([x, x0], [x1, x0]), [b, a])
    } else if x < x0 {
        extend(a, m, [x, x0])
    } else {
        extend(b, m, [x, x1])
    }
}

/// `(p - q) / (r - s)`, in halves where a difference overflows.
fn quotient([p, q]: [f64; 2], [r, s]: [f64; 2]) -> f64 {
    let (n, d) = (p - q, r - s);
    if n.is_finite() && d.is_finite() {
        n / d
    } else {
        (0.5 * p - 0.5 * q) / (0.5 * r - 0.5 * s)
    }
}

/// `y + k * (p - q)`, in halves where an intermediate overflows.
fn extend(y: f64, k: f64, [p, q]: [f64; 2]) -> f64 {
    let value = y + k * (p - q);
    if value.is_finite() {
        value
    } else {
        2.0 * (0.5 * y + k * (0.5 * p - 0.5 * q))
    }
}

impl Lowered {
    /// At an isoline a value reads that isoline alone, but an outer partial
    /// also reads a neighbour, whose inner range can exclude the lookup.
    /// Check this for the calls whose outer partial an output or a task reads.
    pub(super) fn check_table_slopes(&mut self) {
        if self.checks.table_slopes.is_empty() {
            return;
        }
        let mut live = vec![false; self.nodes.len()];
        for root in self.output_roots().chain(self.task_roots()) {
            live[root.0] = true;
        }
        let mut read = Vec::new();
        // Each node comes after its operands, so one reverse pass suffices.
        for (index, node) in self.nodes.iter().enumerate().rev() {
            if !live[index] {
                continue;
            }
            for operand in node.kind.operands() {
                live[operand.0] = true;
            }
            if let NodeKind::TableModel {
                table,
                args,
                partial: [true, _],
            } = &node.kind
            {
                read.push((*table, args.clone()));
            }
        }
        for (table, args, check) in std::mem::take(&mut self.checks.table_slopes) {
            if read.contains(&(table, args)) {
                self.checks.analog.push(check);
                self.checks.table_errors.insert(check);
            }
        }
    }
}
