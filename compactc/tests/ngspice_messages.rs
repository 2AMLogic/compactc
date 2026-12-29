//! The system tasks and the multiplier of the instance in the external
//! simulator, run as a black box: ngspice gives a compiled device with `m=3`
//! the operating point, the AC response and the noise of three of it in
//! parallel; a model that calls `$fatal` on a bad parameter stops the run
//! with the model's own message, printed once; and the display tasks follow
//! the first consecutive repeat of local time and voltages.
//!
//! Without ngspice the test skips unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use std::f64::consts::TAU;

use common::Scratch;
use compactc::codegen;
use compactc_harness::{AcScale, Analysis, Deck, Harness, RawData, RawFormat};

const REPORTER: &str = include_str!("fixtures/osdi/reporter.va");

/// A resistor with a capacitor and its thermal noise, in one branch: the
/// device whose three parallels the multiplier stands for.
const PARALLEL_RC: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "`include \"constants.vams\"\n",
    "module scaled_rc(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  parameter real r = 1k from (0:inf);\n",
    "  parameter real c = 1u from (0:inf);\n",
    "  analog I(p, n) <+ V(p, n) / r\n",
    "    + white_noise(4.0 * `P_K * $temperature / r, \"thermal\")\n",
    "    + c * ddt(V(p, n));\n",
    "endmodule\n",
);

/// The relative error of `found` from `expected`, which is not zero.
fn relative(found: f64, expected: f64) -> f64 {
    (found - expected).abs() / expected.abs()
}

#[test]
fn ngspice_gives_an_instance_with_m_3_the_response_of_three_in_parallel() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-multiplier");
    let library = scratch.path().join("scaled_rc.osdi");
    codegen::compile_source(
        "scaled_rc.va",
        PARALLEL_RC,
        &library,
        &codegen::Options::default(),
    )
    .unwrap();
    // One instance with the multiplier three, and the three devices it
    // stands for: the same library, the same model.
    // The source `source` drives the device on `terminals`; each instance
    // is `device` when the three in parallel need names of their own.
    let decks = |source: &str, device: &str, terminals: &str, saved: &[&str]| {
        let triple = Deck::new("three in parallel")
            .pre_osdi(&library)
            .line(source)
            .line(format!("N1 {terminals} {device}"))
            .line(format!("N2 {terminals} {device}"))
            .line(format!("N3 {terminals} {device}"))
            .line(".model scaled scaled_rc")
            .saves(saved.iter().copied());
        let single = Deck::new("one instance, m = 3")
            .pre_osdi(&library)
            .line(source)
            .line(format!("N1 {terminals} {device} m=3"))
            .line(".model scaled scaled_rc")
            .saves(saved.iter().copied());
        (single, triple)
    };
    let (r, c, m): (f64, f64, f64) = (1.0e3, 1.0e-6, 3.0);
    let conductance = m / r;
    let capacitance = m * c;
    // The operating point: 1 V over three 1 kOhm in parallel draws 3 mA.
    let (single, triple) = decks("V1 p 0 1", "scaled", "p 0", &["i(v1)"]);
    let run = |deck: &Deck, analysis: &Analysis| harness.run(deck, analysis).unwrap();
    let reference = run(&triple, &Analysis::Op);
    let candidate = run(&single, &Analysis::Op);
    let (expected, found) = (
        reference.signal("i(v1)").unwrap().samples[0].re,
        candidate.signal("i(v1)").unwrap().samples[0].re,
    );
    eprintln!("multiplier check: operating point i(v1) = {found}, three in parallel {expected}");
    assert!(relative(expected, -conductance) < 1e-9, "{expected}");
    assert!(relative(found, expected) < 1e-9, "{found} vs {expected}");

    // The AC and noise plots are read in ASCII: a binary AC plot of ngspice
    // 47 can hold more rows than its header announces, as its transient
    // plots do.
    let ascii = harness.clone().raw_format(RawFormat::Ascii);
    // The AC current of the three in parallel: g + j w c, scaled three times.
    let (single, triple) = decks("V1 p 0 1 AC 1", "scaled", "p 0", &["i(v1)"]);
    let analysis = Analysis::Ac {
        scale: AcScale::Dec,
        points: 2,
        start: 1.0e3,
        stop: 1.0e6,
    };
    let reference = ascii.run(&triple, &analysis).unwrap();
    let candidate = ascii.run(&single, &analysis).unwrap();
    let (expected, found) = (
        reference.signal("i(v1)").unwrap(),
        candidate.signal("i(v1)").unwrap(),
    );
    assert_eq!(expected.sweep, found.sweep);
    assert_eq!(expected.samples.len(), 7);
    for ((frequency, expected), found) in expected
        .sweep
        .iter()
        .zip(&expected.samples)
        .zip(&found.samples)
    {
        assert!(relative(expected.re, -conductance) < 1e-9, "{expected:?}");
        assert!(
            relative(-expected.im, TAU * frequency * capacitance) < 1e-9,
            "{expected:?} at {frequency}"
        );
        assert!(
            relative(found.re, expected.re) < 1e-9 && relative(found.im, expected.im) < 1e-9,
            "at {frequency} Hz: m = 3 gives {found:?}, three in parallel {expected:?}"
        );
    }

    // The noise: three resistors in parallel have three times the noise
    // current of one, over a third of the resistance. The device goes from
    // the input node, itself at ground for the noise, to the output.
    let (single, triple) = decks(
        "V1 in 0 DC 0 AC 1",
        "scaled",
        "in out",
        &["onoise_spectrum"],
    );
    let analysis = Analysis::Noise {
        output: "v(out)".to_owned(),
        source: "V1".to_owned(),
        scale: AcScale::Dec,
        points: 2,
        start: 1.0,
        stop: 1.0e3,
    };
    // The noise plot is read in binary, as the spectrum is the first of the
    // two plots a noise analysis writes.
    let reference = run(&triple, &analysis);
    let candidate = run(&single, &analysis);
    let (expected, found) = (
        reference.signal("onoise_spectrum").unwrap(),
        candidate.signal("onoise_spectrum").unwrap(),
    );
    assert_eq!(expected.sweep, found.sweep);
    assert_eq!(expected.samples.len(), 7);
    // 4 k T (r / 3) in power at the temperature ngspice runs at, 27 °C,
    // over the resistance the capacitor of the three leaves as it shunts
    // it: within the 1e-3 the noise test of the resistor allows the
    // constants of ngspice against the exact Boltzmann constant of the model.
    let (parallel_r, parallel_c) = (r / m, c * m);
    for (frequency, (expected, found)) in expected
        .sweep
        .iter()
        .zip(expected.samples.iter().zip(&found.samples))
    {
        let spectrum = (4.0 * 1.380649e-23 * 300.15 * parallel_r).sqrt()
            / (1.0 + (TAU * frequency * parallel_r * parallel_c).powi(2)).sqrt();
        assert!(
            relative(expected.re, spectrum) < 1e-3,
            "at {frequency} Hz the three in parallel give {}",
            expected.re
        );
        assert!(
            relative(found.re, expected.re) < 1e-9,
            "at {frequency} Hz: m = 3 gives {}, three in parallel {}",
            found.re,
            expected.re
        );
    }
}

