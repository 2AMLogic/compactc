//! The DC, AC, noise and single-device transient matrix of the BSIM-CMG
//! comparisons with OpenVAF: the declared cases, limits and report rows. Each
//! version supplies its own `.model` card.

use std::path::Path;

use compactc::osdi::Library;
use compactc_harness::{AcScale, Analysis, Compare, Deck, Harness, RawData, Tolerance};

use crate::common::cmc::validate_plot;

// The limits and grids below were committed before the matrix was first run.
// A sample passes iff |compactc - openvaf| <= abs_tol + rel_tol * |openvaf|,
// for the real and the imaginary part separately.

/// DC terminal currents, in A.
pub const DC_LIMIT: Tolerance = Tolerance::new(1e-15, 1e-6);
/// AC terminal currents per 1 V of stimulus, in A.
const AC_LIMIT: Tolerance = Tolerance::new(1e-15, 1e-6);
/// Output- and input-referred noise spectrum, in V/sqrt(Hz).
const NOISE_LIMIT: Tolerance = Tolerance::new(1e-15, 1e-6);
/// Transient terminal currents, in A.
const TRAN_LIMIT: Tolerance = Tolerance::new(1e-9, 1e-4);
pub const DC_POINTS: usize = 17;

/// Temperature and solver options of every matrix deck. Nothing sets an initial
/// condition: every analysis starts from the DC operating point.
pub const OPTIONS: [&str; 2] = [
    ".temp 27",
    ".option reltol=1e-6 abstol=1e-15 vntol=1e-9 chgtol=1e-18",
];

const CURRENTS: [&str; 4] = ["i(vd)", "i(vg)", "i(vs)", "i(ve)"];
const NOISE: [&str; 2] = ["onoise_spectrum", "inoise_spectrum"];

/// One analysis of the matrix and what a complete run of it looks like.
pub struct Case {
    pub name: &'static str,
    pub analysis: Analysis,
    pub sources: Vec<String>,
    pub quantities: &'static [&'static str],
    pub limit: Tolerance,
    pub points: usize,
}

pub fn dc_analysis(source: &str, sign: f64) -> Analysis {
    Analysis::Dc {
        source: source.to_owned(),
        start: 0.0,
        stop: 0.8 * sign,
        step: 0.05 * sign,
    }
}

/// The analyses of one polarity, `sign` being 1 for n and -1 for p.
pub fn cases(sign: f64) -> Vec<Case> {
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

/// ngspice ignores a parameter a model does not have; reject that here.
pub fn require_parameters(library: &Path, pairs: &[(String, String)]) {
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

pub fn run(harness: &Harness, case: &Case, deck: &Deck, library: &Path) -> Result<RawData, String> {
    let plot = harness
        .run(&deck.clone().pre_osdi(library), &case.analysis)
        .map_err(|err| err.to_string())?;
    validate_plot(&plot, &case.analysis, case.points, case.quantities)?;
    Ok(plot)
}

/// Prints one row per quantity and part, and returns how many rows failed.
pub fn report(device: &str, case: &Case, expected: &RawData, actual: &RawData) -> usize {
    // The comparator also rejects plots whose grids differ anywhere.
    let comparison = Compare::new(case.limit)
        .plots(expected, actual)
        .unwrap_or_else(|err| panic!("{device} {}: {err}", case.name));
    assert_eq!(comparison.signals.len(), case.quantities.len());

    let sweep = expected.sweep().expect("checked by run");
    let mut failed = 0;
    let parts: &[&str] = if matches!(case.analysis, Analysis::Ac { .. }) {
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

/// The deck of one case, without the library: `card` is the `.model` line of
/// the model `cmg` and any continuation lines.
pub fn deck(title: &str, case: &Case, card: &[String]) -> Deck {
    let mut deck = Deck::new(title);
    for line in OPTIONS
        .iter()
        .copied()
        .chain(card.iter().map(String::as_str))
    {
        deck = deck.line(line);
    }
    deck = deck.line("N1 d g s e cmg");
    for source in &case.sources {
        deck = deck.line(source.as_str());
    }
    deck.saves(case.quantities.iter().copied())
}
