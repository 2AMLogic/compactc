//! BSIM-CMG 111.2.1, compiled by compactc from the unmodified source: the
//! build itself, the analytical Jacobian against finite differences, and DC,
//! AC, noise, transient and ring-oscillator comparisons with the OpenVAF build
//! of the same source in one ngspice.
//!
//! The model and the reference compiler are external downloads, so the test is
//! ignored by default. `scripts/bsimcmg111.sh` fetches them, checks their
//! hashes and runs it; `docs/bsimcmg111.md` describes the checks. It is one
//! test so that the slow compactc build happens once; every check runs, and
//! the test fails at the end if any of them did.

// The builds here are the test's own; only `validate_plot` is used.
#[allow(dead_code)]
#[path = "common/cmc.rs"]
mod cmc;
mod common;
#[path = "common/bsimcmg_matrix.rs"]
mod matrix;
#[path = "common/ring.rs"]
mod oscillation;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::Scratch;
use compactc::osdi::{Device, Library, Tolerance};
use compactc_harness::{compile_openvaf, Analysis, Deck, Harness, Ngspice, RawData};
use matrix::{cases, report, require_parameters, run, Case};
use oscillation::{measure, samples, Oscillation};

/// The module name, which is the ngspice model type.
const MODULE: &str = "bsimcmg_va";
/// 27 °C, in K.
const TEMPERATURE: f64 = 300.15;
const VDD: f64 = 0.7;

// Jacobian bounds: |analytical - finite difference| <= abs + rel * |value|.

/// `dI/dV` off and near threshold, in S.
const RESISTIVE: Tolerance = Tolerance {
    absolute: 1e-15,
    relative: 1e-6,
};
/// `dI/dV` in the on state, in S. A current of 3e-5 A resolved to one part in
/// 2^52 and divided by a 6e-6 V step is 1e-15 S of rounding, so the finite
/// difference cannot decide an entry against the bound of [`RESISTIVE`].
const RESISTIVE_ON: Tolerance = Tolerance {
    absolute: 1e-14,
    relative: 1e-6,
};
/// `dQ/dV`, in F: the capacitances of the device are of order 1e-17 F.
const REACTIVE: Tolerance = Tolerance {
    absolute: 1e-24,
    relative: 1e-6,
};

/// The parameter sets of the Jacobian points, besides `TYPE`.
const SETTINGS: [(&str, &[(&str, f64)]); 4] = [
    ("defaults", &[]),
    ("geometry", &[("L", 2e-8), ("TFIN", 1.2e-8), ("NFIN", 4.0)]),
    ("series resistance", &[("RDSMOD", 1.0)]),
    ("gate current", &[("IGCMOD", 1.0), ("IGBMOD", 1.0)]),
];

// Ring oscillator: the transient, and the bounds on the two builds.
const STAGES: usize = 9;
const STEP: f64 = 1e-12;
const STOP: f64 = 6e-9;
const WINDOW: f64 = 1.5e-9;
const PERIOD_LIMIT: f64 = 1e-3;
const SWING_LIMIT: f64 = 1e-3;

fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}; see docs/bsimcmg111.md"))
}

/// Builds with the `compactc` executable, which must succeed and print nothing:
/// any diagnostic, warning included, fails.
fn compile_quietly(source: &Path, library: &Path) {
    let output = Command::new(env!("CARGO_BIN_EXE_compactc"))
        .arg(source)
        .arg("-o")
        .arg(library)
        .output()
        .expect("run compactc");
    let printed = common::ngspice::console(&output);
    assert!(output.status.success(), "compactc failed:\n{printed}");
    assert!(printed.is_empty(), "compactc was not silent:\n{printed}");
    println!("compactc: built without diagnostics");
}

/// The unknowns' voltages of an n-type device at `vg`, with the drain at `VDD`
/// and the internal nodes of `RDSMOD = 1` 2 mV inside their terminals.
fn voltage(node: &str, vg: f64) -> f64 {
    match node {
        "d" => VDD,
        "di" => VDD - 0.002,
        "si" => 0.002,
        "g" => vg,
        _ => 0.0,
    }
}

