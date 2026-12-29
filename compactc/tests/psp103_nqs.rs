//! PSPNQS103VA (`psp103_nqs.va`) compiled by compactc against the same source
//! compiled by OpenVAF, on the four IHP SG13G2 transistors with their RF model
//! cards.
//!
//! Ignored by default: it needs files that are not in this repository. Run it
//! with `scripts/psp103-compare.sh --nqs`. The matrix, limits and a recorded
//! run are in `docs/psp103-verification.md`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use compactc_harness::{AcScale, Analysis, Deck, Harness, Ngspice, Sample};

#[path = "common/psp103_compare.rs"]
mod compare;
use compare::*;

#[cfg(all(test, unix))]
#[path = "common/scratch.rs"]
mod scratch;

// ---------------------------------------------------------------------------
// Declared departures of the activation check, in S: the modulus of the
// difference of i(vg) for a 1 V gate excitation. Each must also exceed the
// parity bound `AC_CURRENT` allows at that sample. They apply to each library
// and each device.
// ---------------------------------------------------------------------------

/// NQS against the same RF card with only `SWNQS` set to zero.
const MIN_TOGGLE_DEPARTURE: f64 = 1e-5;
/// NQS against the matched quasi-static `rfmode=0` deck.
const MIN_QUASI_STATIC_DEPARTURE: f64 = 1e-4;
/// The sample of the activation check, Hz: the last of the AC grid.
const ACTIVATION_FREQUENCY: f64 = 1.0e11;

/// The collocation count the RF cards set at `rfmode=1`.
const STOCK_SWNQS: u32 = 5;
/// The other legal nonzero counts.
const OTHER_SWNQS: [u32; 4] = [1, 2, 3, 9];
/// The expression of the RF cards that an override replaces.
const SWNQS_EXPRESSION: &str = "'rfmode * 5.0'";

struct Device {
    name: &'static str,
    high_voltage: bool,
    pmos: bool,
    /// `(W, L, ng)`, W and L in µm.
    sizes: [(f64, f64, u32); 2],
}

impl Device {
    fn supply(&self) -> f64 {
        if self.high_voltage {
            3.3
        } else {
            1.2
        }
    }

    /// `(Vd, Vg, Vb)` magnitudes of the operating points and AC sweeps. The
    /// last is the bias of the activation check.
    fn biases(&self) -> [(f64, f64, f64); 4] {
        let vdd = self.supply();
        [
            (vdd, vdd, 0.0),
            (0.05, vdd / 2.0, 0.0),
            (vdd, vdd, -vdd / 2.0),
            (vdd / 2.0, vdd * 2.0 / 3.0, 0.0),
        ]
    }
}

const DEVICES: [Device; 4] = [
    Device {
        name: "sg13_lv_nmos",
        high_voltage: false,
        pmos: false,
        sizes: [(10.0, 0.13, 4), (10.0, 0.5, 2)],
    },
    Device {
        name: "sg13_lv_pmos",
        high_voltage: false,
        pmos: true,
        sizes: [(10.0, 0.13, 4), (10.0, 0.5, 2)],
    },
    Device {
        name: "sg13_hv_nmos",
        high_voltage: true,
        pmos: false,
        sizes: [(10.0, 0.45, 4), (10.0, 1.0, 2)],
    },
    Device {
        name: "sg13_hv_pmos",
        high_voltage: true,
        pmos: true,
        sizes: [(10.0, 0.4, 4), (10.0, 1.0, 2)],
    },
];

const TEMPERATURE: f64 = 27.0;
const CURRENTS: [&str; 4] = ["i(vd)", "i(vg)", "i(vs)", "i(vb)"];

fn gigahertz_ac() -> Analysis {
    Analysis::Ac {
        scale: AcScale::Dec,
        points: 5,
        start: 1.0e8,
        stop: ACTIVATION_FREQUENCY,
    }
}

