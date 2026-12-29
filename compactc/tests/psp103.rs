//! PSP103 compiled by compactc against the same source compiled by OpenVAF,
//! on the four quasi-static IHP SG13G2 transistors.
//!
//! Ignored by default: it needs files that are not in this repository. Run it
//! with `scripts/psp103-compare.sh`, which fetches and verifies them and sets
//! `PSP103_WORK`, `PSP103_PDK`, `OPENVAF_BIN` and `NGSPICE_BIN`. The matrix,
//! limits and a recorded run are in `docs/psp103-verification.md`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use compactc::codegen;
use compactc_harness::{
    compile_openvaf, AcScale, Analysis, Deck, Harness, Ngspice, RawData, Sample, Tolerance,
};

// ---------------------------------------------------------------------------
// The declared limits. A sample passes iff
//   |compactc - openvaf| <= abs_tol + rel_tol * |openvaf|,
// with `|.|` the modulus of the complex difference for AC. Near zero the
// absolute part governs; where both magnitudes are at most `abs_tol`, the
// point is left out of the relative statistics. A missing or non-finite
// sample fails.
// ---------------------------------------------------------------------------

/// DC terminal currents, A.
const DC_CURRENT: Tolerance = Tolerance::new(1e-15, 1e-6);
/// Complex AC terminal currents for a 1 V excitation, A.
const AC_CURRENT: Tolerance = Tolerance::new(1e-15, 1e-6);
/// Output noise: drain current noise through a 1 ohm transresistance, V/√Hz.
const OUTPUT_NOISE: Tolerance = Tolerance::new(1e-20, 1e-6);
/// Noise referred to the gate source, V/√Hz.
const INPUT_NOISE: Tolerance = Tolerance::new(1e-12, 1e-6);
/// Transient node voltages, V.
const TRAN_VOLTAGE: Tolerance = Tolerance::new(1e-3, 1e-3);
/// Transient supply current, A.
const TRAN_CURRENT: Tolerance = Tolerance::new(1e-7, 1e-2);

/// Simulator options of the DC, AC and noise decks. `abstol`, `vntol` and
/// `gmin` are the ngspice defaults: tighter values leave some sweep points of
/// the long-channel PMOS unconverged (docs/psp103-verification.md).
const STATIC_OPTIONS: &str = "tnom=27 reltol=1e-6 abstol=1e-12 vntol=1e-6 gmin=1e-12";
/// Simulator options of the transient decks.
const TRAN_OPTIONS: &str = "tnom=27 reltol=1e-5 abstol=1e-12 vntol=1e-6 chgtol=1e-16";

/// Celsius.
const TEMPERATURES: [f64; 3] = [-40.0, 27.0, 125.0];

/// The most failures shown in the human-readable summary.
const MAX_REPORTED: usize = 50;

struct Device {
    name: &'static str,
    high_voltage: bool,
    pmos: bool,
    /// `(W, L)` in µm, inside the range the PDK parameter files state.
    sizes: [(f64, f64); 3],
}

impl Device {
    fn supply(&self) -> f64 {
        if self.high_voltage {
            3.3
        } else {
            1.2
        }
    }
}

const DEVICES: [Device; 4] = [
    Device {
        name: "sg13_lv_nmos",
        high_voltage: false,
        pmos: false,
        sizes: [(0.15, 0.13), (1.0, 0.13), (10.0, 10.0)],
    },
    Device {
        name: "sg13_lv_pmos",
        high_voltage: false,
        pmos: true,
        sizes: [(0.15, 0.13), (1.0, 0.13), (10.0, 10.0)],
    },
    Device {
        name: "sg13_hv_nmos",
        high_voltage: true,
        pmos: false,
        sizes: [(0.3, 0.45), (1.0, 0.45), (10.0, 10.0)],
    },
    Device {
        name: "sg13_hv_pmos",
        high_voltage: true,
        pmos: true,
        sizes: [(0.3, 0.4), (1.0, 0.4), (10.0, 10.0)],
    },
];

/// The two libraries, reference first.
const SIDES: [&str; 2] = ["openvaf", "compactc"];

#[derive(Clone)]
struct Worst {
    value: f64,
    case: String,
    coordinate: String,
}

