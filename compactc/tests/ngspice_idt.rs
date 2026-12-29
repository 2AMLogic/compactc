//! `idt` (Accellera Verilog-AMS LRM, 4.5.4) in ngspice, run as a black box,
//! against the closed forms of two fixtures. With `k = 1e6`:
//!
//! - the integrator, `V(o) = ic + k times the integral of V(i)`: DC gives
//!   `ic`, AC gives the input times `k / jw`, and a transient starts at `ic`
//!   and, with `V(i) = sin(2 pi f t)`, follows
//!   `ic + k (1 - cos(2 pi f t)) / (2 pi f)`;
//! - the integrator in a feedback loop, without an initial value: DC gives
//!   `V(o) = V(i)` and AC `1 / (1 + jw / k)`.
//!
//! # Tolerances
//!
//! DC and AC solve linear equations: 1e-9 of the expected magnitude. The
//! transient has a fixed largest step of a thousandth of a period, where the
//! trapezoidal rule's error is some 3e-6 of the amplitude: 1e-4 of it.
//!
//! Without ngspice the tests skip with a notice unless
//! `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use std::f64::consts::TAU;
use std::path::PathBuf;

use common::Scratch;
use compactc::codegen;
use compactc_harness::{AcScale, Analysis, Deck, Harness, RawData};

const K: f64 = 1e6;
const EXACT: f64 = 1e-9;
const TRAN: f64 = 1e-4;

fn library(scratch: &Scratch, name: &str, source: &str) -> PathBuf {
    let path = scratch.path().join(format!("{name}.osdi"));
    codegen::compile_source(
        &format!("{name}.va"),
        source,
        &path,
        &codegen::Options::default(),
    )
    .unwrap();
    path
}

fn run(harness: &Harness, library: &PathBuf, lines: &[&str], analysis: &Analysis) -> RawData {
    let deck = lines
        .iter()
        .fold(Deck::new("compactc idt"), |deck, line| deck.line(*line))
        .saves(["v(o)"])
        .pre_osdi(library);
    harness.run(&deck, analysis).unwrap()
}

fn close(found: f64, expected: f64, bound: f64, what: &str) {
    assert!(
        (found - expected).abs() <= bound,
        "{what}: {found} against {expected}, bound {bound}"
    );
}

#[test]
fn ngspice_gives_the_integrator_its_closed_forms() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-idt-integrator");
    let library = library(
        &scratch,
        "integrator",
        include_str!("fixtures/idt/integrator.va"),
    );
    // A constant initial value, and one that depends on the bias.
    for (model, initial) in [("v0=2", 2.0), ("v0=1 a=0.25", 1.0 + 0.25 * 9.0)] {
        let model = format!(".model m va_integ k=1e6 {model}");
        let bias = [model.as_str(), "N1 i o r m", "Vr r 0 DC 3", "Ro o 0 1k"];

        let dc = [&bias[..], &["Vi i 0 DC 0.5"]].concat();
        let plot = run(&harness, &library, &dc, &Analysis::Op);
        let found = plot.signal("v(o)").unwrap().samples[0].re;
        close(found, initial, EXACT * initial, "DC");

        let ac = [&bias[..], &["Vi i 0 DC 0 AC 1"]].concat();
        let analysis = Analysis::Ac {
            scale: AcScale::Dec,
            points: 3,
            start: 1e3,
            stop: 1e7,
        };
        let signal = run(&harness, &library, &ac, &analysis)
            .signal("v(o)")
            .unwrap();
        assert_eq!(signal.samples.len(), 13);
        for (&freq, sample) in signal.sweep.iter().zip(&signal.samples) {
            let magnitude = K / (TAU * freq);
            close(sample.re, 0.0, EXACT * magnitude, "AC, real");
            close(sample.im, -magnitude, EXACT * magnitude, "AC, imaginary");
        }

        let freq = 250e3;
        let tran = [&bias[..], &["Vi i 0 SIN(0 1 250k)", ".options reltol=1e-6"]].concat();
        // The output grid is also the largest step.
        let analysis = Analysis::Tran {
            step: 4e-9,
            stop: 8e-6,
        };
        let signal = run(&harness, &library, &tran, &analysis)
            .signal("v(o)")
            .unwrap();
        let amplitude = K / (TAU * freq);
        close(signal.samples[0].re, initial, EXACT * initial, "start");
        for (&time, sample) in signal.sweep.iter().zip(&signal.samples) {
            let expected = initial + amplitude * (1.0 - (TAU * freq * time).cos());
            close(sample.re, expected, TRAN * amplitude, "transient");
        }
    }
}

#[test]
fn ngspice_solves_the_integrator_without_an_initial_value_in_its_loop() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-idt-follower");
    let library = library(
        &scratch,
        "follower",
        include_str!("fixtures/idt/follower.va"),
    );
    let lines = [".model m va_follow k=1e6", "N1 i o m", "Vi i 0 DC 0.5 AC 1"];
    let plot = run(&harness, &library, &lines, &Analysis::Op);
    close(plot.signal("v(o)").unwrap().samples[0].re, 0.5, EXACT, "DC");
    let analysis = Analysis::Ac {
        scale: AcScale::Dec,
        points: 3,
        start: 1e3,
        stop: 1e7,
    };
    let signal = run(&harness, &library, &lines, &analysis)
        .signal("v(o)")
        .unwrap();
    for (&freq, sample) in signal.sweep.iter().zip(&signal.samples) {
        let ratio = TAU * freq / K;
        let scale = 1.0 / (1.0 + ratio * ratio);
        close(sample.re, scale, EXACT, "AC, real");
        close(sample.im, -ratio * scale, EXACT, "AC, imaginary");
    }
}

