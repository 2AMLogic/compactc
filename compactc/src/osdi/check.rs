//! Bias-point checks of the assembled Jacobian against the loaded residuals.

use super::{Device, EvalError, Values};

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
    /// The two scales or the one-sided slopes disagree, or a value
    /// is non-finite. No conclusion about the derivative is justified.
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
    pub tolerance: Tolerance,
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
    /// centered differences can straddle a kink.
    pub fn check_jacobian(
        &mut self,
        bias: &[f64],
        tolerance: Tolerance,
    ) -> Result<Check, EvalError> {
        if [tolerance.absolute, tolerance.relative]
            .iter()
            .any(|t| !t.is_finite() || *t < 0.0)
        {
            return Err(EvalError::InvalidTolerance);
        }
        let mut center = self.evaluate(bias)?;
        let matrix = center.jacobian()?;
        let residual = center.residuals()?;
        let nodes: Vec<_> = self.descriptor.nodes().collect();
        let mut check = Check {
            bias: bias.to_vec(),
            tolerance,
            checked: 0,
            failures: 0,
            inconclusive: 0,
            details: Vec::new(),
        };
        let mut probe = bias.to_vec();
        for (col, &v) in bias.iter().enumerate() {
            let h = f64::EPSILON.cbrt() * v.abs().max(1.0);
            let mut sample = |delta| {
                probe[col] = v + delta;
                self.evaluate(&probe)?.residuals()
            };
            let samples = [sample(-h)?, sample(-h / 2.0)?, sample(h / 2.0)?, sample(h)?];
            probe[col] = v;
            let name = |slot: usize| {
                let node = self.unknowns()[slot];
                nodes[node]
                    .name()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("#{node}"))
            };
            for (row, base) in residual.iter().enumerate() {
                let entry = matrix.get(&(row, col));
                for part in [Part::Resistive, Part::Reactive] {
                    let component = |value: &Values| match part {
                        Part::Resistive => value.resistive,
                        Part::Reactive => value.reactive,
                    };
                    let stamp = entry.map_or(0.0, component);
                    let [lo, left, right, hi] = samples.each_ref().map(|s| component(&s[row]));
                    let mid = component(base);
                    let wide = (hi - lo) / (2.0 * h);
                    let fine = (right - left) / h;
                    let bound =
                        tolerance.absolute + tolerance.relative * stamp.abs().max(fine.abs());
                    // Extrapolate each side to zero step to cancel ordinary
                    // curvature without cancelling a jump in the slope.
                    let forward = (4.0 * (right - mid) - (hi - mid)) / h;
                    let backward = (4.0 * (mid - left) - (mid - lo)) / h;
                    check.checked += 1;
                    let finding = if ![stamp, wide, fine, forward, backward, bound]
                        .iter()
                        .all(|x| x.is_finite())
                        || (wide - fine).abs() > bound
                        || (forward - backward).abs() > bound
                    {
                        check.inconclusive += 1;
                        Finding::Inconclusive
                    } else if (fine - stamp).abs() > bound {
                        check.failures += 1;
                        if entry.is_none() {
                            Finding::MissingEntry
                        } else {
                            Finding::Mismatch
                        }
                    } else {
                        continue;
                    };
                    if check.details.len() < 32 {
                        check.details.push(Discrepancy {
                            row: name(row),
                            column: name(col),
                            part,
                            finding,
                            jacobian: stamp,
                            difference: fine,
                            tolerance: bound,
                        });
                    }
                }
            }
        }
        Ok(check)
    }
}
