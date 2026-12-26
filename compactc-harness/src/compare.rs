//! Tolerance rule and point-by-point comparison of two plots.

use std::fmt;

use crate::raw::{RawData, Sample, Signal};

/// A pair of absolute and relative tolerances.
///
/// A candidate value `a` is within tolerance of a reference value `b` iff
/// `|a - b| <= abs_tol + rel_tol * |b|`.
///
/// ```
/// use compactc_harness::Tolerance;
///
/// let tolerance = Tolerance::new(1e-6, 1e-3);
/// assert!(tolerance.allows(1.0005, 1.0));
/// assert!(!tolerance.allows(1.002, 1.0));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tolerance {
    /// Absolute part of the allowed deviation.
    pub abs_tol: f64,
    /// Relative part, scaled by the magnitude of the reference value.
    pub rel_tol: f64,
}

impl Tolerance {
    /// A tolerance of `abs_tol + rel_tol * |reference|`.
    pub const fn new(abs_tol: f64, rel_tol: f64) -> Self {
        Self { abs_tol, rel_tol }
    }

    /// Whether both parts are finite and not negative.
    pub fn is_valid(&self) -> bool {
        self.abs_tol.is_finite()
            && self.rel_tol.is_finite()
            && self.abs_tol >= 0.0
            && self.rel_tol >= 0.0
    }

    /// The allowed deviation from `reference`.
    pub fn bound(&self, reference: f64) -> f64 {
        self.abs_tol + self.rel_tol * reference.abs()
    }

    /// Whether `candidate` is within tolerance of `reference`.
    pub fn allows(&self, candidate: f64, reference: f64) -> bool {
        candidate.is_finite()
            && reference.is_finite()
            && (candidate - reference).abs() <= self.bound(reference)
    }
}

/// The part of a [`Sample`](crate::raw::Sample) a mismatch was found in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    /// The real part.
    Re,
    /// The imaginary part.
    Im,
}

/// A plot side a vector is missing from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The reference plot.
    Reference,
    /// The candidate plot.
    Candidate,
}

/// One value outside the tolerance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mismatch {
    /// Point index, from zero.
    pub index: usize,
    /// Sweep value of the point; `None` for an operating point.
    pub sweep: Option<f64>,
    /// The part of the value that is out of tolerance.
    pub component: Component,
    /// Reference value.
    pub reference: f64,
    /// Candidate value.
    pub candidate: f64,
    /// `|candidate - reference|`.
    pub abs_diff: f64,
    /// The tolerance bound at the reference value.
    pub allowed: f64,
}

/// The outcome of comparing one vector of two plots.
#[derive(Clone, Debug, PartialEq)]
pub struct SignalComparison {
    /// Vector name.
    pub name: String,
    /// Number of compared points.
    pub points: usize,
    /// Number of values outside the tolerance, counted in full.
    pub mismatch_count: usize,
    /// The first mismatches, at most `max_reported` of them.
    pub mismatches: Vec<Mismatch>,
    /// The largest `|candidate - reference|` over every point and part.
    pub max_abs_diff: f64,
}

impl SignalComparison {
    /// Whether no value is outside the tolerance.
    pub fn passes(&self) -> bool {
        self.mismatch_count == 0
    }
}

/// The outcome of comparing the vectors of two plots.
#[derive(Clone, Debug, PartialEq)]
pub struct Comparison {
    /// The tolerance every vector was held to.
    pub tolerance: Tolerance,
    /// One entry per compared vector, in reference order.
    pub signals: Vec<SignalComparison>,
}

impl Comparison {
    /// Whether every compared vector passes.
    pub fn passes(&self) -> bool {
        self.signals.iter().all(SignalComparison::passes)
    }

    /// The number of values outside the tolerance over every vector.
    pub fn mismatch_count(&self) -> usize {
        self.signals
            .iter()
            .map(|signal| signal.mismatch_count)
            .sum()
    }
}

impl fmt::Display for Comparison {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for signal in &self.signals {
            writeln!(
                f,
                "{}: {} points, {}, max |a-b| = {:.6e}",
                signal.name,
                signal.points,
                counted(signal.mismatch_count, "mismatch", "mismatches"),
                signal.max_abs_diff
            )?;
            for mismatch in &signal.mismatches {
                write!(f, "  #{}", mismatch.index)?;
                if let Some(sweep) = mismatch.sweep {
                    write!(f, " t={sweep:.6e}")?;
                }
                let part = match mismatch.component {
                    Component::Re => "re",
                    Component::Im => "im",
                };
                if !mismatch.reference.is_finite() || !mismatch.candidate.is_finite() {
                    writeln!(
                        f,
                        " {part}: non-finite sample (candidate {:.6e}, reference {:.6e})",
                        mismatch.candidate, mismatch.reference
                    )?;
                } else {
                    writeln!(
                        f,
                        " {part}: candidate {:.6e} reference {:.6e} |a-b| {:.6e} > allowed {:.6e}",
                        mismatch.candidate, mismatch.reference, mismatch.abs_diff, mismatch.allowed
                    )?;
                }
            }
            let unreported = signal.mismatch_count - signal.mismatches.len();
            if unreported > 0 {
                writeln!(f, "  ... {unreported} more not shown")?;
            }
        }
        let Tolerance { abs_tol, rel_tol } = self.tolerance;
        let tolerance = format!("(abs_tol {abs_tol:.6e}, rel_tol {rel_tol:.6e})");
        if self.passes() {
            write!(
                f,
                "PASS: {} within tolerance {tolerance}",
                counted(self.signals.len(), "signal", "signals")
            )
        } else {
            write!(
                f,
                "FAIL: {} in {} {tolerance}",
                counted(self.mismatch_count(), "mismatch", "mismatches"),
                counted(self.signals.len(), "signal", "signals")
            )
        }
    }
}

