//! Piecewise partials of the linear interpolant (VAMS-2023 §9.21).
//! In two dimensions, interpolate the inner values (or slopes) first.
//! Their outer slope gives the first partial (or the mixed partial).

use crate::sema::{Extrapolation, Table};

impl Table {
    pub(super) fn lookup(
        &self,
        first: f64,
        second: Option<f64>,
        partial: [bool; 2],
    ) -> Option<f64> {
        let line = |i: usize, x, axis: usize| {
            let range = self.offsets[i]..self.offsets[i + 1];
            interpolate(
                &self.inner[range.clone()],
                x,
                self.ends[axis],
                partial[axis],
                |j| Some(self.values[range.start + j]),
            )
        };
        match second {
            None => line(0, first, 0),
            Some(x) => interpolate(&self.outer, first, self.ends[0], partial[0], |i| {
                line(i, x, 1)
            }),
        }
    }
}

/// Use the segment on the right at a knot, except at the highest point.
/// Constant extrapolation needs only the endpoint isoline, which can have
/// a different inner domain from its neighbour.
fn interpolate(
    xs: &[f64],
    x: f64,
    ends: [Extrapolation; 2],
    slope: bool,
    value: impl Fn(usize) -> Option<f64>,
) -> Option<f64> {
    let last = xs.len() - 1;
    let high = x > xs[last];
    if x < xs[0] || high {
        match ends[usize::from(high)] {
            Extrapolation::Error => return None,
            Extrapolation::Constant => {
                let y = value(if high { last } else { 0 })?;
                return Some(if slope { 0.0 } else { y });
            }
            Extrapolation::Linear => {}
        }
    }
    let hi = xs.partition_point(|&v| v <= x).clamp(1, last);
    let lo = hi - 1;
    let (a, b) = (value(lo)?, value(hi)?);
    let m = (b - a) / (xs[hi] - xs[lo]);
    Some(if slope {
        m
    } else if x == xs[hi] {
        b
    } else if x == xs[lo] {
        a
    } else {
        a + (x - xs[lo]) * m
    })
}
