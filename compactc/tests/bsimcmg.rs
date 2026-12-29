//! BSIM-CMG 107.0.0 in ngspice, compiled by compactc and by OpenVAF from the
//! same unmodified source: DC, AC, noise and single-device transient, both
//! polarities, at the shipped defaults and with the ASAP7 RVT model cards.
//!
//! The model, the reference compiler and the model cards are external
//! downloads, so the test is ignored by default. `scripts/bsimcmg.sh` fetches
//! them, checks their hashes and runs it; `docs/bsimcmg.md` describes the
//! matrix and the standalone DC smoke check.

mod common;

use std::path::{Path, PathBuf};

use common::Scratch;
use compactc::codegen;
use compactc::osdi::Library;
use compactc_harness::{
    compile_openvaf, AcScale, Analysis, Compare, Deck, Harness, Ngspice, RawData, Tolerance,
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
const DC_POINTS: usize = 17;

/// Temperature and solver options of every matrix deck. Nothing sets an initial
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
}

fn dc_analysis(source: &str, sign: f64) -> Analysis {
    Analysis::Dc {
        source: source.to_owned(),
        start: 0.0,
        stop: 0.8 * sign,
        step: 0.05 * sign,
    }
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
        analysis: dc_analysis(source, sign),
        sources: sources(
            format!("VD d 0 {}", v(drain)),
            format!("VG g 0 {}", v(gate)),
        ),
        quantities: &CURRENTS,
        limit: DC_LIMIT,
        points: DC_POINTS,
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
        },
    ]
}

/// The path an environment variable must name.
fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}; see docs/bsimcmg.md"))
}