/// The netlist of one device with its source grounded; a PMOS takes negated
/// voltages. `ac` names the node with the 1 V excitation.
fn circuit(
    run: &Run,
    device: &Device,
    (w, l, ng): (f64, f64, u32),
    rfmode: u32,
    (vd, vg, vb): (f64, f64, f64),
    ac: &str,
) -> Vec<String> {
    let sign = if device.pmos { -1.0 } else { 1.0 };
    let signed = |v: f64| if v == 0.0 { 0.0 } else { sign * v };
    let excite = |node: &str| if ac == node { " ac 1" } else { "" };
    let mut body = run.header(TEMPERATURE, STATIC_OPTIONS);
    body.push(format!("VD d 0 dc {}{}", signed(vd), excite("d")));
    body.push(format!("VG g 0 dc {}{}", signed(vg), excite("g")));
    body.push("VS s 0 dc 0".to_owned());
    body.push(format!("VB b 0 dc {}", signed(vb)));
    body.push(format!(
        "X1 d g s b {} w={w}u l={l}u ng={ng} rfmode={rfmode}",
        device.name
    ));
    body
}

fn label(device: &Device, (w, l, ng): (f64, f64, u32), swnqs: u32) -> String {
    format!("{} W={w}u L={l}u ng={ng} SWNQS={swnqs}", device.name)
}

fn bias_label(device: &Device, (vd, vg, vb): (f64, f64, f64)) -> String {
    let sign = if device.pmos { -1.0 } else { 1.0 };
    let signed = |v: f64| if v == 0.0 { 0.0 } else { sign * v };
    format!("Vd={} Vg={} Vb={}", signed(vd), signed(vg), signed(vb))
}

/// DC operating points and sweeps, AC and noise of one RF device.
fn single_device(run: &mut Run, device: &Device, size: (f64, f64, u32)) {
    let vdd = device.supply();
    let sign = if device.pmos { -1.0 } else { 1.0 };
    let id = label(device, size, STOCK_SWNQS);
    let dc = CURRENTS.map(|v| (v, DC_CURRENT));
    let ac = CURRENTS.map(|v| (v, AC_CURRENT));

    for bias in device.biases() {
        let at = bias_label(device, bias);
        let body = circuit(run, device, size, 1, bias, "");
        run.case("op", &format!("{id} op {at}"), &Analysis::Op, &body, &dc);
        for node in ["g", "d"] {
            let body = circuit(run, device, size, 1, bias, node);
            let case = format!("{id} ac on {node} {at}");
            run.case("ac", &case, &gigahertz_ac(), &body, &ac);
        }
    }

    let sweep = |source: &str| Analysis::Dc {
        source: source.to_owned(),
        start: 0.0,
        stop: sign * vdd,
        step: sign * vdd / 24.0,
    };
    for vd in [0.05, vdd] {
        let body = circuit(run, device, size, 1, (vd, 0.0, 0.0), "");
        let case = format!("{id} transfer Vd={}", sign * vd);
        run.case("dc", &case, &sweep("VG"), &body, &dc);
    }
    for vg in [vdd / 2.0, vdd] {
        let body = circuit(run, device, size, 1, (0.0, vg, 0.0), "");
        let case = format!("{id} output Vg={}", sign * vg);
        run.case("dc", &case, &sweep("VD"), &body, &dc);
    }

    let noise = Analysis::Noise {
        output: "v(out)".to_owned(),
        source: "VG".to_owned(),
        scale: AcScale::Dec,
        points: 4,
        start: 1.0,
        stop: 1.0e11,
    };
    for (vd, vg) in [(vdd, vdd), (vdd / 2.0, vdd * 2.0 / 3.0)] {
        let case = format!("{id} noise {}", bias_label(device, (vd, vg, 0.0)));
        let mut body = circuit(run, device, size, 1, (vd, vg, 0.0), "g");
        // v(out) is the drain supply current through 1 ohm, noiselessly.
        body.push("H1 out 0 VD 1".to_owned());
        run.case(
            "noise",
            &case,
            &noise,
            &body,
            &[
                ("onoise_spectrum", OUTPUT_NOISE),
                ("inoise_spectrum", INPUT_NOISE),
            ],
        );
    }
}

