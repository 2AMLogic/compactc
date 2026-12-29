//! The resistor, capacitor and diode fixtures, compiled to OSDI v0.3
//! libraries, beside the built-in primitives of the external simulator, run
//! as a black box: the same ngspice binary runs one deck with each, and every
//! node voltage and the source current agree to 1e-9 V and 1e-9 A, with no
//! relative allowance, in a DC sweep, in AC (real and imaginary parts) and in
//! a transient.
//!
//! # Circuit
//!
//! `V1 in 0` drives the device under test at node `a` through a 200 Ohm
//! built-in resistor `R1`. Saved: `v(in)`, `v(a)` and `i(v1)`.
//!
//! | device | compiled | built-in |
//! |---|---|---|
//! | resistor | `r=1k` | `R2 a 0 1k` |
//! | capacitor | `c=20p` | `C2 a 0 20p` |
//! | diode | `rs=100 is=1e-14 n=1 cjo=20p phi=0.9 tt=5n` | `d(rs=100 is=1e-14 n=N cjo=20p vj=0.9 m=0.5 fc=0.9 tt=5n)` |
//!
//! Both sides run at `temp=27 tnom=27`, so the built-in model applies no
//! temperature scaling. Initial conditions are those of the operating point
//! at time zero (no `uic`, no `.ic`).
//!
//! # Where the diodes are the same
//!
//! - The depletion charge of the fixture is that of a grading coefficient
//!   `m=0.5`. The built-in one departs from it above `fc * vj`, and the
//!   fixture changes formula at `phi`. The junction stays below
//!   `fc * vj = 0.81 V` here, which the DC test checks.
//! - The built-in diode adds `gmin` across the junction, so `gmin` is lowered
//!   to 1e-18 S. It has no breakdown without `bv`. Its reverse current below
//!   `-3 n vt` differs from Shockley's by less than 1e-15 A.
//! - `$vt` of compactc uses the exact SI values of k and q. ngspice 47
//!   behaves as if it used the CODATA 2014 values, which put its thermal
//!   voltage 3.4e-7 lower, about 2e-9 A at the top of the sweep. The built-in
//!   model therefore gets `N = n * vt(SI) / vt(2014)`, so that both
//!   junctions have the same `n * vt`.
//!
//! # Solver and sampling
//!
//! `reltol=1e-12 abstol=1e-15 vntol=1e-12` put the Newton error far below the
//! bound. `trtol=1e9 chgtol=1` keep the truncation error estimate from
//! choosing time steps, so both decks integrate on the same grid: parity of
//! the two devices is compared, not the accuracy of the integration.
//!
//! - DC: `V1` swept in steps of 0.02 V, from -2 V to 1.2 V.
//! - AC: 1 kHz to 1 GHz, 5 points per decade, 1 V excitation, at DC biases of
//!   -1, 0.4, 0.8 and 1.1 V.
//! - Transient: a pulse from -0.5 V to 1.0 V (10 ns delay, 10 ns edges, 60 ns
//!   width), sampled every 1 ns to 200 ns on the interpolated grid.
//!
//! # Module names
//!
//! ngspice takes a module named `resistor`, `capacitor` or `diode` for its
//! built-in device of that name and rejects the `.model` card, so the test
//! compiles each fixture with its module renamed `va_*`. Nothing else
//! changes.
//!
//! Without ngspice the tests skip with a notice unless
//! `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use std::path::PathBuf;
use std::process::Command;

use common::Scratch;
use compactc::codegen;
use compactc_harness::{AcScale, Analysis, Compare, Deck, Harness, RawData, Tolerance};

/// 1e-9 V for the voltages and 1e-9 A for the current, nothing relative.
const BOUND: f64 = 1e-9;

/// The series resistance of the diode, in Ohm, and the limit of its junction
/// voltage, `fc * vj`, in V.
const RS: f64 = 100.0;
const JUNCTION_LIMIT: f64 = 0.9 * 0.9;

const OPTIONS: &str = ".options gmin=1e-18 reltol=1e-12 abstol=1e-15 vntol=1e-12 \
                       chgtol=1 trtol=1e9 itl4=200 temp=27 tnom=27";

/// The emission coefficient of the built-in diode that gives its junction the
/// `n * vt` of the compiled one at `n = 1`.
fn builtin_emission() -> f64 {
    let si = 1.380649e-23 / 1.602176634e-19;
    let codata_2014 = 1.38064852e-23 / 1.6021766208e-19;
    si / codata_2014
}