fn jacobian(library: &Path, failures: &mut Vec<String>) {
    let library = Library::open(library).expect("open the compactc library");
    let descriptor = library.descriptor(0).expect("one module");
    let nodes: Vec<_> = descriptor.nodes().collect();
    println!("temperature: {TEMPERATURE} K");
    println!("dI/dV bound: {RESISTIVE:?}; on state {RESISTIVE_ON:?}");
    println!("dQ/dV bound: {REACTIVE:?}");
    println!("| type | setting | state | Vg (V) | drain current (A) | checked | mismatch | inconclusive |");
    println!("|---|---|---|---|---|---|---|---|");
    for (polarity, sign) in [("n", 1.0), ("p", -1.0)] {
        // Gate drive magnitudes: off, near threshold and on.
        let near = if sign > 0.0 { 0.4 } else { 0.35 };
        for (setting, extra) in SETTINGS {
            let mut parameters = vec![("TYPE", sign)];
            parameters.extend_from_slice(extra);
            let mut currents = Vec::new();
            for (state, vg, resistive) in [
                ("off", 0.0, RESISTIVE),
                ("near threshold", near, RESISTIVE),
                ("on", 0.8, RESISTIVE_ON),
            ] {
                let what = format!("{polarity} {setting} {state}");
                let mut device = Device::setup(descriptor, TEMPERATURE, &parameters, &[])
                    .unwrap_or_else(|err| panic!("{what}: {err}"));
                let unknowns: Vec<&str> = device
                    .unknowns()
                    .iter()
                    .map(|&node| nodes[node].name().expect("a named node"))
                    .collect();
                let bias: Vec<f64> = unknowns
                    .iter()
                    .map(|node| sign * voltage(node, vg))
                    .collect();
                let residuals = device
                    .evaluate(&bias)
                    .and_then(|mut evaluation| evaluation.residuals())
                    .unwrap_or_else(|err| panic!("{what}: {err}"));
                // Less the series current between `d` and `di`, if any.
                let current: f64 = unknowns
                    .iter()
                    .zip(&residuals)
                    .filter(|(node, _)| matches!(**node, "d" | "di"))
                    .map(|(_, value)| value.resistive)
                    .sum();
                currents.push(current.abs());
                let check = device
                    .check_jacobian_by_part(&bias, resistive, REACTIVE)
                    .unwrap_or_else(|err| panic!("{what}: {err}"));
                println!(
                    "| {polarity} | {setting} {parameters:?} | {state} | {} | {current:.3e} | {} | {} | {} |",
                    sign * vg,
                    check.checked,
                    check.failures,
                    check.inconclusive
                );
                if check.checked != 2 * unknowns.len().pow(2)
                    || !check.passed()
                    || !current.is_finite()
                {
                    failures.push(format!("Jacobian {what}: {unknowns:?} {check:#?}"));
                }
            }
            // The three states must be what their names say.
            if !(currents[0] * 100.0 < currents[1] && currents[1] * 10.0 < currents[2]) {
                failures.push(format!(
                    "Jacobian {polarity} {setting}: states are not separated: {currents:?}"
                ));
            }
        }
    }
}

fn model_card(name: &str, sign: f64) -> String {
    format!(".model {name} {MODULE} type={sign}")
}

/// Prints how many samples of each quantity are bit-identical, which the
/// tolerance table does not say.
fn exact(polarity: &str, case: &Case, expected: &RawData, actual: &RawData) {
    for name in case.quantities {
        let want = &expected.signal(name).expect("checked by run").samples;
        let got = &actual.signal(name).expect("checked by run").samples;
        let same = want
            .iter()
            .zip(got)
            .filter(|(w, g)| w.re.to_bits() == g.re.to_bits() && w.im.to_bits() == g.im.to_bits())
            .count();
        println!(
            "exact: {polarity} {} {name}: {same}/{}",
            case.name,
            want.len()
        );
    }
}

/// The largest modulus of one signal.
fn largest(plot: &RawData, name: &str) -> f64 {
    plot.signal(name)
        .expect("checked by run")
        .samples
        .iter()
        .fold(0.0, |m, s| m.max(s.re.hypot(s.im)))
}

/// The output noise must show both regimes: a density in V/sqrt(Hz) falling
/// close to `1/sqrt(f)` from 1 Hz to 100 Hz (flicker), and level from 1 GHz to
/// 10 GHz (thermal). The grid has 10 points per decade from 1 Hz.
fn noise_regimes(build: &str, plot: &RawData) -> Result<(), String> {
    let density = &plot.signal("onoise_spectrum").expect("checked").samples;
    let flicker = density[0].re / density[20].re;
    let thermal = density[90].re / density[100].re;
    println!(
        "{build} noise: {:.4e} V/sqrt(Hz) at 1 Hz, 1 Hz / 100 Hz = {flicker:.4}, \
         {:.4e} at 10 GHz, 1 GHz / 10 GHz = {thermal:.4}",
        density[0].re, density[100].re
    );
    if (8.0..=12.0).contains(&flicker) && (0.95..=1.05).contains(&thermal) {
        Ok(())
    } else {
        Err(format!(
            "{build}: no flicker or thermal regime: ratios {flicker}, {thermal}"
        ))
    }
}