fn counted(n: usize, singular: &str, plural: &str) -> String {
    if n == 1 {
        format!("1 {singular}")
    } else {
        format!("{n} {plural}")
    }
}

/// Why two plots or vectors could not be compared.
#[derive(Clone, Debug, PartialEq)]
pub enum CompareError {
    /// A tolerance part is negative or not finite.
    InvalidTolerance(Tolerance),
    /// A vector has no points.
    EmptySignal {
        /// Vector name.
        name: String,
    },
    /// The vectors have different lengths.
    PointCount {
        /// Vector name.
        name: String,
        /// Points in the reference.
        reference: usize,
        /// Points in the candidate.
        candidate: usize,
    },
    /// The sweep grids differ, or only one plot has a sweep.
    Sweep {
        /// Vector name.
        name: String,
        /// First point whose sweep values disagree.
        index: usize,
        /// Reference sweep value; `None` when the reference has no sweep.
        reference: Option<f64>,
        /// Candidate sweep value; `None` when the candidate has no sweep.
        candidate: Option<f64>,
    },
    /// A vector is absent from one of the plots.
    MissingSignal {
        /// Vector name.
        name: String,
        /// The plot the vector is absent from.
        side: Side,
    },
    /// There is no vector to compare.
    EmptySelection,
}

impl fmt::Display for CompareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTolerance(Tolerance { abs_tol, rel_tol }) => {
                write!(f, "tolerance parts must be finite and non-negative, got abs_tol {abs_tol}, rel_tol {rel_tol}")
            }
            Self::EmptySignal { name } => write!(f, "{name} has no points"),
            Self::PointCount {
                name,
                reference,
                candidate,
            } => {
                write!(f, "{name} has {reference} points in the reference and {candidate} in the candidate")
            }
            Self::Sweep {
                name,
                index,
                reference,
                candidate,
            } => write!(
                f,
                "{name} sweep values differ at point {index}: reference {}, candidate {}",
                optional(*reference),
                optional(*candidate)
            ),
            Self::MissingSignal { name, side } => {
                let plot = match side {
                    Side::Reference => "reference",
                    Side::Candidate => "candidate",
                };
                write!(f, "{name} is missing from the {plot} plot")
            }
            Self::EmptySelection => write!(f, "no vectors selected"),
        }
    }
}

fn optional(value: Option<f64>) -> String {
    value
        .map(|v| v.to_string())
        .unwrap_or_else(|| "none".to_owned())
}

impl std::error::Error for CompareError {}

/// One vector as the comparator reads it: a sample and a sweep value per
/// point, in place.
trait Column {
    /// The number of points.
    fn points(&self) -> usize;
    /// The sample at `point`, which is below [`Self::points`].
    fn sample_at(&self, point: usize) -> Sample;
    /// The sweep value at `point`, which is below [`Self::points`].
    /// Returns `None` where there is no sweep.
    fn sweep_at(&self, point: usize) -> Option<f64>;
}

impl Column for Signal {
    fn points(&self) -> usize {
        self.samples.len()
    }

    fn sample_at(&self, point: usize) -> Sample {
        self.samples[point]
    }

    fn sweep_at(&self, point: usize) -> Option<f64> {
        self.sweep.get(point).copied()
    }
}

/// One vector of a parsed plot, read where the plot holds it.
struct PlotColumn<'a> {
    plot: &'a RawData,
    variable: usize,
    has_sweep: bool,
}

impl<'a> PlotColumn<'a> {
    /// The vector of `plot` named `name`; `None` when the plot has none.
    fn new(plot: &'a RawData, name: &str, has_sweep: bool) -> Option<Self> {
        Some(Self {
            plot,
            variable: plot.variable_index(name)?,
            has_sweep,
        })
    }
}

impl Column for PlotColumn<'_> {
    fn points(&self) -> usize {
        self.plot.points()
    }

    fn sample_at(&self, point: usize) -> Sample {
        self.plot.value(self.variable, point)
    }

    fn sweep_at(&self, point: usize) -> Option<f64> {
        self.has_sweep.then(|| self.plot.value(0, point).re)
    }
}

/// Compares vectors and plots under one tolerance, reporting at most
/// `max_reported` mismatches per vector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Compare {
    /// The tolerance every value is held to.
    pub tolerance: Tolerance,
    /// Mismatches listed per vector; further ones are only counted.
    pub max_reported: usize,
}

impl Compare {
    /// The default `max_reported`.
    pub const DEFAULT_MAX_REPORTED: usize = 20;

    /// A comparison under `tolerance` reporting [`Self::DEFAULT_MAX_REPORTED`]
    /// mismatches per vector.
    pub const fn new(tolerance: Tolerance) -> Self {
        Self {
            tolerance,
            max_reported: Self::DEFAULT_MAX_REPORTED,
        }
    }

    /// Compares two vectors point by point; point `i` of one with point `i` of
    /// the other.
    pub fn signals(
        &self,
        reference: &Signal,
        candidate: &Signal,
    ) -> Result<SignalComparison, CompareError> {
        self.columns(&reference.name, reference, candidate)
    }