impl Default for Worst {
    fn default() -> Self {
        Self {
            value: 0.0,
            case: "none (all differences zero)".to_owned(),
            coordinate: "-".to_owned(),
        }
    }
}

impl Worst {
    fn offer(&mut self, value: f64, case: &str, coordinate: &str) {
        if value > self.value {
            *self = Self {
                value,
                case: case.to_owned(),
                coordinate: coordinate.to_owned(),
            };
        }
    }
}

struct Quantity {
    limit: Tolerance,
    samples: usize,
    failed: usize,
    absolute: Worst,
    relative: Worst,
}

struct Failure {
    case: String,
    reason: String,
}

struct Run {
    harness: Harness,
    libraries: [PathBuf; 2],
    models: PathBuf,
    quantities: BTreeMap<String, Quantity>,
    /// Simulation wall time and run count per analysis and side.
    times: BTreeMap<&'static str, ([Duration; 2], usize)>,
    failures: Vec<Failure>,
}

/// The sample grid an analysis must produce. An analysis without a fixed grid
/// cannot be compared point by point and is refused.
fn grid(analysis: &Analysis) -> Result<Vec<f64>, String> {
    let points = match *analysis {
        Analysis::Dc {
            start, stop, step, ..
        } => {
            let n = ((stop - start) / step).round() as usize;
            (0..=n).map(|i| start + i as f64 * step).collect()
        }
        Analysis::Ac {
            points,
            start,
            stop,
            ..
        }
        | Analysis::Noise {
            points,
            start,
            stop,
            ..
        } => {
            let n = ((stop / start).log10() * f64::from(points)).round() as usize;
            (0..=n)
                .map(|i| start * 10f64.powf(i as f64 / f64::from(points)))
                .collect()
        }
        Analysis::Tran { step, stop } => {
            let n = (stop / step).round() as usize;
            (0..=n).map(|i| i as f64 * step).collect()
        }
        Analysis::Op => Vec::new(),
        Analysis::TranUic { .. } => {
            return Err(format!(
                "{} reports the simulator's own time steps, not a fixed grid",
                analysis.card()
            ));
        }
    };
    Ok(points)
}

/// The samples of `name`, checked against the expected grid.
fn samples(plot: &RawData, name: &str, expected: &[f64]) -> Result<Vec<Sample>, String> {
    let signal = plot
        .signal(name)
        .ok_or_else(|| format!("vector {name} is missing"))?;
    if signal.samples.len() != expected.len() || signal.sweep.len() != expected.len() {
        return Err(format!(
            "{name} has {} samples, expected {}",
            signal.samples.len(),
            expected.len()
        ));
    }
    for (index, (&got, &want)) in signal.sweep.iter().zip(expected).enumerate() {
        let slack = if want == 0.0 {
            1e-15
        } else {
            1e-9 * want.abs()
        };
        if !got.is_finite() || (got - want).abs() > slack {
            return Err(format!(
                "{name} point {index} is at {got:e}, expected {want:e}"
            ));
        }
    }
    if let Some(index) = signal
        .samples
        .iter()
        .position(|s| !s.re.is_finite() || !s.im.is_finite())
    {
        return Err(format!("{name} is not finite at {:e}", signal.sweep[index]));
    }
    Ok(signal.samples)
}

impl Run {
    fn fail(&mut self, case: &str, reason: String) {
        if self.failures.len() < MAX_REPORTED {
            eprintln!("FAIL: {case}: {reason}");
        }
        self.failures.push(Failure {
            case: case.to_owned(),
            reason,
        });
    }

