//! Compare the pinned, unmodified DIODE_CMC model with OpenVAF in ngspice.
//! scripts/diode-cmc.sh supplies the inputs. See docs/diode-cmc.md for units
//! and the measurement protocol.

#[path = "common/cmc.rs"]
mod cmc;
mod common;

use std::path::{Path, PathBuf};

use cmc::{compile_libraries, validate_plot};
use common::Scratch;
use compactc_harness::{AcScale, Analysis, Deck, Harness, Ngspice, Tolerance};

const CARDS: [(&str, &str); 2] = [
    ("default", ""),
    (
        "custom",
        "vbrbot=6 vbrsti=7 cjorbot=0.002 tt=5e-10 kf=1e-22",
    ),
];

struct Case {
    name: &'static str,
    analysis: Analysis,
    points: usize,
    circuit: &'static [&'static str],
    vector: &'static str,
    limit: Tolerance,
}

fn cases() -> [Case; 5] {
    let dc = |name, stop, step, points| Case {
        name,
        analysis: Analysis::Dc {
            source: "VB".into(),
            start: 0.0,
            stop,
            step,
        },
        points,
        circuit: &["VB a 0 0"],
        vector: "i(vb)",
        limit: Tolerance::new(1e-15, 1e-6),
    };
    [
        dc("forward DC", 0.8, 0.025, 33),
        dc("reverse DC", -12.0, -0.1, 121),
        Case {
            name: "AC capacitance",
            analysis: Analysis::Ac {
                scale: AcScale::Dec,
                points: 5,
                start: 1e3,
                stop: 1e9,
            },
            points: 31,
            circuit: &["VB a 0 DC -1 AC 1"],
            vector: "i(vb)",
            limit: Tolerance::new(1e-21, 1e-6),
        },
        Case {
            name: "noise",
            analysis: Analysis::Noise {
                output: "v(a)".into(),
                source: "VB".into(),
                scale: AcScale::Dec,
                points: 5,
                start: 1.0,
                stop: 1e8,
            },
            points: 41,
            circuit: &["VB drive 0 DC 0.65 AC 1", "RB drive a 1k noisy=0"],
            vector: "onoise_spectrum",
            limit: Tolerance::new(1e-15, 1e-6),
        },
        Case {
            name: "switching",
            analysis: Analysis::Tran {
                step: 25e-12,
                stop: 10e-9,
            },
            points: 401,
            circuit: &[
                "VB drive 0 PULSE(0.7 -1 2n 0.5n 0.5n 4n 12n)",
                "RB drive a 100",
            ],
            vector: "i(vb)",
            limit: Tolerance::new(1e-9, 1e-4),
        },
    ]
}

impl Case {
    fn deck(&self, card: &str, temperature: i32) -> Deck {
        let mut deck = Deck::new(format!("DIODE_CMC {}", self.name))
            .line(format!(".temp {temperature}"))
            .line(".option tnom=27 reltol=1e-6 abstol=1e-15 vntol=1e-9 chgtol=1e-18")
            .line(format!(".model specimen diode_cmc {card}"))
            .line("N1 a 0 specimen");
        for &line in self.circuit {
            deck = deck.line(line);
        }
        deck.saves([self.vector])
    }

    fn measure(&self, harness: &Harness, deck: &Deck, library: &Path) -> Result<Vec<f64>, String> {
        let plot = harness
            .run(&deck.clone().pre_osdi(library), &self.analysis)
            .map_err(|err| err.to_string())?;
        validate_plot(&plot, &self.analysis, self.points, &[self.vector])?;
        let signal = plot.signal(self.vector).expect("validated vector");
        signal
            .samples
            .iter()
            .zip(signal.sweep)
            .map(|(sample, at)| {
                let value = match self.analysis {
                    // VB applies one volt AC. The diode draws the negative of
                    // the voltage source current, so C = -Im(I(VB)) / (2*pi*f).
                    Analysis::Ac { .. } => -sample.im / (std::f64::consts::TAU * at),
                    Analysis::Noise { .. } => sample.re,
                    _ => -sample.re,
                };
                if value.is_finite() {
                    Ok(value)
                } else {
                    Err(format!("non-finite observable at {at:e}"))
                }
            })
            .collect()
    }
}

