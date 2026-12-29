//! BSIM-CMG 107.0.0 in ngspice, compiled by compactc and by OpenVAF from the
//! same unmodified source: DC, AC, noise and single-device transient, both
//! polarities, at the shipped defaults and with the ASAP7 RVT model cards.
//!
//! The model, the reference compiler and the model cards are external
//! downloads, so the test is ignored by default. `scripts/bsimcmg.sh` fetches
//! them, checks their hashes and runs it; `docs/bsimcmg.md` describes the
//! matrix.

mod common;

use std::path::{Path, PathBuf};

use common::Scratch;
use compactc::codegen;
use compactc::osdi::Library;
use compactc_harness::{
    compile_openvaf, AcScale, Analysis, Compare, Deck, Harness, Ngspice, RawData, RawFormat,
    Tolerance,
};

// The limits and grids below were committed before the matrix was first run.
// A sample passes iff |compactc - openvaf| <= abs_tol + rel_tol * |openvaf|,
// for the real and the imaginary part separately.

/// DC terminal currents, in A.
const DC_LIMIT: Tolerance = Tolerance::new(1e-15, 1e-6);
/// AC terminal currents per 1 V of stimulus, in A.
const AC_LIMIT: Tolerance = Tolerance::new(1e-15, 1e-6);
/// Output- and input-referred noise spectrum, in V/sqrt(Hz).
const NOISE_LIMIT: Tolerance = Tolerance::new(1e-15, 1e-6);
/// Transient terminal currents, in A.
const TRAN_LIMIT: Tolerance = Tolerance::new(1e-9, 1e-4);

/// Temperature and solver options of every deck. Nothing sets an initial
/// condition: every analysis starts from the DC operating point.
const OPTIONS: [&str; 2] = [
    ".temp 27",
    ".option reltol=1e-6 abstol=1e-15 vntol=1e-9 chgtol=1e-18",
];

const CURRENTS: [&str; 4] = ["i(vd)", "i(vg)", "i(vs)", "i(ve)"];
const NOISE: [&str; 2] = ["onoise_spectrum", "inoise_spectrum"];

/// One analysis of the matrix and what a complete run of it looks like.
struct Case {
    name: &'static str,
    analysis: Analysis,
    sources: Vec<String>,
    quantities: &'static [&'static str],
    limit: Tolerance,
    points: usize,
    /// The first and last sweep value.
    grid: (f64, f64),
}

/// The analyses of one polarity, `sign` being 1 for n and -1 for p.
fn cases(sign: f64) -> Vec<Case> {
    let v = |volts: f64| volts * sign;
    // Every terminal has its own source, so each current is measured.
    let sources = |drain: String, gate: String| {
        vec![drain, gate, "VS s 0 0".to_owned(), "VE e 0 0".to_owned()]
    };
    let dc = |name, source: &str, drain: f64, gate: f64| Case {
        name,
        analysis: Analysis::Dc {
            source: source.to_owned(),
            start: 0.0,
            stop: v(0.8),
            step: v(0.05),
        },
        sources: sources(
            format!("VD d 0 {}", v(drain)),
            format!("VG g 0 {}", v(gate)),
        ),
        quantities: &CURRENTS,
        limit: DC_LIMIT,
        points: 17,
        grid: (0.0, v(0.8)),
    };
    let ac = |name, drain_ac: u8, gate_ac: u8| Case {
        name,
        analysis: Analysis::Ac {
            scale: AcScale::Dec,
            points: 5,
            start: 1e3,
            stop: 1e11,
        },
        sources: sources(
            format!("VD d 0 dc {} ac {drain_ac}", v(0.7)),
            format!("VG g 0 dc {} ac {gate_ac}", v(0.5)),
        ),
        quantities: &CURRENTS,
        limit: AC_LIMIT,
        points: 41,
        grid: (1e3, 1e11),
    };
    // The drain has a noiseless load, so the output noise is the device's.
    let mut noise_sources = sources(
        "RD dd d 10k noisy=0".to_owned(),
        format!("VG g 0 dc {} ac 1", v(0.5)),
    );
    noise_sources.push(format!("VDD dd 0 {}", v(0.7)));
    vec![
        dc("dc-gate", "VG", 0.7, 0.0),
        dc("dc-drain", "VD", 0.0, 0.7),
        ac("ac-gate", 0, 1),
        ac("ac-drain", 1, 0),
        Case {
            name: "noise",
            analysis: Analysis::Noise {
                output: "v(d)".to_owned(),
                source: "VG".to_owned(),
                scale: AcScale::Dec,
                points: 10,
                start: 1.0,
                stop: 1e10,
            },
            sources: noise_sources,
            quantities: &NOISE,
            limit: NOISE_LIMIT,
            points: 101,
            grid: (1.0, 1e10),
        },
        Case {
            name: "tran",
            // Both libraries are sampled on this 5 ps grid (`.option interp`).
            analysis: Analysis::Tran {
                step: 5e-12,
                stop: 1e-9,
            },
            sources: sources(
                format!("VD d 0 {}", v(0.7)),
                format!("VG g 0 pulse(0 {} 100p 50p 50p 400p 1n)", v(0.7)),
            ),
            quantities: &CURRENTS,
            limit: TRAN_LIMIT,
            points: 201,
            grid: (0.0, 1e-9),
        },
    ]
}