#[test]
fn a_fatal_on_a_bad_parameter_stops_the_ngspice_run_with_its_message() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-fatal");
    let library = scratch.path().join("reporter.osdi");
    codegen::compile_source(
        "reporter.va",
        REPORTER,
        &library,
        &codegen::Options::default(),
    )
    .unwrap();
    let deck = |resistance: &str| {
        Deck::new("fatal reporter")
            .pre_osdi(&library)
            .line("V1 p 0 1")
            .line("N1 p 0 reporter")
            .line(format!(".model reporter reporter {resistance}"))
            .saves(["i(v1)"])
    };
    // A good parameter: the run completes, and the tasks print once each
    // for the point, through the message slot of §4.1.1.
    let (status, output) = run_output(&harness, &scratch, "good.cir", &deck("r=1k"), &Analysis::Op);
    assert!(status.success(), "{output}");
    assert_eq!(
        output.matches("strobe: v=1 id=1.000000e-03").count(),
        1,
        "{output}"
    );
    assert_eq!(
        output.matches("display: 7% of 1,   0.0 and 3").count(),
        1,
        "{output}"
    );
    assert_eq!(output.matches("warning: r=1000").count(), 1, "{output}");
    assert_eq!(output.matches("error: id=0.001").count(), 1, "{output}");
    assert!(!output.contains("fatal:"), "{output}");

    // A bad parameter: the model's own message, once, and the run stops
    // with the fatal flag of §6.6.2, which ngspice 47 answers by abandoning
    // the operating point.
    let error = harness.run(&deck("r=-1k"), &Analysis::Op).unwrap_err();
    eprintln!("fatal check: {error}");
    let compactc_harness::Error::Failed { status, output } = &error else {
        panic!("{error:?}")
    };
    assert!(status.contains("exit code 1"), "{status}");
    assert_eq!(
        output.matches("fatal: r=-1000 is not positive").count(),
        1,
        "{output}"
    );
    assert!(output.contains("run simulation(s) aborted"), "{output}");
}

#[test]
fn four_dc_sweep_points_with_one_local_bias_report_once() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-fixed-bias");
    let library = scratch.path().join("meter.osdi");
    let model = r#"`include "disciplines.vams"