/// A device under test: its fixture, and the lines that instantiate it and
/// its built-in equivalent between node `a` and ground.
struct Device {
    name: &'static str,
    source: &'static str,
    compiled: &'static str,
    builtin: String,
}

struct Bench {
    harness: Harness,
    _scratch: Scratch,
    library: PathBuf,
    device: Device,
}

impl Bench {
    /// `None` when there is no ngspice to compare with.
    fn new(device: Device) -> Option<Self> {
        let harness = Harness::for_test()?;
        let path = harness.ngspice().path().to_owned();
        let version = Command::new(&path)
            .arg("-v")
            .output()
            .unwrap_or_else(|err| panic!("cannot run {}: {err}", path.display()));
        let banner = String::from_utf8_lossy(&version.stdout).to_string()
            + &String::from_utf8_lossy(&version.stderr);
        let release = banner
            .lines()
            .find(|line| line.contains("ngspice-"))
            .unwrap_or_else(|| {
                panic!(
                    "{} does not identify itself as ngspice; set NGSPICE_BIN to an ngspice \
                     built with OSDI v0.3 support. It printed:\n{banner}",
                    path.display()
                )
            });
        eprintln!("{}: {}; {OPTIONS}", device.name, release.trim());

        let scratch = Scratch::new("ngspice-primitives");
        let library = scratch.path().join(format!("{}.osdi", device.name));
        let module = format!("module {}(", device.name);
        assert_eq!(device.source.matches(&module).count(), 1, "{module}");
        let source = device
            .source
            .replace(&module, &format!("module va_{}(", device.name));
        codegen::compile_source(
            &format!("{}.va", device.name),
            &source,
            &library,
            &codegen::Options::default(),
        )
        .unwrap();
        Some(Self {
            harness,
            _scratch: scratch,
            library,
            device,
        })
    }

    fn deck(&self, source: &str, lines: &[&str]) -> Deck {
        let deck = Deck::new(format!("compactc {} parity", self.device.name))
            .line(OPTIONS)
            .line(source)
            .line("R1 in a 200");
        lines
            .iter()
            .fold(deck, |deck, line| deck.line(*line))
            .saves(["v(in)", "v(a)", "i(v1)"])
    }

    fn builtin(&self, source: &str) -> Deck {
        let lines: Vec<&str> = self.device.builtin.lines().collect();
        self.deck(source, &lines)
    }

    fn compiled(&self, source: &str, model: &str) -> Deck {
        let model = format!(".model dut va_{} {model}", self.device.name);
        self.deck(source, &[&model, "N1 a 0 dut"])
            .pre_osdi(&self.library)
    }

    /// Runs both decks, holds every vector to the bound and returns the
    /// built-in plot.
    fn agree(&self, source: &str, analysis: &Analysis, points: usize, what: &str) -> RawData {
        let what = format!("{}, {what}", self.device.name);
        let run = |deck: &Deck| {
            self.harness
                .run(deck, analysis)
                .unwrap_or_else(|err| panic!("{what}: {err}"))
        };
        let reference = run(&self.builtin(source));
        let candidate = run(&self.compiled(source, self.device.compiled));
        assert_eq!(reference.points(), points, "{what}: points");
        let comparison = Compare::new(Tolerance::new(BOUND, 0.0))
            .plots(&reference, &candidate)
            .unwrap_or_else(|err| panic!("{what}: {err}"));
        assert_eq!(comparison.signals.len(), 3, "{what}: vectors");
        for signal in &comparison.signals {
            eprintln!(
                "{what}: {} max |compiled - built-in| = {:.3e}",
                signal.name, signal.max_abs_diff
            );
        }
        assert!(
            comparison.passes(),
            "{what} (candidate is the compiled device, reference the built-in one):\n{comparison}"
        );
        reference
    }

    fn dc(&self) -> RawData {
        let analysis = Analysis::Dc {
            source: "V1".to_owned(),
            start: -2.0,
            stop: 1.2,
            step: 0.02,
        };
        self.agree("V1 in 0 0", &analysis, 161, "DC sweep")
    }

    /// The AC comparisons; returns the built-in plot of each bias.
    fn ac(&self) -> Vec<RawData> {
        let analysis = Analysis::Ac {
            scale: AcScale::Dec,
            points: 5,
            start: 1e3,
            stop: 1e9,
        };
        [-1.0, 0.4, 0.8, 1.1]
            .into_iter()
            .map(|bias| {
                let source = format!("V1 in 0 DC {bias} AC 1");
                self.agree(&source, &analysis, 31, &format!("AC at {bias} V"))
            })
            .collect()
    }

