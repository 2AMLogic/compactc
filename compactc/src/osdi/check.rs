//! Bias-point checks of the assembled Jacobian against the loaded residuals.

use std::collections::{hash_map::Entry, HashMap};

use super::{Device, EvalError, Evaluation, Values};

/// Acceptance bound `absolute + relative * max(|stamp|, |difference|)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tolerance {
    pub absolute: f64,
    pub relative: f64,
}

impl Default for Tolerance {
    fn default() -> Self {
        Self {
            absolute: 1e-15,
            relative: 1e-6,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Resistive,
    Reactive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    Mismatch,
    MissingEntry,
    /// The samples disagree, are non-finite, or do not resolve the tolerance.
    Inconclusive,
}

/// One non-passing comparison, with the names of the independent unknowns.
#[derive(Debug)]
pub struct Discrepancy {
    pub row: String,
    pub column: String,
    pub part: Part,
    pub finding: Finding,
    pub jacobian: f64,
    pub difference: f64,
    pub tolerance: f64,
}

/// Counts cover all comparisons at this bias. Details are limited to the
/// first 32 in column, row, then component order.
#[derive(Debug)]
pub struct Check {
    pub bias: Vec<f64>,
    /// The bound applied to the `dI/dV` comparisons.
    pub tolerance: Tolerance,
    /// The bound applied to the `dQ/dV` comparisons.
    pub reactive_tolerance: Tolerance,
    pub checked: usize,
    pub failures: usize,
    pub inconclusive: usize,
    pub details: Vec<Discrepancy>,
}

impl Check {
    pub fn passed(&self) -> bool {
        self.failures == 0 && self.inconclusive == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Comparison {
    Pass,
    Mismatch,
    Inconclusive,
    Unresolved,
    /// Least absolute error per residual sample that could explain the
    /// excess over the allowed slope disagreement at this step.
    Disagree(f64),
}

fn compare(
    [lo, left, right, hi]: [f64; 4],
    mid: f64,
    stamp: f64,
    h: f64,
    tolerance: Tolerance,
    noise: f64,
) -> (Comparison, f64, f64) {
    let wide = (hi - lo) / (2.0 * h);
    let fine = (right - left) / h;
    let bound = tolerance.absolute + tolerance.relative * stamp.abs().max(fine.abs());
    // Extrapolate each side to zero step to cancel ordinary curvature
    // without cancelling a jump in the slope.
    let forward = (4.0 * (right - mid) - (hi - mid)) / h;
    let backward = (4.0 * (mid - left) - (mid - lo)) / h;
    // The centered numerator can lose up to half an ulp at each sampled
    // residual before subtraction. Equal samples can hide a small slope.
    let magnitude = left.abs().max(right.abs()).max(f64::MIN_POSITIVE);
    let roundoff = (f64::EPSILON * magnitude + 2.0 * noise) / h;
    let error = (fine - stamp).abs();
    let central_gap = (wide - fine).abs();
    let side_gap = (forward - backward).abs();
    let comparison = if ![stamp, wide, fine, central_gap, side_gap, bound, roundoff]
        .iter()
        .all(|x| x.is_finite())
    {
        Comparison::Inconclusive
    } else if central_gap > bound || side_gap > bound {
        // Sum of the absolute sample weights in wide - fine is 3/h.
        // In forward - backward the weights are (-1, 4, -6, 4, -1)/h.
        Comparison::Disagree(((central_gap - bound) / 3.0).max((side_gap - bound) / 16.0) * h)
    } else if error + roundoff <= bound {
        Comparison::Pass
    } else if error - roundoff > bound {
        Comparison::Mismatch
    } else {
        Comparison::Unresolved
    };
    (comparison, fine, bound)
}

/// Evaluate with `state` as the incoming internal state: every evaluation
/// advances it, and the samples of a difference shall read the same one.
fn evaluate_from<'dev, 'lib>(
    device: &'dev mut Device<'lib>,
    state: &[f64],
    bias: &[f64],
) -> Result<Evaluation<'dev, 'lib>, EvalError> {
    device.set_state(state)?;
    device.evaluate(bias)
}

fn stencil(
    h: f64,
    sample: &mut impl FnMut(f64) -> Result<f64, EvalError>,
) -> Result<[f64; 4], EvalError> {
    Ok([sample(-h)?, sample(-h / 2.0)?, sample(h / 2.0)?, sample(h)?])
}

/// Estimate residual noise from the departure of each midpoint from the
/// line through its neighbours. Stay on one side of the bias at a time:
/// a jump in slope right at the bias must not count as noise.
fn residual_noise(
    mid: f64,
    step: f64,
    sample: &mut impl FnMut(f64) -> Result<f64, EvalError>,
) -> Result<Option<f64>, EvalError> {
    let mut noise = 0.0_f64;
    for dx in [-step, step] {
        let a = sample(dx)?;
        let b = sample(2.0 * dx)?;
        let c = sample(3.0 * dx)?;
        for [left, center, right] in [[mid, a, b], [a, b, c]] {
            let departure = 0.5 * ((right - center) - (center - left));
            if !departure.is_finite() {
                return Ok(None);
            }
            noise = noise.max(departure.abs());
        }
    }
    Ok(Some(noise))
}

fn check_entry(
    v: f64,
    mid: f64,
    stamp: f64,
    tolerance: Tolerance,
    mut sample: impl FnMut(f64) -> Result<f64, EvalError>,
) -> Result<(Comparison, f64, f64), EvalError> {
    let scale = v.abs().max(1.0);
    let mut h = f64::EPSILON.cbrt() * scale;
    let max_h = 1024.0 * h;
    let mut result = compare(stencil(h, &mut sample)?, mid, stamp, h, tolerance, 0.0);
    let noise = match result.0 {
        Comparison::Disagree(_) => {
            let small = f64::EPSILON.sqrt() * scale;
            let Some(noise) = residual_noise(mid, small, &mut sample)? else {
                result.0 = Comparison::Inconclusive;
                return Ok(result);
            };
            noise
        }
        Comparison::Unresolved if (v.abs() + max_h).is_finite() => {
            // The original residual-ulp test alone straddles the bound.
            return Ok(compare(
                stencil(max_h, &mut sample)?,
                mid,
                stamp,
                max_h,
                tolerance,
                0.0,
            ));
        }
        _ => return Ok(result),
    };

    // Never step past a mismatch, a non-finite sample or a slope jump
    // larger than the measured variation can explain. The noise estimate
    // contributes 2 * noise / h to the uncertainty of each fine slope.
    while h < max_h && (v.abs() + 2.0 * h).is_finite() {
        match result.0 {
            Comparison::Disagree(required) if required <= noise => {}
            Comparison::Unresolved => {}
            _ => break,
        }
        h *= 2.0;
        result = compare(stencil(h, &mut sample)?, mid, stamp, h, tolerance, noise);
    }
    Ok(result)
}

impl Device<'_> {
    /// Check both components at every independent (row, column) pair,
    /// including implicit zeros. Call once per bias in [`Device::unknowns`] order.
    ///
    /// OSDI v0.3 §2.4, equations (2.1)–(2.2), uses J = dF/dx. For the
    /// resistive part this is **+dI/dV**, where I is the stored KCL residual.
    /// SPICE subtracts I in Jx − I (§3.10). For the reactive
    /// part it is **+dQ/dV**, before time differentiation or scaling by
    /// alpha (§§3.4, 3.11, 3.13). The external test in `tests/osdi_loader.rs`
    /// checks these signs against both the node offsets and the derivatives
    /// of a nonlinear parallel RC compiled by OpenVAF 23.5.0. A SPICE DC
    /// result alone cannot distinguish equivalent ways of forming Jx − I.
    ///
    /// A centered difference balances truncation and rounding at a step of
    /// order epsilon^(1/3) times the voltage scale. Sample again at half
    /// that step and check one-sided slopes too, since even two identical
    /// centered differences can straddle a kink. If residual rounding makes
    /// the tolerance undecidable, retry that comparison at a larger scale.
    /// For disagreeing slopes, first measure residual variation around the
    /// local line on each side, spaced by sqrt(epsilon) times the voltage scale. Only disagreement
    /// that this variation could explain gets wider probes (successive
    /// doublings up to 1024 times the initial step).
    ///
    /// Every evaluation of the check reads the internal state the device
    /// holds on entry ([`Device::state`]), and the device holds it again on
    /// return, whether the check succeeds or not.
    pub fn check_jacobian(
        &mut self,
        bias: &[f64],
        tolerance: Tolerance,
    ) -> Result<Check, EvalError> {
        self.check_jacobian_by_part(bias, tolerance, tolerance)
    }

    /// [`Self::check_jacobian`] with a bound of its own for each part. The
    /// `absolute` term of `resistive` is in the units of `dI/dV` and that of
    /// `reactive` in those of `dQ/dV`: a capacitance of a small transistor is
    /// far below the default 1e-15, which would accept any value for it.
    pub fn check_jacobian_by_part(
        &mut self,
        bias: &[f64],
        resistive: Tolerance,
        reactive: Tolerance,
    ) -> Result<Check, EvalError> {
        if [resistive, reactive]
            .iter()
            .flat_map(|t| [t.absolute, t.relative])
            .any(|t| !t.is_finite() || t < 0.0)
        {
            return Err(EvalError::InvalidTolerance);
        }
        let state = self.state().to_vec();
        let check = self.compare_jacobian(&state, bias, resistive, reactive);
        self.set_state(&state)?;
        check
    }

    fn compare_jacobian(
        &mut self,
        state: &[f64],
        bias: &[f64],
        tolerance: Tolerance,
        reactive_tolerance: Tolerance,
    ) -> Result<Check, EvalError> {
        let mut center = evaluate_from(self, state, bias)?;
        let matrix = center.jacobian()?;
        let residual = center.residuals()?;
        let nodes: Vec<_> = self.descriptor.nodes().collect();
        let mut check = Check {
            bias: bias.to_vec(),
            tolerance,
            reactive_tolerance,
            checked: 0,
            failures: 0,
            inconclusive: 0,
            details: Vec::new(),
        };
        let mut probe = bias.to_vec();
        for (col, &v) in bias.iter().enumerate() {
            // Every row and both parts can reuse a residual vector, including
            // the inner samples of each doubled stencil.
            let mut cache = HashMap::new();
            for (row, base) in residual.iter().enumerate() {
                let entry = matrix.get(&(row, col));
                for part in [Part::Resistive, Part::Reactive] {
                    let component = |value: &Values| match part {
                        Part::Resistive => value.resistive,
                        Part::Reactive => value.reactive,
                    };
                    let stamp = entry.map_or(0.0, component);
                    let tolerance = match part {
                        Part::Resistive => tolerance,
                        Part::Reactive => reactive_tolerance,
                    };
                    let (comparison, difference, bound) =
                        check_entry(v, component(base), stamp, tolerance, |delta| {
                            let residuals = match cache.entry(delta.to_bits()) {
                                Entry::Occupied(entry) => entry.into_mut(),
                                Entry::Vacant(entry) => {
                                    probe[col] = v + delta;
                                    entry.insert(evaluate_from(self, state, &probe)?.residuals()?)
                                }
                            };
                            Ok(component(&residuals[row]))
                        })?;
                    check.checked += 1;
                    let finding = match comparison {
                        Comparison::Pass => continue,
                        Comparison::Mismatch => {
                            check.failures += 1;
                            if entry.is_none() {
                                Finding::MissingEntry
                            } else {
                                Finding::Mismatch
                            }
                        }
                        Comparison::Inconclusive
                        | Comparison::Unresolved
                        | Comparison::Disagree(_) => {
                            check.inconclusive += 1;
                            Finding::Inconclusive
                        }
                    };
                    if check.details.len() < 32 {
                        let name = |slot: usize| {
                            let node = self.unknowns()[slot];
                            nodes[node]
                                .name()
                                .map(str::to_owned)
                                .unwrap_or_else(|| format!("#{node}"))
                        };
                        check.details.push(Discrepancy {
                            row: name(row),
                            column: name(col),
                            part,
                            finding,
                            jacobian: stamp,
                            difference,
                            tolerance: bound,
                        });
                    }
                }
            }
            probe[col] = v;
        }
        Ok(check)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_can_resolve_to_either_a_pass_or_a_mismatch() {
        // Subtracting the offset quantizes the residual long before its final
        // scaling. The exact derivative is 1e-10.
        let residual = |v: f64| 1e-4 * ((1.0 + 1e-6 * v) - 1.0);
        for (stamp, expected) in [(1e-10, Comparison::Pass), (0.0, Comparison::Mismatch)] {
            let mut largest: f64 = 0.0;
            let (result, ..) =
                check_entry(0.05, residual(0.05), stamp, Tolerance::default(), |dv| {
                    largest = largest.max(dv.abs());
                    Ok(residual(0.05 + dv))
                })
                .unwrap();
            assert!(largest > f64::EPSILON.cbrt());
            assert_eq!(result, expected);
        }
    }

    #[test]
    fn wider_samples_cannot_clear_a_local_kink() {
        let h = f64::EPSILON.cbrt();
        // A triangular cusp and its stamped zero slope would agree at every
        // sample of a 2h stencil. The fine stencil detects the feature.
        let (result, ..) = check_entry(0.0, 0.0, 0.0, Tolerance::default(), |dv| {
            Ok(dv.abs().min((h - dv.abs()).max(0.0)))
        })
        .unwrap();
        assert!(matches!(result, Comparison::Disagree(_)));
    }

    #[test]
    fn nonfinite_noise_probes_leave_the_comparison_inconclusive() {
        let (result, ..) = check_entry(0.0, 0.0, 1e-10, Tolerance::default(), |dv| {
            if dv.abs() == f64::EPSILON.sqrt() {
                Ok(f64::NAN)
            } else {
                Ok(1e-4 * ((1.0 + 1e-6 * dv) - 1.0))
            }
        })
        .unwrap();
        assert_eq!(result, Comparison::Inconclusive);
    }
}