    /// Runs `body` with each library and compares `vectors`.
    fn case(
        &mut self,
        kind: &'static str,
        case: &str,
        analysis: &Analysis,
        body: &[String],
        vectors: &[(&str, Tolerance)],
    ) {
        let mut plots: [Option<RawData>; 2] = [None, None];
        // Alternate which library runs first, so neither is always timed cold.
        let first = self.times.get(kind).map_or(0, |t| t.1 % 2);
        for side in [first, 1 - first] {
            let mut deck = Deck::new(case).pre_osdi(&self.libraries[side]);
            for line in body {
                deck = deck.line(line);
            }
            let deck = deck.saves(vectors.iter().map(|v| v.0));
            let start = Instant::now();
            let result = self.harness.run(&deck, analysis);
            self.times.entry(kind).or_default().0[side] += start.elapsed();
            match result {
                Ok(plot) => plots[side] = Some(plot),
                Err(err) => self.fail(
                    case,
                    format!("simulation with the {} library: {err}", SIDES[side]),
                ),
            }
        }
        self.times.entry(kind).or_default().1 += 1;
        let [Some(reference), Some(candidate)] = plots else {
            return;
        };
        let expected = match grid(analysis) {
            Ok(expected) => expected,
            Err(err) => return self.fail(case, err),
        };
        for &(name, limit) in vectors {
            let pair = (
                samples(&reference, name, &expected),
                samples(&candidate, name, &expected),
            );
            let (reference, candidate) = match pair {
                (Ok(r), Ok(c)) => (r, c),
                (r, c) => {
                    for (side, result) in [r, c].into_iter().enumerate() {
                        if let Err(err) = result {
                            self.fail(case, format!("{} library: {err}", SIDES[side]));
                        }
                    }
                    continue;
                }
            };
            let key = format!("{kind} {name}");
            let quantity = self.quantities.entry(key).or_insert_with(|| Quantity {
                limit,
                samples: 0,
                failed: 0,
                absolute: Worst::default(),
                relative: Worst::default(),
            });
            let mut first_bad = None;
            let mut bad = 0;
            for ((r, c), &x) in reference.iter().zip(&candidate).zip(&expected) {
                let difference = (c.re - r.re).hypot(c.im - r.im);
                let magnitude = r.re.hypot(r.im);
                let coordinate = match analysis {
                    Analysis::Dc { source, .. } => format!("{source}={x:.4} V"),
                    Analysis::Tran { .. } => format!("t={x:.4e} s"),
                    _ => format!("f={x:.4e} Hz"),
                };
                quantity.samples += 1;
                quantity.absolute.offer(difference, case, &coordinate);
                let scale = magnitude.max(c.re.hypot(c.im));
                if scale > limit.abs_tol {
                    quantity
                        .relative
                        .offer(difference / scale, case, &coordinate);
                }
                if difference > limit.bound(magnitude) {
                    bad += 1;
                    quantity.failed += 1;
                    first_bad.get_or_insert_with(|| {
                        format!(
                            "{coordinate}: openvaf {:e}{:+e}j, compactc {:e}{:+e}j",
                            r.re, r.im, c.re, c.im
                        )
                    });
                }
            }
            if let Some(first) = first_bad {
                self.fail(
                    case,
                    format!("{name}: {bad} samples above the limit, first at {first}"),
                );
            }
        }
    }

    fn header(&self, temperature: f64, options: &str) -> Vec<String> {
        let lib = |name: &str| {
            format!(
                ".lib \"{}\" mos_tt",
                self.models.join(name).to_string_lossy()
            )
        };
        vec![
            lib("cornerMOSlv.lib"),
            lib("cornerMOShv.lib"),
            format!(".options temp={temperature} {options}"),
        ]
    }

