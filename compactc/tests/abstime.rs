//! Source diagnostics and simulator observations for Verilog-A simulation time.

mod common;

use std::path::PathBuf;

use common::{ngspice, place, Scratch};
use compactc::codegen::{self, Options};
use compactc_harness::{AcScale, Analysis, Deck, Harness, RawData, RawFormat};

#[test]
fn unavailable_time_reads_and_invalid_calls_have_source_locations() {
    for (body, location, message) in [
        (
            "analog I(p) <+ $abstime(1);",
            "$abstime(1)",
            "takes 0 arguments",
        ),
        ("parameter real a = 1 + $abstime;", "$abstime", "parameter"),
        ("localparam real a = $abstime();", "$abstime()", "parameter"),
        (
            "parameter real a = 0 from [0:1 + $abstime];",
            "$abstime",
            "range",
        ),
        (
            "localparam real a = 0 exclude $abstime();",
            "$abstime()",
            "range",
        ),
        (
            "real a = 1 + $abstime();",
            "$abstime()",
            "variable declaration",
        ),
        ("analog initial x = $abstime;", "$abstime", "analog initial"),
        (
            "analog @(initial_step) x = $abstime();",
            "$abstime()",
            "initial_step",
        ),
        (
            "analog initial x = nested(1);",
            "nested(1)",
            "reads `$abstime`",
        ),
        (
            "analog @(initial_step) x = nested(1);",
            "nested(1)",
            "reads `$abstime`",
        ),
        (
            "analog repeat ($abstime > 0) x = x + 1;",
            "repeat",
            "simulation time",
        ),
        (
            "analog repeat (count) x = x + $abstime;",
            "repeat",
            "simulation time",
        ),
        (
            "analog if ($abstime > 0) repeat (count) x = x + 1;",
            "repeat",
            "simulation time",
        ),
        ("analog I(p) <+ ddt($abstime);", "ddt", "reads `$abstime`"),
        (
            "analog begin x = nested(1); I(p) <+ ddt(x * V(p)); end",
            "ddt",
            "reads `$abstime`",
        ),
        (
            "analog I(p) <+ $abstime * ddt(V(p));",
            "$abstime *",
            "simulation time",
        ),
        (
            "analog I(p) <+ ddt(V(p)) / (1 + $abstime);",
            "ddt",
            "simulation time",
        ),
    ] {
        let declarations = r#"`include "disciplines.vams"
module m(p);
  inout p; electrical p;
  parameter integer count = 3;
  real x;
  analog function real clock; input v; real v; clock = v * $abstime; endfunction
  analog function real nested; input v; real v; nested = clock(v); endfunction
"#;
        let source = format!("{declarations}{body}\nendmodule\n");
        let error = codegen::c_source_text("clock.va", &source, &Options::default())
            .unwrap_err()
            .to_string();
        let (line, col) = place(body, location);
        let prefix = format!(
            "clock.va:{}:{col}: error:",
            declarations.lines().count() + line
        );
        assert!(
            error
                .lines()
                .any(|s| s.contains(&prefix) && s.contains(message)),
            "{body}\n{error}"
        );
    }
}

// The conductance and white current noise density both read time. Setting g
// to zero leaves just a current ramp of 1 A/s during transient analysis.
fn compile_probe(dir: &Scratch) -> PathBuf {
    let source = r#"`include "disciplines.vams"
module clock_probe(p,n);
  inout p,n; electrical p,n;
  parameter real g = 1;
  analog begin
    I(p,n) <+ $abstime + g * (1 + $abstime()) * V(p,n);
    I(p,n) <+ white_noise(4 + 16 * $abstime, "clock_noise");
    $strobe("clock=%.16e ramp=%.16e", $abstime(), V(p,n));
  end
endmodule"#;
    let path = dir.path().join("clock_probe.osdi");
    codegen::compile_source("clock_probe.va", source, &path, &Options::default()).unwrap();
    path
}

