//! Compare the experimental symbols with independent scalar Device instances.
//! Access to the completed OSDI setup buffers stays local to this test.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::time::{Duration, Instant};

use super::Device;
use crate::codegen::{self, Options};
use crate::osdi::{Descriptor, Library, OsdiDescriptor, OsdiSimParas};
use crate::scratch::Scratch;

type Pack = unsafe extern "C" fn(usize, usize, *mut f64, *const c_void, *const c_void);
type Eval =
    unsafe extern "C" fn(usize, *const f64, *const f64, *const OsdiSimParas, *mut f64) -> u32;

#[repr(C)]
struct Workload {
    n: usize,
    setup: *const f64,
    bias: *const f64,
    dst: *mut f64,
    instances: *const *mut c_void,
    models: *const *mut c_void,
}

#[derive(Default)]
#[repr(C)]
struct CheckedEval {
    status: u32,
    invalid: bool,
    div_by_zero: bool,
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/osdi/{name}.va"))
}

// Compile the measurement driver once against the emitted OSDI types. It
// calls the scalar and batch libraries through pointers supplied at run time.
struct Driver {
    _library: libloading::Library,
    checked_batch: unsafe extern "C" fn(Eval, &Workload, &mut CheckedEval) -> i32,
    checked_scalar: unsafe extern "C" fn(&OsdiDescriptor, &Workload, &mut CheckedEval) -> i32,
    connect: unsafe extern "C" fn(&OsdiDescriptor, &Workload),
    scalar: unsafe extern "C" fn(&OsdiDescriptor, &Workload, usize) -> u32,
    batch: unsafe extern "C" fn(Eval, &Workload, usize) -> u32,
}

impl Driver {
    fn compile(dir: &Scratch, options: &Options) -> Self {
        let declarations = codegen::c_source(&fixture("resistor"), options).unwrap();
        let source = dir.write(
            "driver.c",
            &(declarations + include_str!("../../../tests/fixtures/batch_driver.c")),
        );
        let path = dir.path().join("driver.so");
        let run = Command::new(options.resolve_c_compiler().unwrap())
            .arg(&source)
            .args(options.effective_c_flags())
            .arg("-o")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        // SAFETY: these are the named entry points of our just-built driver.
        unsafe {
            let lib = libloading::Library::new(path).unwrap();
            Self {
                checked_batch: *lib.get(b"checked_batch").unwrap(),
                checked_scalar: *lib.get(b"checked_scalar").unwrap(),
                connect: *lib.get(b"connect_matrix").unwrap(),
                scalar: *lib.get(b"repeat_scalar").unwrap(),
                batch: *lib.get(b"repeat_batch").unwrap(),
                _library: lib,
            }
        }
    }
}

struct Lane {
    kelvin: f64,
    model: Vec<(&'static str, f64)>,
    instance: Vec<(&'static str, f64)>,
    bias: Vec<f64>,
}

impl Lane {
    fn new(name: &str, key: usize) -> Self {
        let x = (key % 127) as f64;
        let mut lane = Lane {
            kelvin: 285.0 + (key % 55) as f64,
            model: vec![],
            instance: vec![("m", 1.0 + x / 100.0)],
            bias: vec![],
        };
        match name {
            "resistor" => {
                lane.model.push(("r", 700.0 + 3.0 * x));
                lane.bias = vec![0.015 * x - 0.15, 0.002 * x];
                if key == 0 {
                    lane.bias = vec![-0.0, 0.0];
                }
            }
            "diode" => {
                lane.model = vec![
                    ("is", 1e-14 * (1.0 + x / 100.0)),
                    ("cjo", 2e-12),
                    ("tt", 3e-10),
                ];
                lane.instance.push(("rs", 0.8 + x / 20.0));
                // a, c, mid. phi = 0.7; adjacent lanes select opposite arms.
                let junction = if key.is_multiple_of(2) {
                    0.3 - x / 300.0
                } else {
                    0.75 + x / 1000.0
                };
                lane.bias = vec![junction + 0.11, 0.01, junction + 0.01];
            }
            "mosfet" | "ekv26" => {
                lane.instance.extend([
                    ("w", (5.0 + x / 10.0) * 1e-6),
                    ("l", (1.0 + x / 200.0) * 1e-6),
                ]);
                lane.model.push(("vto", 0.42 + x / 5000.0));
                if name == "mosfet" {
                    lane.model.extend([
                        ("cgso", 2e-10),
                        ("cgdo", 3e-10),
                        ("cgbo", 1e-10),
                        ("gamma", 0.4),
                    ]);
                }
                lane.bias = vec![0.9 - x / 110.0, 0.2 + (key % 11) as f64 / 8.0, 0.05, -0.4];
            }
            "initialized_resistor" => {
                lane.instance.push(("p", 0.002 + x / 1000.0));
                lane.bias = vec![0.8, 0.02 * x];
            }
            _ => unreachable!(),
        }
        lane
    }

    fn device<'a>(&self, d: Descriptor<'a>) -> Device<'a> {
        Device::setup(d, self.kelvin, &self.model, &self.instance).unwrap()
    }
}