/// An inverter of one voltage family with 10 ps input edges. The output falls
/// and rises, so each polarity switches both on and off.
fn inverter(run: &mut Run, nmos: &Device, pmos: &Device, index: usize) {
    let vdd = nmos.supply();
    let (wn, ln, ngn) = nmos.sizes[index];
    let (wp, lp, ngp) = pmos.sizes[index];
    let step = if nmos.high_voltage { 2.0e-12 } else { 1.0e-12 };
    let step = if index == 0 { step } else { step * 4.0 };
    let stop = step * 800.0;
    let edge = 1.0e-11;
    let case = format!(
        "inverter {} W={wn}u L={ln}u / {} W={wp}u L={lp}u SWNQS={STOCK_SWNQS} Vdd={vdd}",
        nmos.name, pmos.name
    );
    let mut body = run.header(TEMPERATURE, TRAN_OPTIONS);
    body.push(format!("VDD vdd 0 {vdd}"));
    body.push(format!(
        "VIN in 0 pulse(0 {vdd} {} {edge} {edge} {})",
        stop * 0.1,
        stop * 0.4
    ));
    body.push(format!(
        "XN out in 0 0 {} w={wn}u l={ln}u ng={ngn} rfmode=1",
        nmos.name
    ));
    body.push(format!(
        "XP out in vdd vdd {} w={wp}u l={lp}u ng={ngp} rfmode=1",
        pmos.name
    ));
    body.push("CL out 0 5f".to_owned());
    // The transient's starting point, under the strict convergence check.
    run.case(
        "op",
        &format!("{case} op"),
        &Analysis::Op,
        &body,
        &[("v(out)", TRAN_VOLTAGE), ("i(vdd)", TRAN_CURRENT)],
    );
    run.case(
        "tran",
        &case,
        &Analysis::Tran { step, stop },
        &body,
        &[
            ("v(in)", TRAN_VOLTAGE),
            ("v(out)", TRAN_VOLTAGE),
            ("i(vdd)", TRAN_CURRENT),
            ("i(vin)", TRAN_CURRENT),
        ],
    );
}