#[test]
fn ngspice_uses_zero_model_time_for_op_dc_ac_and_noise() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let dir = Scratch::new("abstime-static");
    let library = compile_probe(&dir);
    let deck = Deck::new("clock at fixed bias")
        .pre_osdi(&library)
        .line(".model m clock_probe")
        .line("V1 p 0 DC 2 AC 1")
        .line("N1 p 0 m")
        .saves(["i(v1)"]);
    for analysis in [
        Analysis::Op,
        Analysis::Dc {
            source: "V1".into(),
            start: 0.0,
            stop: 2.0,
            step: 0.5,
        },
        Analysis::Ac {
            scale: AcScale::Dec,
            points: 1,
            start: 1.0,
            stop: 100.0,
        },
    ] {
        let plot = harness.run(&deck, &analysis).unwrap();
        let current = plot.signal("i(v1)").unwrap();
        assert!(!current.samples.is_empty());
        for (x, i) in current.sweep.iter().zip(current.samples) {
            let expected = match analysis {
                Analysis::Op => -2.0,
                Analysis::Dc { .. } => -x,
                Analysis::Ac { .. } => -1.0,
                _ => unreachable!(),
            };
            assert!(
                (i.re - expected).abs() <= 1e-12 && i.im.abs() <= 1e-12,
                "{analysis:?} at {x}: {i:?} vs {expected}"
            );
        }
    }
    // An open-circuit output sees sqrt(4 A²/Hz) / (1 S) = 2 V/sqrt(Hz).
    let deck = Deck::new("clock noise")
        .pre_osdi(&library)
        .line(".model m clock_probe")
        .line("V1 in 0 DC 0 AC 1")
        .line("N1 in out m")
        .saves(["onoise_spectrum"]);
    let noise = Analysis::Noise {
        output: "v(out)".into(),
        source: "V1".into(),
        scale: AcScale::Dec,
        points: 1,
        start: 1.0,
        stop: 100.0,
    };
    let spectrum = harness
        .run(&deck, &noise)
        .unwrap()
        .signal("onoise_spectrum")
        .unwrap();
    assert_eq!(spectrum.samples.len(), 3);
    for sample in spectrum.samples {
        assert!((sample.re - 2.0).abs() <= 1e-12, "{sample:?}");
    }
}

#[test]
fn ngspice_tracks_the_current_ramp_and_reports_a_positive_strobe_time() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let dir = Scratch::new("abstime-tran");
    let library = compile_probe(&dir);
    let deck = Deck::new("1 A/s current and independent 1 V/s clock")
        .pre_osdi(&library)
        .line(".model m clock_probe g=0")
        .line("Vref p 0 PWL(0 0 1m 1m)")
        .line("N1 p 0 m")
        // The diode needs additional Newton iterations. The model can strobe
        // once the simulator repeats a time and local bias.
        .line("Vdrive drive 0 PWL(0 0 1m 2)")
        .line("Rseries drive junction 1k")
        .line("Dload junction 0 native_d")
        .line(".model native_d D(Is=1e-14)")
        .saves(["i(vref)"]);
    let analysis = Analysis::Tran {
        step: 1e-4,
        stop: 1e-3,
    };
    let deck = deck.render(&analysis, RawFormat::Ascii).unwrap();
    let (raw, output) = ngspice::batch(&harness, &dir, "clock.cir", &deck);
    let log = ngspice::console(&output);
    assert!(output.status.success(), "{log}");

    let waveform = RawData::parse(&std::fs::read(raw).unwrap())
        .unwrap()
        .signal("i(vref)")
        .unwrap();
    assert_eq!(waveform.sweep.first(), Some(&0.0));
    assert!(waveform.sweep.len() >= 3 && waveform.sweep.windows(2).all(|w| w[1] > w[0]));
    for (time, current) in waveform.sweep.iter().zip(waveform.samples) {
        assert!(
            (current.re + time).abs() <= 1e-12,
            "at {time} s: {current:?} A"
        );
    }
    let mut positive = false;
    for line in log.lines() {
        if let Some((clock, ramp)) = line
            .split_once("clock=")
            .and_then(|(_, s)| s.split_once(" ramp="))
        {
            let time: f64 = clock.parse().unwrap();
            let reference: f64 = ramp.trim().parse().unwrap();
            assert!((time - reference).abs() <= 1e-12, "{line}");
            positive |= reference > 1e-12;
        }
    }
    assert!(positive, "expected a strobe at positive time\n{log}");
}