struct Kernel {
    library: Library,
    _symbols: libloading::Library,
    fields: usize,
    pack: Pack,
    eval: Eval,
}

impl Kernel {
    fn compile(name: &str, dir: &Scratch) -> Self {
        let path = dir.path().join(format!("{name}-batch.osdi"));
        codegen::compile(
            &fixture(name),
            &path,
            &Options {
                experimental_batch: true,
                ..Options::default()
            },
        )
        .unwrap();
        let library = Library::open(&path).unwrap();
        // SAFETY: compactc emitted these signatures for descriptor 0.
        unsafe {
            let symbols = libloading::Library::new(&path).unwrap();
            let fields = symbols
                .get::<unsafe extern "C" fn() -> usize>(b"compactc_batch_0_fields")
                .unwrap()();
            Self {
                library,
                fields,
                pack: *symbols.get(b"compactc_batch_0_pack").unwrap(),
                eval: *symbols.get(b"compactc_batch_0_eval").unwrap(),
                _symbols: symbols,
            }
        }
    }
}

fn compare(name: &str, n: usize, expected: &[f64], actual: &[f64]) {
    assert_eq!(expected.len(), actual.len());
    for (i, (&want, &got)) in expected.iter().zip(actual).enumerate() {
        let matches = if name == "resistor" {
            want.to_bits() == got.to_bits()
        } else {
            (want - got).abs() <= 1e-24 + 1e-12 * want.abs()
        };
        assert!(
            want.is_finite() && got.is_finite() && matches,
            "{name}, N={n}, lane {}, column {}: expected {want:e}, got {got:e}",
            i % n,
            i / n
        );
    }
}

fn run_lanes(
    name: &str,
    n: usize,
    d: Descriptor<'_>,
    kernel: &Kernel,
    driver: &Driver,
    measure: bool,
) {
    let nodes = d.nodes().len();
    let entries = d.jacobian_entries().len();
    let mut bias = vec![0.0; n * nodes];
    let mut setup = vec![0.0; n * kernel.fields];
    let mut expected = vec![0.0; 2 * n * (nodes + entries)];
    let mut scalars = Vec::new();
    for lane in 0..n {
        // Repeat the first complete input in the last position, including tails.
        let input = Lane::new(name, if lane + 1 == n { 0 } else { lane });
        let mut scalar = input.device(d);
        assert!(scalar.unknowns().iter().copied().eq(0..nodes));
        let mut point = scalar.evaluate(&input.bias).unwrap();
        let rows = point.residuals().unwrap();
        let jac = point.jacobian_entries(1.0).unwrap();
        for (col, value) in rows
            .iter()
            .map(|v| v.resistive)
            .chain(rows.iter().map(|v| v.reactive))
            .chain(jac.iter().map(|v| v.resistive))
            .chain(jac.iter().map(|v| v.reactive))
            .enumerate()
        {
            expected[col * n + lane] = value;
        }
        scalars.push(scalar);
        for (col, v) in input.bias.iter().enumerate() {
            bias[col * n + lane] = *v;
        }
        let mut source = input.device(kernel.library.descriptor(0).unwrap());
        // SAFETY: both setup buffers belong to this kernel, and the column
        // storage covers every field and lane reported by the generated ABI.
        unsafe {
            (kernel.pack)(
                n,
                lane,
                setup.as_mut_ptr(),
                source.instance_ptr(),
                source.model_ptr(),
            );
        }
    }
    let instances: Vec<_> = scalars.iter_mut().map(Device::instance_ptr).collect();
    let models: Vec<_> = scalars.iter_mut().map(Device::model_ptr).collect();
    let mut output = vec![f64::NAN; expected.len()];
    let w = Workload {
        n,
        setup: setup.as_ptr(),
        bias: bias.as_ptr(),
        dst: output.as_mut_ptr(),
        instances: instances.as_ptr(),
        models: models.as_ptr(),
    };
    let mut scalar_output = vec![f64::NAN; expected.len()];
    let scalar_work = Workload {
        dst: scalar_output.as_mut_ptr(),
        ..w
    };
    let mut scalar = CheckedEval::default();
    let mut batch = CheckedEval::default();
    // SAFETY: the devices and both output buffers stay alive across the calls.
    // The scalar Jacobian loads point into scalar_output after connect.
    unsafe {
        (driver.connect)(d.raw(), &scalar_work);
        assert_eq!(
            (driver.checked_scalar)(d.raw(), &scalar_work, &mut scalar),
            0,
            "{name} N={n}: clearing scalar exceptions"
        );
        assert_eq!(
            (driver.checked_batch)(kernel.eval, &w, &mut batch),
            0,
            "{name} N={n}: clearing batch exceptions"
        );
    }
    for (path, result) in [("scalar", &scalar), ("batch", &batch)] {
        assert_eq!(result.status, 0, "{name} N={n}, {path}");
        assert!(!result.invalid, "{name} N={n}, {path}: FE_INVALID");
    }
    // The mixed-bias diode must leave both flags clear. EKV's guarded
    // divisions can raise FE_DIVBYZERO in the shared evaluator when the
    // C compiler speculates across a guard. A batch-only flag fails parity.
    assert_eq!(
        batch.div_by_zero, scalar.div_by_zero,
        "{name} N={n}: FE_DIVBYZERO differs between batch and scalar"
    );
    if name == "diode" {
        assert!(!batch.div_by_zero, "{name} N={n}: FE_DIVBYZERO");
    }
    if batch.div_by_zero {
        println!("{name} N={n}: FE_DIVBYZERO in both scalar and batch");
    }
    compare(name, n, &expected, &scalar_output);
    compare(name, n, &expected, &output);
    for column in output.chunks_exact(n) {
        assert_eq!(column[0].to_bits(), column[n - 1].to_bits(), "{name} N={n}");
    }
    if matches!(name, "diode" | "mosfet") {
        assert!(output[n * nodes..2 * n * nodes].iter().any(|&v| v != 0.0));
        assert!(output[n * (2 * nodes + entries)..]
            .iter()
            .any(|&v| v != 0.0));
    }

    if measure {
        // SAFETY: both closures reuse the live, wired workloads above.
        let scalar = |repeats| unsafe { (driver.scalar)(d.raw(), &scalar_work, repeats) };
        let batch = |repeats| unsafe { (driver.batch)(kernel.eval, &w, repeats) };
        benchmark(name, n, scalar, batch);
    }
}