    /// [`Self::signals`] over any two columns, named as the reference is.
    fn columns(
        &self,
        name: &str,
        reference: &impl Column,
        candidate: &impl Column,
    ) -> Result<SignalComparison, CompareError> {
        if !self.tolerance.is_valid() {
            return Err(CompareError::InvalidTolerance(self.tolerance));
        }
        let points = reference.points();
        if points != candidate.points() {
            return Err(CompareError::PointCount {
                name: name.to_owned(),
                reference: points,
                candidate: candidate.points(),
            });
        }
        if points == 0 {
            return Err(CompareError::EmptySignal {
                name: name.to_owned(),
            });
        }
        for index in 0..points {
            let expected = reference.sweep_at(index);
            let found = candidate.sweep_at(index);
            let agrees = match (expected, found) {
                (None, None) => true,
                (Some(expected), Some(found)) => self.tolerance.allows(found, expected),
                _ => false,
            };
            if !agrees {
                return Err(CompareError::Sweep {
                    name: name.to_owned(),
                    index,
                    reference: expected,
                    candidate: found,
                });
            }
        }
        let mut mismatches = Vec::new();
        let mut mismatch_count = 0;
        let mut max_abs_diff = 0.0f64;
        for index in 0..points {
            let expected = reference.sample_at(index);
            let found = candidate.sample_at(index);
            for (component, expected, found) in [
                (Component::Re, expected.re, found.re),
                (Component::Im, expected.im, found.im),
            ] {
                let abs_diff = (found - expected).abs();
                max_abs_diff = max_abs_diff.max(abs_diff);
                if self.tolerance.allows(found, expected) {
                    continue;
                }
                mismatch_count += 1;
                if mismatches.len() < self.max_reported {
                    mismatches.push(Mismatch {
                        index,
                        sweep: reference.sweep_at(index),
                        component,
                        reference: expected,
                        candidate: found,
                        abs_diff,
                        allowed: self.tolerance.bound(expected),
                    });
                }
            }
        }
        Ok(SignalComparison {
            name: name.to_owned(),
            points,
            mismatch_count,
            mismatches,
            max_abs_diff,
        })
    }

    /// Compares every vector of `reference` except its sweep vector.
    pub fn plots(
        &self,
        reference: &RawData,
        candidate: &RawData,
    ) -> Result<Comparison, CompareError> {
        let sweep = reference.sweep_variable();
        let names: Vec<&str> = reference
            .variables()
            .iter()
            .filter(|variable| Some(*variable) != sweep)
            .map(|variable| variable.name.as_str())
            .collect();
        if names.is_empty() {
            return Err(CompareError::EmptySelection);
        }
        self.selected(reference, candidate, &names)
    }