module meter(p,n);
  inout p,n; electrical p,n;
  parameter real m = 2;
  analog begin
    I(p,n) <+ m * V(p,n);
    $display("local voltage %g, m %g, multiplier %g", V(p,n), m, $mfactor);
  end
endmodule"#;
    codegen::compile_source("meter.va", model, &library, &codegen::Options::default()).unwrap();
    let deck = Deck::new("sweep an independent source")
        .pre_osdi(&library)
        .line("Vfixed p 0 1")
        .line("Vsweep x 0 0")
        .line("N1 p 0 measured m=3")
        .line(".model measured meter va_m=5")
        .saves(["v(p)", "i(vfixed)"]);
    let sweep = Analysis::Dc {
        source: "Vsweep".to_owned(),
        start: 0.0,
        stop: 3.0,
        step: 1.0,
    };
    let (status, output) = run_output(&harness, &scratch, "sweep.cir", &deck, &sweep);
    assert!(status.success(), "{output}");
    let raw = RawData::parse(&std::fs::read(scratch.path().join("sweep.raw")).unwrap()).unwrap();
    let fixed = raw.signal("v(p)").unwrap();
    assert_eq!(fixed.sweep, [0.0, 1.0, 2.0, 3.0]);
    assert!(fixed.samples.iter().all(|sample| sample.re == 1.0));
    let current = raw.signal("i(vfixed)").unwrap();
    assert!(current.samples.iter().all(|sample| sample.re == -15.0));
    assert_eq!(
        output.matches("local voltage 1, m 5, multiplier 3").count(),
        1,
        "{output}"
    );
}

#[test]
fn ngspice_prints_the_module_name_for_the_hierarchical_name_conversion() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("ngspice-module-name");
    let library = scratch.path().join("format_probe.osdi");
    let model = r#"`include "disciplines.vams"
module format_probe(p,n);
  inout p,n; electrical p,n;
  analog begin
    I(p,n) <+ V(p,n);
    $strobe("%m");
    $warning("%g %M %d", V(p,n), 7);
    $display("twice %m and %M, escaped %%m %%M");
  end
endmodule"#;
    codegen::compile_source(
        "format_probe.va",
        model,
        &library,
        &codegen::Options::default(),
    )
    .unwrap();
    let deck = Deck::new("module name in messages")
        .pre_osdi(&library)
        .line("V1 p 0 1.25")
        .line("V2 q 0 2.5")
        .line("Nfirst p 0 probe")
        .line("Nsecond q 0 probe")
        .line(".model probe format_probe")
        .saves(["i(v1)"]);
    let (status, output) = run_output(&harness, &scratch, "name.cir", &deck, &Analysis::Op);
    assert!(status.success(), "{output}");
    // Each line is `OSDI(level) instance: payload`, where all before the
    // payload is the simulator's own.
    let mut found: Vec<(&str, &str)> = output
        .lines()
        .filter_map(|line| line.strip_prefix("OSDI("))
        .map(|line| {
            line.split_once(") ")
                .and_then(|(_, rest)| rest.split_once(": "))
                .unwrap_or_else(|| panic!("an unexpected log line: {line}"))
        })
        .collect();
    found.sort_unstable();
    let display = "twice format_probe and format_probe, escaped %m %M";
    let expected = [
        ("nfirst", "1.25 format_probe 7"),
        ("nfirst", "format_probe"),
        ("nfirst", display),
        ("nsecond", "2.5 format_probe 7"),
        ("nsecond", "format_probe"),
        ("nsecond", display),
    ];
    assert_eq!(found, expected, "{output}");
}

/// Run the analysis and retain both its plot and the simulator's console output.
fn run_output(
    harness: &Harness,
    scratch: &Scratch,
    name: &str,
    deck: &Deck,
    analysis: &Analysis,
) -> (std::process::ExitStatus, String) {
    let text = deck.render(analysis, RawFormat::Ascii).unwrap();
    let path = scratch.write(name, &text);
    let output = std::process::Command::new(harness.ngspice().path())
        // ngspice 42 can interleave a message's prefix and payload with
        // those of another instance when it evaluates them in parallel.
        .env("OMP_THREAD_LIMIT", "1")
        .args(["-n", "-b", "-r"])
        .arg(path.with_extension("raw"))
        .arg(&path)
        .current_dir(scratch.path())
        // ngspice evaluates device instances on OpenMP threads, whose
        // `OSDI(level) instance: ` prefixes and messages can interleave on
        // one line. One thread keeps each instance's lines whole.
        // `OMP_NUM_THREADS` does not do this: ngspice sets its own count.
        .env("OMP_THREAD_LIMIT", "1")
        .output()
        .expect("run ngspice");
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status, log)
}
