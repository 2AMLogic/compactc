//! `$limit` in the external simulator, run as a black box. The library
//! names its limiting function in `OSDI_LIM_TABLE` and keeps the previous
//! value of the junction in a state slot; ngspice fills the callback in,
//! supplies the state and asks for an initial value. A stiff diode circuit,
//! the junction of `limited_diode.va` over the plain exponential in series
//! with a resistance across a source, comes to the same operating point with
//! and without `$limit`, and limiting takes fewer iterations to get there. A
//! sweep that starts near its solutions agrees point for point.
//!
//! Measured with ngspice 47 (2026-12-28). The simulator reads the callback's
//! arguments in the order of the worked example of OSDI v0.3 §8, the value
//! of the current iteration before the stored one, which is the order the
//! library passes them in: in the order the prose of §4.2 names them, the
//! same circuit settles at 0.7105 V, where the junction's equations are not
//! satisfied, against 0.6929 V without `$limit`. The simulator gives `eval`
//! the same storage as `prev_state` and as `next_state` (§5.10.5 allows
//! it), writes the position of the slot into the state index, asks for an
//! initial value in its first evaluation alone, and gives `vcrit` for it.
//! The iteration counts are those of `.option acct`, `Total iterations`.
//!
//! Without ngspice the test skips unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use std::path::Path;

use common::{ngspice, Scratch};
use compactc::codegen;
use compactc_harness::{Analysis, Deck, Harness, RawData, RawFormat};

const LIMITED_DIODE: &str = include_str!("fixtures/osdi/limited_diode.va");
const UNLIMITED_DIODE: &str = include_str!("fixtures/osdi/unlimited_diode.va");

/// The Boltzmann constant and the elementary charge, as `constants.vams`
/// gives them: `$vt` divides their product with a temperature by the charge.
const P_K: f64 = 1.380649e-23;
const P_Q: f64 = 1.602176634e-19;

/// The source, in volts, and the series resistance, in ohms: a stiff
/// circuit, where the first Newton step from a flat start overshoots by
/// volts and the plain exponential overflows.
const SOURCE: f64 = 5.0;
const RESISTANCE: f64 = 1e3;

/// Runs `deck` through ngspice with the analysis card `analysis` and
/// `.option acct` added, and gives the plot and the text ngspice printed.
fn run(harness: &Harness, deck: &Deck, analysis: &Analysis) -> (RawData, String) {
    let text = deck
        .render(analysis, RawFormat::Ascii)
        .unwrap()
        .replace(".end\n", ".option acct\n.end\n");
    assert!(text.contains(".option acct"), "{text}");
    let scratch = Scratch::new("ngspice-limit");
    let (raw_path, output) = ngspice::batch(harness, &scratch, "deck.cir", &text);
    let printed = ngspice::console(&output);
    assert!(
        output.status.success(),
        "ngspice failed on\n{text}\n{printed}"
    );
    let bytes = std::fs::read(raw_path).expect("ngspice writes the plot");
    let plot = RawData::parse(&bytes).expect("the plot reads");
    eprintln!("{}", printed.trim());
    (plot, printed)
}

/// `Total iterations = N` in what ngspice printed with `.option acct`.
fn iterations(printed: &str) -> usize {
    printed
        .lines()
        .find_map(|line| line.trim().strip_prefix("Total iterations = "))
        .expect("the accounting names the iterations")
        .trim()
        .parse()
        .expect("a count")
}

/// The one point the circuit's equations satisfy, by bisection on the
/// current: the source less the drop over the resistance is the junction's
/// voltage, and the junction is `is (exp(vd / vte) - 1)` at 300.15 K.
fn solved() -> (f64, f64) {
    let vte = P_K * 300.15 / P_Q;
    let (mut low, mut high) = (0.0, SOURCE);
    for _ in 0..200 {
        let middle = 0.5 * (low + high);
        let current = 1e-14 * ((middle / vte).exp() - 1.0);
        if current > (SOURCE - middle) / RESISTANCE {
            high = middle;
        } else {
            low = middle;
        }
    }
    let voltage = 0.5 * (low + high);
    (voltage, (SOURCE - voltage) / RESISTANCE)
}

fn close(actual: f64, expected: f64, relative: f64, what: &str) {
    let tolerance = relative * expected.abs().max(1e-30);
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: {actual:e} is not within {tolerance:e} of {expected:e}"
    );
}