    /// Compares the named vectors, which both plots must hold.
    pub fn selected(
        &self,
        reference: &RawData,
        candidate: &RawData,
        names: &[&str],
    ) -> Result<Comparison, CompareError> {
        if names.is_empty() {
            return Err(CompareError::EmptySelection);
        }
        let reference_has_sweep = reference.sweep_variable().is_some();
        let candidate_has_sweep = candidate.sweep_variable().is_some();
        let mut signals = Vec::with_capacity(names.len());
        for &name in names {
            let expected =
                PlotColumn::new(reference, name, reference_has_sweep).ok_or_else(|| {
                    CompareError::MissingSignal {
                        name: name.to_owned(),
                        side: Side::Reference,
                    }
                })?;
            let found = PlotColumn::new(candidate, name, candidate_has_sweep).ok_or_else(|| {
                CompareError::MissingSignal {
                    name: name.to_owned(),
                    side: Side::Candidate,
                }
            })?;
            signals.push(self.columns(name, &expected, &found)?);
        }
        Ok(Comparison {
            tolerance: self.tolerance,
            signals,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::Sample;

    fn signal(name: &str, sweep: &[f64], samples: &[f64]) -> Signal {
        Signal {
            name: name.to_owned(),
            sweep: sweep.to_vec(),
            samples: samples.iter().map(|&re| Sample::real(re)).collect(),
        }
    }

    fn plot(variables: &[&str], columns: &[&[f64]]) -> RawData {
        named_plot("Transient Analysis", variables, columns)
    }

    fn named_plot(plot_name: &str, variables: &[&str], columns: &[&[f64]]) -> RawData {
        let real: Vec<Vec<Sample>> = columns
            .iter()
            .map(|column| column.iter().map(|&re| Sample::real(re)).collect())
            .collect();
        let columns: Vec<&[Sample]> = real.iter().map(Vec::as_slice).collect();
        plot_of(plot_name, false, variables, &columns)
    }

    fn plot_of(
        plot_name: &str,
        complex: bool,
        variables: &[&str],
        columns: &[&[Sample]],
    ) -> RawData {
        let points = columns[0].len();
        let mut text = format!(
            "Title: fixture\nPlotname: {plot_name}\nFlags: {}\nNo. Variables: {}\nNo. Points: {points}\nVariables:\n",
            if complex { "complex" } else { "real" },
            variables.len()
        );
        for (index, name) in variables.iter().enumerate() {
            text += &format!("\t{index}\t{name}\tvoltage\n");
        }
        text += "Values:\n";
        for point in 0..points {
            for (variable, column) in columns.iter().enumerate() {
                let lead = if variable == 0 {
                    format!("{point}\t\t")
                } else {
                    "\t".to_owned()
                };
                let sample = column[point];
                let value = if complex {
                    format!("{},{}", sample.re, sample.im)
                } else {
                    sample.re.to_string()
                };
                text += &format!("{lead}{value}\n");
            }
        }
        RawData::parse(text.as_bytes()).unwrap()
    }

    #[test]
    fn allows_holds_at_the_boundary_and_fails_beyond_it() {
        let tolerance = Tolerance::new(0.25, 0.25);
        assert_eq!(tolerance.bound(2.0), 0.75);
        assert_eq!(tolerance.bound(-2.0), 0.75);
        assert!(tolerance.allows(2.75, 2.0));
        assert!(!tolerance.allows(2.750_000_000_000_000_4, 2.0));
        assert!(tolerance.allows(1.25, 2.0));
        assert!(!tolerance.allows(1.249_999_999_999_999_8, 2.0));
        assert!(Tolerance::new(0.0, 0.0).allows(0.5, 0.5));
        assert!(Tolerance::new(0.0, 0.0).allows(0.0, -0.0));
        assert!(!Tolerance::new(0.0, 0.0).allows(0.1 + 0.2, 0.3));
    }

    #[test]
    fn rel_tol_scales_with_the_reference_not_the_candidate() {
        let tolerance = Tolerance::new(0.0, 0.0625);
        assert!(tolerance.allows(17.0, 16.0));
        assert!(!tolerance.allows(17.000_000_000_000_004, 16.0));
        assert!(tolerance.allows(1.0625, 1.0));
        assert!(!tolerance.allows(16.0, 1.0));
        assert!(!tolerance.allows(1.0, 16.0));
        assert!(tolerance.allows(-17.0, -16.0));
    }

    #[test]
    fn nan_and_infinite_values_never_pass() {
        let tolerance = Tolerance::new(1.0, 1.0);
        assert!(!tolerance.allows(f64::NAN, 1.0));
        assert!(!tolerance.allows(1.0, f64::NAN));
        assert!(!tolerance.allows(f64::INFINITY, f64::INFINITY));
        assert!(!tolerance.allows(f64::NEG_INFINITY, 1.0));
        assert!(!tolerance.allows(1.0, f64::INFINITY));
        assert!(!tolerance.allows(1.0, f64::NEG_INFINITY));
        assert!(tolerance.allows(f64::MAX, f64::MAX));
    }

    #[test]
    fn nonfinite_samples_and_sweep_values_fail_on_either_side() {
        let compare = Compare::new(Tolerance::new(1e-9, 1e-6));
        let finite = signal("v(out)", &[0.0], &[1.0]);
        for value in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            let invalid = signal("v(out)", &[0.0], &[value]);
            assert!(!compare.signals(&invalid, &finite).unwrap().passes());
            assert!(!compare.signals(&finite, &invalid).unwrap().passes());
            let invalid = signal("v(out)", &[value], &[1.0]);
            assert!(matches!(
                compare.signals(&invalid, &finite),
                Err(CompareError::Sweep { .. })
            ));
            assert!(matches!(
                compare.signals(&finite, &invalid),
                Err(CompareError::Sweep { .. })
            ));
        }
    }

    #[test]
    fn a_tolerance_must_be_finite_and_non_negative() {
        assert!(Tolerance::new(0.0, 0.0).is_valid());
        assert!(Tolerance::new(1e-6, 1e-3).is_valid());
        assert!(!Tolerance::new(-1.0, 0.0).is_valid());
        assert!(!Tolerance::new(0.0, f64::NAN).is_valid());
        assert!(!Tolerance::new(f64::INFINITY, 0.0).is_valid());
        let invalid = Tolerance::new(-1e-3, 1e-3);
        let one = signal("v(out)", &[0.0], &[1.0]);
        let err = Compare::new(invalid).signals(&one, &one).unwrap_err();
        assert_eq!(err, CompareError::InvalidTolerance(invalid));
        assert_eq!(
            err.to_string(),
            "tolerance parts must be finite and non-negative, got abs_tol -0.001, rel_tol 0.001"
        );
    }

    #[test]
    fn identical_signals_pass_with_zero_deviation() {
        let one = signal("v(out)", &[0.0, 1e-3], &[1.0, 0.5]);
        let result = Compare::new(Tolerance::new(1e-9, 1e-9))
            .signals(&one, &one)
            .unwrap();
        assert!(result.passes());
        assert_eq!(result.name, "v(out)");
        assert_eq!(result.points, 2);
        assert_eq!(result.mismatch_count, 0);
        assert!(result.mismatches.is_empty());
        assert_eq!(result.max_abs_diff, 0.0);
    }

    #[test]
    fn a_mismatch_reports_point_component_values_and_bound() {
        let reference = signal("v(out)", &[0.0, 1.0], &[1.0, 2.0]);
        let candidate = signal("v(out)", &[0.0, 1.0], &[1.0, 3.5]);
        let result = Compare::new(Tolerance::new(0.5, 0.25))
            .signals(&reference, &candidate)
            .unwrap();
        assert!(!result.passes());
        assert_eq!(result.mismatch_count, 1);
        assert_eq!(result.max_abs_diff, 1.5);
        assert_eq!(
            result.mismatches,
            [Mismatch {
                index: 1,
                sweep: Some(1.0),
                component: Component::Re,
                reference: 2.0,
                candidate: 3.5,
                abs_diff: 1.5,
                allowed: 1.0,
            }]
        );
    }

    #[test]
    fn imaginary_parts_are_compared_independently() {
        let reference = Signal {
            name: "v(out)".to_owned(),
            sweep: vec![1e3],
            samples: vec![Sample::new(1.0, -2.0)],
        };
        let candidate = Signal {
            name: "v(out)".to_owned(),
            sweep: vec![1e3],
            samples: vec![Sample::new(1.0, -3.0)],
        };
        let result = Compare::new(Tolerance::new(0.25, 0.0))
            .signals(&reference, &candidate)
            .unwrap();
        assert_eq!(result.mismatch_count, 1);
        assert_eq!(result.mismatches[0].component, Component::Im);
        assert_eq!(result.mismatches[0].abs_diff, 1.0);
        assert_eq!(result.mismatches[0].allowed, 0.25);
        assert_eq!(result.max_abs_diff, 1.0);

        let candidate = Signal {
            samples: vec![Sample::new(4.0, -3.0)],
            ..candidate
        };
        let result = Compare::new(Tolerance::new(0.25, 0.0))
            .signals(&reference, &candidate)
            .unwrap();
        assert_eq!(result.mismatch_count, 2);
        assert_eq!(result.max_abs_diff, 3.0);
    }

    #[test]
    fn mismatches_are_truncated_to_the_report_limit_and_still_counted() {
        let values: Vec<f64> = (0..250).map(|i| i as f64).collect();
        let shifted: Vec<f64> = values.iter().map(|v| v + 10.0).collect();
        let reference = signal("v(out)", &values, &values);
        let candidate = signal("v(out)", &values, &shifted);
        let mut compare = Compare::new(Tolerance::new(1.0, 0.0));
        assert_eq!(compare.max_reported, Compare::DEFAULT_MAX_REPORTED);
        let result = compare.signals(&reference, &candidate).unwrap();
        assert_eq!(result.mismatch_count, 250);
        assert_eq!(result.mismatches.len(), 20);
        assert_eq!(result.mismatches[19].index, 19);
        assert_eq!(result.max_abs_diff, 10.0);

        compare.max_reported = 0;
        let result = compare.signals(&reference, &candidate).unwrap();
        assert_eq!(result.mismatch_count, 250);
        assert!(result.mismatches.is_empty());
    }

    #[test]
    fn compared_signals_must_have_the_same_number_of_points() {
        let compare = Compare::new(Tolerance::new(1.0, 0.0));
        let reference = signal("v(out)", &[0.0, 1.0], &[1.0, 2.0]);
        let candidate = signal("v(out)", &[0.0], &[1.0]);
        let err = compare.signals(&reference, &candidate).unwrap_err();
        assert_eq!(
            err,
            CompareError::PointCount {
                name: "v(out)".to_owned(),
                reference: 2,
                candidate: 1
            }
        );
        assert_eq!(
            err.to_string(),
            "v(out) has 2 points in the reference and 1 in the candidate"
        );
    }

    #[test]
    fn an_empty_signal_is_not_compared() {
        let empty = signal("v(out)", &[], &[]);
        let err = Compare::new(Tolerance::new(1.0, 0.0))
            .signals(&empty, &empty)
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::EmptySignal {
                name: "v(out)".to_owned()
            }
        );
        assert_eq!(err.to_string(), "v(out) has no points");
    }

    #[test]
    fn the_sweep_grids_must_agree_under_the_tolerance() {
        let reference = signal("v(out)", &[0.0, 1.0], &[1.0, 2.0]);
        let shifted = signal("v(out)", &[0.0, 1.5], &[1.0, 2.0]);
        let err = Compare::new(Tolerance::new(0.25, 0.0))
            .signals(&reference, &shifted)
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::Sweep {
                name: "v(out)".to_owned(),
                index: 1,
                reference: Some(1.0),
                candidate: Some(1.5)
            }
        );
        assert_eq!(
            err.to_string(),
            "v(out) sweep values differ at point 1: reference 1, candidate 1.5"
        );
        assert!(Compare::new(Tolerance::new(0.5, 0.0))
            .signals(&reference, &shifted)
            .is_ok());
    }

