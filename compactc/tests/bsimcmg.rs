//! BSIM-CMG 107.0.0 in ngspice, compiled by compactc and by OpenVAF from the
//! same unmodified source: DC, AC, noise and single-device transient, both
//! polarities, at the shipped defaults and with the ASAP7 RVT model cards.
//!
//! The model, the reference compiler and the model cards are external
//! downloads, so the test is ignored by default. `scripts/bsimcmg.sh` fetches
//! them, checks their hashes and runs it; `docs/bsimcmg.md` describes the
//! matrix and the standalone DC smoke check.

#[path = "common/cmc.rs"]
mod cmc;
mod common;
#[path = "common/bsimcmg_matrix.rs"]
mod matrix;

use std::path::{Path, PathBuf};

use cmc::{compile_libraries, validate_plot};
use common::Scratch;
use compactc_harness::{Compare, Deck, Harness, Ngspice, RawData};
use matrix::{cases, dc_analysis, report, require_parameters, run, Case, DC_LIMIT, DC_POINTS};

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

/// The deck of one case, without the library.
fn deck(case: &Case, devtype: i32, parameters: &[(String, String)]) -> Deck {
    let mut card = vec![format!(".model cmg bsimcmg devtype={devtype}")];
    card.extend(parameters.iter().map(|(n, v)| format!("+ {n}={v}")));
    matrix::deck(&format!("BSIM-CMG 107 {}", case.name), case, &card)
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

#[test]
#[ignore = "needs external downloads; run scripts/bsimcmg.sh"]
fn compactc_agrees_with_openvaf() {
    let cards = std::fs::read_to_string(required("ASAP7_MODELCARD")).expect("read the cards");
    let harness = Harness::new(Ngspice::new(required("NGSPICE_BIN")));

    let scratch = Scratch::new("bsimcmg");
    let (candidate, reference) = compile_libraries(
        scratch.path(),
        &required("BSIMCMG_SOURCE"),
        &required("OPENVAF_BIN"),
    );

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
    let (candidate, reference) = compile_libraries(
        scratch.path(),
        &required("BSIMCMG_SOURCE"),
        &required("OPENVAF_BIN"),
    );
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