    /// DC transfer and output sweeps, AC terminal currents and noise of one
    /// device. The source is grounded; a PMOS takes negated voltages.
    fn single_device(&mut self, device: &Device, (w, l): (f64, f64), temperature: f64) {
        let sign = if device.pmos { -1.0 } else { 1.0 };
        let vdd = device.supply();
        let signed = |v: f64| if v == 0.0 { 0.0 } else { sign * v };
        let id = format!("{} W={w}u L={l}u T={temperature}C", device.name);
        let instance = format!("X1 d g s b {} w={w}u l={l}u", device.name);
        let circuit = |run: &Self, vd: f64, vg: f64, vb: f64, ac: &str| {
            let mut body = run.header(temperature, STATIC_OPTIONS);
            let excite = |node: &str| if ac == node { " ac 1" } else { "" };
            body.push(format!("VD d 0 dc {}{}", signed(vd), excite("d")));
            body.push(format!("VG g 0 dc {}{}", signed(vg), excite("g")));
            body.push("VS s 0 dc 0".to_owned());
            body.push(format!("VB b 0 dc {}", signed(vb)));
            body.push(instance.clone());
            body
        };
        let sweep = |source: &str| Analysis::Dc {
            source: source.to_owned(),
            start: 0.0,
            stop: signed(vdd),
            step: signed(vdd / 24.0),
        };
        let dc = ["i(vd)", "i(vg)", "i(vs)", "i(vb)"].map(|v| (v, DC_CURRENT));
        // Reverse body bias: half the supply.
        let reverse = -vdd / 2.0;

        for vd in [0.05, vdd] {
            for vb in [0.0, reverse] {
                let case = format!("{id} transfer Vd={} Vb={}", signed(vd), signed(vb));
                let body = circuit(self, vd, 0.0, vb, "");
                self.case("dc", &case, &sweep("VG"), &body, &dc);
            }
        }
        for vg in [vdd / 2.0, vdd] {
            let case = format!("{id} output Vg={} Vb=0", signed(vg));
            let body = circuit(self, 0.0, vg, 0.0, "");
            self.case("dc", &case, &sweep("VD"), &body, &dc);
        }

        let ac = Analysis::Ac {
            scale: AcScale::Dec,
            points: 3,
            start: 1.0e3,
            stop: 1.0e10,
        };
        let currents = ["i(vd)", "i(vg)", "i(vs)", "i(vb)"].map(|v| (v, AC_CURRENT));
        for (vd, vg, vb) in [(vdd, vdd, 0.0), (0.05, vdd / 2.0, 0.0), (vdd, vdd, reverse)] {
            for node in ["g", "d"] {
                let case = format!(
                    "{id} ac on {node} Vd={} Vg={} Vb={}",
                    signed(vd),
                    signed(vg),
                    signed(vb)
                );
                let body = circuit(self, vd, vg, vb, node);
                self.case("ac", &case, &ac, &body, &currents);
            }
        }

        let noise = Analysis::Noise {
            output: "v(out)".to_owned(),
            source: "VG".to_owned(),
            scale: AcScale::Dec,
            points: 5,
            start: 1.0,
            stop: 1.0e9,
        };
        for (vd, vg) in [(vdd, vdd), (vdd / 2.0, vdd / 3.0)] {
            let case = format!("{id} noise Vd={} Vg={} Vb=0", signed(vd), signed(vg));
            let mut body = circuit(self, vd, vg, 0.0, "g");
            // v(out) is the drain supply current through 1 ohm, noiselessly.
            body.push("H1 out 0 VD 1".to_owned());
            self.case(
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

    /// An inverter of the NMOS and PMOS of one voltage family at their
    /// `index`th sizes, driven by one pulse.
    fn inverter(&mut self, nmos: &Device, pmos: &Device, index: usize, temperature: f64) {
        let vdd = nmos.supply();
        let (wn, ln) = nmos.sizes[index];
        let (wp, lp) = pmos.sizes[index];
        // The delay grows with L squared, so the long devices need a longer
        // window. 800 steps in each.
        let step = match (nmos.high_voltage, index) {
            (false, 2) => 2.0e-10,
            (false, _) => 5.0e-12,
            (true, 2) => 1.0e-9,
            (true, _) => 1.0e-11,
        };
        let stop = step * 800.0;
        let case = format!(
            "inverter {} W={wn}u L={ln}u / {} W={wp}u L={lp}u T={temperature}C Vdd={vdd}",
            nmos.name, pmos.name
        );
        let mut body = self.header(temperature, TRAN_OPTIONS);
        body.push(format!("VDD vdd 0 {vdd}"));
        body.push(format!(
            "VIN in 0 pulse(0 {vdd} {} {} {} {})",
            stop * 0.1,
            step * 20.0,
            step * 20.0,
            stop * 0.4
        ));
        body.push(format!("XN out in 0 0 {} w={wn}u l={ln}u", nmos.name));
        body.push(format!("XP out in vdd vdd {} w={wp}u l={lp}u", pmos.name));
        body.push("CL out 0 1f".to_owned());
        self.case(
            "tran",
            &case,
            &Analysis::Tran { step, stop },
            &body,
            &[
                ("v(in)", TRAN_VOLTAGE),
                ("v(out)", TRAN_VOLTAGE),
                ("i(vdd)", TRAN_CURRENT),
            ],
        );
    }
}

fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("{name} is not set; run scripts/psp103-compare.sh"))
}

/// The first line of output of an identification command.
fn identify(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> String {
    let output = Command::new(&program)
        .args(args)
        .output()
        .unwrap_or_else(|err| panic!("run {:?}: {err}", program.as_ref()));
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim_matches(['*', ' ']))
        .find(|line| !line.is_empty())
        .unwrap_or("unknown")
        .to_owned()
}

fn sha256(path: &Path) -> String {
    let line = identify("sha256sum", &[&path.to_string_lossy()]);
    line.split_whitespace()
        .next()
        .unwrap_or("unknown")
        .to_owned()
}

/// The value of the first `key : value` line of a `/proc` file.
fn proc_value(path: &str, key: &str) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key).then(|| value.trim().to_owned())
        })
        .unwrap_or_else(|| "unknown".to_owned())
}