/// Both integrands are 1e6. When the enable steps at 2 us, each integral
/// should already be 2, including the one whose input passes through `$limit`.
#[test]
fn ngspice_integrates_in_operands_that_are_not_read() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-idt-operands");
    let library = library(
        &scratch,
        "operands",
        include_str!("fixtures/idt/operands.va"),
    );
    let deck = [
        ".model m va_operands",
        "N1 i e o p m",
        "Vi i 0 DC 0.1",
        "Ve e 0 PULSE(0 1 2u 1n 1n 10u 20u)",
        ".options reltol=1e-6",
    ]
    .iter()
    .fold(Deck::new("compactc idt"), |deck, line| deck.line(*line))
    .saves(["v(o)", "v(p)"])
    .pre_osdi(&library);
    let analysis = Analysis::Tran {
        step: 10e-9,
        stop: 4e-6,
    };
    let plot = harness.run(&deck, &analysis).unwrap();
    let (and, or) = (plot.signal("v(o)").unwrap(), plot.signal("v(p)").unwrap());
    let mut after = 0;
    for ((&time, and), or) in and.sweep.iter().zip(&and.samples).zip(&or.samples) {
        let and_expected = if time < 2e-6 {
            0.0
        } else if time > 2.001e-6 {
            after += 1;
            1.0
        } else {
            continue;
        };
        close(and.re, and_expected, EXACT, "`&&`");
        close(or.re, 1.0, EXACT, "`||`");
    }
    assert!(after > 100);
}

/// The reference changes after startup. Its initial bias contributes to the
/// constant of integration once, including when the DC solve is skipped.
#[test]
fn ngspice_starts_at_the_explicit_ic_with_or_without_an_operating_point() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-idt-start");
    let lib = library(
        &scratch,
        "integrator",
        include_str!("fixtures/idt/integrator.va"),
    );
    let step = 10e-9;
    let stop = 2e-6;
    for analysis in [
        Analysis::Tran { step, stop },
        Analysis::TranUic { step, stop },
    ] {
        for (model, ic, slope) in [
            ("k=0 v0=2", 2.0, 0.0),
            ("k=0 v0=1 a=0.25", 3.25, 0.0),
            ("k=1e6 v0=1 a=0.25", 3.25, 1e6),
        ] {
            let card = format!(".model m va_integ {model}");
            let lines = [
                card.as_str(),
                "N1 i o r m",
                "Vi i 0 DC 1",
                "Vr r 0 PWL(0 3 0.4u 3 1u 6)",
                ".options reltol=1e-8",
            ];
            let signal = run(&harness, &lib, &lines, &analysis)
                .signal("v(o)")
                .unwrap();
            assert!(signal.samples.len() > 100);
            for (&time, sample) in signal.sweep.iter().zip(&signal.samples) {
                close(
                    sample.re,
                    ic + time * slope,
                    EXACT * ic,
                    "initial condition",
                );
            }
        }
    }
}

#[test]
fn ngspice_integrates_the_change_in_voltage() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-idt-ddt");
    let lib = library(
        &scratch,
        "change",
        r#"`include "disciplines.vams"
        module change(i,o); inout i,o; electrical i,o;
        analog V(o) <+ idt(ddt(V(i)), 2.0);
        endmodule"#,
    );
    let lines = [
        ".model m change",
        "N1 i o m",
        "Vi i 0 PWL(0 3 0.2u 3 1.2u 4 2u 4)",
    ];
    let step = 10e-9;
    let stop = 2e-6;
    for analysis in [
        Analysis::Tran { step, stop },
        Analysis::TranUic { step, stop },
    ] {
        let signal = run(&harness, &lib, &lines, &analysis)
            .signal("v(o)")
            .unwrap();
        assert!(signal.samples.len() > 100);
        for (&time, sample) in signal.sweep.iter().zip(&signal.samples) {
            close(
                sample.re,
                2.0 + ((time - 0.2e-6) * 1e6).clamp(0.0, 1.0),
                EXACT * 3.0,
                "idt(ddt(V(i)))",
            );
        }
    }
}

#[test]
fn ngspice_solves_a_message_integral_between_reports() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-idt-strobe");
    let lib = library(
        &scratch,
        "report",
        r#"`include "disciplines.vams"
        module report(o,n); inout o,n; electrical o,n; real y;
        analog begin
            $strobe("inline=%g", idt(1e6, 2.0));
            y = idt(1e6, 2.0);
            $strobe("assigned=%g", y);
            V(o,n) <+ y;
        end endmodule"#,
    );
    let deck = Deck::new("message integrals")
        .line(".model m report")
        .line("N1 o 0 m")
        .pre_osdi(&lib);
    for analysis in [
        Analysis::Op,
        Analysis::Tran {
            step: 10e-9,
            stop: 2e-6,
        },
    ] {
        let plot = harness.run(&deck, &analysis).unwrap();
        let inline = plot.signal("v(n1#idt(0))").unwrap();
        let assigned = plot.signal("v(o)").unwrap();
        for (index, (a, b)) in inline.samples.iter().zip(&assigned.samples).enumerate() {
            let time = if analysis == Analysis::Op {
                0.0
            } else {
                inline.sweep[index]
            };
            close(a.re, b.re, EXACT, "inline versus assigned");
            close(a.re, 2.0 + time * 1e6, EXACT * 4.0, "message integral");
        }
    }
}