/// Copies the staged model libraries to a new directory, with the collocation
/// count of every RF card replaced. The Verilog-A source is not touched.
fn override_swnqs(staged: &Path, work: &Path, swnqs: u32) -> PathBuf {
    let dir = work.join(format!("psp103-nqs-models-swnqs{swnqs}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).expect("create the override directory");
    let mut replaced = 0;
    for entry in std::fs::read_dir(staged).expect("read the staged models") {
        let entry = entry.expect("read the staged models");
        let text = std::fs::read_to_string(entry.path()).expect("read a staged model library");
        replaced += text.matches(SWNQS_EXPRESSION).count();
        let text = text.replace(SWNQS_EXPRESSION, &format!("'rfmode * {swnqs}.0'"));
        std::fs::write(dir.join(entry.file_name()), text).expect("write a derived library");
    }
    // Two lv and two hv transistor cards, and the lv clamp card.
    assert_eq!(replaced, 5, "RF cards with {SWNQS_EXPRESSION}");
    dir
}

/// Runs the full AC current comparison and gives i(vg) at the last point of
/// its grid, `ACTIVATION_FREQUENCY`.
fn gate_samples(
    run: &mut Run,
    kind: &'static str,
    case: &str,
    body: &[String],
) -> Option<[Sample; 2]> {
    let currents = CURRENTS.map(|v| (v, AC_CURRENT));
    let endpoints = run.case(kind, case, &gigahertz_ac(), body, &currents)?;
    Some(endpoints["i(vg)"])
}

fn checked_departure(run: &mut Run, case: &str, side: &str, a: Sample, b: Sample) -> Option<f64> {
    let value = (a.re - b.re).hypot(a.im - b.im);
    if !value.is_finite() {
        run.fail(case, format!("{side} i(vg) departure is not finite"));
        return None;
    }
    Some(value)
}

struct Departure {
    device: &'static str,
    side: &'static str,
    against: &'static str,
    nqs: Sample,
    other: Sample,
    minimum: f64,
    value: f64,
}

impl Departure {
    /// The declared minimum, or the parity bound at this sample if larger.
    fn required_minimum(&self) -> f64 {
        self.minimum
            .max(AC_CURRENT.bound(self.nqs.re.hypot(self.nqs.im)))
    }

    fn passes(&self) -> bool {
        self.value > self.required_minimum()
    }
}

/// At one AC sample per device: NQS against the same card with only `SWNQS`
/// zero, and against the quasi-static `rfmode=0` deck. All three runs share
/// bias, excitation and frequency grid.
fn activation(
    run: &mut Run,
    off: &Path,
    quasi_static: &[PathBuf; 2],
    departures: &mut Vec<Departure>,
) -> BTreeMap<&'static str, [Sample; 2]> {
    let mut stock = BTreeMap::new();
    for device in &DEVICES {
        let size = device.sizes[0];
        let bias = device.biases()[3];
        let at = bias_label(device, bias);
        let sample = |run: &mut Run, rfmode: u32, swnqs: u32, kind: &'static str| {
            let body = circuit(run, device, size, rfmode, bias, "g");
            let case = format!(
                "{} rfmode={rfmode} activation ac on g {at}",
                label(device, size, swnqs)
            );
            gate_samples(run, kind, &case, &body)
        };
        let nqs = sample(run, 1, STOCK_SWNQS, "ac");

        let staged = std::mem::replace(&mut run.models, off.to_owned());
        let toggled = sample(run, 1, 0, "ac");
        run.models = staged;

        // The rfmode=0 cards use PSP103VA, from the quasi-static libraries.
        let libraries = std::mem::replace(&mut run.libraries, quasi_static.clone());
        let static_ = sample(run, 0, 0, "ac quasi-static");
        run.libraries = libraries;

        let Some(nqs) = nqs else { continue };
        stock.insert(device.name, nqs);
        for (other, against, minimum) in [
            (toggled, "SWNQS=0", MIN_TOGGLE_DEPARTURE),
            (static_, "rfmode=0", MIN_QUASI_STATIC_DEPARTURE),
        ] {
            let Some(other) = other else { continue };
            let case = format!("{} activation against {against}", device.name);
            for (side, (nqs, other)) in SIDES.into_iter().zip(nqs.into_iter().zip(other)) {
                let Some(value) = checked_departure(run, &case, side, nqs, other) else {
                    continue;
                };
                let departure = Departure {
                    device: device.name,
                    side,
                    against,
                    nqs,
                    other,
                    minimum,
                    value,
                };
                if !departure.passes() {
                    run.fail(
                        &case,
                        format!(
                            "{side} departure {value:e} S must exceed {:e} S",
                            departure.required_minimum()
                        ),
                    );
                }
                departures.push(departure);
            }
        }
    }
    stock
}

/// The departure of a library's i(vg) at `ACTIVATION_FREQUENCY` from its value
/// at the stock count, which shows that an override reached the model.
struct Override {
    device: &'static str,
    side: &'static str,
    swnqs: u32,
    departure: f64,
}

/// DC operating point and high-frequency AC at the other collocation counts.
/// `stock` holds each device's samples at the stock count and the same bias.
fn collocation(
    run: &mut Run,
    work: &Path,
    stock: &BTreeMap<&str, [Sample; 2]>,
    overrides: &mut Vec<Override>,
) {
    let staged = run.models.clone();
    let dc = CURRENTS.map(|v| (v, DC_CURRENT));
    for swnqs in OTHER_SWNQS {
        run.models = override_swnqs(&staged, work, swnqs);
        for device in [&DEVICES[0], &DEVICES[3]] {
            let size = device.sizes[0];
            let bias = device.biases()[3];
            let at = bias_label(device, bias);
            let id = label(device, size, swnqs);
            let body = circuit(run, device, size, 1, bias, "");
            run.case("op", &format!("{id} op {at}"), &Analysis::Op, &body, &dc);
            let body = circuit(run, device, size, 1, bias, "g");
            let case = format!("{id} ac on g {at}");
            let samples = gate_samples(run, "ac", &case, &body);
            let (Some(samples), Some(stock)) = (samples, stock.get(device.name)) else {
                continue;
            };
            for (side, (sample, stock)) in SIDES.into_iter().zip(samples.into_iter().zip(*stock)) {
                let Some(departure) = checked_departure(run, &case, side, sample, stock) else {
                    continue;
                };
                if departure <= AC_CURRENT.bound(stock.re.hypot(stock.im)) {
                    run.fail(
                        &case,
                        format!("{side} does not depart from SWNQS={STOCK_SWNQS}: {departure:e} A"),
                    );
                }
                overrides.push(Override {
                    device: device.name,
                    side,
                    swnqs,
                    departure,
                });
            }
        }
    }
    run.models = staged;
}