fn comparisons(harness: &Harness, libraries: [&Path; 2], failures: &mut Vec<String>) {
    let [candidate, reference] = libraries;
    println!("| device | analysis | quantity | at (V, Hz or s) | compactc | openvaf | diff | allowed | max abs openvaf | result |");
    println!("|---|---|---|---|---|---|---|---|---|---|");
    for (polarity, sign) in [("n", 1.0), ("p", -1.0)] {
        for case in cases(sign) {
            let what = format!("{polarity} {}", case.name);
            let deck = matrix::deck(
                &format!("BSIM-CMG 111 {what}"),
                &case,
                &[model_card("cmg", sign)],
            );
            if std::env::var_os("BSIMCMG_PRINT_DECKS").is_some() {
                let text = harness
                    .render_deck(
                        &deck.clone().pre_osdi("/path/to/bsimcmg.osdi"),
                        &case.analysis,
                    )
                    .expect("renders");
                println!("{what}:\n{text}");
            }
            let plots = run(harness, &case, &deck, reference)
                .map_err(|err| format!("openvaf: {err}"))
                .and_then(|expected| {
                    run(harness, &case, &deck, candidate)
                        .map(|actual| (expected, actual))
                        .map_err(|err| format!("compactc: {err}"))
                });
            let (expected, actual) = match plots {
                Ok(plots) => plots,
                Err(err) => {
                    failures.push(format!("{what}: {err}"));
                    continue;
                }
            };
            let failed = report(polarity, &case, &expected, &actual);
            if failed > 0 {
                failures.push(format!("{what}: {failed} rows out of bounds"));
            }
            exact(polarity, &case, &expected, &actual);
            if case.name == "noise" {
                for (build, plot) in [("openvaf", &expected), ("compactc", &actual)] {
                    if let Err(err) = noise_regimes(build, plot) {
                        failures.push(format!("{what}: {err}"));
                    }
                }
            } else if largest(&expected, "i(vd)") < 1e-7 {
                // Two builds of a device that does nothing would agree too.
                failures.push(format!("{what}: the drain current stays below 100 nA"));
            }
        }
    }
}

fn ring(library: &Path) -> Deck {
    let mut deck = Deck::new("BSIM-CMG 111 nine-stage ring oscillator")
        .pre_osdi(library)
        .line(".temp 27")
        .line(model_card("nch", 1.0))
        .line(model_card("pch", -1.0))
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

fn oscillate(harness: &Harness, library: &Path) -> Result<Oscillation, String> {
    let analysis = Analysis::Tran {
        step: STEP,
        stop: STOP,
    };
    let plot = harness
        .run(&ring(library), &analysis)
        .map_err(|err| err.to_string())?;
    let time = samples(&plot, "time")?;
    let voltage = samples(&plot, "v(n1)")?;
    match time.last() {
        Some(&last) if last > STOP - STEP => {}
        last => return Err(format!("the run stopped early, at {last:?} s")),
    }
    measure(&time, &voltage, VDD, WINDOW)
}

fn ring_comparison(harness: &Harness, libraries: [&Path; 2], failures: &mut Vec<String>) {
    let [candidate, reference] = libraries;
    let results = [("openvaf", reference), ("compactc", candidate)].map(|(build, library)| {
        let result = oscillate(harness, library)?;
        println!(
            "ring {build}: period {:.9e} s over {} periods (spread {:.3e}), swing \
             {:.9} V (spread {:.3e})",
            1.0 / result.frequency,
            result.periods,
            result.period_spread,
            result.amplitude,
            result.amplitude_spread
        );
        Ok::<_, String>(result)
    });
    match results {
        [Ok(expected), Ok(actual)] => {
            let period = (expected.frequency / actual.frequency - 1.0).abs();
            let swing = (actual.amplitude / expected.amplitude - 1.0).abs();
            println!(
                "ring relative difference: period {period:.3e} (limit {PERIOD_LIMIT:e}), \
                 swing {swing:.3e} (limit {SWING_LIMIT:e})"
            );
            if !(period <= PERIOD_LIMIT && swing <= SWING_LIMIT) {
                failures.push(format!("ring: period {period:e}, swing {swing:e}"));
            }
        }
        results => failures.extend(
            results
                .into_iter()
                .filter_map(Result::err)
                .map(|err| format!("ring: {err}")),
        ),
    }
}

#[test]
#[ignore = "needs external downloads; run scripts/bsimcmg111.sh"]
fn compactc_111_is_verified() {
    let source = required("BSIMCMG111_SOURCE");
    let openvaf = required("OPENVAF_BIN");
    let harness = Harness::new(Ngspice::new(required("NGSPICE_BIN")));

    let scratch = Scratch::new("bsimcmg111");
    let candidate = scratch.path().join("compactc.osdi");
    let reference = scratch.path().join("openvaf.osdi");
    compile_quietly(&source, &candidate);
    compile_openvaf(&openvaf, &source, &reference).expect("OpenVAF compiles the model");

    // ngspice ignores a parameter a model does not have.
    let mut names = vec![("type".to_owned(), String::new())];
    names.extend(
        SETTINGS
            .iter()
            .flat_map(|(_, set)| set.iter())
            .map(|(name, _)| (name.to_ascii_lowercase(), String::new())),
    );
    require_parameters(&candidate, &names);

    let mut failures = Vec::new();
    jacobian(&candidate, &mut failures);
    let libraries = [candidate.as_path(), reference.as_path()];
    comparisons(&harness, libraries, &mut failures);
    ring_comparison(&harness, libraries, &mut failures);
    println!(
        "overall: {}",
        if failures.is_empty() { "PASS" } else { "FAIL" }
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
