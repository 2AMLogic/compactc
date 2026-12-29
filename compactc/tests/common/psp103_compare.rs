//! The comparison machinery shared by `psp103.rs` and `psp103_nqs.rs`: the
//! declared limits, running a case with both libraries, the sample checks and
//! the report.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use compactc::codegen;
use compactc_harness::{compile_openvaf, Analysis, Deck, Harness, RawData, Sample, Tolerance};

// ---------------------------------------------------------------------------
// The declared limits. A sample passes iff
//   |compactc - openvaf| <= abs_tol + rel_tol * |openvaf|,
// with `|.|` the modulus of the complex difference for AC. Near zero the
// absolute part governs; where both magnitudes are at most `abs_tol`, the
// point is left out of the relative statistics. A missing or non-finite
// sample fails.
// ---------------------------------------------------------------------------

/// DC terminal currents, A.
pub const DC_CURRENT: Tolerance = Tolerance::new(1e-15, 1e-6);
/// Complex AC terminal currents for a 1 V excitation, A.
pub const AC_CURRENT: Tolerance = Tolerance::new(1e-15, 1e-6);
/// Output noise: drain current noise through a 1 ohm transresistance, V/√Hz.
pub const OUTPUT_NOISE: Tolerance = Tolerance::new(1e-20, 1e-6);
/// Noise referred to the gate source, V/√Hz.
pub const INPUT_NOISE: Tolerance = Tolerance::new(1e-12, 1e-6);
/// Transient node voltages, V.
pub const TRAN_VOLTAGE: Tolerance = Tolerance::new(1e-3, 1e-3);
/// Transient supply current, A.
pub const TRAN_CURRENT: Tolerance = Tolerance::new(1e-7, 1e-2);

/// Simulator options of the DC, AC and noise decks. `abstol`, `vntol` and
/// `gmin` are the ngspice defaults: tighter values leave some sweep points of
/// the long-channel PMOS unconverged (docs/psp103-verification.md).
pub const STATIC_OPTIONS: &str = "tnom=27 reltol=1e-6 abstol=1e-12 vntol=1e-6 gmin=1e-12";
/// Simulator options of the transient decks.
pub const TRAN_OPTIONS: &str = "tnom=27 reltol=1e-5 abstol=1e-12 vntol=1e-6 chgtol=1e-16";

/// The two libraries, reference first.
pub const SIDES: [&str; 2] = ["openvaf", "compactc"];

/// The most failures shown in the human-readable summary.
pub const MAX_REPORTED: usize = 50;

