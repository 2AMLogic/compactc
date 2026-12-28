//! The values variables are declared with and the `analog initial` blocks
//! in the external simulator, run as a black box: a device whose conductance
//! comes from a value declared with its variable, which an initial block
//! reads, gives the operating point of the device whose initial blocks assign
//! everything; two instances of one model with different instance parameters
//! keep their own conductances while ngspice solves them together; and a
//! value on the model line reaches every instance the line gave none.
//!
//! Without ngspice the test skips unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use common::Scratch;
use compactc::codegen;
use compactc_harness::{Analysis, Compare, Deck, Harness, Tolerance};

const INITIALIZED_RESISTOR: &str = include_str!("fixtures/osdi/initialized_resistor.va");
const DECLARED_RESISTOR: &str = include_str!("fixtures/osdi/declared_resistor.va");

/// The temperature ngspice runs a default deck at: 27 °C, its `tnom`, which
/// the library is given as `$temperature` when it sets an instance up.
const TEMPERATURE: f64 = 300.15;

/// The current a 1 V source drives through `series` ohm and a conductance
/// `g`, the sign ngspice gives the current through the source.
fn current(series: f64, g: f64) -> f64 {
    -1.0 / (series + 1.0 / g)
}

/// The conductance of both fixtures at the instance parameter `p`: the
/// declared value `x = p * $temperature` and the initial block `g = x + 1`.
fn conductance(p: f64) -> f64 {
    p * TEMPERATURE + 1.0
}

#[test]
fn ngspice_gives_the_declared_resistor_the_operating_point_of_the_initialized_one() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-declared");
    let compile = |name: &str, text: &str| {
        let library = scratch.path().join(format!("{name}.osdi"));
        codegen::compile_source(
            &format!("{name}.va"),
            text,
            &library,
            &codegen::Options::default(),
        )
        .unwrap();
        library
    };
    let declared = compile("declared_resistor", DECLARED_RESISTOR);
    let initialized = compile("initialized_resistor", INITIALIZED_RESISTOR);

    // A device behind 12 ohm driven by 1 V, each form with p = 2m on the
    // instance line: the same operating point, and the closed form.
    let deck = |library: &std::path::Path, model: &str| {
        Deck::new("declared against initialized")
            .pre_osdi(library)
            .line("V1 in 0 1")
            .line("R1 in a 12")
            .line(format!("N1 a 0 {model} p=2m"))
            .line(format!(".model {model} {}", model))
            .saves(["i(v1)", "v(a)"])
    };
    let reference = harness
        .run(&deck(&initialized, "initialized_resistor"), &Analysis::Op)
        .unwrap();
    let candidate = harness
        .run(&deck(&declared, "declared_resistor"), &Analysis::Op)
        .unwrap();
    let (expected, found) = (
        reference.signal("i(v1)").unwrap().samples[0].re,
        candidate.signal("i(v1)").unwrap().samples[0].re,
    );
    eprintln!("declared check: operating point i(v1) = {found}, initialized {expected}");
    let closed = current(12.0, conductance(2e-3));
    assert!(
        (expected - closed).abs() <= 1e-9 * closed.abs(),
        "{expected} vs the closed form {closed}"
    );
    let report = Compare::new(Tolerance::new(1e-12, 1e-9))
        .selected(&reference, &candidate, &["i(v1)", "v(a)"])
        .unwrap();
    eprintln!("{report}");
    assert!(report.passes(), "{report}");

    // Two instances of one model in one circuit, solved together: each
    // keeps the conductance its own `p` gave it, and the third takes the
    // value its model line gave, as its instance line gave none.
    let deck = Deck::new("two instances, one model")
        .pre_osdi(&declared)
        .line("V1 in 0 1")
        .line("R1 in a 12")
        .line("N1 a 0 d p=2m")
        .line("V2 jn 0 1")
        .line("R2 jn b 12")
        .line("N2 b 0 d p=4m")
        .line("V3 kn 0 1")
        .line("R3 kn c 12")
        .line("N3 c 0 e")
        .line(".model d declared_resistor")
        .line(".model e declared_resistor p=1m")
        .saves(["i(v1)", "i(v2)", "i(v3)"]);
    let plot = harness.run(&deck, &Analysis::Op).unwrap();
    for (signal, p) in [("i(v1)", 2e-3), ("i(v2)", 4e-3), ("i(v3)", 1e-3)] {
        let found = plot.signal(signal).unwrap().samples[0].re;
        let expected = current(12.0, conductance(p));
        eprintln!("declared check: {signal} = {found}, expected {expected}");
        assert!(
            (found - expected).abs() <= 1e-9 * expected.abs(),
            "{signal}: {found} vs {expected}"
        );
    }
}