fn activation_report(departures: &[Departure], overrides: &[Override]) -> (String, String) {
    let mut md = format!(
        "\n## NQS activation\n\ni(vg) for a 1 V gate excitation at {ACTIVATION_FREQUENCY:e} Hz, in A.\n\n\
         | Device | Library | Against | NQS | Other | Departure | Minimum |\n|---|---|---|---|---|---|---|\n"
    );
    let mut js = String::from(",\"activation\":[");
    for (index, d) in departures.iter().enumerate() {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {:.6e}{:+.6e}j | {:.6e}{:+.6e}j | {:.3e} | {:e} |",
            d.device,
            d.side,
            d.against,
            d.nqs.re,
            d.nqs.im,
            d.other.re,
            d.other.im,
            d.value,
            d.minimum
        );
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(
            js,
            "{comma}{{\"device\":{},\"library\":{},\"against\":{},\"frequency_hz\":{ACTIVATION_FREQUENCY:e},\
             \"nqs\":[{:e},{:e}],\"other\":[{:e},{:e}],\"departure\":{:e},\"minimum\":{:e},\"passed\":{}}}",
            json(d.device),
            json(d.side),
            json(d.against),
            d.nqs.re,
            d.nqs.im,
            d.other.re,
            d.other.im,
            d.value,
            d.minimum,
            d.passes()
        );
    }
    let _ = write!(
        md,
        "\n## Collocation overrides\n\nDeparture of i(vg) at {ACTIVATION_FREQUENCY:e} Hz from SWNQS={STOCK_SWNQS}, in A.\n\n\
         | Device | SWNQS | Library | Departure |\n|---|---|---|---|\n"
    );
    js.push_str("],\"collocation\":[");
    for (index, o) in overrides.iter().enumerate() {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {:.3e} |",
            o.device, o.swnqs, o.side, o.departure
        );
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(
            js,
            "{comma}{{\"device\":{},\"swnqs\":{},\"library\":{},\"departure\":{:e}}}",
            json(o.device),
            o.swnqs,
            json(o.side),
            o.departure
        );
    }
    js.push(']');
    (md, js)
}

#[test]
#[ignore = "needs the pinned PDK, OpenVAF and ngspice: run scripts/psp103-compare.sh --nqs"]
fn pspnqs103_compactc_matches_openvaf() {
    let work = required("PSP103_WORK");
    let openvaf = required("OPENVAF_BIN");
    let ngspice = required("NGSPICE_BIN");
    let pdk = required("PSP103_PDK");
    let cc = c_compiler();
    let source = |name: &str| pdk.join("verilog-a/psp103").join(name);
    let (nqs, nqs_time) =
        compile_both(&work, "psp103-nqs", &source("psp103_nqs.va"), &openvaf, &cc);
    // For the matched quasi-static case of the activation check.
    let (quasi_static, static_time) = compile_both(
        &work,
        "psp103-nqs-quasi-static",
        &source("psp103.va"),
        &openvaf,
        &cc,
    );

    let mut run = Run {
        harness: Harness::new(Ngspice::new(&ngspice))
            .timeout(Duration::from_secs(300))
            .strict_dc(),
        libraries: nqs.clone(),
        models: pdk.join("ngspice/models"),
        quantities: BTreeMap::new(),
        times: BTreeMap::new(),
        failures: Vec::new(),
    };
    let off = override_swnqs(&run.models, &work, 0);

    // Each library must load and give all four RF devices before the matrix
    // starts.
    for (side, library) in nqs.iter().enumerate() {
        for device in &DEVICES {
            let case = format!("{} load check for {}", SIDES[side], device.name);
            let mut deck = Deck::new(&case).pre_osdi(library);
            let size = device.sizes[0];
            for line in circuit(&run, device, size, 1, device.biases()[0], "") {
                deck = deck.line(line);
            }
            if let Err(err) = run.harness.run(&deck.saves(["i(vd)"]), &Analysis::Op) {
                run.fail(&case, err.to_string());
            }
        }
    }

    let mut departures = Vec::new();
    let mut overrides = Vec::new();
    if run.failures.is_empty() {
        for device in &DEVICES {
            for size in device.sizes {
                single_device(&mut run, device, size);
            }
            eprintln!("done: {}", device.name);
        }
        for family in DEVICES.chunks(2) {
            for index in 0..2 {
                inverter(&mut run, &family[0], &family[1], index);
            }
        }
        let stock = activation(&mut run, &off, &quasi_static, &mut departures);
        collocation(&mut run, &work, &stock, &mut overrides);
    }

    let compiled: Vec<_> = [
        ("", &nqs, nqs_time),
        (" (psp103.va)", &quasi_static, static_time),
    ]
    .into_iter()
    .flat_map(|(suffix, libraries, times)| {
        (0..2).map(move |side| Compiled {
            label: format!("{}{suffix}", SIDES[side]),
            library: libraries[side].clone(),
            time: times[side],
        })
    })
    .collect();
    let (md, js) = activation_report(&departures, &overrides);
    report(
        &work,
        &ReportNames {
            stem: "psp103-nqs-report",
            schema: "compactc.psp103-nqs-compare.v1",
        },
        &run,
        &identities(&openvaf, &ngspice, &cc),
        &compiled,
        (&md, &js),
    );

    assert!(
        run.failures.is_empty(),
        "{} failures; see {}",
        run.failures.len(),
        work.join("psp103-nqs-report.json").display()
    );
}