/// The path an environment variable must name.
fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}; see docs/bsimcmg.md"))
}

/// The `name=value` pairs of one `.model` card of an ASAP7 file, without
/// `level` and `version`, which select the model in other simulators.
fn card(text: &str, model: &str) -> Vec<(String, String)> {
    let mut lines = text.lines().map(str::trim);
    lines
        .by_ref()
        .find(|line| {
            let mut fields = line.split_whitespace();
            fields.next() == Some(".model") && fields.next() == Some(model)
        })
        .unwrap_or_else(|| panic!("no .model {model}"));
    let mut pairs = Vec::new();
    for line in lines.take_while(|line| !line.starts_with(".model")) {
        let Some(rest) = line.strip_prefix('+') else {
            assert!(
                line.is_empty() || line.starts_with('*'),
                "{model}: unexpected line {line:?}"
            );
            continue;
        };
        let spaced = rest.replace('=', " = ");
        let fields: Vec<&str> = spaced.split_whitespace().collect();
        for pair in fields.chunks(3) {
            let [name, "=", value] = pair else {
                panic!("{model}: not name = value: {pair:?}");
            };
            let name = name.to_ascii_lowercase();
            if name != "level" && name != "version" {
                pairs.push((name, (*value).to_owned()));
            }
        }
    }
    assert!(!pairs.is_empty(), "{model} is empty");
    pairs
}

/// The published nMOS card sets `eotacc = 1e-10`, the closed lower bound of
/// the model's `[0.1n:inf)`, which the OpenVAF build rejects (see
/// docs/bsimcmg.md). The matrix uses the next value it accepts.
const EOTACC: (&str, &str) = ("1e-010", "1.000000000000001e-10");

fn raise_eotacc(mut pairs: Vec<(String, String)>) -> Vec<(String, String)> {
    let (_, value) = pairs
        .iter_mut()
        .find(|(name, _)| name == "eotacc")
        .expect("the card sets eotacc");
    assert_eq!(value, EOTACC.0, "the card changed");
    *value = EOTACC.1.to_owned();
    pairs
}

/// ngspice ignores a parameter a model does not have; reject that here.
fn require_parameters(library: &Path, pairs: &[(String, String)]) {
    let library = Library::open(library).expect("open the compactc library");
    let device = library.descriptors().next().expect("one device");
    let known: Vec<String> = device
        .param_opvar()
        .flat_map(|entry| {
            entry
                .names()
                .flatten()
                .map(str::to_ascii_lowercase)
                .collect::<Vec<_>>()
        })
        .collect();
    let unknown: Vec<&str> = pairs
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| !known.iter().any(|k| k == name))
        .collect();
    assert!(unknown.is_empty(), "the model has no parameter {unknown:?}");
}