struct Measurement {
    deviation: f64,
    bound: f64,
    exact: usize,
}

impl Measurement {
    fn ratio(&self) -> f64 {
        self.deviation / self.bound
    }
}

// Retain the deviation and bound of the same worst normalized sample.
fn compare(reference: &[f64], candidate: &[f64], limit: Tolerance) -> Measurement {
    assert!(!reference.is_empty());
    assert_eq!(reference.len(), candidate.len());
    let mut worst = Measurement {
        deviation: 0.0,
        bound: limit.bound(reference[0]),
        exact: 0,
    };
    for (&want, &got) in reference.iter().zip(candidate) {
        let deviation = (got - want).abs();
        let bound = limit.bound(want);
        if deviation / bound > worst.ratio() {
            worst.deviation = deviation;
            worst.bound = bound;
        }
        worst.exact += usize::from(want.to_bits() == got.to_bits());
    }
    worst
}

fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .unwrap_or_else(|| panic!("set {name} with scripts/diode-cmc.sh"))
        .into()
}

#[test]
#[ignore = "requires pinned external inputs and ngspice 47; run scripts/diode-cmc.sh"]
fn compactc_agrees_with_openvaf() {
    let scratch = Scratch::new("diode-cmc");
    let (candidate, reference) = compile_libraries(
        scratch.path(),
        &required("DIODE_CMC_SOURCE"),
        &required("OPENVAF_BIN"),
    );
    let harness = Harness::new(Ngspice::new(required("NGSPICE_BIN")));
    let mut failures = Vec::new();
    let mut measured = 0;
    println!("| Card | °C | Analysis | Deviation | Bound | Ratio | Bit-exact samples | Result |");
    println!("|---|---:|---|---:|---:|---:|---:|---|");
    for (name, card) in CARDS {
        for temperature in [27, 85] {
            for case in cases() {
                let deck = case.deck(card, temperature);
                let cell = format!("{name} | {temperature} | {}", case.name);
                let run = |library: &Path| {
                    case.measure(&harness, &deck, library)
                        .map_err(|err| format!("{cell} with {}: {err}", library.display()))
                };
                match (run(&reference), run(&candidate)) {
                    (Ok(want), Ok(got)) => {
                        let result = compare(&want, &got, case.limit);
                        let ratio = result.ratio();
                        let passed = ratio <= 1.0;
                        let verdict = if passed { "pass" } else { "FAIL" };
                        println!(
                            "| {cell} | {:.6e} | {:.6e} | {ratio:.6e} | {}/{} | {verdict} |",
                            result.deviation, result.bound, result.exact, case.points
                        );
                        measured += 1;
                        if !passed {
                            failures.push(format!("{cell}: ratio {ratio:e} exceeds 1"));
                        }
                    }
                    (reference, candidate) => {
                        println!("| {cell} | — | — | — | — | FAIL |");
                        failures.extend([reference, candidate].into_iter().filter_map(Result::err));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(measured > 0, "no comparisons ran");
}

#[test]
fn worst_ratio_uses_its_own_bound_and_exact_counts_bits() {
    // The largest absolute error (2) passes its bound at 100. The smaller
    // error at zero fails its bound. Signed zeros agree within tolerance.
    let result = compare(
        &[100.0, 0.0, -0.0, 4.0],
        &[102.0, 1.5, 0.0, 4.0],
        Tolerance::new(1.0, 0.1),
    );
    assert_eq!(
        (result.deviation, result.bound, result.ratio()),
        (1.5, 1.0, 1.5)
    );
    assert_eq!(result.exact, 1);
}
