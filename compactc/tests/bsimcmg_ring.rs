//! A nine-stage BSIM-CMG 107.0.0 CMOS ring oscillator in ngspice, compiled by
//! compactc and by OpenVAF from the same unmodified source.
//!
//! The model and the reference compiler are external downloads, so the test
//! is ignored by default. `scripts/bsimcmg-ring.sh` fetches both, checks their
//! hashes and runs it; `docs/bsimcmg.md` describes the setup and states the
//! measurement rules that the constants below implement.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::Scratch;
use compactc::codegen;
use compactc_harness::{compile_openvaf, Analysis, Deck, Harness, Ngspice, RawData, RawFormat};

const STAGES: usize = 9;
const VDD: f64 = 0.7;
/// Output step, and so the largest internal step, of the transient.
const STEP: f64 = 1e-12;
const STOP: f64 = 6e-9;
/// Start of the measurement window, which ends at [`STOP`].
const WINDOW: f64 = 1.5e-9;
/// Steady oscillation: at least this many full periods in the window,
const MIN_PERIODS: usize = 5;
/// every period this close to the mean period, relative to it,
const PERIOD_SPREAD: f64 = 5e-3;
/// every cycle reaching above `HIGH` and below `LOW`,
const HIGH: f64 = 0.9 * VDD;
const LOW: f64 = 0.1 * VDD;
/// and every peak-to-peak amplitude this close to the mean amplitude, with no
/// more than a period after the last rising crossing.
const AMPLITUDE_SPREAD: f64 = 1e-2;
/// The bound on `|f_compactc - f_openvaf| / f_openvaf`.
const FREQUENCY_LIMIT: f64 = 1e-3;

/// The path an environment variable must name.
fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}; see docs/bsimcmg.md"))
}

/// The ring with one library loaded. Nothing else depends on the library.
fn ring(library: &Path) -> Deck {
    let mut deck = Deck::new("BSIM-CMG 107 nine-stage ring oscillator")
        .pre_osdi(library)
        .line(".temp 27")
        .line(".model nch bsimcmg devtype=1")
        .line(".model pch bsimcmg devtype=0")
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

/// A steady oscillation measured in the window.
struct Oscillation {
    frequency: f64,
    periods: usize,
    period_spread: f64,
    amplitude: f64,
    amplitude_spread: f64,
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

/// Frequency from the rising crossings of `VDD / 2`, each placed by linear
/// interpolation, as whole periods over the time they span. An error says
/// which part of the steady-oscillation definition the samples miss.
fn measure(time: &[f64], voltage: &[f64]) -> Result<Oscillation, String> {
    let middle = VDD / 2.0;
    // Each crossing with the index of the first sample at or above the middle.
    let mut crossings = Vec::new();
    for index in 1..time.len() {
        let (before, after) = (voltage[index - 1], voltage[index]);
        if before < middle && after >= middle {
            let fraction = (middle - before) / (after - before);
            let at = time[index - 1] + fraction * (time[index] - time[index - 1]);
            if at >= WINDOW {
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
        if high < HIGH || low > LOW {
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

/// One timed run. The time covers the ngspice process, with the library load
/// and the ASCII raw file, and the harness reading that file back.
fn run(harness: &Harness, library: &Path) -> Result<(Oscillation, Duration), String> {
    let analysis = Analysis::Tran {
        step: STEP,
        stop: STOP,
    };
    let start = Instant::now();
    let plot = harness
        .run(&ring(library), &analysis)
        .map_err(|err| err.to_string())?;
    let elapsed = start.elapsed();
    let time = samples(&plot, "time")?;
    let voltage = samples(&plot, "v(n1)")?;
    match time.last() {
        Some(&last) if last > STOP - STEP => {}
        last => return Err(format!("the run stopped early, at {last:?} s")),
    }
    Ok((measure(&time, &voltage)?, elapsed))
}

#[test]
#[ignore = "needs external downloads; run scripts/bsimcmg-ring.sh"]
fn ring_oscillator_frequencies_agree_with_openvaf() {
    let source = required("BSIMCMG_SOURCE");
    let openvaf = required("OPENVAF_BIN");
    let harness = Harness::new(Ngspice::new(required("NGSPICE_BIN")));

    let scratch = Scratch::new("bsimcmg-ring");
    let candidate = scratch.path().join("compactc.osdi");
    let reference = scratch.path().join("openvaf.osdi");
    let text = std::fs::read_to_string(&source).expect("read the model");
    let name = source.to_str().expect("a UTF-8 path");
    codegen::compile_source(name, &text, &candidate, &codegen::Options::default())
        .unwrap_or_else(|err| panic!("compactc: {err:?}"));
    compile_openvaf(&openvaf, &source, &reference).expect("OpenVAF compiles the model");

    // The deck of a failure, for the record.
    let deck = |library: &Path| {
        let analysis = Analysis::Tran {
            step: STEP,
            stop: STOP,
        };
        ring(library)
            .render(&analysis, RawFormat::Ascii)
            .expect("the deck renders")
    };
    let [expected, actual] =
        [("openvaf", &reference), ("compactc", &candidate)].map(|(build, library)| {
            let (result, elapsed) = run(&harness, library)
                .unwrap_or_else(|err| panic!("{build}: {err}\n{}", deck(library)));
            println!(
                "{build}: f = {:.9e} Hz over {} periods (spread {:.3e}), amplitude \
                 {:.6} V (spread {:.3e}), wall time {:.3} s",
                result.frequency,
                result.periods,
                result.period_spread,
                result.amplitude,
                result.amplitude_spread,
                elapsed.as_secs_f64()
            );
            result
        });
    let difference = (actual.frequency - expected.frequency).abs() / expected.frequency;
    println!("relative frequency difference: {difference:.3e}, limit {FREQUENCY_LIMIT:e}");
    assert!(
        difference <= FREQUENCY_LIMIT,
        "frequency comparison failed: {difference:.3e} > {FREQUENCY_LIMIT:e}\n{}",
        deck(&candidate)
    );
}

/// A sine of 2 GHz, sampled as the transient would be, with an envelope.
#[cfg(test)]
fn wave(envelope: impl Fn(f64) -> f64) -> (Vec<f64>, Vec<f64>) {
    (0..=(STOP / STEP).round() as usize)
        .map(|index| {
            let time = index as f64 * STEP;
            let phase = std::f64::consts::TAU * 2e9 * time;
            (time, VDD / 2.0 * (1.0 + envelope(time) * phase.sin()))
        })
        .unzip()
}

// The measurement itself needs no download, so these run with `cargo test`.
#[test]
fn the_measurement_finds_the_frequency_of_a_steady_wave() {
    let (time, voltage) = wave(|_| 1.0);
    let result = measure(&time, &voltage).map_err(|err| err.to_string());
    let result = result.unwrap_or_else(|err| panic!("{err}"));
    assert!((result.frequency / 2e9 - 1.0).abs() < 1e-6);
}

#[test]
fn the_measurement_rejects_what_is_not_a_steady_oscillation() {
    for (what, envelope) in [
        ("flat", (|_| 0.0) as fn(f64) -> f64),
        ("small", |_| 0.5),
        ("dies", |time| if time < 5e-9 { 1.0 } else { 0.0 }),
        ("decays", |time| 1.0 - time * 3e7),
    ] {
        let (time, voltage) = wave(envelope);
        assert!(measure(&time, &voltage).is_err(), "{what}");
    }
}
