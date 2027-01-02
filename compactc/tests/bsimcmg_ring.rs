//! A nine-stage BSIM-CMG 107.0.0 CMOS ring oscillator in ngspice, compiled by
//! compactc and by OpenVAF from the same unmodified source.
//!
//! The model and the reference compiler are external downloads, so the test
//! is ignored by default. `scripts/bsimcmg-ring.sh` fetches both, checks their
//! hashes and runs it; `docs/bsimcmg.md` describes the setup and states the
//! measurement rules, which `common/ring.rs` implements.

mod common;
#[path = "common/ring.rs"]
mod oscillation;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::Scratch;
use compactc::codegen;
use compactc_harness::{compile_openvaf, Deck, Harness, Ngspice, RawFormat};
use oscillation::{measure, measure_plot, Oscillation, STEP, STOP, TRANSIENT, VDD, WINDOW};

/// The bound on `|f_compactc - f_openvaf| / f_openvaf`.
const FREQUENCY_LIMIT: f64 = 1e-3;
/// The path an environment variable must name.
fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}; see docs/bsimcmg.md"))
}

fn ring(library: &Path) -> Deck {
    oscillation::ring(
        "BSIM-CMG 107 nine-stage ring oscillator",
        library,
        [
            ".model nch bsimcmg devtype=1",
            ".model pch bsimcmg devtype=0",
        ],
    )
}

/// One timed run. The time covers the ngspice process, with the library load
/// and the ASCII raw file, and the harness reading that file back.
fn run(harness: &Harness, library: &Path) -> Result<(Oscillation, Duration), String> {
    let start = Instant::now();
    let plot = harness
        .run(&ring(library), &TRANSIENT)
        .map_err(|err| err.to_string())?;
    let elapsed = start.elapsed();
    Ok((measure_plot(&plot)?, elapsed))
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
        ring(library)
            .render(&TRANSIENT, RawFormat::Ascii)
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
    let result = measure(&time, &voltage, VDD, WINDOW).map_err(|err| err.to_string());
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
        assert!(measure(&time, &voltage, VDD, WINDOW).is_err(), "{what}");
    }
}
