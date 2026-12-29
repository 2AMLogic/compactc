//! Bias-point checks of the assembled Jacobian against the loaded residuals.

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Pass,
    Mismatch,
    Inconclusive,
    Unresolved,
}

fn compare(
    [lo, left, right, hi]: [f64; 4],
    mid: f64,
    stamp: f64,
    h: f64,
    tolerance: Tolerance,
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
    let roundoff = (f64::EPSILON * magnitude) / h;
    let error = (fine - stamp).abs();
    let comparison = if ![stamp, wide, fine, forward, backward, bound]
        .iter()
        .all(|x| x.is_finite())
        || (wide - fine).abs() > bound
        || (forward - backward).abs() > bound
    {
        Comparison::Inconclusive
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

fn sample_residuals(
    device: &mut Device<'_>,
    state: &[f64],
    probe: &mut [f64],
    col: usize,
    h: f64,
) -> Result<[Vec<Values>; 4], EvalError> {
    let v = probe[col];
    let mut sample = |delta| {
        probe[col] = v + delta;
        evaluate_from(device, state, probe)?.residuals()
    };
    let samples = [sample(-h)?, sample(-h / 2.0)?, sample(h / 2.0)?, sample(h)?];
    probe[col] = v;
    Ok(samples)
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
            let h = f64::EPSILON.cbrt() * v.abs().max(1.0);
            let samples = sample_residuals(self, state, &mut probe, col, h)?;
            // A single larger probe can resolve small derivatives riding
            // on a large DC residual. Share its samples within this column.
            let larger_h = 1024.0 * h;
            let mut larger_samples = None;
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
                    let mid = component(base);
                    let slopes = |samples: &[Vec<Values>; 4], step| {
                        let values = samples.each_ref().map(|s| component(&s[row]));
                        compare(values, mid, stamp, step, tolerance)
                    };
                    let (mut comparison, mut difference, mut bound) = slopes(&samples, h);
                    if comparison == Comparison::Unresolved && (v.abs() + larger_h).is_finite() {
                        let larger = match &mut larger_samples {
                            Some(samples) => samples,
                            None => larger_samples
                                .insert(sample_residuals(self, state, &mut probe, col, larger_h)?),
                        };
                        (comparison, difference, bound) = slopes(larger, larger_h);
                    }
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
                        Comparison::Inconclusive | Comparison::Unresolved => {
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
        }
        Ok(check)
    }
}