    fn tran(&self) -> RawData {
        let analysis = Analysis::Tran {
            step: 1e-9,
            stop: 200e-9,
        };
        let source = "V1 in 0 PULSE(-0.5 1.0 10n 10n 10n 60n 200n)";
        self.agree(source, &analysis, 201, "transient")
    }
}

/// The greatest magnitude of a part of a vector over a plot.
fn peak(plot: &RawData, name: &str, part: fn(compactc_harness::Sample) -> f64) -> f64 {
    plot.signal(name)
        .unwrap()
        .samples
        .into_iter()
        .map(|sample| part(sample).abs())
        .fold(0.0, f64::max)
}

#[test]
fn ngspice_gives_the_compiled_resistor_the_values_of_its_built_in_one() {
    let Some(bench) = Bench::new(Device {
        name: "resistor",
        source: include_str!("fixtures/osdi/resistor.va"),
        compiled: "r=1k",
        builtin: "R2 a 0 1k".to_owned(),
    }) else {
        return;
    };
    assert!(peak(&bench.dc(), "i(v1)", |s| s.re) > 1e-3);
    for plot in bench.ac() {
        assert!(peak(&plot, "i(v1)", |s| s.re) > 5e-4);
    }
    assert!(peak(&bench.tran(), "i(v1)", |s| s.re) > 5e-4);
}

#[test]
fn ngspice_gives_the_compiled_capacitor_the_values_of_its_built_in_one() {
    let Some(bench) = Bench::new(Device {
        name: "capacitor",
        source: include_str!("fixtures/analog/capacitor.va"),
        compiled: "c=20p",
        builtin: "C2 a 0 20p".to_owned(),
    }) else {
        return;
    };
    // No current flows in DC, and the node follows the source.
    assert!(peak(&bench.dc(), "v(a)", |s| s.re) > 1.9);
    for plot in bench.ac() {
        assert!(peak(&plot, "i(v1)", |s| s.im) > 1e-3);
        assert!(peak(&plot, "v(a)", |s| s.im) > 0.1);
    }
    assert!(peak(&bench.tran(), "i(v1)", |s| s.re) > 1e-4);
}

#[test]
fn ngspice_gives_the_compiled_diode_the_values_of_its_built_in_one() {
    let Some(bench) = Bench::new(Device {
        name: "diode",
        source: include_str!("fixtures/osdi/diode.va"),
        compiled: "rs=100 is=1e-14 n=1 cjo=20p phi=0.9 tt=5n",
        builtin: format!(
            ".model dref d(rs={RS} is=1e-14 n={} cjo=20p vj=0.9 m=0.5 fc=0.9 tt=5n)\n\
             D2 a 0 dref",
            builtin_emission()
        ),
    }) else {
        return;
    };

    // The sweep reaches well into forward conduction and stays where the two
    // depletion charges are one formula. `i(v1)` flows into the source.
    let dc = bench.dc();
    let anode = dc.signal("v(a)").unwrap().samples;
    let current = dc.signal("i(v1)").unwrap().samples;
    let junction = anode
        .iter()
        .zip(&current)
        .map(|(v, i)| v.re + RS * i.re)
        .fold(f64::NEG_INFINITY, f64::max);
    eprintln!("diode, DC sweep: greatest junction voltage {junction} V");
    assert!(junction > 0.6 && junction < JUNCTION_LIMIT, "{junction}");
    assert!(peak(&dc, "i(v1)", |s| s.re) > 1e-3);

    for plot in bench.ac() {
        assert!(peak(&plot, "i(v1)", |s| s.im) > 1e-5);
    }
    let tran = bench.tran();
    assert!(peak(&tran, "i(v1)", |s| s.re) > 1e-3);
    assert!(peak(&tran, "v(a)", |s| s.re) > 0.6);

    // The bound resolves the junction capacitance: 1 % more of it is seen,
    // and the report names the vector and the sample.
    let analysis = Analysis::Ac {
        scale: AcScale::Dec,
        points: 1,
        start: 1e6,
        stop: 1e7,
    };
    let source = "V1 in 0 DC -1 AC 1";
    let other = bench.device.compiled.replace("cjo=20p", "cjo=20.2p");
    let report = bench
        .harness
        .compare(
            &bench.builtin(source),
            &bench.compiled(source, &other),
            &analysis,
            &Compare::new(Tolerance::new(BOUND, 0.0)),
        )
        .unwrap();
    assert!(!report.passes(), "{report}");
    let text = report.to_string();
    assert!(text.contains("i(v1)") && text.contains("#0 "), "{text}");
}
