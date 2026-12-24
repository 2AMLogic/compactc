//! Checks the ABI declarations against the external simulator: a fixture
//! compiled from them must load into ngspice through `pre_osdi`, be
//! instantiated, and return its known values from an operating point, an AC
//! and a transient analysis. The in-process loader cannot catch a layout it
//! and the fixture share by construction; a simulator can.
//!
//! Without an ngspice binary the test skips with a notice.

mod common;

use std::f64::consts::TAU;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use common::Scratch;
use compactc_harness::{Analysis, Deck, Harness};

/// Builds the synthetic fixture once for this test binary.
fn fixture() -> &'static PathBuf {
    static FIXTURE: OnceLock<(Scratch, PathBuf)> = OnceLock::new();
    &FIXTURE
        .get_or_init(|| {
            let scratch = Scratch::new("ngspice");
            let source = common::crate_dir()
                .join("tests")
                .join("fixtures")
                .join("synthetic.rs");
            let library = common::compile(scratch.path(), "synthetic", &source, &[]);
            (scratch, library)
        })
        .1
}

fn harness() -> Option<Harness> {
    match Harness::from_env() {
        Ok(Some(harness)) => Some(harness),
        Ok(None) => {
            eprintln!("skipping: no ngspice binary found; set NGSPICE_BIN or put ngspice on PATH");
            None
        }
        Err(err) => panic!("NGSPICE_BIN is unusable: {err}"),
    }
}

fn close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: {actual} is not within {tolerance} of {expected}"
    );
}

#[test]
fn ngspice_loads_the_fixture_and_simulates_its_known_values() {
    let Some(harness) = harness() else { return };
    let version = Command::new(harness.ngspice().path())
        .arg("-v")
        .output()
        .expect("run ngspice -v");
    let banner = String::from_utf8_lossy(&version.stdout).to_string()
        + &String::from_utf8_lossy(&version.stderr);
    let release = banner
        .lines()
        .find(|line| line.contains("ngspice-"))
        .unwrap_or("ngspice, version unknown");
    eprintln!("osdi layout check: {}", release.trim());

    let deck = |device: &str, model: &str, source: &str, rest: &[&str], node: &str| {
        let deck = Deck::new("compactc osdi layout")
            .pre_osdi(fixture())
            .line(source)
            .line(device)
            .line(format!(".model probe compactc_probe {model}"));
        rest.iter()
            .fold(deck, |deck, line| deck.line(*line))
            .saves(["i(v1)", node])
    };

    // Collapsed: v = 1 V through the cubic conductance, so i = gm v + beta v^3.
    let plot = harness
        .run(
            &deck("N1 p 0 probe", "gm=1m beta=2m", "V1 p 0 1", &[], "v(p)"),
            &Analysis::Op,
        )
        .unwrap();
    let current = plot.signal("i(v1)").unwrap().samples[0].re;
    eprintln!("osdi layout check: operating point i(v1) = {current}");
    close(current, -3e-3, 1e-8, "operating point current");

    // With a series resistance and a divider: 1 V over 3 kOhm.
    let plot = harness
        .run(
            &deck(
                "N1 p n probe",
                "gm=1m rs=1k",
                "V1 p 0 1",
                &["R1 n 0 1k"],
                "v(n)",
            ),
            &Analysis::Op,
        )
        .unwrap();
    let current = plot.signal("i(v1)").unwrap().samples[0].re;
    let node = plot.signal("v(n)").unwrap().samples[0].re;
    eprintln!("osdi layout check: operating point i(v1) = {current}, v(n) = {node}");
    close(current, -1e-3 / 3.0, 1e-9, "series current");
    close(node, 1.0 / 3.0, 1e-9, "divider node");

    // The instance parameter set on the instance line (§3.1).
    let plot = harness
        .run(
            &deck(
                "N1 p n probe rs=1k",
                "gm=1m",
                "V1 p 0 1",
                &["R1 n 0 1k"],
                "v(n)",
            ),
            &Analysis::Op,
        )
        .unwrap();
    let current = plot.signal("i(v1)").unwrap().samples[0].re;
    eprintln!("osdi layout check: operating point i(v1) = {current}");
    close(current, -1e-3 / 3.0, 1e-9, "instance series current");

    // Small signal at v = 1 V: dq/dv = c + 2 cj v = 5 uF, so I = (gm + j w C) V.
    let plot = harness
        .run(
            &deck(
                "N1 p 0 probe",
                "gm=1m c=1u cj=2u",
                "V1 p 0 1 AC 1",
                &[],
                "v(p)",
            ),
            &Analysis::Ac {
                scale: compactc_harness::AcScale::Dec,
                points: 1,
                start: 1e3,
                stop: 1e4,
            },
        )
        .unwrap();
    assert_eq!(plot.points(), 2);
    let current = plot.signal("i(v1)").unwrap();
    for (index, frequency) in [1e3f64, 1e4].into_iter().enumerate() {
        let sample = current.samples[index];
        eprintln!(
            "osdi layout check: ac i(v1) at {frequency} Hz = {} + {}j",
            sample.re, sample.im
        );
        close(sample.re, -1e-3, 1e-9, "ac current through the conductance");
        close(
            -sample.im,
            TAU * frequency * 5e-6,
            1e-6 * TAU * frequency * 5e-6,
            "ac current through the capacitance",
        );
    }

    // A step into the probe and a 1 kOhm to ground: tau = 0.5 ms.
    let plot = harness
        .run(
            &deck(
                "N1 p n probe",
                "gm=1m c=1u",
                "V1 p 0 PULSE(0 1 0 1n 1n 10m 20m)",
                &["R1 n 0 1k"],
                "v(n)",
            ),
            &Analysis::Tran {
                step: 1e-4,
                stop: 3e-4,
            },
        )
        .unwrap();
    assert_eq!(plot.points(), 4);
    let node = plot.signal("v(n)").unwrap();
    for (index, time) in [0.0f64, 1e-4, 2e-4, 3e-4].into_iter().enumerate() {
        let sample = node.samples[index].re;
        eprintln!("osdi layout check: transient v(n) at {time} s = {sample}");
        if index == 0 {
            close(sample, 0.0, 1e-12, "v(n) at t = 0");
        } else {
            close(
                sample,
                0.5 + 0.5 * (-time / 5e-4).exp(),
                2e-3,
                "transient v(n)",
            );
        }
    }
}