fn compile_libraries(dir: &Path) -> (PathBuf, PathBuf) {
    let source = required("BSIMCMG_SOURCE");
    let openvaf = required("OPENVAF_BIN");
    let candidate = dir.join("compactc.osdi");
    let reference = dir.join("openvaf.osdi");
    let text = std::fs::read_to_string(&source).expect("read the model");
    let name = source.to_str().expect("a UTF-8 path");
    codegen::compile_source(name, &text, &candidate, &codegen::Options::default())
        .unwrap_or_else(|err| panic!("compactc: {err:?}"));
    compile_openvaf(&openvaf, &source, &reference).expect("OpenVAF compiles the model");
    (candidate, reference)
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

fn sweep_coordinate(analysis: &Analysis, index: usize) -> f64 {
    let index = index as f64;
    match analysis {
        Analysis::Dc { start, step, .. } => start + step * index,
        Analysis::Tran { step, .. } => step * index,
        Analysis::Ac {
            scale: AcScale::Dec,
            start,
            points,
            ..
        }
        | Analysis::Noise {
            scale: AcScale::Dec,
            start,
            points,
            ..
        } => start * 10_f64.powf(index / f64::from(*points)),
        _ => unreachable!("the BSIM-CMG checks use only DC, transient and decade sweeps"),
    }
}

fn requires_complex(analysis: &Analysis) -> bool {
    matches!(analysis, Analysis::Ac { .. })
}

/// Check one plot against the declared analysis before comparing the two builds.
fn validate_plot(
    plot: &RawData,
    analysis: &Analysis,
    points: usize,
    quantities: &[&str],
) -> Result<(), String> {
    if plot.points() != points {
        return Err(format!(
            "incomplete: {} points, expected {points}",
            plot.points()
        ));
    }
    let complex = requires_complex(analysis);
    if plot.is_complex() != complex {
        let expected = if complex { "complex" } else { "real" };
        return Err(format!("expected a {expected} plot"));
    }
    let sweep = plot.sweep().ok_or("the plot has no sweep")?;
    // Allow rounding of coordinates independently of the signal error limits.
    let grid_tolerance = Tolerance::new(0.0, 1e-9);
    for (index, &got) in sweep.iter().enumerate() {
        let expected = sweep_coordinate(analysis, index);
        if !grid_tolerance.allows(got, expected) {
            return Err(format!(
                "sweep point {index}: got {got:.12e}, expected {expected:.12e}"
            ));
        }
    }
    for name in quantities {
        let signal = plot
            .signal(name)
            .ok_or_else(|| format!("no vector {name}"))?;
        for (index, sample) in signal.samples.iter().enumerate() {
            if !sample.re.is_finite() || !sample.im.is_finite() {
                return Err(format!("{name}: non-finite sample at point {index}"));
            }
        }
    }
    Ok(())
}

fn run(harness: &Harness, case: &Case, deck: &Deck, library: &Path) -> Result<RawData, String> {
    let plot = harness
        .run(&deck.clone().pre_osdi(library), &case.analysis)
        .map_err(|err| err.to_string())?;
    validate_plot(&plot, &case.analysis, case.points, case.quantities)?;
    Ok(plot)
}

fn print_deck(harness: &Harness, device: &str, case: &Case, deck: &Deck) {
    if std::env::var_os("BSIMCMG_PRINT_DECKS").is_some() {
        let text = harness
            .render_deck(
                &deck.clone().pre_osdi("/path/to/bsimcmg.osdi"),
                &case.analysis,
            )
            .expect("renders");
        println!("{device} {}:\n{text}", case.name);
    }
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
    let parts: &[&str] = if requires_complex(&case.analysis) {
        &["re", "im"]
    } else {
        &["re"]
    };
    for name in case.quantities {
        let want = expected.signal(name).expect("checked by run");
        let got = actual.signal(name).expect("checked by run");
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
    let cards = std::fs::read_to_string(required("ASAP7_MODELCARD")).expect("read the cards");
    let harness = Harness::new(Ngspice::new(required("NGSPICE_BIN")));

    let scratch = Scratch::new("bsimcmg");
    let (candidate, reference) = compile_libraries(scratch.path());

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
    let published_deck = deck(&case, 1, &published);
    print_deck(&harness, "asap7-n published card", &case, &published_deck);
    let outcomes = [("openvaf", &reference), ("compactc", &candidate)].map(|(build, library)| {
        match run(&harness, &case, &published_deck, library) {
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
            print_deck(&harness, device, &case, &deck);
            let plots = run(&harness, &case, &deck, &reference)
                .map_err(|err| format!("openvaf: {err}"))
                .and_then(|expected| {
                    run(&harness, &case, &deck, &candidate)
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

#[test]
#[ignore = "needs external downloads; run scripts/bsimcmg-dc.sh"]
fn default_dc_sweeps_agree_with_openvaf() {
    let harness = Harness::new(Ngspice::new(required("NGSPICE_BIN")));
    let scratch = Scratch::new("bsimcmg-dc");
    let (candidate, reference) = compile_libraries(scratch.path());
    let mut failures = Vec::new();
    for (polarity, sign) in [("n", 1.0), ("p", -1.0)] {
        let devtype = i32::from(sign > 0.0);
        let quantities = ["i(vd)"];
        let deck = Deck::new("BSIM-CMG 107 default DC smoke check")
            .line(".temp 27")
            .line(format!(".model cmg bsimcmg devtype={devtype}"))
            .line("N1 d g 0 0 cmg")
            .line(format!("VD d 0 {}", 0.7 * sign))
            .line("VG g 0 0")
            .saves(quantities);
        let analysis = dc_analysis("VG", sign);
        let run = |library: &Path| {
            let plot = harness
                .run(&deck.clone().pre_osdi(library), &analysis)
                .unwrap_or_else(|err| panic!("{} {polarity}-type: {err}", library.display()));
            validate_plot(&plot, &analysis, DC_POINTS, &quantities)
                .unwrap_or_else(|err| panic!("{} {polarity}-type: {err}", library.display()));
            plot
        };
        let expected = run(&reference);
        let actual = run(&candidate);
        let comparison = Compare::new(DC_LIMIT)
            .plots(&expected, &actual)
            .expect("the plots have the same vectors and grid");
        let signal = &comparison.signals[0];
        let want = expected.signal("i(vd)").unwrap();
        let got = actual.signal("i(vd)").unwrap();
        let (worst_point, worst_relative) = want
            .samples
            .iter()
            .zip(&got.samples)
            .map(|(want, got)| (got.re - want.re).abs() / want.re.abs())
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .expect("17 points");
        println!(
            "{polarity}-type: {} points, max |a-b| = {:.3e} A, worst relative {worst_relative:.3e} at point {worst_point}",
            signal.points, signal.max_abs_diff
        );
        if !comparison.passes() {
            failures.push(format!("{polarity}-type:\n{comparison}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn synthetic_plot(case: &Case, sweep: &[f64], complex: bool, drain_imaginary: f64) -> RawData {
    use std::fmt::Write;

    let flags = if complex { "complex" } else { "real" };
    let mut raw = format!(
        "Flags: {flags}\nNo. Variables: {}\nNo. Points: {}\nVariables:\n0 sweep scale\n",
        case.quantities.len() + 1,
        sweep.len()
    );
    for (index, name) in case.quantities.iter().enumerate() {
        writeln!(raw, "{} {name} current", index + 1).unwrap();
    }
    raw.push_str("Values:\n");
    for (index, coordinate) in sweep.iter().enumerate() {
        writeln!(
            raw,
            "{index} {coordinate:.15e}{}",
            if complex { ",0" } else { "" }
        )
        .unwrap();
        for name in case.quantities {
            if complex {
                let imaginary = if *name == "i(vd)" {
                    drain_imaginary
                } else {
                    0.0
                };
                writeln!(raw, "0,{imaginary}").unwrap();
            } else {
                raw.push_str("0\n");
            }
        }
    }
    RawData::parse(raw.as_bytes()).unwrap()
}

#[test]
fn a_duplicate_transient_coordinate_fails_with_the_declared_count_and_endpoints() {
    let case = cases(1.0)
        .into_iter()
        .find(|case| case.name == "tran")
        .unwrap();
    let mut sweep: Vec<_> = (0..201).map(|index| f64::from(index) * 5e-12).collect();
    sweep[113] *= 1.0 + 1e-11;
    let validate = |sweep: &[f64]| {
        let plot = synthetic_plot(&case, sweep, false, 0.0);
        validate_plot(&plot, &case.analysis, case.points, case.quantities)
    };
    assert_eq!(validate(&sweep), Ok(()));
    sweep[113] = sweep[112];
    assert!(validate(&sweep)
        .unwrap_err()
        .starts_with("sweep point 113:"));
}

#[test]
fn ac_requires_complex_samples_on_the_declared_decade_grid() {
    let case = cases(1.0)
        .into_iter()
        .find(|case| case.name == "ac-gate")
        .unwrap();
    let mut sweep: Vec<_> = (0..41)
        .map(|index| 1e3 * 10_f64.powf(f64::from(index) * 0.2))
        .collect();
    let validate = |plot| validate_plot(plot, &case.analysis, case.points, case.quantities);
    let real = synthetic_plot(&case, &sweep, false, 0.0);
    assert_eq!(validate(&real).unwrap_err(), "expected a complex plot");

    let expected = synthetic_plot(&case, &sweep, true, 0.0);
    let actual = synthetic_plot(&case, &sweep, true, 2e-15);
    assert_eq!(validate(&expected), Ok(()));
    assert_eq!(validate(&actual), Ok(()));
    assert_eq!(report("default-n", &case, &expected, &actual), 1);

    sweep[10] = sweep[9];
    let duplicate = synthetic_plot(&case, &sweep, true, 0.0);
    assert!(validate(&duplicate)
        .unwrap_err()
        .starts_with("sweep point 10:"));
}
