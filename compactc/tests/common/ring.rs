//! The nine-stage ring oscillator of the BSIM-CMG tests: the circuit, its
//! transient, and the steady-oscillation measurement. `docs/bsimcmg.md` states
//! the setup and the measurement rules; each test has its own pass criteria.

use std::path::Path;

use compactc_harness::{Analysis, Deck, RawData};

const STAGES: usize = 9;
pub const VDD: f64 = 0.7;
/// Output step, and so the largest internal step, of the transient.
pub const STEP: f64 = 1e-12;
pub const STOP: f64 = 6e-9;
/// Start of the measurement window, which ends at [`STOP`].
pub const WINDOW: f64 = 1.5e-9;
/// The transient that [`measure_plot`] expects.
pub const TRANSIENT: Analysis = Analysis::Tran {
    step: STEP,
    stop: STOP,
};

/// Steady oscillation: at least this many full periods in the window,
pub const MIN_PERIODS: usize = 5;
/// every period this close to the mean period, relative to it,
pub const PERIOD_SPREAD: f64 = 5e-3;
/// every cycle reaching above `HIGH` and below `LOW` of the supply,
const HIGH: f64 = 0.9;
const LOW: f64 = 0.1;
/// and every peak-to-peak amplitude this close to the mean amplitude, with no
/// more than a period after the last rising crossing.
const AMPLITUDE_SPREAD: f64 = 1e-2;
/// A steady oscillation measured in the window.
pub struct Oscillation {
    pub frequency: f64,
    pub periods: usize,
    pub period_spread: f64,
    pub amplitude: f64,
    pub amplitude_spread: f64,
}

/// The ring with one library loaded. The cards define the models `nch` and
/// `pch`, in that order. Nothing else depends on the library.
pub fn ring(title: &str, library: &Path, cards: [&str; 2]) -> Deck {
    let [nch, pch] = cards;
    let mut deck = Deck::new(title)
        .pre_osdi(library)
        .line(".temp 27")
        .line(nch)
        .line(pch)
        .line(format!("VDD vdd 0 {VDD}"));
    for stage in 1..=STAGES {
        let next = stage % STAGES + 1;
        deck = deck
            .line(format!("NP{stage} n{next} n{stage} vdd vdd pch"))
            .line(format!("NN{stage} n{next} n{stage} 0 0 nch"))
            .line(format!("C{stage} n{next} 0 1f"));
    }
    // Starts the ring off its unstable operating point.
    deck.line(".ic v(n1)=0").saves(["v(n1)"])
}

/// The oscillation in the plot of a [`ring`] run over [`TRANSIENT`]. A sample
/// that is not finite or a run that stopped early is an error.
pub fn measure_plot(plot: &RawData) -> Result<Oscillation, String> {
    let time = samples(plot, "time")?;
    let voltage = samples(plot, "v(n1)")?;
    match time.last() {
        Some(&last) if last > STOP - STEP => {}
        last => return Err(format!("the run stopped early, at {last:?} s")),
    }
    measure(&time, &voltage, VDD, WINDOW)
}

/// The largest deviation from the mean, relative to it, and the mean.
fn spread(values: &[f64]) -> (f64, f64) {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let worst = values
        .iter()
        .map(|value| (value - mean).abs() / mean)
        .fold(0.0, f64::max);
    (worst, mean)
}

/// Frequency from the rising crossings of `vdd / 2` at or after `window`, each placed by linear
/// interpolation, as whole periods over the time they span. An error says
/// which part of the steady-oscillation definition the samples miss.
pub fn measure(
    time: &[f64],
    voltage: &[f64],
    vdd: f64,
    window: f64,
) -> Result<Oscillation, String> {
    let middle = vdd / 2.0;
    // Each crossing with the index of the first sample at or above the middle.
    let mut crossings = Vec::new();
    for index in 1..time.len() {
        let (before, after) = (voltage[index - 1], voltage[index]);
        if before < middle && after >= middle {
            let fraction = (middle - before) / (after - before);
            let at = time[index - 1] + fraction * (time[index] - time[index - 1]);
            if at >= window {
                crossings.push((at, index));
            }
        }
    }
    let periods = crossings.len().saturating_sub(1);
    if periods < MIN_PERIODS {
        return Err(format!(
            "no steady oscillation: {periods} full periods in the window, need {MIN_PERIODS}"
        ));
    }
    let mut lengths = Vec::new();
    let mut amplitudes = Vec::new();
    for pair in crossings.windows(2) {
        let cycle = &voltage[pair[0].1..pair[1].1];
        let high = cycle.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let low = cycle.iter().copied().fold(f64::INFINITY, f64::min);
        if high < HIGH * vdd || low > LOW * vdd {
            return Err(format!(
                "no steady oscillation: a cycle spans only {low} V to {high} V"
            ));
        }
        lengths.push(pair[1].0 - pair[0].0);
        amplitudes.push(high - low);
    }
    let (period_spread, period) = spread(&lengths);
    // A ring that stops inside the window leaves a tail without crossings.
    let tail = time[time.len() - 1] - crossings[crossings.len() - 1].0;
    if tail > (1.0 + PERIOD_SPREAD) * period {
        return Err(format!(
            "no steady oscillation: no rising crossing in the last {tail:e} s"
        ));
    }
    let (amplitude_spread, amplitude) = spread(&amplitudes);
    if period_spread > PERIOD_SPREAD {
        return Err(format!(
            "no steady oscillation: periods vary by {period_spread:.3e}, limit {PERIOD_SPREAD:e}"
        ));
    }
    if amplitude_spread > AMPLITUDE_SPREAD {
        return Err(format!(
            "no steady oscillation: amplitudes vary by {amplitude_spread:.3e}, \
             limit {AMPLITUDE_SPREAD:e}"
        ));
    }
    Ok(Oscillation {
        frequency: 1.0 / period,
        periods,
        period_spread,
        amplitude,
        amplitude_spread,
    })
}

/// The samples of one saved vector, all finite.
fn samples(plot: &RawData, name: &str) -> Result<Vec<f64>, String> {
    let signal = plot.signal(name).ok_or(format!("no vector {name}"))?;
    let values: Vec<f64> = signal.samples.iter().map(|sample| sample.re).collect();
    match values.iter().position(|value| !value.is_finite()) {
        Some(index) => Err(format!("{name} is not finite at point {index}")),
        None => Ok(values),
    }
}