    #[test]
    fn a_sweep_on_one_side_only_is_an_error() {
        let swept = signal("v(out)", &[0.0], &[1.0]);
        let unswept = signal("v(out)", &[], &[1.0]);
        let err = Compare::new(Tolerance::new(1.0, 0.0))
            .signals(&swept, &unswept)
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::Sweep {
                name: "v(out)".to_owned(),
                index: 0,
                reference: Some(0.0),
                candidate: None
            }
        );
        let err = Compare::new(Tolerance::new(1.0, 0.0))
            .signals(&unswept, &swept)
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::Sweep {
                name: "v(out)".to_owned(),
                index: 0,
                reference: None,
                candidate: Some(0.0)
            }
        );
        assert!(Compare::new(Tolerance::new(1.0, 0.0))
            .signals(&unswept, &unswept)
            .is_ok());
    }

    #[test]
    fn plots_compare_every_non_sweep_vector_in_reference_order() {
        let reference = plot(
            &["time", "v(out)", "i(v1)"],
            &[&[0.0, 1.0], &[1.0, 2.0], &[0.5, 1.0]],
        );
        let candidate = plot(
            &["time", "i(v1)", "v(out)"],
            &[&[0.0, 1.0], &[0.5, 1.0], &[1.0, 2.0]],
        );
        let compare = Compare::new(Tolerance::new(1e-12, 1e-12));
        let result = compare.plots(&reference, &candidate).unwrap();
        let names: Vec<&str> = result.signals.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["v(out)", "i(v1)"]);
        assert!(result.passes());
        assert_eq!(result.mismatch_count(), 0);
        assert_eq!(result.tolerance, compare.tolerance);
    }

    #[test]
    fn a_plot_passes_only_when_every_vector_passes() {
        let reference = plot(
            &["time", "v(out)", "i(v1)"],
            &[&[0.0, 1.0], &[1.0, 2.0], &[0.5, 1.0]],
        );
        let candidate = plot(
            &["time", "v(out)", "i(v1)"],
            &[&[0.0, 1.0], &[1.0, 2.0], &[0.5, 2.0]],
        );
        let result = Compare::new(Tolerance::new(0.1, 0.0))
            .plots(&reference, &candidate)
            .unwrap();
        assert!(!result.passes());
        assert_eq!(result.mismatch_count(), 1);
        assert!(result.signals[0].passes());
        assert_eq!(result.signals[1].mismatches[0].index, 1);
    }

    #[test]
    fn plots_require_every_reference_vector_in_the_candidate() {
        let reference = plot(&["time", "v(out)", "i(v1)"], &[&[0.0], &[1.0], &[0.5]]);
        let candidate = plot(&["time", "v(out)"], &[&[0.0], &[1.0]]);
        let err = Compare::new(Tolerance::new(0.1, 0.0))
            .plots(&reference, &candidate)
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::MissingSignal {
                name: "i(v1)".to_owned(),
                side: Side::Candidate
            }
        );
        assert_eq!(err.to_string(), "i(v1) is missing from the candidate plot");

        let compare = Compare::new(Tolerance::new(0.1, 0.0));
        let result = compare.plots(&candidate, &reference).unwrap();
        assert_eq!(result.signals.len(), 1);
        let err = compare
            .selected(&candidate, &reference, &["i(v1)"])
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::MissingSignal {
                name: "i(v1)".to_owned(),
                side: Side::Reference
            }
        );
        assert_eq!(err.to_string(), "i(v1) is missing from the reference plot");
    }

    #[test]
    fn a_selection_limits_the_compared_vectors() {
        let reference = plot(&["time", "v(out)", "i(v1)"], &[&[0.0], &[1.0], &[0.5]]);
        let candidate = plot(&["time", "v(out)"], &[&[0.0], &[1.0]]);
        let compare = Compare::new(Tolerance::new(0.1, 0.0));
        let result = compare
            .selected(&reference, &candidate, &["v(out)"])
            .unwrap();
        assert_eq!(result.signals.len(), 1);
        assert_eq!(result.signals[0].name, "v(out)");
        assert!(result.passes());

        let err = compare
            .selected(&reference, &candidate, &["v(out)", "i(v1)"])
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::MissingSignal {
                name: "i(v1)".to_owned(),
                side: Side::Candidate
            }
        );
        let err = compare
            .selected(&reference, &candidate, &["v(dd)"])
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::MissingSignal {
                name: "v(dd)".to_owned(),
                side: Side::Reference
            }
        );
        let err = compare.selected(&reference, &candidate, &[]).unwrap_err();
        assert_eq!(err, CompareError::EmptySelection);
        assert_eq!(err.to_string(), "no vectors selected");
    }

    #[test]
    fn a_selection_stops_at_the_first_failing_vector_in_selection_order() {
        let reference = plot(
            &["time", "v(out)", "i(v1)"],
            &[&[0.0, 1.0], &[1.0, 2.0], &[0.5, 1.0]],
        );
        let candidate = plot(
            &["time", "i(v1)", "v(out)"],
            &[&[0.0, 1.0], &[0.5, 1.0], &[1.0, 2.0]],
        );
        let compare = Compare::new(Tolerance::new(0.1, 0.0));
        let result = compare
            .selected(&reference, &candidate, &["i(v1)", "v(out)"])
            .unwrap();
        let names: Vec<&str> = result.signals.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["i(v1)", "v(out)"]);
        assert!(result.passes());

        let short = plot(&["time", "v(out)"], &[&[0.0, 1.0], &[1.0, 2.0]]);
        let err = compare
            .selected(&reference, &short, &["v(out)", "i(v1)", "v(dd)"])
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::MissingSignal {
                name: "i(v1)".to_owned(),
                side: Side::Candidate
            }
        );
        let err = compare
            .selected(&short, &reference, &["v(out)", "i(v1)", "v(dd)"])
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::MissingSignal {
                name: "i(v1)".to_owned(),
                side: Side::Reference
            }
        );
    }

    #[test]
    fn a_selection_reports_a_missing_vector_then_the_tolerance_then_the_points() {
        let reference = plot(&["time", "v(out)"], &[&[0.0, 1.0], &[1.0, 2.0]]);
        let short = plot(&["time", "v(out)"], &[&[0.0], &[1.0]]);
        let invalid = Compare::new(Tolerance::new(-1.0, 0.0));

        let err = invalid
            .selected(&reference, &short, &["v(dd)", "v(out)"])
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::MissingSignal {
                name: "v(dd)".to_owned(),
                side: Side::Reference
            }
        );
        let err = invalid
            .selected(&reference, &short, &["v(out)", "v(dd)"])
            .unwrap_err();
        assert_eq!(err, CompareError::InvalidTolerance(invalid.tolerance));

        let err = Compare::new(Tolerance::new(0.1, 0.0))
            .selected(&reference, &short, &["v(out)"])
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::PointCount {
                name: "v(out)".to_owned(),
                reference: 2,
                candidate: 1
            }
        );
    }

    #[test]
    fn an_empty_vector_is_reported_once_the_point_counts_agree() {
        let empty = plot(&["time", "v(out)"], &[&[], &[]]);
        let one = plot(&["time", "v(out)"], &[&[0.0], &[1.0]]);
        let compare = Compare::new(Tolerance::new(0.1, 0.0));
        for (reference, candidate) in [(&empty, &one), (&one, &empty)] {
            let err = compare
                .selected(reference, candidate, &["v(out)"])
                .unwrap_err();
            assert_eq!(
                err,
                CompareError::PointCount {
                    name: "v(out)".to_owned(),
                    reference: reference.points(),
                    candidate: candidate.points()
                }
            );
        }
        let err = compare.selected(&empty, &empty, &["v(out)"]).unwrap_err();
        assert_eq!(
            err,
            CompareError::EmptySignal {
                name: "v(out)".to_owned()
            }
        );
    }

    #[test]
    fn a_selection_reads_the_first_vector_of_a_duplicated_name_in_each_plot() {
        let reference = plot(
            &["time", "v(out)", "v(out)"],
            &[&[0.0, 1.0], &[1.0, 2.0], &[10.0, 20.0]],
        );
        let candidate = plot(
            &["time", "v(out)", "v(out)"],
            &[&[0.0, 1.0], &[1.0, 2.5], &[10.0, 25.0]],
        );
        let compare = Compare::new(Tolerance::new(0.1, 0.0));
        // A name selected twice is compared twice, each time against the
        // first vector of that name in each plot.
        let result = compare
            .selected(&reference, &candidate, &["v(out)", "v(out)"])
            .unwrap();
        assert_eq!(result.signals.len(), 2);
        for signal in &result.signals {
            assert_eq!(signal.name, "v(out)");
            assert_eq!(signal.points, 2);
            assert_eq!(signal.mismatch_count, 1);
            assert_eq!(signal.max_abs_diff, 0.5);
            assert_eq!(
                signal.mismatches,
                [Mismatch {
                    index: 1,
                    sweep: Some(1.0),
                    component: Component::Re,
                    reference: 2.0,
                    candidate: 2.5,
                    abs_diff: 0.5,
                    allowed: 0.1,
                }]
            );
        }
        let err = compare
            .selected(&reference, &candidate, &["V(OUT)"])
            .unwrap_err();
        assert_eq!(
            err,
            CompareError::MissingSignal {
                name: "V(OUT)".to_owned(),
                side: Side::Reference
            }
        );
    }

    #[test]
    fn a_selection_from_plots_agrees_with_the_owned_signals() {
        let compare = Compare::new(Tolerance::new(0.1, 0.0));
        let sweep = [Sample::new(1e3, 0.0), Sample::new(1e4, 0.0)];
        let current = [Sample::new(-1e-3, 2e-3), Sample::new(-5e-4, 1e-3)];
        let reference = plot_of(
            "AC Analysis",
            true,
            &["frequency", "v(out)", "i(v1)"],
            &[
                &sweep,
                &[Sample::new(1.0, -2.0), Sample::new(0.5, -1.0)],
                &current,
            ],
        );
        let candidate = plot_of(
            "AC Analysis",
            true,
            &["frequency", "i(v1)", "v(out)"],
            &[
                &sweep,
                &current,
                &[Sample::new(1.0, -2.0), Sample::new(0.5, -3.0)],
            ],
        );
        let point = plot_of(
            "Operating Point",
            false,
            &["v(out)", "i(v1)"],
            &[&[Sample::real(0.5)], &[Sample::real(-0.5)]],
        );
        let moved = plot_of(
            "Operating Point",
            false,
            &["v(out)", "i(v1)"],
            &[&[Sample::real(0.5)], &[Sample::real(-0.25)]],
        );
        let swept = plot(&["time", "v(out)"], &[&[0.0, 1.0], &[1.0, 2.0]]);
        let shifted = plot(&["time", "v(out)"], &[&[0.0, 1.5], &[1.0, 2.0]]);

        let pairs: [(&RawData, &RawData, &[&str]); 7] = [
            (&reference, &candidate, &["v(out)", "i(v1)", "frequency"]),
            (&candidate, &reference, &["v(out)"]),
            (&point, &moved, &["v(out)", "i(v1)"]),
            (&reference, &point, &["v(out)"]),
            (&swept, &shifted, &["v(out)"]),
            (&swept, &point, &["v(out)"]),
            (&point, &point, &["i(v1)", "v(out)"]),
        ];
        for (reference, candidate, names) in pairs {
            let direct = compare.selected(reference, candidate, names);
            let owned = names
                .iter()
                .map(|name| {
                    compare.signals(
                        &reference.signal(name).unwrap(),
                        &candidate.signal(name).unwrap(),
                    )
                })
                .collect::<Result<Vec<_>, _>>()
                .map(|signals| Comparison {
                    tolerance: compare.tolerance,
                    signals,
                });
            assert_eq!(direct, owned, "{names:?}");
        }

        let report = compare
            .selected(&reference, &candidate, &["v(out)", "i(v1)"])
            .unwrap();
        assert_eq!(
            report.signals[0].mismatches,
            [Mismatch {
                index: 1,
                sweep: Some(1e4),
                component: Component::Im,
                reference: -1.0,
                candidate: -3.0,
                abs_diff: 2.0,
                allowed: 0.1,
            }]
        );
        assert!(report.signals[1].passes());
        let report = compare.selected(&point, &moved, &["i(v1)"]).unwrap();
        assert_eq!(
            report.signals[0].mismatches,
            [Mismatch {
                index: 0,
                sweep: None,
                component: Component::Re,
                reference: -0.5,
                candidate: -0.25,
                abs_diff: 0.25,
                allowed: 0.1,
            }]
        );
        assert_eq!(
            compare.selected(&swept, &shifted, &["v(out)"]),
            Err(CompareError::Sweep {
                name: "v(out)".to_owned(),
                index: 1,
                reference: Some(1.0),
                candidate: Some(1.5)
            })
        );
    }

    #[test]
    fn a_reference_plot_without_vectors_beyond_the_sweep_is_an_empty_selection() {
        let reference = plot(&["time"], &[&[0.0]]);
        let err = Compare::new(Tolerance::new(0.1, 0.0))
            .plots(&reference, &reference)
            .unwrap_err();
        assert_eq!(err, CompareError::EmptySelection);
    }

    #[test]
    fn an_operating_point_reference_compares_every_vector_in_order() {
        let reference = named_plot(
            "Operating Point",
            &["v(out)", "v(dd)", "i(v1)"],
            &[&[0.5], &[1.5], &[-5e-4]],
        );
        let candidate = named_plot(
            "operating point",
            &["i(v1)", "v(dd)", "v(out)"],
            &[&[-5e-4], &[1.5], &[0.5]],
        );
        let result = Compare::new(Tolerance::new(1e-12, 1e-12))
            .plots(&reference, &candidate)
            .unwrap();
        let names: Vec<&str> = result.signals.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["v(out)", "v(dd)", "i(v1)"]);
        assert!(result.passes());
        assert_eq!(result.mismatch_count(), 0);
    }

    #[test]
    fn a_selection_uses_each_plots_first_plot_name_to_determine_its_sweep() {
        let point = RawData::parse(
            b"pLoTnAmE: oPeRaTiNg PoInT\n\
              Plotname: Transient Analysis\n\
              Flags: real\n\
              No. Variables: 1\n\
              No. Points: 1\n\
              Variables:\n\
              0 v(out) voltage\n\
              Values:\n\
              0 0.5\n",
        )
        .unwrap();
        let swept = plot(&["time", "v(out)"], &[&[0.0], &[0.5]]);
        let compare = Compare::new(Tolerance::new(0.0, 0.0));
        for (reference, candidate, reference_sweep, candidate_sweep) in [
            (&point, &swept, None, Some(0.0)),
            (&swept, &point, Some(0.0), None),
        ] {
            assert_eq!(
                compare.selected(reference, candidate, &["v(out)"]),
                Err(CompareError::Sweep {
                    name: "v(out)".to_owned(),
                    index: 0,
                    reference: reference_sweep,
                    candidate: candidate_sweep,
                })
            );
        }
    }

    #[test]
    fn the_comparison_display_names_each_vector_and_the_verdict() {
        let tolerance = Tolerance::new(0.5, 0.25);
        let reference = signal("v(out)", &[0.0, 1.0], &[1.0, 2.0]);
        let candidate = signal("v(out)", &[0.0, 1.0], &[1.0, 3.5]);
        let result = Compare::new(tolerance)
            .signals(&reference, &candidate)
            .unwrap();
        let report = Comparison {
            tolerance,
            signals: vec![result],
        };
        assert_eq!(
            report.to_string(),
            "v(out): 2 points, 1 mismatch, max |a-b| = 1.500000e0\n  \
             #1 t=1.000000e0 re: candidate 3.500000e0 reference 2.000000e0 |a-b| 1.500000e0 > allowed 1.000000e0\n\
             FAIL: 1 mismatch in 1 signal (abs_tol 5.000000e-1, rel_tol 2.500000e-1)"
        );

        let result = Compare::new(tolerance)
            .signals(&reference, &reference)
            .unwrap();
        let report = Comparison {
            tolerance,
            signals: vec![result],
        };
        assert_eq!(
            report.to_string(),
            "v(out): 2 points, 0 mismatches, max |a-b| = 0.000000e0\n\
             PASS: 1 signal within tolerance (abs_tol 5.000000e-1, rel_tol 2.500000e-1)"
        );
    }

    #[test]
    fn the_display_truncates_and_says_so() {
        let reference = plot(&["time", "v(out)"], &[&[0.0, 1.0, 2.0], &[0.0, 0.0, 0.0]]);
        let candidate = plot(&["time", "v(out)"], &[&[0.0, 1.0, 2.0], &[1.0, 1.0, 1.0]]);
        let mut compare = Compare::new(Tolerance::new(0.0, 0.0));
        compare.max_reported = 2;
        let report = compare.plots(&reference, &candidate).unwrap();
        assert_eq!(
            report.to_string(),
            "v(out): 3 points, 3 mismatches, max |a-b| = 1.000000e0\n  \
             #0 t=0.000000e0 re: candidate 1.000000e0 reference 0.000000e0 |a-b| 1.000000e0 > allowed 0.000000e0\n  \
             #1 t=1.000000e0 re: candidate 1.000000e0 reference 0.000000e0 |a-b| 1.000000e0 > allowed 0.000000e0\n  \
             ... 1 more not shown\n\
             FAIL: 3 mismatches in 1 signal (abs_tol 0.000000e0, rel_tol 0.000000e0)"
        );
    }
}