/// The deck of one case, without the library.
fn deck(case: &Case, devtype: i32, parameters: &[(String, String)]) -> Deck {
    let mut deck = Deck::new(format!("BSIM-CMG 107 {}", case.name));
    for line in OPTIONS {
        deck = deck.line(line);
    }
    deck = deck.line(format!(".model cmg bsimcmg devtype={devtype}"));
    for (name, value) in parameters {
        deck = deck.line(format!("+ {name}={value}"));
    }
    deck = deck.line("N1 d g s e cmg");
    for source in &case.sources {
        deck = deck.line(source.as_str());
    }
    deck.saves(case.quantities.iter().copied())
}

/// Runs a case and rejects a failed load, an aborted or incomplete run and a
/// missing or non-finite sample.
fn run(harness: &Harness, case: &Case, deck: Deck, library: &Path) -> Result<RawData, String> {
    let plot = harness
        .run(&deck.pre_osdi(library), &case.analysis)
        .map_err(|err| err.to_string())?;
    if plot.points() != case.points {
        return Err(format!(
            "incomplete: {} points, expected {}",
            plot.points(),
            case.points
        ));
    }
    let sweep = plot.sweep().ok_or("the plot has no sweep")?;
    let close =
        |got: f64, want: f64| (got - want).abs() <= 1e-9 * want.abs().max(f64::MIN_POSITIVE);
    let (first, last) = (sweep[0], sweep[sweep.len() - 1]);
    if !close(first, case.grid.0) || !close(last, case.grid.1) {
        return Err(format!(
            "incomplete: sweep from {first} to {last}, expected {:?}",
            case.grid
        ));
    }
    for name in case.quantities {
        let signal = plot.signal(name).ok_or(format!("no vector {name}"))?;
        for (index, sample) in signal.samples.iter().enumerate() {
            if !sample.re.is_finite() || !sample.im.is_finite() || !sweep[index].is_finite() {
                return Err(format!("{name}: non-finite sample at point {index}"));
            }
        }
    }
    Ok(plot)
}

/// Prints one row per quantity and part, and returns how many rows failed.
fn report(device: &str, case: &Case, expected: &RawData, actual: &RawData) -> usize {
    // The comparator also rejects plots whose grids differ anywhere.
    let comparison = Compare::new(case.limit)
        .plots(expected, actual)
        .unwrap_or_else(|err| panic!("{device} {}: {err}", case.name));
    assert_eq!(comparison.signals.len(), case.quantities.len());

    let sweep = expected.sweep().expect("checked by run");
    let mut failed = 0;
    for name in case.quantities {
        let want = expected.signal(name).expect("checked by run");
        let got = actual.signal(name).expect("checked by run");
        let parts: &[&str] =
            if expected.is_complex() && *name != "frequency" && name.starts_with("i(") {
                &["re", "im"]
            } else {
                &["re"]
            };
        for part in parts {
            let value = |re: f64, im: f64| if *part == "re" { re } else { im };
            let samples: Vec<(f64, f64)> = got
                .samples
                .iter()
                .zip(&want.samples)
                .map(|(g, w)| (value(g.re, g.im), value(w.re, w.im)))
                .collect();
            // The sample furthest along its own bound.
            let ratio = |&(got, want): &(f64, f64)| (got - want).abs() / case.limit.bound(want);
            let (index, worst) = samples
                .iter()
                .enumerate()
                .max_by(|a, b| ratio(a.1).total_cmp(&ratio(b.1)))
                .expect("points");
            let passed = samples
                .iter()
                .all(|&(got, want)| case.limit.allows(got, want));
            failed += usize::from(!passed);
            let largest = samples.iter().fold(0.0_f64, |m, s| m.max(s.1.abs()));
            let label = if parts.len() == 2 {
                format!("{name}.{part}")
            } else {
                (*name).to_owned()
            };
            println!(
                "| {device} | {} | {label} | {:.6e} | {:.9e} | {:.9e} | {:.2e} | {:.2e} | {largest:.2e} | {} |",
                case.name,
                sweep[index],
                worst.0,
                worst.1,
                (worst.0 - worst.1).abs(),
                case.limit.bound(worst.1),
                if passed { "pass" } else { "FAIL" }
            );
        }
    }
    assert_eq!(
        failed == 0,
        comparison.passes(),
        "the report and the comparator disagree:\n{comparison}"
    );
    failed
}

