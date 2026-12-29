//! The analytical Jacobian of the compactc build of BSIM-CMG 107.0.0 against
//! finite differences of its own residuals at ten qualification points
//! and five points with default resistances.
//!
//! The model is an external download, so the test is ignored by default.
//! `scripts/bsimcmg-jacobian.sh` fetches it, checks its hash and runs this;
//! `docs/bsimcmg.md` describes the points and the pass rule. It is in-process:
//! neither ngspice nor a reference compiler takes part.

mod common;

use common::Scratch;
use compactc::codegen;
use compactc::osdi::{Device, Library, Tolerance};

/// The bound on a `dI/dV` entry, in S: the default of `check_jacobian`.
const RESISTIVE: Tolerance = Tolerance {
    absolute: 1e-15,
    relative: 1e-6,
};

/// The bound on a `dQ/dV` entry, in F. The capacitances of the default device
/// are of order 1e-17 F, so the absolute term is far below that of
/// [`RESISTIVE`], which would accept any value for them.
const REACTIVE: Tolerance = Tolerance {
    absolute: 1e-24,
    relative: 1e-6,
};

/// 27 °C, in K.
const TEMPERATURE: f64 = 300.15;

/// The source and drain diffusion resistances, 1 square of 1 kOhm each, set
/// with `DEVTYPE` at the ten qualification points. By default the two are
/// 1 mOhm: the millivolts across them here would then drive amperes, and the 1e3 S on the
/// diagonal of `di` and `si` would hide the channel from a relative bound.
const SERIES: [(&str, f64); 3] = [("NRS", 1.0), ("NRD", 1.0), ("RSHS", 1000.0)];

/// The unknowns of the device with these parameters, in bias vector order.
const UNKNOWNS: [&str; 6] = ["d", "g", "s", "e", "di", "si"];

struct Point {
    name: &'static str,
    /// The parameter `DEVTYPE`: 1 for n-type, 0 for p-type.
    devtype: f64,
    /// The voltages in V, in the order of [`UNKNOWNS`].
    bias: [f64; 6],
}

const fn point(name: &'static str, devtype: f64, bias: [f64; 6]) -> Point {
    Point {
        name,
        devtype,
        bias,
    }
}

/// Five points of each polarity. "Forward" has the drain above the source for
/// n-type and below it for p-type; "reverse" exchanges the two. No point has
/// `di` at the voltage of `si`, where the model exchanges drain and source.
#[rustfmt::skip]
const POINTS: [Point; 10] = [
    //                                     d       g      s       e     di      si
    point("n subthreshold forward",   1.0, [ 0.7,   0.05,  0.0,    0.0,  0.699,  0.001]),
    point("n near-threshold forward", 1.0, [ 0.7,   0.35,  0.0,    0.0,  0.698,  0.002]),
    point("n saturation forward",     1.0, [ 0.8,   0.8,   0.0,    0.0,  0.78,   0.02]),
    point("n linear reverse",         1.0, [ 0.0,   0.8,   0.05,   0.0,  0.004,  0.046]),
    point("n subthreshold reverse",   1.0, [ 0.1,   0.15,  0.6,   -0.2,  0.101,  0.599]),
    point("p subthreshold forward",   0.0, [-0.7,  -0.05,  0.0,    0.0, -0.699, -0.001]),
    point("p near-threshold reverse", 0.0, [ 0.0,  -0.35, -0.7,    0.0, -0.002, -0.698]),
    point("p saturation forward",     0.0, [-0.8,  -0.8,   0.0,    0.0, -0.78,  -0.02]),
    point("p linear forward",         0.0, [-0.05, -0.8,   0.0,    0.0, -0.046, -0.004]),
    point("p saturation reverse",     0.0, [ 0.0,  -0.6,  -0.6,    0.2, -0.01,  -0.59]),
];