#[test]
fn ngspice_limits_the_stiff_diode_to_the_operating_point_it_finds_without_limiting() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    eprintln!("limiting check: {}", ngspice::release(&harness));

    let scratch = Scratch::new("ngspice-limit-libraries");
    let compile = |name: &str, text: &str| {
        let library = scratch.path().join(format!("{name}.osdi"));
        codegen::compile_source(
            &format!("{name}.va"),
            text,
            &library,
            &codegen::Options::default(),
        )
        .unwrap_or_else(|err| panic!("{name} compiles: {err}"));
        library
    };
    let limited = compile("limited_diode", LIMITED_DIODE);
    let unlimited = compile("unlimited_diode", UNLIMITED_DIODE);
    // The junction in series with the resistance across the source.
    let deck = |library: &Path| {
        let model = library.file_stem().unwrap().to_string_lossy().into_owned();
        Deck::new("stiff diode")
            .pre_osdi(library)
            .line(format!("V1 a 0 {SOURCE}"))
            .line(format!("R1 a b {RESISTANCE}"))
            .line(format!("N1 b 0 {model}"))
            .line(format!(".model {model} {model}"))
            .saves(["i(v1)", "v(b)"])
    };
    let (voltage, current) = solved();
    eprintln!("the equations are satisfied at v(b) = {voltage:e} V, i = {current:e} A");

    // The operating point from a flat start: the same with and without
    // `$limit`, and the iterations each took.
    let (limited_plot, limited_printed) = run(&harness, &deck(&limited), &Analysis::Op);
    let (unlimited_plot, unlimited_printed) = run(&harness, &deck(&unlimited), &Analysis::Op);
    let point = |plot: &RawData, name: &str| {
        plot.signal(name)
            .unwrap_or_else(|| panic!("{name} is saved"))
            .samples[0]
            .re
    };
    let limited_current = point(&limited_plot, "i(v1)");
    let unlimited_current = point(&unlimited_plot, "i(v1)");
    let limited_voltage = point(&limited_plot, "v(b)");
    let unlimited_voltage = point(&unlimited_plot, "v(b)");
    let (limited_iterations, unlimited_iterations) =
        (iterations(&limited_printed), iterations(&unlimited_printed));
    eprintln!(
        "with $limit: v(b) = {limited_voltage:e} V, i(v1) = {limited_current:e} A in {limited_iterations} iterations",
    );
    eprintln!(
        "without $limit: v(b) = {unlimited_voltage:e} V, i(v1) = {unlimited_current:e} A in {unlimited_iterations} iterations",
    );
    // Both are the point the equations satisfy, to the simulator's own
    // tolerance of a converged operating point.
    for (what, found, expected) in [
        ("v(b) with $limit", limited_voltage, voltage),
        ("v(b) without $limit", unlimited_voltage, voltage),
        ("i(v1) with $limit", -limited_current, current),
        ("i(v1) without $limit", -unlimited_current, current),
    ] {
        close(found, expected, 1e-3, what);
    }
    // The same answer: the converged point is where `$limit` returns the
    // value of its access function (9.17.3).
    close(
        limited_voltage,
        unlimited_voltage,
        1e-4,
        "v(b) with and without $limit",
    );
    close(
        limited_current,
        unlimited_current,
        1e-4,
        "i(v1) with and without $limit",
    );
    // Limiting is what the circuit needed: fewer iterations than without.
    assert!(
        limited_iterations < unlimited_iterations,
        "{limited_iterations} iterations with $limit against {unlimited_iterations} without"
    );

    // A sweep from near the solutions, where nothing needs limiting: the
    // same curve point for point.
    let analysis = Analysis::Dc {
        source: "V1".to_owned(),
        start: 0.6,
        stop: 0.8,
        step: 0.02,
    };
    let (limited_plot, limited_printed) = run(&harness, &deck(&limited), &analysis);
    let (unlimited_plot, _) = run(&harness, &deck(&unlimited), &analysis);
    eprintln!(
        "the sweep takes {} iterations with $limit",
        iterations(&limited_printed)
    );
    let limited = limited_plot.signal("v(b)").unwrap();
    let unlimited = unlimited_plot.signal("v(b)").unwrap();
    assert_eq!(limited.samples.len(), 11);
    assert_eq!(limited.sweep, unlimited.sweep);
    for (source, (found, expected)) in limited
        .sweep
        .iter()
        .zip(limited.samples.iter().zip(&unlimited.samples))
    {
        close(
            found.re,
            expected.re,
            1e-6,
            &format!("v(b) at {source} V with and without $limit"),
        );
    }
}

#[cfg(unix)]
#[test]
fn direct_batch_accepts_relative_ngspice_and_tmpdir() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let caller = Scratch::new("ngspice-relative-paths");
    let binary = std::path::absolute(harness.ngspice().path()).unwrap();
    std::os::unix::fs::symlink(binary, caller.path().join("simulator")).unwrap();

    // Run the limiting test in its own process so the relative paths exercise
    // simulator discovery, deck and plot I/O, and OSDI loading.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "ngspice_limits_the_stiff_diode_to_the_operating_point_it_finds_without_limiting",
            "--nocapture",
        ])
        .current_dir(caller.path())
        .env("NGSPICE_BIN", "./simulator")
        .env("TMPDIR", ".")
        .env("COMPACTC_REQUIRE_NGSPICE", "1")
        .output()
        .unwrap();
    let log = ngspice::console(&output);
    assert!(output.status.success(), "{log}");
    assert!(log.contains("limiting check:"), "{log}");
}