#[test]
#[ignore = "needs external downloads; run scripts/bsimcmg.sh"]
fn compactc_agrees_with_openvaf() {
    let source = required("BSIMCMG_SOURCE");
    let openvaf = required("OPENVAF_BIN");
    let cards = std::fs::read_to_string(required("ASAP7_MODELCARD")).expect("read the cards");
    let harness = Harness::new(Ngspice::new(required("NGSPICE_BIN")));

    let scratch = Scratch::new("bsimcmg");
    let candidate = scratch.path().join("compactc.osdi");
    let reference = scratch.path().join("openvaf.osdi");
    let text = std::fs::read_to_string(&source).expect("read the model");
    let name = source.to_str().expect("a UTF-8 path");
    codegen::compile_source(name, &text, &candidate, &codegen::Options::default())
        .unwrap_or_else(|err| panic!("compactc: {err:?}"));
    compile_openvaf(&openvaf, &source, &reference).expect("OpenVAF compiles the model");

    let devices = [
        ("default-n", 1.0, Vec::new()),
        ("default-p", -1.0, Vec::new()),
        ("asap7-n", 1.0, raise_eotacc(card(&cards, "nmos_rvt"))),
        ("asap7-p", -1.0, card(&cards, "pmos_rvt")),
    ];

    println!("| device | analysis | quantity | at (V, Hz or s) | compactc | openvaf | diff | allowed | max abs openvaf | result |");
    println!("|---|---|---|---|---|---|---|---|---|---|");
    let mut failures = Vec::new();

    // The nMOS card as published, without the adjustment: one load cell.
    let published = card(&cards, "nmos_rvt");
    let case = cases(1.0).swap_remove(0);
    let outcomes = [("openvaf", &reference), ("compactc", &candidate)].map(|(build, library)| {
        match run(&harness, &case, deck(&case, 1, &published), library) {
            Ok(_) => (true, format!("{build} ran")),
            Err(err) => {
                let reason = err
                    .lines()
                    .find(|line| line.contains("out of bounds"))
                    .unwrap_or(&err);
                (false, format!("{build} failed: {reason}"))
            }
        }
    });
    let loaded = outcomes.iter().all(|(ran, _)| *ran);
    println!(
        "asap7-n published card: {}; {}: {}",
        outcomes[0].1,
        outcomes[1].1,
        if loaded { "pass" } else { "FAIL" }
    );
    if !loaded {
        failures.push("asap7-n published card: did not load in both builds".to_owned());
    }

    for (device, sign, parameters) in &devices {
        require_parameters(&candidate, parameters);
        let devtype = i32::from(*sign > 0.0);
        for case in cases(*sign) {
            let deck = deck(&case, devtype, parameters);
            // Printed without the library, the only line that differs.
            if std::env::var_os("BSIMCMG_PRINT_DECKS").is_some() {
                let text = deck.render(&case.analysis, RawFormat::Binary);
                println!("{device} {}:\n{}", case.name, text.expect("renders"));
            }
            let plots = run(&harness, &case, deck.clone(), &reference)
                .map_err(|err| format!("openvaf: {err}"))
                .and_then(|expected| {
                    run(&harness, &case, deck, &candidate)
                        .map(|actual| (expected, actual))
                        .map_err(|err| format!("compactc: {err}"))
                });
            match plots {
                Ok((expected, actual)) => {
                    let failed = report(device, &case, &expected, &actual);
                    if failed > 0 {
                        failures.push(format!("{device} {}: {failed} rows", case.name));
                    }
                }
                Err(err) => {
                    println!("| {device} | {} | all | | | | | | | FAIL |", case.name);
                    failures.push(format!("{device} {}: {err}", case.name));
                }
            }
        }
    }
    println!(
        "overall: {}",
        if failures.is_empty() { "PASS" } else { "FAIL" }
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