/// Regression vectors for cancellation in subthreshold (#161), and two
/// above-threshold controls. Only DEVTYPE is set.
#[rustfmt::skip]
const DEFAULT_POINTS: [Point; 5] = [
    point("default n subthreshold forward", 1.0, [ 0.7,  0.05, 0.0, 0.0,  0.7, 0.0]),
    point("default n subthreshold reverse", 1.0, [ 0.0,  0.05, 0.7, 0.0,  0.0, 0.7]),
    point("default p subthreshold forward", 0.0, [-0.7, -0.05, 0.0, 0.0, -0.7, 0.0]),
    point("default n forward control",      1.0, [ 0.7,  0.40, 0.0, 0.0,  0.7, 0.0]),
    point("default p forward control",      0.0, [-0.7, -0.40, 0.0, 0.0, -0.7, 0.0]),
];

#[test]
#[ignore = "needs an external download; run scripts/bsimcmg-jacobian.sh"]
fn the_jacobian_matches_finite_differences() {
    let source = std::env::var("BSIMCMG_SOURCE")
        .expect("set BSIMCMG_SOURCE, a UTF-8 path; see docs/bsimcmg.md");
    let scratch = Scratch::new("bsimcmg-jacobian");
    let path = scratch.path().join("compactc.osdi");
    let text = std::fs::read_to_string(&source).expect("read the model");
    codegen::compile_source(&source, &text, &path, &codegen::Options::default())
        .unwrap_or_else(|err| panic!("compactc: {err:?}"));
    let library = Library::open(&path).unwrap();
    let descriptor = library.descriptor(0).expect("one module");
    let nodes: Vec<_> = descriptor.nodes().collect();

    println!("temperature: {TEMPERATURE} K");
    println!("dI/dV tolerance: {RESISTIVE:?}");
    println!(
        "dQ/dV tolerance: {REACTIVE:?} (qualification), {:?} (defaults)",
        Tolerance::default()
    );
    let mut failed = Vec::new();
    let qualification = POINTS.into_iter().map(|point| (point, &SERIES[..]));
    let defaults = DEFAULT_POINTS.into_iter().map(|point| (point, &[][..]));
    for (point, series) in qualification.chain(defaults) {
        let Point {
            name,
            devtype,
            bias,
        } = point;
        let mut parameters = vec![("DEVTYPE", devtype)];
        parameters.extend_from_slice(series);
        let mut device = Device::setup(descriptor, TEMPERATURE, &parameters, &[])
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let unknowns: Vec<_> = device
            .unknowns()
            .iter()
            .map(|&node| nodes[node].name().expect("a named node"))
            .collect();
        assert_eq!(unknowns, UNKNOWNS, "{name}");

        // The current the device draws at its drain, less that through the
        // series resistance, and the largest entry of each part show what
        // the point exercises.
        let mut center = device.evaluate(&bias).unwrap();
        let residuals = center.residuals().unwrap();
        let current = residuals[0].resistive + residuals[4].resistive;
        let matrix = center.jacobian().unwrap();
        let conductance = matrix.values().fold(0.0, |m, v| v.resistive.abs().max(m));
        let capacitance = matrix.values().fold(0.0, |m, v| v.reactive.abs().max(m));

        let check = if series.is_empty() {
            device.check_jacobian(&bias, Tolerance::default())
        } else {
            device.check_jacobian_by_part(&bias, RESISTIVE, REACTIVE)
        }
        .unwrap_or_else(|err| panic!("{name}: {err}"));
        let voltages: Vec<_> = UNKNOWNS
            .iter()
            .zip(bias)
            .map(|(node, v)| format!("{node}={v}"))
            .collect();
        println!("{name}: {parameters:?}, V: {}", voltages.join(" "));
        println!(
            "  channel current {current:.3e} A, max |dI/dV| = {conductance:.3e} S, \
             max |dQ/dV| = {capacitance:.3e} F"
        );
        println!(
            "  checked {}, mismatch {}, inconclusive {}",
            check.checked, check.failures, check.inconclusive
        );
        if check.checked != 2 * UNKNOWNS.len().pow(2) || !check.passed() {
            failed.push(format!("{name}: {check:#?}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