#[derive(Clone)]
pub struct Worst {
    pub value: f64,
    pub case: String,
    pub coordinate: String,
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

pub struct Quantity {
    pub limit: Tolerance,
    pub samples: usize,
    pub failed: usize,
    pub absolute: Worst,
    pub relative: Worst,
}

pub struct Failure {
    pub case: String,
    pub reason: String,
}

pub struct Run {
    pub harness: Harness,
    pub libraries: [PathBuf; 2],
    pub models: PathBuf,
    pub quantities: BTreeMap<String, Quantity>,
    /// Simulation wall time and run count per analysis and side.
    pub times: BTreeMap<&'static str, ([Duration; 2], usize)>,
    pub failures: Vec<Failure>,
}

/// The sample grid an analysis must produce. An analysis without a fixed grid
/// cannot be compared point by point and is refused.
pub fn grid(analysis: &Analysis) -> Result<Vec<f64>, String> {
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
        // One point, which has no sweep vector.
        Analysis::Op => vec![0.0],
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
pub fn samples(plot: &RawData, name: &str, expected: &[f64]) -> Result<Vec<Sample>, String> {
    let signal = plot
        .signal(name)
        .ok_or_else(|| format!("vector {name} is missing"))?;
    // An operating point has no sweep vector.
    let sweep = if plot.sweep_variable().is_none() && expected == [0.0] {
        vec![0.0]
    } else {
        signal.sweep
    };
    if signal.samples.len() != expected.len() || sweep.len() != expected.len() {
        return Err(format!(
            "{name} has {} samples, expected {}",
            signal.samples.len(),
            expected.len()
        ));
    }
    for (index, (&got, &want)) in sweep.iter().zip(expected).enumerate() {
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
        .position(|s| !s.re.hypot(s.im).is_finite())
    {
        return Err(format!("{name} is not finite at {:e}", sweep[index]));
    }
    Ok(signal.samples)
}

impl Run {
    pub fn fail(&mut self, case: &str, reason: String) {
        if self.failures.len() < MAX_REPORTED {
            eprintln!("FAIL: {case}: {reason}");
        }
        self.failures.push(Failure {
            case: case.to_owned(),
            reason,
        });
    }

    /// Runs `body` with each library and compares `vectors`. If the case
    /// passes, returns the last sample of each vector, reference first.
    pub fn case<'a>(
        &mut self,
        kind: &'static str,
        case: &str,
        analysis: &Analysis,
        body: &[String],
        vectors: &[(&'a str, Tolerance)],
    ) -> Option<BTreeMap<&'a str, [Sample; 2]>> {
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
        let [Some(reference_plot), Some(candidate_plot)] = plots else {
            return None;
        };
        let expected = match grid(analysis) {
            Ok(expected) => expected,
            Err(err) => {
                self.fail(case, err);
                return None;
            }
        };
        let failures_before_comparison = self.failures.len();
        let mut endpoints = BTreeMap::new();
        for &(name, limit) in vectors {
            let pair = (
                samples(&reference_plot, name, &expected),
                samples(&candidate_plot, name, &expected),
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
                    Analysis::Op => "op".to_owned(),
                    _ => format!("f={x:.4e} Hz"),
                };
                quantity.samples += 1;
                if difference.is_finite() {
                    quantity.absolute.offer(difference, case, &coordinate);
                    let scale = magnitude.max(c.re.hypot(c.im));
                    if scale > limit.abs_tol {
                        quantity
                            .relative
                            .offer(difference / scale, case, &coordinate);
                    }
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
            if let (Some(&r), Some(&c)) = (reference.last(), candidate.last()) {
                endpoints.insert(name, [r, c]);
            }
        }
        (self.failures.len() == failures_before_comparison).then_some(endpoints)
    }

    pub fn header(&self, temperature: f64, options: &str) -> Vec<String> {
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
}

pub fn required(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("{name} is not set; run scripts/psp103-compare.sh"))
}

/// The first line of output of an identification command.
pub fn identify(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> String {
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

pub fn sha256(path: &Path) -> String {
    let line = identify("sha256sum", &[&path.to_string_lossy()]);
    line.split_whitespace()
        .next()
        .unwrap_or("unknown")
        .to_owned()
}

/// Where a report goes and what it declares itself to be.
pub struct ReportNames {
    pub stem: &'static str,
    pub schema: &'static str,
}

/// One compiled library, for the report.
pub struct Compiled {
    pub label: String,
    pub library: PathBuf,
    pub time: Duration,
}

/// compactc's host C compiler, as the report records it.
pub struct CCompiler {
    pub program: std::ffi::OsString,
    pub version: String,
    pub flags: String,
}

pub fn c_compiler() -> CCompiler {
    let options = codegen::Options::default();
    let program = options
        .resolve_c_compiler()
        .expect("select compactc's C compiler");
    CCompiler {
        version: identify(&program, &["--version"]),
        flags: options
            .effective_c_flags()
            .join(std::ffi::OsStr::new(" "))
            .to_string_lossy()
            .into_owned(),
        program,
    }
}

/// Compiles `source` with both compilers to `<work>/<stem>-<side>.osdi`.
pub fn compile_both(
    work: &Path,
    stem: &str,
    source: &Path,
    openvaf: &Path,
    cc: &CCompiler,
) -> ([PathBuf; 2], [Duration; 2]) {
    let libraries = SIDES.map(|side| work.join(format!("{stem}-{side}.osdi")));
    let mut compile = [Duration::ZERO; 2];
    for library in &libraries {
        let _ = std::fs::remove_file(library);
    }
    let start = Instant::now();
    compile_openvaf(openvaf, source, &libraries[0])
        .unwrap_or_else(|err| panic!("OpenVAF compilation of {}: {err}", source.display()));
    compile[0] = start.elapsed();
    let start = Instant::now();
    let status = Command::new(env!("CARGO_BIN_EXE_compactc"))
        .arg("--cc")
        .arg(&cc.program)
        .arg(source)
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
    (libraries, compile)
}

/// The tools and host a run used.
pub fn identities(openvaf: &Path, ngspice: &Path, cc: &CCompiler) -> Vec<(&'static str, String)> {
    vec![
        (
            "openvaf",
            format!(
                "{}; --version says \"{}\"; sha256 {}",
                std::env::var("PSP103_OPENVAF_RELEASE").unwrap_or_default(),
                identify(openvaf, &["--version"]),
                sha256(openvaf)
            ),
        ),
        (
            "compactc_sha256",
            sha256(Path::new(env!("CARGO_BIN_EXE_compactc"))),
        ),
        ("cc", cc.program.to_string_lossy().into_owned()),
        ("cc_version", cc.version.clone()),
        ("cc_flags", cc.flags.clone()),
        ("rustc", identify("rustc", &["--version"])),
        (
            "ngspice",
            format!(
                "{}; archive sha256 {}; configure {}; sha256 {}",
                identify(ngspice, &["-v"]),
                std::env::var("PSP103_NGSPICE_ARCHIVE_SHA256").unwrap_or_default(),
                std::env::var("PSP103_NGSPICE_CONFIGURE").unwrap_or_default(),
                sha256(ngspice)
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
    ]
}

/// The value of the first `key : value` line of a `/proc` file.
pub fn proc_value(path: &str, key: &str) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key).then(|| value.trim().to_owned())
        })
        .unwrap_or_else(|| "unknown".to_owned())
}

pub fn json(text: &str) -> String {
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

/// Writes `<stem>.json` and `<stem>.md` to the work directory and prints the
/// latter. `extra` is appended Markdown and `,"key":value` JSON.
pub fn report(
    work: &Path,
    names: &ReportNames,
    run: &Run,
    identities: &[(&str, String)],
    compiled: &[Compiled],
    extra: (&str, &str),
) {
    let mut md = String::from("## Identities and host\n\n");
    let mut js = format!("{{\"schema\":{},\"identities\":{{", json(names.schema));
    for (index, (name, value)) in identities.iter().enumerate() {
        let _ = writeln!(md, "- {name}: {value}");
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(js, "{comma}{}:{}", json(name), json(value));
    }

    md.push_str("\n## Compilation\n\n| Compiler | Wall time (s) | Library (bytes) | Library sha256 |\n|---|---|---|---|\n");
    js.push_str("},\"compile\":{");
    for (index, compiled) in compiled.iter().enumerate() {
        let library = &compiled.library;
        let bytes = std::fs::metadata(library).map_or(0, |m| m.len());
        let seconds = compiled.time.as_secs_f64();
        let hash = sha256(library);
        let _ = writeln!(
            md,
            "| {} | {seconds:.1} | {bytes} | `{hash}` |",
            compiled.label
        );
        let comma = if index == 0 { "" } else { "," };
        let _ = write!(
            js,
            "{comma}{}:{{\"seconds\":{seconds},\"bytes\":{bytes},\"sha256\":{}}}",
            json(&compiled.label),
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
    md.push_str(extra.0);
    js.push_str(extra.1);
    append_failures(&mut md, &mut js, &run.failures);
    js.push('}');

    std::fs::write(work.join(format!("{}.md", names.stem)), &md).expect("write the report");
    std::fs::write(work.join(format!("{}.json", names.stem)), js).expect("write the report");
    println!("{md}");
}

pub fn append_failures(md: &mut String, js: &mut String, failures: &[Failure]) {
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