fn json(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[test]
#[ignore = "needs the pinned PDK, OpenVAF and ngspice: run scripts/psp103-compare.sh"]
fn psp103_compactc_matches_openvaf() {
    let work = required("PSP103_WORK");
    let openvaf = required("OPENVAF_BIN");
    let ngspice = required("NGSPICE_BIN");
    let pdk = required("PSP103_PDK");
    let source = pdk.join("verilog-a/psp103/psp103.va");
    let compactc = Path::new(env!("CARGO_BIN_EXE_compactc"));
    let libraries = SIDES.map(|side| work.join(format!("psp103-{side}.osdi")));
    let options = codegen::Options::default();
    let cc = options
        .resolve_c_compiler()
        .expect("select compactc's C compiler");
    let cc_version = identify(&cc, &["--version"]);
    let c_flags = options.effective_c_flags().join(std::ffi::OsStr::new(" "));

    let mut compile = [Duration::ZERO; 2];
    for library in &libraries {
        let _ = std::fs::remove_file(library);
    }
    let start = Instant::now();
    compile_openvaf(&openvaf, &source, &libraries[0])
        .unwrap_or_else(|err| panic!("OpenVAF compilation of {}: {err}", source.display()));
    compile[0] = start.elapsed();
    let start = Instant::now();
    let status = Command::new(compactc)
        .arg("--cc")
        .arg(&cc)
        .arg(&source)
        .arg("-o")
        .arg(&libraries[1])
        .status()
        .expect("start compactc");
    compile[1] = start.elapsed();
    assert!(
        status.success(),
        "compactc compilation of {}: {status}",
        source.display()
    );

    let mut run = Run {
        harness: Harness::new(Ngspice::new(&ngspice))
            .timeout(Duration::from_secs(120))
            .strict_dc(),
        libraries,
        models: pdk.join("ngspice/models"),
        quantities: BTreeMap::new(),
        times: BTreeMap::new(),
        failures: Vec::new(),
    };

    // Each library must load and give all four devices before the matrix
    // starts; the harness reports a failed `pre_osdi` as an error.
    for (side, library) in run.libraries.clone().into_iter().enumerate() {
        for device in &DEVICES {
            let case = format!("{} load check for {}", SIDES[side], device.name);
            let mut deck = Deck::new(&case).pre_osdi(&library);
            for line in run.header(27.0, STATIC_OPTIONS) {
                deck = deck.line(line);
            }
            let (w, l) = device.sizes[1];
            let deck = deck
                .line("VD d 0 0.1")
                .line(format!("X1 d d 0 0 {} w={w}u l={l}u", device.name))
                .saves(["i(vd)"]);
            if let Err(err) = run.harness.run(&deck, &Analysis::Op) {
                run.fail(&case, err.to_string());
            }
        }
    }

    if run.failures.is_empty() {
        for device in &DEVICES {
            for size in device.sizes {
                for temperature in TEMPERATURES {
                    run.single_device(device, size, temperature);
                }
            }
            eprintln!("done: {}", device.name);
        }
        for family in DEVICES.chunks(2) {
            for index in 0..3 {
                for temperature in TEMPERATURES {
                    run.inverter(&family[0], &family[1], index, temperature);
                }
            }
        }
    }

    let identities = [
        (
            "openvaf",
            format!(
                "{}; --version says \"{}\"; sha256 {}",
                std::env::var("PSP103_OPENVAF_RELEASE").unwrap_or_default(),
                identify(&openvaf, &["--version"]),
                sha256(&openvaf)
            ),
        ),
        ("compactc_sha256", sha256(compactc)),
        ("cc", cc.to_string_lossy().into_owned()),
        ("cc_version", cc_version),
        ("cc_flags", c_flags.to_string_lossy().into_owned()),
        ("rustc", identify("rustc", &["--version"])),
        (
            "ngspice",
            format!(
                "{}; archive sha256 {}; configure {}; sha256 {}",
                identify(&ngspice, &["-v"]),
                std::env::var("PSP103_NGSPICE_ARCHIVE_SHA256").unwrap_or_default(),
                std::env::var("PSP103_NGSPICE_CONFIGURE").unwrap_or_default(),
                sha256(&ngspice)
            ),
        ),
        ("cpu", proc_value("/proc/cpuinfo", "model name")),
        (
            // Honours affinity and the cgroup CPU quota.
            "cpus_available",
            std::thread::available_parallelism()
                .map_or_else(|_| "unknown".to_owned(), |n| n.to_string()),
        ),
        ("memory", proc_value("/proc/meminfo", "MemTotal")),
        ("kernel", identify("uname", &["-sr"])),
        ("load_average", identify("cat", &["/proc/loadavg"])),
    ];
    report(&work, &run, &identities, compile);

    assert!(
        run.failures.is_empty(),
        "{} failures; see {}",
        run.failures.len(),
        work.join("report.json").display()
    );
}

/// Writes `report.json` and `report.md` to the work directory and prints the
/// latter.
fn report(work: &Path, run: &Run, identities: &[(&str, String)], compile: [Duration; 2]) {
    let mut md = String::from("## Identities and host\n\n");
    let mut js = String::from("{\"schema\":\"compactc.psp103-compare.v2\",\"identities\":{");
    for (index, (name, value)) in identities.iter().enumerate() {
        let _ = writeln!(md, "- {name}: {value}");
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(js, "{comma}{}:{}", json(name), json(value));
    }

    md.push_str("\n## Compilation\n\n| Compiler | Wall time (s) | Library (bytes) | Library sha256 |\n|---|---|---|---|\n");
    js.push_str("},\"compile\":{");
    for side in 0..2 {
        let library = &run.libraries[side];
        let bytes = std::fs::metadata(library).map_or(0, |m| m.len());
        let seconds = compile[side].as_secs_f64();
        let hash = sha256(library);
        let _ = writeln!(
            md,
            "| {} | {seconds:.1} | {bytes} | `{hash}` |",
            SIDES[side]
        );
        let comma = if side == 0 { "" } else { "," };
        let _ = write!(
            js,
            "{comma}{}:{{\"seconds\":{seconds},\"bytes\":{bytes},\"sha256\":{}}}",
            json(SIDES[side]),
            json(&hash)
        );
    }

    md.push_str("\n## Simulation wall time\n\nSum over runs, one ngspice process each, including model loading.\n\n| Analysis | Runs per library | openvaf (s) | compactc (s) |\n|---|---|---|---|\n");
    js.push_str("},\"simulation\":{");
    for (index, (kind, (times, runs))) in run.times.iter().enumerate() {
        let [a, b] = times.map(|t| t.as_secs_f64());
        let _ = writeln!(md, "| {kind} | {runs} | {a:.1} | {b:.1} |");
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(
            js,
            "{comma}{}:{{\"runs\":{runs},\"openvaf_seconds\":{a},\"compactc_seconds\":{b}}}",
            json(kind)
        );
    }

    md.push_str("\n## Deviations\n\nWorst relative deviation divides the absolute difference by the larger magnitude. It excludes points where both magnitudes are at most the absolute limit.\n\n| Quantity | Samples | Limit (abs, rel) | Above limit | Worst absolute | at | Worst relative | at |\n|---|---|---|---|---|---|---|---|\n");
    js.push_str("},\"quantities\":{");
    for (index, (name, q)) in run.quantities.iter().enumerate() {
        let _ = writeln!(
            md,
            "| {name} | {} | {:e}, {:e} | {} | {:.2e} | {}, {} | {:.2e} | {}, {} |",
            q.samples,
            q.limit.abs_tol,
            q.limit.rel_tol,
            q.failed,
            q.absolute.value,
            q.absolute.case,
            q.absolute.coordinate,
            q.relative.value,
            q.relative.case,
            q.relative.coordinate,
        );
        let worst = |w: &Worst| {
            format!(
                "{{\"value\":{:e},\"case\":{},\"coordinate\":{}}}",
                w.value,
                json(&w.case),
                json(&w.coordinate)
            )
        };
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(
            js,
            "{comma}{}:{{\"samples\":{},\"abs_tol\":{:e},\"rel_tol\":{:e},\"above_limit\":{},\"worst_absolute\":{},\"worst_relative\":{}}}",
            json(name),
            q.samples,
            q.limit.abs_tol,
            q.limit.rel_tol,
            q.failed,
            worst(&q.absolute),
            worst(&q.relative)
        );
    }

    js.push('}');
    append_failures(&mut md, &mut js, &run.failures);
    js.push('}');

    std::fs::write(work.join("report.md"), &md).expect("write report.md");
    std::fs::write(work.join("report.json"), js).expect("write report.json");
    println!("{md}");
}

fn append_failures(md: &mut String, js: &mut String, failures: &[Failure]) {
    let _ = writeln!(md, "\n## Failures: {}\n", failures.len());
    for failure in failures.iter().take(MAX_REPORTED) {
        let _ = writeln!(md, "- {}: {}", failure.case, failure.reason);
    }
    if failures.len() > MAX_REPORTED {
        let _ = writeln!(
            md,
            "\nShowing the first {MAX_REPORTED} failures. See report.json for the full list."
        );
    }
    let _ = write!(js, ",\"failure_count\":{},\"failures\":[", failures.len());
    for (index, failure) in failures.iter().enumerate() {
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(
            js,
            "{comma}{{\"case\":{},\"reason\":{}}}",
            json(&failure.case),
            json(&failure.reason)
        );
    }
    js.push(']');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise_plot(frequencies: &[f64]) -> RawData {
        let mut raw = format!(
            "Title: Noise grid probe\nPlotname: Noise Spectral Density Curves\nFlags: real\n\
             No. Variables: 2\nNo. Points: {}\nVariables:\n\
             \t0\tfrequency\tfrequency\n\t1\tonoise_spectrum\tvoltage-density\nValues:\n",
            frequencies.len()
        );
        for (index, frequency) in frequencies.iter().enumerate() {
            let _ = writeln!(raw, "{index}\t{frequency:e}\n\t1e-12");
        }
        RawData::parse(raw.as_bytes()).unwrap()
    }

    #[test]
    fn noise_frequency_alignment_is_local_even_on_a_wide_log_sweep() {
        let expected: Vec<_> = (0..=45).map(|i| 10f64.powf(f64::from(i) / 5.0)).collect();
        assert!(samples(&noise_plot(&expected), "onoise_spectrum", &expected).is_ok());

        let mut actual = expected.clone();
        for frequency in [0.98, 1.02] {
            actual[0] = frequency;
            let error = samples(&noise_plot(&actual), "onoise_spectrum", &expected).unwrap_err();
            assert!(error.contains("point 0"), "{error}");
        }
    }

    #[test]
    fn grid_refuses_an_analysis_on_the_simulator_time_steps() {
        let analysis = Analysis::TranUic {
            step: 1e-9,
            stop: 1e-6,
        };
        assert!(grid(&analysis).unwrap_err().contains("fixed grid"));
    }

    #[test]
    fn json_keeps_failed_cases_beyond_the_markdown_limit() {
        let mut run = Run {
            harness: Harness::new(Ngspice::new("unused")),
            libraries: [PathBuf::new(), PathBuf::new()],
            models: PathBuf::new(),
            quantities: BTreeMap::new(),
            times: BTreeMap::new(),
            failures: Vec::new(),
        };
        for index in 0..MAX_REPORTED {
            run.fail(&format!("device {index}"), "above limit".to_owned());
        }
        run.fail("late simulator case", "simulation timed out".to_owned());

        let mut md = String::new();
        let mut js = String::new();
        append_failures(&mut md, &mut js, &run.failures);
        assert_eq!(
            md.lines().filter(|line| line.starts_with("- ")).count(),
            MAX_REPORTED
        );
        assert!(!md.contains("late simulator case"));
        assert!(md.contains("See report.json"));
        assert!(js.contains("\"failure_count\":51"));
        assert_eq!(js.matches("\"case\":").count(), MAX_REPORTED + 1);
        assert!(
            js.contains("{\"case\":\"late simulator case\",\"reason\":\"simulation timed out\"}")
        );
    }
}