#[cfg(unix)]
#[test]
fn non_finite_activation_samples_leave_a_parseable_failure_report() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let scratch = scratch::Scratch::new("psp103-nqs-report");
    let expected = grid(&gigahertz_ac()).unwrap();
    let mut script = format!(
        "#!/bin/sh\ncat > \"$4\" <<'PLOT'\nPlotname: AC Analysis\nFlags: complex\n\
         No. Variables: 5\nNo. Points: {}\nVariables:\n\
         0 frequency frequency\n1 i(vd) current\n2 i(vg) current\n\
         3 i(vs) current\n4 i(vb) current\nValues:\n",
        expected.len()
    );
    for (point, frequency) in expected.iter().enumerate() {
        let gate = if point + 1 == expected.len() {
            "NaN"
        } else {
            "0"
        };
        writeln!(script, "{point}\t{frequency:e},0\n0,0\n{gate},0\n0,0\n0,0").unwrap();
    }
    script.push_str("PLOT\n");
    let simulator = scratch.write("ngspice", &script);
    fs::set_permissions(&simulator, fs::Permissions::from_mode(0o755)).unwrap();

    let libraries = SIDES.map(|side| scratch.path().join(format!("{side}.osdi")));
    let mut run = Run {
        harness: Harness::new(Ngspice::new(simulator)).strict_dc(),
        libraries: libraries.clone(),
        models: scratch.path().to_path_buf(),
        quantities: BTreeMap::new(),
        times: BTreeMap::new(),
        failures: Vec::new(),
    };
    let mut departures = Vec::new();
    let stock = activation(&mut run, scratch.path(), &libraries, &mut departures);
    assert!(stock.is_empty());
    let (md, js) = activation_report(&departures, &[]);
    report(
        scratch.path(),
        &ReportNames {
            stem: "psp103-nqs-report",
            schema: "compactc.psp103-nqs-compare.v1",
        },
        &run,
        &[],
        &[],
        (&md, &js),
    );
    let json = fs::read(scratch.path().join("psp103-nqs-report.json")).unwrap();
    let report: serde_json::Value = serde_json::from_slice(&json).unwrap();
    let failures = report["failures"].as_array().unwrap();
    assert_eq!(failures.len(), DEVICES.len() * 3 * SIDES.len());
    assert_eq!(report["failure_count"], failures.len());
    assert!(failures.iter().all(|failure| failure["reason"]
        .as_str()
        .unwrap()
        .contains("i(vg) is not finite at 1e11")));
    assert!(report["activation"].as_array().unwrap().is_empty());
}
