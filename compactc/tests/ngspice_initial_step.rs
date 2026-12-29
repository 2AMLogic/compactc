//! `@(initial_step)` in the external simulator, run as a black box: a model
//! whose setup stands under the event gives the DC, temperature sweep, AC and
//! transient results of the same model without the event control.
//!
//! Without ngspice the test skips unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use common::Scratch;
use compactc::codegen;
use compactc_harness::{AcScale, Analysis, Compare, Deck, Harness, Tolerance};

const EVENT: &str = include_str!("fixtures/osdi/initial_step_rc.va");

/// The fixture with both event controls removed.
fn plain() -> String {
    let text = EVENT
        .replace(
            "@(initial_step(\"static\", \"dc\", \"ac\", \"noise\", \"tran\")) ",
            "",
        )
        .replace("@(initial_step) ", "");
    assert!(!text.contains("@(initial_step)\n") && !text.contains("    @("));
    text
}

#[test]
fn ngspice_gives_the_initial_step_model_the_results_of_the_plain_one() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-initial-step");
    let compile = |name: &str, text: &str| {
        let library = scratch.path().join(format!("{name}.osdi"));
        codegen::compile_source(
            "initial_step_rc.va",
            text,
            &library,
            &codegen::Options::default(),
        )
        .unwrap();
        library
    };
    let event = compile("event", EVENT);
    let reference = compile("plain", &plain());

    let deck = |library: &std::path::Path| {
        Deck::new("initial_step against plain")
            .pre_osdi(library)
            .line("V1 in 0 DC 1 AC 1 PULSE(0 1 1u 10n 10n 5u 20u)")
            .line("R1 in a 1k")
            .line("N1 a 0 m")
            .line(".model m initial_step_rc boost=2")
            .saves(["i(v1)", "v(a)"])
    };
    let analyses = [
        Analysis::Op,
        Analysis::Dc {
            source: "V1".to_owned(),
            start: -1.0,
            stop: 1.0,
            step: 0.5,
        },
        Analysis::Dc {
            source: "temp".to_owned(),
            start: -40.0,
            stop: 120.0,
            step: 40.0,
        },
        Analysis::Ac {
            scale: AcScale::Dec,
            points: 5,
            start: 1e3,
            stop: 1e7,
        },
        Analysis::Tran {
            step: 100e-9,
            stop: 10e-6,
        },
    ];
    for analysis in &analyses {
        let expected = harness.run(&deck(&reference), analysis).unwrap();
        let found = harness.run(&deck(&event), analysis).unwrap();
        let report = Compare::new(Tolerance::new(1e-12, 1e-9))
            .selected(&expected, &found, &["i(v1)", "v(a)"])
            .unwrap();
        eprintln!("{}: {report}", analysis.card());
        assert!(report.passes(), "{}: {report}", analysis.card());
    }

    // The temperature sweep sets the instance up again at each step: the
    // conductance follows it, as the closed form says.
    let plot = harness.run(&deck(&event), &analyses[2]).unwrap();
    let samples = plot.signal("v(a)").unwrap().samples;
    assert_eq!(samples.len(), 5);
    for (step, sample) in samples.iter().enumerate() {
        let kelvin = 273.15 - 40.0 + 40.0 * step as f64;
        let factor = 1.0 + 4e-3 * (kelvin - 300.15);
        let g = 2.0 / (2e3 * factor) + 1e-12;
        let expected = 1.0 / (1.0 + 1e3 * g);
        assert!(
            (sample.re - expected).abs() <= 1e-6 * expected,
            "step {step}: {} vs {expected}",
            sample.re
        );
    }
}