fn benchmark(name: &str, n: usize, scalar: impl Fn(usize) -> u32, batch: impl Fn(usize) -> u32) {
    let repeats = 1_000_000_usize.div_ceil(n);
    let sample = |run: &dyn Fn(usize) -> u32| {
        let start = Instant::now();
        let flags = run(repeats);
        let time = start.elapsed();
        assert_eq!(flags, 0);
        time
    };
    let mut scalar_times = [Duration::ZERO; 5];
    let mut batch_times = scalar_times;
    for i in 0..5 {
        if i % 2 == 0 {
            scalar_times[i] = sample(&scalar);
            batch_times[i] = sample(&batch);
        } else {
            batch_times[i] = sample(&batch);
            scalar_times[i] = sample(&scalar);
        }
    }
    scalar_times.sort();
    batch_times.sort();
    let count = (n * repeats) as f64;
    println!(
        "throughput {name} N={n} scalar={:.0} batch={:.0} instances/s",
        count / scalar_times[2].as_secs_f64(),
        count / batch_times[2].as_secs_f64()
    );
}

#[test]
fn batch_matches_scalar() {
    let options = Options::default();
    let dir = Scratch::new("batch");
    let driver = Driver::compile(&dir, &options);
    let measure = std::env::var("COMPACTC_BATCH_BENCH").as_deref() == Ok("1");
    for name in [
        "resistor",
        "diode",
        "mosfet",
        "ekv26",
        "initialized_resistor",
    ] {
        let path = dir.path().join(format!("{name}.osdi"));
        codegen::compile(&fixture(name), &path, &options).unwrap();
        let scalar = Library::open(&path).unwrap();
        let kernel = Kernel::compile(name, &dir);
        // SAFETY: no setup or data pointer is accessed for an empty batch.
        assert_eq!(
            unsafe { (kernel.eval)(0, ptr::null(), ptr::null(), ptr::null(), ptr::null_mut()) },
            0
        );
        for n in [1, 7, 8, 1000] {
            run_lanes(
                name,
                n,
                scalar.descriptor(0).unwrap(),
                &kernel,
                &driver,
                measure && name != "initialized_resistor",
            );
        }
    }
}

#[test]
fn unsupported_batch_features_have_located_diagnostics() {
    let dir = Scratch::new("batch-reject");
    let output = dir.path().join("model.osdi");
    for (name, feature) in [
        ("limited_diode", "$limit"),
        ("noisy_resistor", "noise source white_noise"),
        ("reporter", "simulator message task $strobe"),
    ] {
        let path = fixture(name);
        codegen::compile(&path, &output, &Options::default()).unwrap();
        let message = codegen::compile(
            &path,
            &output,
            &Options {
                experimental_batch: true,
                ..Options::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            message.contains(&format!("{name}.va:")) && message.contains(feature),
            "{message}"
        );
    }
}
