//! Compiles models to OSDI v0.3 libraries with the host C toolchain, loads
//! them with `Library`, and checks what they do through `Device`: the
//! metadata of their descriptors, their parameters as the setup routines
//! apply them, the values their declarations and `analog initial` blocks give
//! each instance once at setup, and their residuals and Jacobians against
//! closed forms the test computes on its own.

mod common;

use std::cell::{Cell, RefCell};
use std::ffi::{c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{fn_addr_eq, null_mut};
use std::sync::OnceLock;

use common::{place, table_power, Scratch};
use compactc::codegen::{self, Compiled, Error, Options};
use compactc::osdi::{
    access_flag, calc, eval_ret, init_error, jacobian_entry, log, param, Descriptor, Device,
    EvalError, Library, LimitCallback, OsdiInitInfo, OsdiNodePair, OsdiSimInfo, OsdiSimParas, Part,
    SetupError, Tolerance, Values, Version, NO_OFFSET,
};

const RESISTOR: &str = include_str!("fixtures/osdi/resistor.va");
const INITIALIZED_RESISTOR: &str = include_str!("fixtures/osdi/initialized_resistor.va");
const DECLARED_RESISTOR: &str = include_str!("fixtures/osdi/declared_resistor.va");
const GMIN_RESISTOR: &str = include_str!("fixtures/osdi/gmin_resistor.va");
const REPORTER: &str = include_str!("fixtures/osdi/reporter.va");
const CAPACITOR: &str = include_str!("fixtures/analog/capacitor.va");
const DIODE: &str = include_str!("fixtures/osdi/diode.va");
const NOISY_RESISTOR: &str = include_str!("fixtures/osdi/noisy_resistor.va");
const NOISY_DIODE: &str = include_str!("fixtures/osdi/noisy_diode.va");
const MIXED_NOISE: &str = include_str!("fixtures/osdi/mixed_noise.va");
const TABLE_RESISTOR: &str = include_str!("fixtures/osdi/table_resistor.va");
const MOSFET: &str = include_str!("fixtures/osdi/mosfet.va");
const EKV: &str = include_str!("fixtures/osdi/ekv26.va");
const DDX_DIODE: &str = include_str!("fixtures/osdi/ddx_diode.va");
const DDX_PROBES: &str = include_str!("fixtures/osdi/ddx_probes.va");
const LIMITED_DIODE: &str = include_str!("fixtures/osdi/limited_diode.va");
const UNLIMITED_DIODE: &str = include_str!("fixtures/osdi/unlimited_diode.va");

/// The analytical tolerance of the tests: a residual or an entry of the
/// loaded library agrees with the closed form to within this relative error.
const ANALYTICAL: f64 = 1e-12;

/// The finite-difference tolerance of the `ddx` tests: `check_jacobian`
/// accepts the stamp within `absolute + relative * magnitude` of the slope
/// it measures with a step of order eps^(1/3).
const FINITE: Tolerance = Tolerance {
    absolute: 1e-15,
    relative: 1e-6,
};

/// A value no callback of the library computes, to fill a destination
/// with before a callback that must write nothing runs.
const SENTINEL: f64 = -6.02e23;

/// The Boltzmann constant, in J/K: `P_K` of `constants.vams`, exact in the
/// SI, as `compactc::ad` evaluates `$vt` with it.
const P_K: f64 = 1.380649e-23;

/// The elementary charge, in C: `P_Q` of `constants.vams`, exact in the SI.
const P_Q: f64 = 1.602176634e-19;

/// The libraries of the fixtures, compiled once for this test binary.
struct Libraries {
    // Keeps the directory alive.
    _scratch: Scratch,
    resistor: PathBuf,
    initialized_resistor: PathBuf,
    declared_resistor: PathBuf,
    capacitor: PathBuf,
    diode: PathBuf,
    noisy_resistor: PathBuf,
    noisy_diode: PathBuf,
    mosfet: PathBuf,
}

fn libraries() -> &'static Libraries {
    static LIBRARIES: OnceLock<Libraries> = OnceLock::new();
    LIBRARIES.get_or_init(|| {
        let scratch = Scratch::new("codegen");
        let compile = |name: &str, text: &str| {
            let output = scratch.path().join(format!("{name}.osdi"));
            let compiled =
                codegen::compile_source(&format!("{name}.va"), text, &output, &Options::default())
                    .unwrap_or_else(|err| panic!("{name} compiles: {err}"));
            assert_eq!(
                compiled,
                Compiled {
                    output: output.clone(),
                    modules: vec![name.to_owned()],
                }
            );
            assert!(output.is_file(), "{}", output.display());
            output
        };
        Libraries {
            resistor: compile("resistor", RESISTOR),
            initialized_resistor: compile("initialized_resistor", INITIALIZED_RESISTOR),
            declared_resistor: compile("declared_resistor", DECLARED_RESISTOR),
            capacitor: compile("capacitor", CAPACITOR),
            diode: compile("diode", DIODE),
            noisy_resistor: compile("noisy_resistor", NOISY_RESISTOR),
            noisy_diode: compile("noisy_diode", NOISY_DIODE),
            mosfet: compile("mosfet", MOSFET),
            _scratch: scratch,
        }
    })
}

/// Whether `actual` is `expected` to within [`ANALYTICAL`], relative to
/// `expected` where it is not zero and to 1e-30 where it is.
fn near(actual: f64, expected: f64, what: &str) {
    let error = (actual - expected).abs();
    let bound = ANALYTICAL * expected.abs().max(1e-30);
    assert!(
        error <= bound,
        "{what}: {actual:e} is not {expected:e}, by {error:e} over {bound:e}"
    );
}

fn close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: {actual:e} is not within {tolerance:e} of {expected:e}"
    );
}

/// Zero-filled storage of `bytes`, aligned to 16: what §3 asks of a
/// simulator for a model or an instance, as `Device::setup` keeps them.
fn zeroed(bytes: u32) -> Vec<u128> {
    vec![0u128; (bytes as usize).div_ceil(size_of::<u128>()).max(1)]
}

/// How many times `text` occurs in `c`.
fn occurrences(c: &str, text: &str) -> usize {
    c.matches(text).count()
}

/// The names of the unknowns of `descriptor`, the terminals first.
fn node_names(descriptor: Descriptor<'_>) -> Vec<String> {
    descriptor
        .nodes()
        .map(|node| node.name().expect("a name").to_owned())
        .collect()
}

/// The names of the parameters of `descriptor`, in the order of its table.
fn param_names(descriptor: Descriptor<'_>) -> Vec<String> {
    descriptor
        .param_opvar()
        .map(|entry| entry.name().expect("a name").to_owned())
        .collect()
}

/// The name of the parameter a setup error names by its index in the table.
fn named(descriptor: Descriptor<'_>, id: u32) -> String {
    descriptor
        .param_opvar()
        .nth(id as usize)
        .and_then(|entry| entry.name().map(str::to_owned))
        .unwrap_or_else(|| "?".to_owned())
}

/// The out-of-bounds setup error for the parameter at `id` of the table.
fn out_of_bounds(id: u32) -> EvalError {
    EvalError::Setup {
        stage: "setup_model",
        flags: 0,
        errors: vec![SetupError {
            code: init_error::OUT_OF_BOUNDS,
            parameter_id: Some(id),
        }],
        messages: Vec::new(),
    }
}

#[test]
fn the_fixtures_compile_to_libraries_that_load_with_their_descriptor_metadata() {
    // The resistor: two terminals, four constant resistive entries and one
    // model parameter.
    let library = Library::open(&libraries().resistor).unwrap();
    assert_eq!(library.version(), Version::V0_3);
    assert_eq!(library.len(), 1);
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.name(), Some("resistor"));
    let raw = descriptor.raw();
    assert_eq!((raw.num_nodes, raw.num_terminals), (2, 2));
    assert_eq!(node_names(descriptor), ["p", "n"]);
    assert_eq!(
        entries(descriptor),
        [(0, 0), (0, 1), (1, 0), (1, 1)],
        "the conductance and the signs of the incidence"
    );
    for entry in descriptor.jacobian_entries() {
        assert_eq!(entry.react_ptr_off, NO_OFFSET);
        assert_eq!(
            entry.flags,
            jacobian_entry::RESIST | jacobian_entry::RESIST_CONST
        );
    }
    // The resistive residual of each node is a double of its own, in the
    // order of the nodes, and it has no charge.
    let first = descriptor.nodes().next().unwrap().raw().resist_residual_off;
    for (index, node) in descriptor.nodes().enumerate() {
        assert_eq!(node.units(), Some("V"));
        assert_eq!(node.residual_units(), Some("A"));
        assert!(!node.raw().is_flow);
        assert_eq!(node.raw().react_residual_off, NO_OFFSET);
        assert_eq!(node.raw().resist_limit_rhs_off, NO_OFFSET);
        assert_eq!(node.raw().react_limit_rhs_off, NO_OFFSET);
        assert_eq!(node.raw().resist_residual_off, first + 8 * index as u32);
    }
    // The multiplier `m` of the instance comes before the model parameters.
    assert_eq!(param_names(descriptor), ["m", "r"]);
    let multiplier = descriptor.param_opvar().next().unwrap();
    assert_eq!(multiplier.kind(), param::KIND_INST);
    assert_eq!(multiplier.ty(), param::TY_REAL);
    let r = descriptor.param_opvar().nth(1).unwrap();
    assert_eq!(r.ty(), param::TY_REAL);
    assert_eq!(r.kind(), param::KIND_MODEL);
    assert_eq!(r.units(), Some("Ohm"));
    assert_eq!(r.description(), None);
    assert_eq!(r.array_len(), 0);
    assert_eq!(r.names().count(), 1);
    assert_eq!(
        (raw.num_params, raw.num_instance_params, raw.num_opvars),
        (2, 1, 0)
    );
    assert_eq!(raw.num_collapsible, 0);
    assert_eq!(raw.collapsed_offset, NO_OFFSET);
    assert_eq!((raw.num_states, raw.state_idx_off), (0, NO_OFFSET));
    assert_eq!(raw.bound_step_offset, NO_OFFSET);
    assert_eq!(raw.num_noise_src, 0);
    for offset in [raw.node_mapping_offset, raw.jacobian_ptr_resist_offset] {
        assert_ne!(offset, NO_OFFSET);
        assert!(offset < raw.instance_size);
    }
    assert!(raw.model_size > 0);
    for present in [
        raw.load_noise.is_some(),
        raw.load_residual_resist.is_some(),
        raw.load_residual_react.is_some(),
        raw.load_limit_rhs_resist.is_some(),
        raw.load_limit_rhs_react.is_some(),
        raw.load_spice_rhs_dc.is_some(),
        raw.load_spice_rhs_tran.is_some(),
        raw.load_jacobian_resist.is_some(),
        raw.load_jacobian_react.is_some(),
        raw.load_jacobian_tran.is_some(),
    ] {
        assert!(present);
    }
    assert!(library.lim_functions().is_empty());

    // The capacitor: two terminals, four constant reactive entries and no
    // resistive residual.
    let library = Library::open(&libraries().capacitor).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.name(), Some("capacitor"));
    let raw = descriptor.raw();
    assert_eq!((raw.num_nodes, raw.num_terminals), (2, 2));
    assert_eq!(node_names(descriptor), ["p", "n"]);
    assert_eq!(entries(descriptor), [(0, 0), (0, 1), (1, 0), (1, 1)]);
    for entry in descriptor.jacobian_entries() {
        assert_ne!(entry.react_ptr_off, NO_OFFSET);
        assert_eq!(
            entry.flags,
            jacobian_entry::REACT | jacobian_entry::REACT_CONST
        );
    }
    for node in descriptor.nodes() {
        assert_eq!(node.raw().resist_residual_off, NO_OFFSET);
        assert_ne!(node.raw().react_residual_off, NO_OFFSET);
    }
    assert_eq!(param_names(descriptor), ["m", "c"]);
    assert_eq!(
        descriptor.param_opvar().nth(1).unwrap().ty(),
        param::TY_REAL
    );
    assert_eq!(descriptor.param_opvar().nth(1).unwrap().units(), None);

    // The diode: the anode and the cathode, then the internal node the
    // series resistance meets the junction at, which is a row and a column
    // of its own; the instance parameter comes first in the table.
    let library = Library::open(&libraries().diode).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.name(), Some("diode"));
    let raw = descriptor.raw();
    assert_eq!((raw.num_nodes, raw.num_terminals), (3, 2));
    assert_eq!(node_names(descriptor), ["a", "c", "mid"]);
    assert_eq!(
        entries(descriptor),
        [(0, 0), (0, 2), (1, 1), (1, 2), (2, 0), (2, 1), (2, 2)]
    );
    assert_eq!(
        flags(descriptor),
        [
            "resist const",
            "resist const",
            "resist react",
            "resist react",
            "resist const",
            "resist react",
            "resist react"
        ]
    );
    // The multiplier `m` follows the instance parameters of the module.
    assert_eq!(
        param_names(descriptor),
        ["rs", "m", "is", "n", "cjo", "phi", "tt"]
    );
    assert_eq!(
        (raw.num_params, raw.num_instance_params, raw.num_opvars),
        (7, 2, 0)
    );
    let table: Vec<_> = descriptor.param_opvar().collect();
    assert_eq!(table[0].kind(), param::KIND_INST);
    assert_eq!(table[0].units(), Some("Ohm"));
    assert_eq!(table[1].kind(), param::KIND_INST);
    assert_eq!(table[1].name(), Some("m"));
    assert_eq!(table[2].kind(), param::KIND_MODEL);
    assert_eq!(table[2].description(), Some("saturation current"));
    assert_eq!(table[2].units(), Some("A"));
    for (entry, units) in table.iter().zip([
        Some("Ohm"),
        None,
        Some("A"),
        None,
        Some("F"),
        Some("V"),
        Some("s"),
    ]) {
        assert_eq!(entry.ty(), param::TY_REAL);
        assert_eq!(entry.units(), units);
        assert_eq!(entry.array_len(), 0);
    }
    for node in descriptor.nodes() {
        assert_ne!(node.raw().resist_residual_off, NO_OFFSET);
        if node.name() == Some("a") {
            assert_eq!(
                node.raw().react_residual_off,
                NO_OFFSET,
                "no charge leaves the anode"
            );
        } else {
            assert_ne!(node.raw().react_residual_off, NO_OFFSET);
        }
    }
    for entry in descriptor.jacobian_entries() {
        // No charge leaves the anode: an entry has a reactive part when
        // neither of its nodes is the anode.
        let reactive = entry.nodes.node_1 != 0 && entry.nodes.node_2 != 0;
        assert_eq!(entry.react_ptr_off != NO_OFFSET, reactive);
        assert_eq!(entry.flags & jacobian_entry::REACT != 0, reactive);
    }

    // The unknowns, in the order of the descriptor; no node collapses.
    let device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    assert_eq!(device.unknowns(), [0, 1, 2]);
    assert_eq!(device.index(2), Some(2));
    assert!(device.collapsed().is_empty());

    // The MOSFET: the drain, the gate, the source and the bulk are the four
    // unknowns, with nothing internal. The width and the length are
    // instance parameters, the channel and its overlaps model parameters,
    // and the multiplier stands between the two.
    let library = Library::open(&libraries().mosfet).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.name(), Some("mosfet"));
    let raw = descriptor.raw();
    assert_eq!((raw.num_nodes, raw.num_terminals), (4, 4));
    assert_eq!(node_names(descriptor), ["d", "g", "s", "b"]);
    assert_eq!(
        entries(descriptor),
        [
            (0, 0),
            (0, 1),
            (0, 2),
            (0, 3),
            (1, 0),
            (1, 1),
            (1, 2),
            (1, 3),
            (2, 0),
            (2, 1),
            (2, 2),
            (2, 3),
            (3, 1),
            (3, 3)
        ]
    );
    for entry in descriptor.jacobian_entries() {
        // The channel current leaves the drain or the source and depends
        // on every terminal: those rows have a resistive part that moves
        // with the bias. An overlap capacitance joins the gate to a
        // terminal, and its charge gives a constant reactive part to every
        // entry of that pair and to the terminal's own diagonal entry.
        let [row, col] = [entry.nodes.node_1, entry.nodes.node_2];
        let channel = row == 0 || row == 2;
        let overlap = row == 1 || col == 1 || row == col;
        assert_eq!(entry.flags & jacobian_entry::RESIST != 0, channel);
        assert_eq!(entry.flags & jacobian_entry::RESIST_CONST, 0);
        assert_eq!(entry.flags & jacobian_entry::REACT != 0, overlap);
        assert_eq!(entry.react_ptr_off != NO_OFFSET, overlap);
        assert_eq!(entry.flags & jacobian_entry::REACT_CONST != 0, overlap);
    }
    for node in descriptor.nodes() {
        assert_eq!(node.units(), Some("V"));
        assert_eq!(node.residual_units(), Some("A"));
        let channel = matches!(node.name(), Some("d" | "s"));
        assert_eq!(node.raw().resist_residual_off != NO_OFFSET, channel);
        assert_ne!(node.raw().react_residual_off, NO_OFFSET);
    }
    assert_eq!(
        param_names(descriptor),
        ["w", "l", "m", "type", "vto", "kp", "gamma", "phi", "lambda", "cgso", "cgdo", "cgbo"]
    );
    let table: Vec<_> = descriptor.param_opvar().collect();
    assert_eq!(
        (raw.num_params, raw.num_instance_params, raw.num_opvars),
        (12, 3, 0)
    );
    for (entry, (kind, units)) in table.iter().zip([
        (param::KIND_INST, Some("m")),
        (param::KIND_INST, Some("m")),
        (param::KIND_INST, None),
        (param::KIND_MODEL, None),
        (param::KIND_MODEL, Some("V")),
        (param::KIND_MODEL, Some("A/V^2")),
        (param::KIND_MODEL, Some("V^0.5")),
        (param::KIND_MODEL, Some("V")),
        (param::KIND_MODEL, Some("1/V")),
        (param::KIND_MODEL, Some("F/m")),
        (param::KIND_MODEL, Some("F/m")),
        (param::KIND_MODEL, Some("F/m")),
    ]) {
        assert_eq!(entry.ty(), param::TY_REAL);
        assert_eq!(entry.kind(), kind);
        assert_eq!(entry.units(), units);
    }
    assert_eq!(
        table[3].description(),
        Some("+1 for an n-channel, -1 for a p-channel")
    );
    let device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    assert_eq!(device.unknowns(), [0, 1, 2, 3]);
    assert!(device.collapsed().is_empty());
}

/// The row and column of each Jacobian entry, as unknowns.
fn entries(descriptor: Descriptor<'_>) -> Vec<(u32, u32)> {
    descriptor
        .jacobian_entries()
        .iter()
        .map(|entry| (entry.nodes.node_1, entry.nodes.node_2))
        .collect()
}

/// The flags of each Jacobian entry, as words.
fn flags(descriptor: Descriptor<'_>) -> Vec<&'static str> {
    descriptor
        .jacobian_entries()
        .iter()
        .map(|entry| {
            let resist = entry.flags & jacobian_entry::RESIST != 0;
            let react = entry.flags & jacobian_entry::REACT != 0;
            let constant =
                entry.flags & (jacobian_entry::RESIST_CONST | jacobian_entry::REACT_CONST) != 0;
            match (resist, react, constant) {
                (true, false, true) => "resist const",
                (true, true, false) => "resist react",
                (false, true, true) => "react const",
                _ => "other",
            }
        })
        .collect()
}

#[test]
fn the_resistor_and_the_capacitor_match_their_closed_forms() {
    let library = Library::open(&libraries().resistor).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let r = 2.5e3;
    let mut device = Device::setup(descriptor, 350.0, &[("r", r)], &[]).unwrap();
    assert_eq!(device.model_parameter("r").unwrap(), r);
    for bias in [[1.0, 0.0], [-0.3, 0.9], [0.0, 0.0], [1e3, -1e3]] {
        let mut point = device.evaluate(&bias).unwrap();
        let current = (bias[0] - bias[1]) / r;
        let residual = point.residuals().unwrap();
        near(residual[0].resistive, current, "the current leaves p");
        near(residual[1].resistive, -current, "the current enters n");
        near(residual[0].reactive, 0.0, "no charge");
        let jacobian = point.jacobian().unwrap();
        for (row, col) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let entry = jacobian[&(row, col)];
            near(
                entry.resistive,
                if row == col { 1.0 / r } else { -1.0 / r },
                "the conductance",
            );
            near(entry.reactive, 0.0, "no capacitance");
        }
        assert_eq!(jacobian.len(), 4);
        // J x minus the current is zero for a linear resistor, and the loads
        // add through the node mapping alone.
        let mut rhs = vec![0.0; 12];
        rhs[7] = 4.0;
        point.load_spice_rhs(&mut rhs, None).unwrap();
        close(
            rhs[0],
            0.0,
            1e-9 * current.abs().max(1e-30),
            "the SPICE RHS",
        );
        close(
            rhs[1],
            0.0,
            1e-9 * current.abs().max(1e-30),
            "the SPICE RHS",
        );
        assert_eq!(rhs[7], 4.0, "the load leaves other entries alone");
        let report = device.check_jacobian(&bias, Tolerance::default()).unwrap();
        assert!(report.passed(), "{report:?}");
    }

    let library = Library::open(&libraries().capacitor).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let c = 3e-6;
    let mut device = Device::setup(descriptor, 300.15, &[("c", c)], &[]).unwrap();
    for bias in [[1.0, 0.0], [0.4, 1.1], [0.0, 0.0]] {
        let mut point = device.evaluate(&bias).unwrap();
        let charge = c * (bias[0] - bias[1]);
        let residual = point.residuals().unwrap();
        near(residual[0].resistive, 0.0, "nothing resistive");
        near(residual[1].resistive, 0.0, "nothing resistive");
        near(residual[0].reactive, charge, "the charge leaves p");
        near(residual[1].reactive, -charge, "the charge enters n");
        let stored = point.stored_residuals();
        near(stored[0].reactive, charge, "the stored charge");
        for alpha in [0.0, 1.0, std::f64::consts::TAU * 1e3] {
            let entries = point.jacobian_entries(alpha).unwrap();
            assert_eq!(entries.len(), 4);
            for (index, entry) in entries.iter().enumerate() {
                let same = index == 0 || index == 3;
                near(entry.resistive, 0.0, "no conductance");
                near(
                    entry.reactive,
                    alpha * if same { c } else { -c },
                    "the capacitance",
                );
            }
            let transient = point.transient_jacobian(alpha).unwrap();
            for (index, value) in transient.iter().enumerate() {
                let same = index == 0 || index == 3;
                near(
                    *value,
                    alpha * if same { c } else { -c },
                    "the transient entry",
                );
            }
        }
        // Into the right-hand side through the node mapping.
        let mut r = vec![0.0; 12];
        let mut q = vec![0.0; 12];
        r[5] = 7.0;
        point.load_residuals(&mut r, &mut q).unwrap();
        near(r[0] + r[1], 0.0, "no current");
        near(q[0], charge, "the charge into the right-hand side");
        near(q[1], -charge, "the charge into the right-hand side");
        assert_eq!(q[5], 0.0, "unmapped slots stay");
        assert_eq!(r[5], 7.0, "unmapped slots stay");
        let report = device.check_jacobian(&bias, Tolerance::default()).unwrap();
        assert!(report.passed(), "{report:?}");
    }
}

/// The diode with its series resistance, as the test computes it on its own.
struct Diode {
    is: f64,
    n: f64,
    cjo: f64,
    phi: f64,
    tt: f64,
    rs: f64,
}

/// The residuals at the voltages of (a, c, mid) and the entries of the
/// Jacobian, in the order of the descriptor.
#[derive(Debug)]
struct DiodeValues {
    resist: [f64; 3],
    charge: [f64; 3],
    jacobian_resist: [f64; 7],
    jacobian_react: [f64; 7],
}

impl Diode {
    fn values(&self, volts: [f64; 3], temperature: f64) -> DiodeValues {
        let [va, vc, vm] = volts;
        let vt = P_K * temperature / P_Q;
        let (vd, vr) = (vm - vc, va - vm);
        let x = vd / (self.n * vt);
        // The limited exponential: the exponential, and a line beyond the
        // logarithm of the largest finite real (4.5.13).
        let limit = f64::MAX.ln();
        let (exponential, slope) = if x < limit {
            (x.exp(), x.exp())
        } else {
            ((x - limit + 1.0) * limit.exp(), limit.exp())
        };
        let id = self.is * (exponential - 1.0);
        let conductance = self.is * slope / (self.n * vt);
        let series = vr / self.rs;
        let below = vd < self.phi;
        let root = || (1.0 - vd / self.phi).sqrt();
        let depletion = if below {
            2.0 * self.cjo * self.phi * (1.0 - root())
        } else {
            2.0 * self.cjo * self.phi
        };
        let capacitance = self.tt * conductance + if below { self.cjo / root() } else { 0.0 };
        let charge = self.tt * id + depletion;
        let (g, c) = (conductance, capacitance);
        let r = 1.0 / self.rs;
        DiodeValues {
            resist: [series, -id, id - series],
            charge: [0.0, -charge, charge],
            jacobian_resist: [r, -r, g, -g, -r, -g, r + g],
            jacobian_react: [0.0, 0.0, c, -c, 0.0, -c, c],
        }
    }
}

#[test]
fn the_diode_matches_its_closed_form_on_both_sides_of_the_barrier_and_at_other_temperatures() {
    let library = Library::open(&libraries().diode).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let diode = Diode {
        is: 1e-14,
        n: 1.2,
        cjo: 2e-12,
        phi: 0.65,
        tt: 5e-10,
        rs: 3.0,
    };
    // (a, c, mid): the junction voltage straddles phi, with the series
    // resistance dropping part of the anode voltage.
    let biases: [[f64; 3]; 8] = [
        [-1.5, 0.0, -1.5],
        [0.0, 0.0, 0.0],
        [0.3, 0.0, 0.299],
        [0.6, 0.0, 0.585],
        [0.8, 0.0, 0.76],
        [0.9, 0.0, 0.85],
        [0.2, 0.6, 0.2],
        [0.5, -0.3, 0.52],
    ];
    for temperature in [273.15, 300.15, 350.0, 400.0] {
        let mut device = Device::setup(
            descriptor,
            temperature,
            &[
                ("is", diode.is),
                ("n", diode.n),
                ("cjo", diode.cjo),
                ("phi", diode.phi),
                ("tt", diode.tt),
            ],
            &[("rs", diode.rs)],
        )
        .unwrap();
        for bias in biases {
            let expected = diode.values(bias, temperature);
            let mut point = device.evaluate(&bias).unwrap();
            let residual = point.residuals().unwrap();
            for (node, what) in ["anode", "cathode", "internal node"]
                .into_iter()
                .enumerate()
            {
                near(
                    residual[node].resistive,
                    expected.resist[node],
                    &format!("at {bias:?}, {temperature} K: the current at the {what}"),
                );
                near(
                    residual[node].reactive,
                    expected.charge[node],
                    &format!("at {bias:?}, {temperature} K: the charge at the {what}"),
                );
            }
            let entries = point.jacobian_entries(1.0).unwrap();
            assert_eq!(entries.len(), 7);
            for (index, entry) in entries.iter().enumerate() {
                near(
                    entry.resistive,
                    expected.jacobian_resist[index],
                    &format!("at {bias:?}, {temperature} K: the conductance of entry {index}"),
                );
                near(
                    entry.reactive,
                    expected.jacobian_react[index],
                    &format!("at {bias:?}, {temperature} K: the capacitance of entry {index}"),
                );
            }
            // The assembled Jacobian, in independent unknown order, holds
            // the internal node as a row and a column.
            let jacobian = point.jacobian().unwrap();
            assert_eq!(jacobian.len(), 7);
            let dense = |row: usize, col: usize| jacobian[&(row, col)];
            near(
                dense(2, 2).resistive,
                expected.jacobian_resist[6],
                "d(mid)/d(mid)",
            );
            near(
                dense(1, 2).reactive,
                expected.jacobian_react[3],
                "d(c)/d(mid)",
            );
            near(
                dense(0, 2).resistive,
                expected.jacobian_resist[1],
                "d(a)/d(mid)",
            );
            // The SPICE right-hand side of each row is J x minus the current.
            let mut rhs = vec![0.0; 12];
            point.load_spice_rhs(&mut rhs, None).unwrap();
            let rows: [(usize, &[usize], &[usize], f64); 3] = [
                (0, &[0, 2], &[0, 1], expected.resist[0]),
                (1, &[1, 2], &[2, 3], expected.resist[1]),
                (2, &[0, 1, 2], &[4, 5, 6], expected.resist[2]),
            ];
            for (row, columns, positions, current) in rows {
                let product: f64 = columns
                    .iter()
                    .zip(positions)
                    .map(|(&col, &position)| expected.jacobian_resist[position] * bias[col])
                    .sum();
                near(rhs[row], product - current, "the SPICE right-hand side");
            }
            let alpha = 2.5e6;
            let mut rhs = vec![0.0; 12];
            point.load_spice_rhs(&mut rhs, Some(alpha)).unwrap();
            for (row, columns, positions, current) in rows {
                let sum = |jacobian: &[f64]| -> f64 {
                    columns
                        .iter()
                        .zip(positions)
                        .map(|(&col, &position)| jacobian[position] * bias[col])
                        .sum()
                };
                // In the order of the load: the charge terms are summed
                // apart and scaled once.
                near(
                    rhs[row],
                    sum(&expected.jacobian_resist) - current
                        + alpha * sum(&expected.jacobian_react),
                    "the transient SPICE right-hand side",
                );
            }
            // The finite differences agree with the stamp at smooth biases,
            // away from the kink at vd = phi, which none of these is. On the
            // high-current branch the default absolute tolerance is below the
            // resolution of a perturbation of a zero stamp.
            let tolerance = Tolerance {
                absolute: 1e-13,
                ..Tolerance::default()
            };
            let report = device.check_jacobian(&bias, tolerance).unwrap();
            assert!(report.passed(), "at {bias:?}, {temperature} K: {report:?}");
            assert_eq!(report.checked, 18);
        }
    }
}

#[test]
fn the_ddx_diode_conducts_its_conductance_and_stamps_the_slope_of_it() {
    // I(a, c) = ddx(is (limexp(vd / n vt) - 1), V(a)) is the partial of
    // Shockley's equation with respect to the anode voltage: the
    // conductance g = is exp(vd / n vt) / n vt, as the slope of the limited
    // exponential is the exponential below its limit. Each Jacobian entry
    // is the second derivative of the equation, g / n vt, with the sign of
    // its terminals.
    let scratch = Scratch::new("codegen-ddx-diode");
    let output = scratch.path().join("ddx_diode.osdi");
    let compiled = codegen::compile_source("ddx_diode.va", DDX_DIODE, &output, &Options::default())
        .unwrap_or_else(|err| panic!("the fixture compiles: {err}"));
    assert_eq!(compiled.modules, ["ddx_diode"]);
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(node_names(descriptor), ["a", "c"]);
    assert_eq!(param_names(descriptor), ["m", "is", "n"]);
    assert_eq!(
        entries(descriptor),
        [(0, 0), (0, 1), (1, 0), (1, 1)],
        "the slope with the signs of the incidence"
    );
    for entry in descriptor.jacobian_entries() {
        assert_eq!(entry.flags, jacobian_entry::RESIST);
        assert_eq!(entry.react_ptr_off, NO_OFFSET);
    }
    let (is, n, m) = (2e-14, 1.2, 3.0);
    let temperature = 300.15;
    let vt = P_K * temperature / P_Q;
    let mut device = Device::setup(
        descriptor,
        temperature,
        &[("is", is), ("n", n)],
        &[("m", m)],
    )
    .unwrap();
    // Five biases on the smooth exponential branch, where the limited
    // exponential is the exponential and the conductance is far from zero.
    for v in [0.1, 0.25, 0.4, 0.5, 0.6] {
        let bias = [v, 0.0];
        // The instance represents m identical junctions in parallel.
        let conductance = m * is * (v / (n * vt)).exp() / (n * vt);
        let of_voltage = conductance / (n * vt);
        assert!(conductance > 1e-12, "a conductance far from zero");
        let mut point = device.evaluate(&bias).unwrap();
        let residual = point.residuals().unwrap();
        near(
            residual[0].resistive,
            conductance,
            &format!("at {v} V: the conductance leaves the anode"),
        );
        near(
            residual[1].resistive,
            -conductance,
            &format!("at {v} V: the conductance enters the cathode"),
        );
        near(residual[0].reactive, 0.0, "no charge");
        near(residual[1].reactive, 0.0, "no charge");
        let jacobian = point.jacobian().unwrap();
        assert_eq!(jacobian.len(), 4);
        for (row, col, sign) in [(0, 0, 1.0), (0, 1, -1.0), (1, 0, -1.0), (1, 1, 1.0)] {
            let entry = jacobian[&(row, col)];
            near(
                entry.resistive,
                sign * of_voltage,
                &format!("at {v} V: the slope of the conductance at ({row}, {col})"),
            );
            near(entry.reactive, 0.0, "no capacitance");
        }
        // The finite differences of the loaded residuals agree with the
        // stamp: two unknowns, two columns, two parts each.
        let report = device.check_jacobian(&bias, FINITE).unwrap();
        assert!(report.passed(), "at {v} V: {report:?}");
        assert_eq!(report.checked, 8);
        assert_eq!(report.tolerance, FINITE);
    }
}

/// Compiles a codegen fixture and checks that it has a single descriptor.
fn compiled(name: &str, text: &str) -> (Scratch, Library) {
    let (scratch, library) = common::compiled("codegen", name, text);
    assert_eq!(library.len(), 1);
    (scratch, library)
}

/// The index of the unknown named `name` in the voltage vector of `device`.
fn slot(device: &Device<'_>, descriptor: Descriptor<'_>, name: &str) -> usize {
    device
        .unknowns()
        .iter()
        .position(|&node| {
            descriptor
                .nodes()
                .nth(node)
                .is_some_and(|found| found.name() == Some(name))
        })
        .unwrap_or_else(|| panic!("the unknown {name}"))
}

#[test]
fn ddx_gathers_each_branch_and_names_the_ground_whichever_way_it_is_written() {
    // Nine derivatives of k V^2, each on a branch of its own to the ground:
    // of V(p, n)^2 with respect to V(p) and V(n), the one the negative of
    // the other; of V(p, n) V(p, q) with respect to V(p), which both
    // branches read, with respect to V(n) and V(q), and with respect to a
    // net nothing reads; and of V(p)^2 with respect to V(p), V(p, g) and
    // V(g, p), where g is declared as the ground.
    let (_scratch, library) = compiled("ddx_probes", DDX_PROBES);
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(
        node_names(descriptor),
        ["p", "n", "q", "s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9"],
        "the ground is no unknown"
    );
    let k = 2e-3;
    let mut device = Device::setup(descriptor, 300.15, &[("k", k)], &[]).unwrap();
    let [p, n, q] = ["p", "n", "q"].map(|name| slot(&device, descriptor, name));
    let s: Vec<usize> = (1..=9)
        .map(|index| slot(&device, descriptor, &format!("s{index}")))
        .collect();
    for [vp, vn, vq] in [[0.3, -0.2, 0.1], [0.0, 0.0, 0.0], [-0.5, 0.25, 1.0]] {
        let (vpn, vpq) = (vp - vn, vp - vq);
        let mut bias = vec![0.0; 12];
        bias[p] = vp;
        bias[n] = vn;
        bias[q] = vq;
        // The currents: each the derivative the fixture names.
        let currents = [
            2.0 * k * vpn,
            -2.0 * k * vpn,
            k * (vpn + vpq),
            -k * vpq,
            -k * vpn,
            0.0,
            2.0 * k * vp,
            2.0 * k * vp,
            -2.0 * k * vp,
        ];
        let mut point = device.evaluate(&bias).unwrap();
        let residual = point.residuals().unwrap();
        for (index, expected) in currents.into_iter().enumerate() {
            near(
                residual[s[index]].resistive,
                expected,
                &format!("at {bias:?}: the current of s{}", index + 1),
            );
            near(residual[s[index]].reactive, 0.0, "no charge");
        }
        for node in [p, n, q] {
            near(residual[node].resistive, 0.0, "no terminal takes a current");
            near(residual[node].reactive, 0.0, "no charge");
        }
        // The Jacobian: each current is linear in the voltages it reads, so
        // each entry is its slope, constant, and there is none for a column
        // or a row of a net nothing reads.
        let two_k = 2.0 * k;
        let slopes: [(usize, [(usize, f64); 3]); 9] = [
            (s[0], [(p, two_k), (n, -two_k), (q, 0.0)]),
            (s[1], [(p, -two_k), (n, two_k), (q, 0.0)]),
            (s[2], [(p, two_k), (n, -k), (q, -k)]),
            (s[3], [(p, -k), (n, 0.0), (q, k)]),
            (s[4], [(p, -k), (n, k), (q, 0.0)]),
            (s[5], [(p, 0.0), (n, 0.0), (q, 0.0)]),
            (s[6], [(p, two_k), (n, 0.0), (q, 0.0)]),
            (s[7], [(p, two_k), (n, 0.0), (q, 0.0)]),
            (s[8], [(p, -two_k), (n, 0.0), (q, 0.0)]),
        ];
        let jacobian = point.jacobian().unwrap();
        assert_eq!(jacobian.len(), 14);
        for (row, columns) in slopes {
            for (col, expected) in columns {
                let found = jacobian.get(&(row, col)).copied();
                // The analytical tolerance is relative to 1e-30 at least,
                // so an absent entry is checked against zero through it.
                match (found, expected == 0.0) {
                    (None, true) => {}
                    (Some(entry), _) => {
                        near(
                            entry.resistive,
                            expected,
                            &format!("at {bias:?}: ({row}, {col})"),
                        );
                        near(entry.reactive, 0.0, "no capacitance");
                    }
                    (None, false) => panic!("at {bias:?}: the entry ({row}, {col}) is missing"),
                }
            }
        }
        let report = device.check_jacobian(&bias, FINITE).unwrap();
        assert!(report.passed(), "at {bias:?}: {report:?}");
        assert_eq!(report.checked, 12 * 12 * 2);
    }
}

#[test]
fn a_power_with_a_parameter_exponent_has_a_finite_stamp_at_a_base_of_zero() {
    // I(p) = ddx(V(p)^k, V(p)) = k V(p)^(k-1), and its entry
    // k (k-1) V(p)^(k-2): both vanish at k = 0, and the entry at k = 1.
    let (_scratch, library) = compiled(
        "ddx_power",
        "`include \"disciplines.vams\"\n\
         module ddx_power(p);\n\
         inout p;\n\
         electrical p;\n\
         parameter real k = 1.0;\n\
         analog I(p) <+ ddx(pow(V(p), k), V(p));\n\
         endmodule\n",
    );
    let descriptor = library.descriptor(0).unwrap();
    for (k, voltage, current, conductance) in [
        (0.0, 0.0, 0.0, 0.0),
        (1.0, 0.0, 1.0, 0.0),
        (2.0, 0.0, 0.0, 2.0),
        (0.0, 0.5, 0.0, 0.0),
        (1.0, 0.5, 1.0, 0.0),
        (3.0, 0.5, 0.75, 3.0),
    ] {
        let mut device = Device::setup(descriptor, 300.15, &[("k", k)], &[]).unwrap();
        let p = slot(&device, descriptor, "p");
        let mut point = device.evaluate(&[voltage]).unwrap();
        let what = format!("at k = {k}, V = {voltage}");
        near(point.residuals().unwrap()[p].resistive, current, &what);
        // An entry that is not stamped is zero.
        let entry = point.jacobian().unwrap().get(&(p, p)).copied();
        near(
            entry.map_or(0.0, |entry| entry.resistive),
            conductance,
            &what,
        );
    }
}

#[test]
fn a_zero_partial_is_a_number_to_the_arithmetic_that_reads_it() {
    // z = ddx(V(p), V(q)) is zero, so atan2(-z, -1) is atan2(-0.0, -1) = -pi,
    // as it is of a literal zero, and tanh(1 / z) is tanh(inf) = 1.
    let (_scratch, library) = compiled(
        "ddx_zero",
        "`include \"disciplines.vams\"\n\
         module ddx_zero(p, q, a, b);\n\
         inout p, q, a, b;\n\
         electrical p, q, a, b;\n\
         real z;\n\
         analog begin\n\
         z = ddx(V(p), V(q));\n\
         I(a) <+ atan2(-z, -1.0);\n\
         I(b) <+ tanh(1.0 / z);\n\
         end\n\
         endmodule\n",
    );
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let [p, q, a, b] = ["p", "q", "a", "b"].map(|name| slot(&device, descriptor, name));
    let mut bias = [0.0; 4];
    bias[p] = 0.25;
    bias[q] = 0.5;
    let mut point = device.evaluate(&bias).unwrap();
    let residual = point.residuals().unwrap();
    near(residual[a].resistive, -std::f64::consts::PI, "atan2");
    near(residual[b].resistive, 1.0, "tanh");
}

#[test]
fn the_noise_sources_of_the_resistor_give_their_densities_and_leave_the_stamp_alone() {
    let library = Library::open(&libraries().noisy_resistor).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let raw = descriptor.raw();
    assert_eq!(raw.num_noise_src, 5);
    assert!(!raw.noise_sources.is_null());
    // The table: the names given, and the nodes of the branch each source
    // is attached to, the first node with a positive contribution.
    let sources: Vec<_> = descriptor.noise_sources().collect();
    assert_eq!(sources.len(), 5);
    assert_eq!(
        sources
            .iter()
            .map(|source| source.name())
            .collect::<Vec<_>>(),
        [
            Some("thermal"),
            Some("flicker"),
            Some("scaled"),
            None,
            Some("switched")
        ]
    );
    for (source, named) in sources.iter().zip([true, true, true, false, true]) {
        // A name given is a string of the library; none is a null pointer.
        assert_eq!(!source.raw().name.is_null(), named, "{source:?}");
        assert_eq!(
            source.nodes(),
            OsdiNodePair {
                node_1: 0,
                node_2: 1
            },
            "(p, n)"
        );
    }
    let quiet = Library::open(&libraries().resistor).unwrap();
    let quiet = quiet.descriptor(0).unwrap();
    for (temperature, r) in [(300.15, 1.0e3), (350.0, 2.5e3), (273.15, 10.0)] {
        let (kf, ef, k, c, g) = (1e-12, 1.3, -2.0, 3e-24, 5e-24);
        let mut device = Device::setup(
            descriptor,
            temperature,
            &[
                ("r", r),
                ("kf", kf),
                ("ef", ef),
                ("k", k),
                ("c", c),
                ("g", g),
            ],
            &[],
        )
        .unwrap();
        let mut reference = Device::setup(quiet, temperature, &[("r", r)], &[]).unwrap();
        for bias in [[0.0, 0.0], [0.25, 0.0], [1.0, -1.0], [-0.75, -0.25]] {
            let v = bias[0] - bias[1];
            let mut point = device.evaluate(&bias).unwrap();
            let mut still = reference.evaluate(&bias).unwrap();
            // The noise adds nothing to the current or to the conductance:
            // they are those of the resistor without it, exactly.
            let residual = point.residuals().unwrap();
            let expected = still.residuals().unwrap();
            for node in 0..2 {
                near(
                    residual[node].resistive,
                    expected[node].resistive,
                    "at {bias:?}: the current is unchanged",
                );
                near(residual[node].reactive, 0.0, "no charge");
            }
            assert_eq!(
                point.jacobian().unwrap(),
                still.jacobian().unwrap(),
                "at {bias:?}: the Jacobian is unchanged"
            );
            for freq in [1.0, 10.0, 1.0e4] {
                let densities = point.noise_densities(freq).unwrap();
                assert_eq!(densities.len(), 5);
                near(
                    densities[0],
                    4.0 * P_K * temperature / r,
                    "at {temperature} K, {r} Ohm: the thermal noise 4 k T / r",
                );
                near(
                    densities[1],
                    k * k * kf * freq.powf(-ef),
                    "at {freq} Hz: the flicker noise k^2 kf / f^ef",
                );
                near(
                    densities[2],
                    k * k * c,
                    "a negative factor scales the density by its square",
                );
                near(
                    densities[3],
                    v * v,
                    "at {bias:?}: a factor that depends on the bias",
                );
                near(
                    densities[4],
                    if v > 0.5 { g } else { 0.0 },
                    "at {bias:?}: the arm that does not run contributes nothing",
                );
            }
        }
    }
    // A frequency that is no number is refused, and a model without a noise
    // function has no source and asks the library for nothing.
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
    assert_eq!(
        point.noise_densities(f64::NAN).err(),
        Some(EvalError::InvalidFrequency)
    );
    let mut reference = Device::setup(quiet, 300.15, &[], &[]).unwrap();
    let mut still = reference.evaluate(&[1.0, 0.0]).unwrap();
    assert_eq!(still.noise_densities(1.0).unwrap(), Vec::<f64>::new());
    assert_eq!(quiet.noise_sources().len(), 0);
    assert_eq!(quiet.raw().num_noise_src, 0);
}

#[test]
fn the_shot_noise_of_the_diode_is_2q_times_the_current_of_its_junction() {
    let library = Library::open(&libraries().noisy_diode).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.raw().num_noise_src, 1);
    let source = descriptor.noise_sources().next().unwrap();
    assert_eq!(source.name(), Some("shot"));
    // The source sits on the junction, between the internal node and the
    // cathode, and not on the terminals the series resistance separates.
    assert_eq!(node_names(descriptor), ["a", "c", "mid"]);
    assert_eq!(
        source.nodes(),
        OsdiNodePair {
            node_1: 2,
            node_2: 1
        },
        "(mid, c)"
    );
    let diode = Diode {
        is: 1e-14,
        n: 1.2,
        cjo: 2e-12,
        phi: 0.65,
        tt: 5e-10,
        rs: 3.0,
    };
    let plain = Library::open(&libraries().diode).unwrap();
    let plain = plain.descriptor(0).unwrap();
    for temperature in [300.15, 350.0] {
        let model = [
            ("is", diode.is),
            ("n", diode.n),
            ("cjo", diode.cjo),
            ("phi", diode.phi),
            ("tt", diode.tt),
        ];
        let mut device =
            Device::setup(descriptor, temperature, &model, &[("rs", diode.rs)]).unwrap();
        let mut reference = Device::setup(plain, temperature, &model, &[("rs", diode.rs)]).unwrap();
        for bias in [[0.3, 0.0, 0.299], [0.6, 0.0, 0.585], [0.8, 0.0, 0.76]] {
            let vd = bias[2] - bias[1];
            let vt = P_K * temperature / P_Q;
            let id = diode.is * ((vd / (diode.n * vt)).exp() - 1.0);
            let mut point = device.evaluate(&bias).unwrap();
            for freq in [1.0, 1.0e6] {
                let densities = point.noise_densities(freq).unwrap();
                assert_eq!(densities.len(), 1);
                near(
                    densities[0],
                    2.0 * P_Q * id,
                    "at {bias:?}, {temperature} K: the shot noise 2 q id",
                );
            }
            // The residuals and the Jacobian are those of the diode without
            // the noise, exactly.
            let mut still = reference.evaluate(&bias).unwrap();
            for (node, residual) in point.residuals().unwrap().into_iter().enumerate() {
                let expected = still.residuals().unwrap();
                near(residual.resistive, expected[node].resistive, "the current");
                near(residual.reactive, expected[node].reactive, "the charge");
            }
            assert_eq!(point.jacobian().unwrap(), still.jacobian().unwrap());
        }
    }
}

#[test]
fn the_logarithm_of_the_noise_density_is_written_only_when_asked_for() {
    let options = Options::default();
    let c = codegen::c_source_text("noisy.va", NOISY_RESISTOR, &options).unwrap();
    let load = c.find("static void m0_load_noise(").expect("load_noise");
    let load = c[load..].lines().take(4).collect::<Vec<_>>().join("\n");
    assert!(load.contains("(void)ln_noise_dens;"), "{load}");
    assert!(!c.contains("ln_noise_dens[0] ="), "{c}");
    let options = Options {
        log_noise_density: true,
        ..Options::default()
    };
    let c = codegen::c_source_text("noisy.va", NOISY_RESISTOR, &options).unwrap();
    assert!(!c.contains("(void)ln_noise_dens;"), "{c}");
    for index in 0..5 {
        let line = format!("ln_noise_dens[{index}] = log(noise_dens[{index}]);");
        assert!(c.contains(&line), "{line:?} is not in the C:\n{c}");
    }
    // The flicker source divides by the frequency through its exponent.
    assert!(c.contains("pow(freq, -in->noise_exponent[1])"), "{c}");
}

/// The points of the two tables of `table_resistor.va`, each as
/// `(frequency, power)`, sorted by frequency.
const TABLES: [[(f64, f64); 3]; 2] = [
    [(1.0, 1e-20), (10.0, 1e-21), (100.0, 1e-22)],
    [(1.0, 1e-19), (10.0, 1e-20), (100.0, 1e-22)],
];

/// The library of `table_resistor.va`, compiled once for the tests of the
/// noise tables: the scratch directory, and the library.
fn table_library() -> &'static (Scratch, PathBuf) {
    static LIBRARY: OnceLock<(Scratch, PathBuf)> = OnceLock::new();
    LIBRARY.get_or_init(|| {
        let scratch = Scratch::new("codegen-noise-table");
        let output = scratch.path().join("table_resistor.osdi");
        let compiled = codegen::compile_source(
            "table_resistor.va",
            TABLE_RESISTOR,
            &output,
            &Options::default(),
        )
        .unwrap();
        assert_eq!(compiled.modules, ["table_resistor", "shuffled_resistor"]);
        (scratch, output)
    })
}

#[test]
fn the_noise_tables_of_the_fixture_give_their_densities_and_leave_the_stamp_alone() {
    let library = Library::open(&table_library().1).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.name(), Some("table_resistor"));
    let sources: Vec<_> = descriptor.noise_sources().collect();
    let pair = |node_1, node_2| OsdiNodePair { node_1, node_2 };
    assert_eq!(
        sources
            .iter()
            .map(|source| (source.name(), source.nodes()))
            .collect::<Vec<_>>(),
        [
            (Some("linear"), pair(0, 1)),
            (Some("logarithmic"), pair(0, 1))
        ]
    );
    let quiet = Library::open(&libraries().resistor).unwrap();
    let quiet = quiet.descriptor(0).unwrap();
    // The frequencies the densities are checked at: the three points of
    // the tables, between each two of them, below the lowest and above the
    // highest.
    let frequencies = [
        0.1,
        0.5,
        1.0,
        10f64.sqrt(),
        10.0,
        10f64.sqrt() * 10.0,
        100.0,
        1.0e4,
    ];
    // A factor scales the density by its square, and the multiplier of the
    // instance scales every noise power (6.3.6).
    for ((a, b), m) in [
        ((1.0, 1.0), None),
        ((2.0, 0.0), None),
        ((0.0, 3.0), None),
        ((0.5, 2.0), Some(3.0)),
    ] {
        let instance: Vec<(&str, f64)> = m.into_iter().map(|m| ("m", m)).collect();
        let mut device = Device::setup(
            descriptor,
            300.15,
            &[("r", 1.0e3), ("a", a), ("b", b)],
            &instance,
        )
        .unwrap();
        let mut reference = Device::setup(quiet, 300.15, &[("r", 1.0e3)], &instance).unwrap();
        for bias in [[0.0, 0.0], [0.25, -0.25], [2.0, 0.0]] {
            let mut point = device.evaluate(&bias).unwrap();
            let mut still = reference.evaluate(&bias).unwrap();
            // The noise adds nothing to the current or to the Jacobian,
            // which the multiplier scales as it does for the quiet resistor.
            let residual = point.residuals().unwrap();
            let expected = still.residuals().unwrap();
            for node in 0..2 {
                near(
                    residual[node].resistive,
                    expected[node].resistive,
                    "the current",
                );
            }
            assert_eq!(point.jacobian().unwrap(), still.jacobian().unwrap());
            for freq in frequencies {
                let densities = point.noise_densities(freq).unwrap();
                assert_eq!(densities.len(), 2);
                for (index, table) in TABLES.iter().enumerate() {
                    let scale = [a, b][index];
                    near(
                        densities[index],
                        m.unwrap_or(1.0) * scale * scale * table_power(freq, table, index == 1),
                        "at {freq} Hz, a = {a}, b = {b}, m = {m:?}",
                    );
                }
            }
        }
    }
    // At the points of the tables the density is the power written there,
    // and outside them the power of the nearest end.
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
    for (index, table) in TABLES.iter().enumerate() {
        for &(freq, power) in table {
            near(
                point.noise_densities(freq).unwrap()[index],
                power,
                "the power written at {freq} Hz",
            );
        }
        near(
            point.noise_densities(1e-3).unwrap()[index],
            table[0].1,
            "below the table",
        );
        near(
            point.noise_densities(1e9).unwrap()[index],
            table[2].1,
            "above the table",
        );
    }
    // A frequency that is no number is refused.
    assert_eq!(
        point.noise_densities(f64::NAN).err(),
        Some(EvalError::InvalidFrequency)
    );
}

#[test]
fn the_same_table_written_out_of_order_gives_the_same_densities() {
    // The simulator sorts the pairs (Accellera Verilog-AMS LRM, 4.6.4.3):
    // the second module of the fixture writes them shuffled, without
    // names and with the factors after the calls.
    let library = Library::open(&table_library().1).unwrap();
    let sorted = library.descriptor(0).unwrap();
    let shuffled = library.descriptor(1).unwrap();
    assert_eq!(shuffled.name(), Some("shuffled_resistor"));
    let names: Vec<Option<String>> = shuffled
        .noise_sources()
        .map(|source| source.name().map(str::to_owned))
        .collect();
    assert_eq!(names, [None, None]);
    let mut sorted = Device::setup(sorted, 300.15, &[("a", 2.0), ("b", 0.5)], &[]).unwrap();
    let mut shuffled = Device::setup(shuffled, 300.15, &[("a", 2.0), ("b", 0.5)], &[]).unwrap();
    for freq in [0.1, 1.0, 3.0, 10.0, 31.0, 100.0, 1e4] {
        let one = sorted
            .evaluate(&[0.0, 0.0])
            .unwrap()
            .noise_densities(freq)
            .unwrap();
        let other = shuffled
            .evaluate(&[0.0, 0.0])
            .unwrap()
            .noise_densities(freq)
            .unwrap();
        for (one, other) in one.iter().zip(&other) {
            near(*other, *one, "at {freq} Hz: the shuffled table");
        }
    }
}

#[test]
fn the_in_process_density_of_a_table_agrees_with_the_compiled_load_noise() {
    // The lowering of the fixture evaluated in-process, and the library it
    // compiles to: the same densities at every frequency, from the argument
    // `eval` computes from the factors alone.
    use compactc::ad::{self, Input, Inputs};
    use compactc::preproc::{preprocess_source, Options as SourceOptions};
    use compactc::sema::{self, Side, Terminal};
    use compactc::syntax;
    let out = preprocess_source(
        "table_resistor.va",
        TABLE_RESISTOR,
        &SourceOptions::default(),
    )
    .unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = &analyzed.modules()[0];
    let lowered = ad::lower(module, &ad::Options::default());
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));
    let sources = lowered.noise_sources();
    assert_eq!(
        sources
            .iter()
            .map(|source| source.table.len())
            .collect::<Vec<_>>(),
        [3, 3]
    );
    let (a, b) = (1.5, 0.25);
    let mut inputs = Inputs::new();
    inputs.set(Input::Param(module.param("r").expect("r")), 2.0e3);
    inputs.set(Input::Param(module.param("a").expect("a")), a);
    inputs.set(Input::Param(module.param("b").expect("b")), b);
    // The potential the contribution reads; the noise reads none of it,
    // so any bias will do for both.
    let (p, n) = (module.node("p").unwrap(), module.node("n").unwrap());
    let branch = module
        .branches
        .iter()
        .position(|branch| (branch.from, branch.to) == (Terminal::Node(p), Terminal::Node(n)))
        .expect("the branch from p to n");
    inputs.set(
        Input::Probe {
            branch: sema::BranchId(branch),
            side: Side::Potential,
        },
        0.0,
    );
    let library = Library::open(&table_library().1).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device =
        Device::setup(descriptor, 300.15, &[("r", 2.0e3), ("a", a), ("b", b)], &[]).unwrap();
    let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
    let evaluated = lowered.evaluate(&inputs);
    for freq in [0.1, 1.0, 2.5, 10.0, 40.0, 100.0, 1e5] {
        let written = point.noise_densities(freq).unwrap();
        for (index, written) in written.iter().enumerate() {
            let in_process = evaluated
                .noise_density(&lowered, index, freq)
                .expect("a density");
            near(*written, in_process, "at {freq} Hz, source {index}");
        }
    }
}

#[test]
fn the_noise_tables_are_written_as_constant_arrays_and_read_by_one_helper() {
    let options = Options::default();
    let c = codegen::c_source_text("tables.va", TABLE_RESISTOR, &options).unwrap();
    // The helper is written once, in the prelude, with the two
    // interpolations, and called once per source.
    assert_eq!(occurrences(&c, "compactc_noise_table("), 1 + 4, "{c}");
    assert!(
        c.contains("return pow(10.0, q1 + (q2 - q1) * (lg - l1) / (l2 - l1));"),
        "{c}"
    );
    assert!(
        c.contains("return p1 + (p2 - p1) * (freq - f1) / (f2 - f1);"),
        "{c}"
    );
    // The tables as the semantic stage sorted them: a frequency and a
    // power per line, and the shuffled module's the same array.
    let table = |module: usize, source: usize, powers: [&str; 3]| {
        format!(
            "static const double m{module}_noise_table_{source}[6] = {{\n    1.0, {},\n    10.0, {},\n    100.0, {},\n}};",
            powers[0], powers[1], powers[2]
        )
    };
    for module in 0..2 {
        assert!(
            c.contains(&table(module, 0, ["1e-20", "1e-21", "1e-22"])),
            "{c}"
        );
        assert!(
            c.contains(&table(module, 1, ["1e-19", "1e-20", "1e-22"])),
            "{c}"
        );
    }
    // load_noise: the argument eval stored, times the table at the
    // frequency: linear for the first source, logarithmic for the second.
    for module in 0..2 {
        for (index, logarithmic) in [(0, 0), (1, 1)] {
            let line = format!(
                "    noise_dens[{index}] = in->noise_argument[{index}] * compactc_noise_table(m{module}_noise_table_{index}, 3u, freq, {logarithmic}u);"
            );
            assert!(c.contains(&line), "{line:?} is not in the C:\n{c}");
        }
    }
    assert!(!c.contains("ln_noise_dens[0] ="), "{c}");
    let options = Options {
        log_noise_density: true,
        ..Options::default()
    };
    let c = codegen::c_source_text("tables.va", TABLE_RESISTOR, &options).unwrap();
    for index in 0..2 {
        let line = format!("ln_noise_dens[{index}] = log(noise_dens[{index}]);");
        assert_eq!(occurrences(&c, &line), 2, "{line:?} in\n{c}");
    }
    // A library without a table defines the helper and never calls it.
    let c = codegen::c_source_text("noisy.va", NOISY_RESISTOR, &Options::default()).unwrap();
    assert_eq!(occurrences(&c, "compactc_noise_table("), 1, "{c}");
    assert!(!c.contains("_noise_table_"), "{c}");
    // The C of the tables stands the strict flags of the host compiler.
    let scratch = Scratch::new("codegen-noise-table-strict");
    let output = scratch.path().join("table_resistor.osdi");
    codegen::compile_source(
        "table_resistor.va",
        TABLE_RESISTOR,
        &output,
        &strict_c_options(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    assert_eq!(library.len(), 2);
    codegen::compile_source(
        "noisy.va",
        NOISY_RESISTOR,
        &scratch.path().join("noisy_resistor.osdi"),
        &strict_c_options(),
    )
    .unwrap();
}

#[test]
fn defaults_and_overrides_behave_as_declared_and_a_value_outside_its_range_is_named() {
    // The defaults of the diode: every parameter as declared, and the
    // instance parameter through the model.
    let library = Library::open(&libraries().diode).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for (name, value) in [
        ("rs", 1.0),
        ("is", 1e-14),
        ("n", 1.0),
        ("cjo", 0.0),
        ("phi", 0.7),
        ("tt", 0.0),
    ] {
        assert_eq!(device.model_parameter(name).unwrap(), value, "{name}");
    }
    assert_eq!(device.instance_parameter("rs").unwrap(), 1.0);
    // The instance parameter follows the model line when the instance gives
    // none, and the instance line when it gives one.
    let mut device = Device::setup(descriptor, 300.15, &[("rs", 3.0)], &[]).unwrap();
    assert_eq!(device.model_parameter("rs").unwrap(), 3.0);
    assert_eq!(device.instance_parameter("rs").unwrap(), 3.0);
    let mut device = Device::setup(descriptor, 300.15, &[("rs", 3.0)], &[("rs", 5.0)]).unwrap();
    assert_eq!(device.model_parameter("rs").unwrap(), 3.0);
    assert_eq!(device.instance_parameter("rs").unwrap(), 5.0);

    // A value outside the range of its parameter fails the setup, naming it
    // by its index in the table: the instance parameter in setup_instance,
    // a model parameter in setup_model.
    let error = Device::setup(descriptor, 300.15, &[], &[("rs", 0.0)])
        .err()
        .unwrap();
    assert_eq!(
        error,
        EvalError::Setup {
            stage: "setup_instance",
            flags: 0,
            errors: vec![SetupError {
                code: init_error::OUT_OF_BOUNDS,
                parameter_id: Some(0),
            }],
            messages: Vec::new(),
        }
    );
    assert_eq!(named(descriptor, 0), "rs");
    assert_eq!(
        Device::setup(descriptor, 300.15, &[], &[("rs", -1.0)]).err(),
        Some(error)
    );
    // The multiplier `m` follows the instance parameters in the table.
    for (name, value, id) in [
        ("rs", 0.0, 0),
        ("is", 0.0, 2),
        ("n", -1.0, 3),
        ("n", f64::INFINITY, 3),
        ("cjo", -1e-12, 4),
        ("phi", 0.0, 5),
        ("tt", -1.0, 6),
    ] {
        let error = Device::setup(descriptor, 300.15, &[(name, value)], &[])
            .err()
            .unwrap_or_else(|| panic!("{name} = {value} is outside its range"));
        assert_eq!(error, out_of_bounds(id as u32), "{name} = {value}");
        assert_eq!(named(descriptor, id as u32), name);
    }
    // The closed ends belong to their ranges.
    Device::setup(descriptor, 300.15, &[("cjo", 0.0), ("tt", 0.0)], &[]).unwrap();
    // Every error is reported, in the order of the table.
    assert_eq!(
        Device::setup(descriptor, 300.15, &[("is", 0.0), ("tt", -1.0)], &[]).err(),
        Some(EvalError::Setup {
            stage: "setup_model",
            flags: 0,
            errors: vec![
                SetupError {
                    code: init_error::OUT_OF_BOUNDS,
                    parameter_id: Some(2),
                },
                SetupError {
                    code: init_error::OUT_OF_BOUNDS,
                    parameter_id: Some(6),
                },
            ],
            messages: Vec::new(),
        })
    );
    // An unknown name is not a parameter of the device.
    assert_eq!(
        Device::setup(descriptor, 300.15, &[("r", 1.0)], &[]).err(),
        Some(EvalError::UnknownParameter("r".into()))
    );
}

#[test]
fn scaled_and_exponent_closed_lower_bounds_accept_the_same_model_overrides() {
    let boundary = 1e-10_f64;
    for literal in ["0.1n", "1e-10"] {
        let scratch = Scratch::new("codegen-lower-bound");
        let library = inline_model(
            &scratch,
            &format!("parameter real r = 1.0 from [{literal}:inf);"),
            "I(p,n) <+ V(p,n) / r;",
            &Options::default(),
        );
        let descriptor = library.descriptor(0).unwrap();
        for (value, expected_error) in [
            (boundary.next_down(), Some(out_of_bounds(1))),
            (boundary, None),
            (boundary.next_up(), None),
        ] {
            assert_eq!(
                Device::setup(descriptor, 300.15, &[("r", value)], &[]).err(),
                expected_error,
                "r = {value:e} with lower bound {literal}"
            );
        }
    }
}

#[test]
fn exclusions_integer_parameters_and_bounds_over_other_parameters_are_checked() {
    let scratch = Scratch::new("codegen-ranges");
    let output = scratch.path().join("ranges.osdi");
    codegen::compile_source(
        "ranges.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module ranges(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  parameter integer law = 1 from [1:3] exclude 2;\n",
            "  parameter real lo = 0.5;\n",
            "  parameter real hi = 2.5;\n",
            "  parameter real w = 1.0 from [lo:hi] exclude (1.5:2.0);\n",
            "  parameter real g = 1.0 / w from (0:inf);\n",
            "  analog I(p, n) <+ law * g * V(p, n);\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(param_names(descriptor), ["m", "law", "lo", "hi", "w", "g"]);
    let table: Vec<_> = descriptor.param_opvar().collect();
    assert_eq!(table[1].ty(), param::TY_INT);
    assert_eq!(table[2].ty(), param::TY_REAL);

    // The defaults: law is 1 and g follows w, which the defaults give.
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    assert_eq!(device.model_parameter("law").unwrap(), 1.0);
    assert_eq!(device.model_parameter("g").unwrap(), 1.0);
    // A default that names another parameter takes the value that parameter
    // was given, not the one it declares.
    let mut device = Device::setup(descriptor, 300.15, &[("w", 0.5)], &[]).unwrap();
    assert_eq!(device.model_parameter("g").unwrap(), 2.0);
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    near(
        point.residuals().unwrap()[0].resistive,
        2.0,
        "the conductance is law * g",
    );
    let mut device = Device::setup(descriptor, 300.15, &[("law", 3.0), ("w", 2.5)], &[]).unwrap();
    assert_eq!(device.model_parameter("law").unwrap(), 3.0);
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    near(
        point.residuals().unwrap()[0].resistive,
        1.2,
        "the conductance follows law and w",
    );

    // An integer parameter takes whole numbers alone.
    assert_eq!(
        Device::setup(descriptor, 300.15, &[("law", 2.5)], &[]).err(),
        Some(EvalError::InvalidParameter("law".into()))
    );
    // The ends of [1:3] belong to it, and 2 is excluded.
    for law in [1.0, 3.0] {
        Device::setup(descriptor, 300.15, &[("law", law)], &[]).unwrap();
    }
    for (name, value, id) in [
        ("law", 2.0, 1),
        ("law", 4.0, 1),
        ("law", 0.0, 1),
        ("w", 1.75, 4),
        ("w", 0.49, 4),
        ("w", 2.51, 4),
    ] {
        let error = Device::setup(descriptor, 300.15, &[(name, value)], &[])
            .err()
            .unwrap_or_else(|| panic!("{name} = {value} is outside its range"));
        assert_eq!(error, out_of_bounds(id as u32), "{name} = {value}");
    }
    // The excluded range leaves its ends out, and the bounds are parameters:
    // a hi below the value makes it out of range.
    Device::setup(descriptor, 300.15, &[("w", 2.0), ("law", 1.0)], &[]).unwrap();
    Device::setup(descriptor, 300.15, &[("w", 1.5)], &[]).unwrap();
    assert_eq!(
        Device::setup(descriptor, 300.15, &[("w", 1.0), ("hi", 0.75)], &[]).err(),
        Some(out_of_bounds(4))
    );
}

#[test]
fn exclusions_apply_wherever_they_are_written_among_the_ranges() {
    let scratch = Scratch::new("codegen-range-order");
    let output = scratch.path().join("order.osdi");
    codegen::compile_source(
        "order.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module order(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  parameter real first = 1.0 exclude 2.0 from (0:inf);\n",
            "  parameter real between = 0.5 from (0:1) exclude 2.5 from (2:3);\n",
            "  parameter real span = 1.0 exclude (1.5:2.0) from (0:inf);\n",
            "  analog I(p, n) <+ (first + between + span) * V(p, n);\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    for (name, value) in [("first", 3.0), ("between", 2.25), ("span", 1.5)] {
        Device::setup(descriptor, 300.15, &[(name, value)], &[]).unwrap();
    }
    for (name, value, id) in [
        ("first", 2.0, 1),
        ("first", -1.0, 1),
        ("between", 2.5, 2),
        ("between", 1.5, 2),
        ("span", 1.75, 3),
    ] {
        assert_eq!(
            Device::setup(descriptor, 300.15, &[(name, value)], &[]).err(),
            Some(out_of_bounds(id)),
            "{name} = {value}"
        );
    }
}

#[test]
fn a_value_assigned_before_the_selection_that_reads_it_is_guarded_after_its_condition() {
    let scratch = Scratch::new("codegen-guard-order");
    let output = scratch.path().join("guard.osdi");
    // `x` is built before the condition of the selection, and only the
    // selection reads it, so its `if` must wait for the condition.
    codegen::compile_source(
        "guard.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module guard(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  real x;\n",
            "  analog begin\n",
            "    x = sqrt(V(p, n) * V(p, n) + 1.0);\n",
            "    I(p, n) <+ (V(p, n) > 0.0) ? x : 0.0;\n",
            "  end\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    for (v, current) in [(2.0, 5f64.sqrt()), (-2.0, 0.0)] {
        let mut point = device.evaluate(&[v, 0.0]).unwrap();
        near(
            point.residuals().unwrap()[0].resistive,
            current,
            "the current of the chosen arm",
        );
    }
}

#[test]
fn a_value_and_a_condition_that_depends_on_it_are_each_computed_where_read() {
    // `e` is read under `V > 0` or under `t > 1.5`, and `t` reads `e` under
    // the first. No one place for `e` is both after the conditions it is read
    // under and ahead of what reads it.
    let text = "`include \"disciplines.vams\"\n\
         module split_guard(p, n);\n\
         inout p, n;\n\
         electrical p, n;\n\
         real e, t, y;\n\
         analog begin\n\
         e = exp(V(p, n));\n\
         if (V(p, n) > 0.0) t = 2.0 * e; else t = 3.0 * V(p, n) + 5.0;\n\
         if (t > 1.5) y = sqrt(e); else y = 0.0;\n\
         I(p, n) <+ y + t;\n\
         end\n\
         endmodule\n";
    // Both entries of `e` are in order, so nothing is left to compute on
    // demand.
    let c = codegen::c_source_text("split_guard.va", text, &Options::default()).unwrap();
    assert_eq!(occurrences(&c, "= exp("), 2);
    assert_eq!(occurrences(&c, "if (!c->computed["), 0);
    let (_scratch, library) = compiled("split_guard", text);
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    // Each way of the two conditions that a bias can take.
    for v in [-2.0_f64, -1.0, 0.5] {
        let e = v.exp();
        let (t, slope) = if v > 0.0 {
            (2.0 * e, 2.0 * e)
        } else {
            (3.0 * v + 5.0, 3.0)
        };
        let (y, dy) = if t > 1.5 {
            (e.sqrt(), 0.5 * e.sqrt())
        } else {
            (0.0, 0.0)
        };
        let mut point = device.evaluate(&[v, 0.0]).unwrap();
        let what = format!("at {v} V");
        near(point.residuals().unwrap()[0].resistive, y + t, &what);
        let entry = point.jacobian().unwrap()[&(0, 0)];
        near(entry.resistive, dy + slope, &what);
    }
}

#[test]
fn a_nested_condition_with_a_later_entry_is_taken_from_the_array() {
    // `e` is a condition under `V > 0`, tested there by a nested guard, and
    // is read again under `t > 1.5`, so it has a second, later entry.
    let text = "`include \"disciplines.vams\"\n\
         module nested_guard(p, n);\n\
         inout p, n;\n\
         electrical p, n;\n\
         real e, t, y;\n\
         analog begin\n\
         e = V(p, n) > 1.0;\n\
         if (V(p, n) > 0.0) t = e ? 2.0 * V(p, n) : 1.0;\n\
         else t = 3.0 * V(p, n) + 5.0;\n\
         if (t > 1.5) y = 2.0 * e; else y = 0.0;\n\
         I(p, n) <+ y + t;\n\
         end\n\
         endmodule\n";
    // Loading resolves every symbol, so a call of an unwritten function fails.
    let (_scratch, library) = compiled("nested_guard", text);
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for (v, current, conductance) in [
        (-2.0, -1.0, 3.0),
        (-1.0, 2.0, 3.0),
        (0.5, 1.0, 0.0),
        (2.0, 6.0, 2.0),
    ] {
        let mut point = device.evaluate(&[v, 0.0]).unwrap();
        let what = format!("at {v} V");
        near(point.residuals().unwrap()[0].resistive, current, &what);
        let entry = point.jacobian().unwrap()[&(0, 0)];
        near(entry.resistive, conductance, &what);
    }
}

#[test]
fn param_given_and_the_scope_of_a_parameter_are_kept() {
    let scratch = Scratch::new("codegen-given");
    let output = scratch.path().join("given.osdi");
    codegen::compile_source(
        "given.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module given(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  parameter real r = 500 from (0:inf);\n",
            "  (* type = \"instance\" *) parameter real w = 2.0 from (0:inf);\n",
            "  analog I(p, n) <+ V(p, n) * ($param_given(r) / r + $param_given(w) * w);\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(param_names(descriptor), ["w", "m", "r"]);
    let conductance = |model: &[(&str, f64)], instance: &[(&str, f64)]| {
        let mut device = Device::setup(descriptor, 300.15, model, instance).unwrap();
        let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
        point.residuals().unwrap()[0].resistive
    };
    // Nothing given: neither parameter counts.
    near(conductance(&[], &[]), 0.0, "nothing given");
    // Given on the model line, or on the instance line.
    near(conductance(&[("r", 250.0)], &[]), 1.0 / 250.0, "r given");
    near(
        conductance(&[("w", 4.0)], &[]),
        4.0,
        "the default of w given on the model",
    );
    near(
        conductance(&[], &[("w", 4.0)]),
        4.0,
        "w given on the instance",
    );
    near(
        conductance(&[("r", 500.0)], &[("w", 2.0)]),
        1.0 / 500.0 + 2.0,
        "both given",
    );
    // A parameter of the instance cannot be set as a model parameter of
    // another scope than its own through the instance without the flag.
    assert_eq!(
        Device::setup(descriptor, 300.15, &[], &[("r", 1.0)]).err(),
        Some(EvalError::InvalidParameter("r".into()))
    );
}

/// The conductance a resistor sets up once from a coefficient `p` and the
/// ambient temperature, as the test computes it on its own: the two initial
/// blocks of `initialized_resistor.va` give `g = p * $temperature + 1`.
fn conductance(p: f64, temperature: f64) -> f64 {
    p * temperature + 1.0
}

/// Checks one evaluation of a two-terminal conductance `g` at `bias`: the
/// resistive residuals `(+gV, -gV)`, no charge, the Jacobian rows `(g, -g)`
/// and `(-g, g)`, and the Jacobian against finite differences.
fn check_conductance(device: &mut Device<'_>, g: f64, bias: [f64; 2], what: &str) {
    let v = bias[0] - bias[1];
    let mut point = device.evaluate(&bias).unwrap();
    let residual = point.residuals().unwrap();
    near(
        residual[0].resistive,
        g * v,
        &format!("{what}: the current leaves the first node"),
    );
    near(
        residual[1].resistive,
        -g * v,
        &format!("{what}: the current enters the second"),
    );
    near(residual[0].reactive, 0.0, &format!("{what}: no charge"));
    near(residual[1].reactive, 0.0, &format!("{what}: no charge"));
    let jacobian = point.jacobian().unwrap();
    assert_eq!(jacobian.len(), 4, "{what}");
    for (row, col) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        let entry = jacobian[&(row, col)];
        near(
            entry.resistive,
            if row == col { g } else { -g },
            &format!("{what}: the entry ({row}, {col})"),
        );
        near(entry.reactive, 0.0, &format!("{what}: no capacitance"));
    }
    let report = device.check_jacobian(&bias, Tolerance::default()).unwrap();
    assert!(report.passed(), "{what}: {report:?}");
}

#[test]
fn the_initial_blocks_of_a_fixture_give_each_instance_its_own_conductance_at_setup() {
    let library = Library::open(&libraries().initialized_resistor).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.name(), Some("initialized_resistor"));
    assert_eq!(node_names(descriptor), ["a", "b"]);
    assert_eq!(param_names(descriptor), ["p", "m"]);
    assert_eq!(
        descriptor.param_opvar().next().unwrap().kind(),
        param::KIND_INST
    );
    // The conductance is constant in time, as a parameter is.
    for entry in descriptor.jacobian_entries() {
        assert_eq!(
            entry.flags,
            jacobian_entry::RESIST | jacobian_entry::RESIST_CONST
        );
    }

    // One instance: at two distinct biases, and again at the first.
    let (p, temperature) = (2e-3, 300.15);
    let mut device = Device::setup(descriptor, temperature, &[], &[("p", p)]).unwrap();
    for (bias, what) in [
        ([1.0, 0.0], "at 1 V"),
        ([-0.3, 0.9], "at -1.2 V"),
        ([1.0, 0.0], "at 1 V again"),
    ] {
        check_conductance(&mut device, conductance(p, temperature), bias, what);
    }

    // Fresh instances inherit the model-line value, override it, or take
    // the declared default when neither line supplies one.
    let (pa, ta, pb, tb) = (1e-3, 300.15, 4e-3, 273.15);
    let mut device = Device::setup(descriptor, ta, &[("p", pb)], &[]).unwrap();
    check_conductance(
        &mut device,
        conductance(pb, ta),
        [0.5, 0.0],
        "p on the model line",
    );
    let mut device = Device::setup(descriptor, tb, &[("p", pb)], &[("p", pa)]).unwrap();
    check_conductance(
        &mut device,
        conductance(pa, tb),
        [0.5, 0.0],
        "the instance line wins",
    );
    let mut device = Device::setup(descriptor, ta, &[], &[]).unwrap();
    check_conductance(
        &mut device,
        conductance(1e-3, ta),
        [0.5, 0.0],
        "the default",
    );

    // The C computes the value once, in setup_instance, and eval reads it
    // there: neither the parameter nor the temperature is named again.
    let c = codegen::c_source_text(
        "initialized_resistor.va",
        INITIALIZED_RESISTOR,
        &Options::default(),
    )
    .unwrap();
    let setup = c.find("static void m0_setup_instance(").unwrap();
    let eval = c.find("static uint32_t m0_eval(").unwrap();
    let stored = c.find("in->s_g = ").expect("the conductance is stored");
    assert!(
        setup < stored && stored < eval,
        "stored by setup_instance:\n{c}"
    );
    assert!(c.contains(
        "double s_g; /* the value `g` holds after its declaration and the `analog initial` blocks (3.2, 5.2.1) */"
    ));
    let body = &c[eval..];
    assert!(
        body.contains("in->s_g"),
        "eval reads the stored value:\n{body}"
    );
    assert!(
        !body.contains("in->temperature") && !body.contains("in->p_p"),
        "and computes it again:\n{body}"
    );
}

#[test]
fn a_switched_capacitor_omits_resistive_offsets_and_overwritten_setup_work() {
    let source = r#"`include "disciplines.vams"
module cap(a, b);
  inout a, b;
  electrical a, b;
  parameter real p = 1.0;
  real c, current;
  analog initial c = sqrt(p);
  analog begin
    if (V(a, b) > 0.0) c = 5.0;
    c = 2.0;
    if (p) current = c * ddt(V(a, b));
    I(a, b) <+ current;
  end
endmodule
"#;
    let options = Options::default();
    let c = codegen::c_source_text("cap.va", source, &options).unwrap();
    assert!(!c.contains("double s_c;"));
    assert!(!c.contains("sqrt("));

    let scratch = Scratch::new("charge-only-setup");
    let output = scratch.path().join("cap.osdi");
    codegen::compile_source("cap.va", source, &output, &options).unwrap();
    let library = Library::open(output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    for node in descriptor.nodes() {
        assert_eq!(node.raw().resist_residual_off, NO_OFFSET);
        assert_ne!(node.raw().react_residual_off, NO_OFFSET);
    }
    let mut device = Device::setup(descriptor, 300.0, &[], &[]).unwrap();
    let mut point = device.evaluate(&[1.5, 0.0]).unwrap();
    let residuals = point.residuals().unwrap();
    assert_eq!((residuals[0].reactive, residuals[1].reactive), (3.0, -3.0));
}

/// Two instances of the model of `library`, on one model set up with two
/// settings of its instance parameter `p` and two temperatures, evaluated
/// in turn: each keeps the conductance `conductance(p, T)` it set up, for
/// the fixture whose `analog initial` blocks assign it and the fixture that
/// declares the value its initial block reads.
fn instances_keep_their_own_conductances(library: &Path) {
    let library = Library::open(library).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let raw = descriptor.raw();
    assert_eq!(node_names(descriptor), ["a", "b"]);
    assert_eq!((raw.num_terminals, raw.num_states), (2, 0));
    let param = descriptor.param_opvar().next().unwrap();
    assert_eq!(
        (param.name(), param.kind(), param.ty()),
        (Some("p"), param::KIND_INST, param::TY_REAL)
    );

    let mut model = zeroed(raw.model_size);
    let model = model.as_mut_ptr().cast();
    let mut instances = [zeroed(raw.instance_size), zeroed(raw.instance_size)];
    let mut end = null_mut();
    let mut params = OsdiSimParas {
        names: &raw mut end,
        vals: null_mut(),
        names_str: &raw mut end,
        vals_str: null_mut(),
    };
    let mut result = OsdiInitInfo {
        flags: 0,
        num_errors: 0,
        errors: null_mut(),
    };
    // SAFETY: the model and instance buffers are aligned, zeroed and sized
    // by the descriptor. The empty parameter lists are null-terminated.
    unsafe { raw.setup_model.unwrap()(null_mut(), model, &mut params, &mut result) };
    assert_eq!((result.flags, result.num_errors), (0, 0));

    let mapping = raw.node_mapping_offset as usize;
    assert!(mapping.is_multiple_of(align_of::<u32>()));
    assert!(mapping + size_of::<[u32; 2]>() <= raw.instance_size as usize);
    let settings = [(2e-3, 300.0), (3e-3, 400.0)];
    for (instance, (p, temperature)) in instances.iter_mut().zip(settings) {
        let inst = instance.as_mut_ptr().cast::<c_void>();
        // SAFETY: parameter zero is the fixture's scalar real instance
        // parameter. The mapping fits the buffer and addresses the two
        // voltage slots supplied to eval below.
        unsafe {
            let ptr = raw.access.unwrap()(inst, model, 0, access_flag::SET | access_flag::INSTANCE);
            assert!(!ptr.is_null());
            ptr.cast::<f64>().write(p);
            raw.setup_instance.unwrap()(
                null_mut(),
                inst,
                model,
                temperature,
                raw.num_terminals,
                &mut params,
                &mut result,
            );
            assert_eq!((result.flags, result.num_errors), (0, 0));
            inst.byte_add(mapping).cast::<[u32; 2]>().write([0, 1]);
        }
    }

    for (index, voltage) in [(0, 1.0), (1, 1.0), (0, -1.5), (1, -1.5), (0, 1.0)] {
        let inst = instances[index].as_mut_ptr().cast();
        let mut bias = [voltage, 0.0];
        let mut info = OsdiSimInfo {
            paras: params,
            abstime: 0.0,
            prev_solve: bias.as_mut_ptr(),
            prev_state: null_mut(),
            next_state: null_mut(),
            flags: calc::RESIST_RESIDUAL | calc::ANALYSIS_DC | calc::ANALYSIS_STATIC,
        };
        let mut current = [0.0; 2];
        // SAFETY: both instances were set up on this model. The fixture has
        // no states and its two nodes map into both bias and current.
        unsafe {
            assert_eq!(raw.eval.unwrap()(null_mut(), inst, model, &mut info), 0);
            raw.load_residual_resist.unwrap()(inst, model, current.as_mut_ptr());
        }
        let (p, temperature) = settings[index];
        let expected = conductance(p, temperature) * voltage;
        near(current[0], expected, "current at a");
        near(current[1], -expected, "current at b");
    }
}

#[test]
fn initialized_instances_share_one_model_and_keep_their_own_conductances() {
    let libraries = libraries();
    instances_keep_their_own_conductances(&libraries.initialized_resistor);
    instances_keep_their_own_conductances(&libraries.declared_resistor);
}

#[test]
fn a_fixture_declaring_its_values_is_the_fixture_whose_initial_blocks_assign_them() {
    // `declared_resistor.va` gives `x` its value in the declaration and
    // lets one initial block read it to replace the value `g` was declared
    // with; `initialized_resistor.va` assigns both in initial blocks. The
    // loaded devices agree on every residual and every Jacobian entry, at
    // three biases, with the parameter at its default, on the model line
    // and on the instance line.
    let libraries = libraries();
    let [declared, initialized] = [
        (&libraries.declared_resistor),
        (&libraries.initialized_resistor),
    ]
    .map(|path| Library::open(path).unwrap());
    let descriptors = [
        declared.descriptor(0).unwrap(),
        initialized.descriptor(0).unwrap(),
    ];
    assert_eq!(
        descriptors.map(|descriptor| descriptor.name()),
        [Some("declared_resistor"), Some("initialized_resistor")]
    );
    assert_eq!(descriptors.map(param_names), [["p", "m"], ["p", "m"]]);
    for (model, instance, temperature, p) in [
        (&[][..], &[][..], 300.15, 1e-3),
        (&[("p", 4e-3)][..], &[][..], 350.0, 4e-3),
        (&[("p", 4e-3)][..], &[("p", 1e-3)][..], 273.15, 1e-3),
    ] {
        let mut devices = descriptors
            .map(|descriptor| Device::setup(descriptor, temperature, model, instance).unwrap());
        let g = conductance(p, temperature);
        for bias in [[1.0, 0.0], [-0.3, 0.9], [1.0, 0.0]] {
            let mut points = devices
                .each_mut()
                .map(|device| device.evaluate(&bias).unwrap());
            let residuals = points.each_mut().map(|point| point.residuals().unwrap());
            let jacobians = points.each_mut().map(|point| point.jacobian().unwrap());
            let v = bias[0] - bias[1];
            for (row, sign) in [(0, 1.0), (1, -1.0)] {
                let found = residuals.each_ref().map(|residual| residual[row]);
                assert_eq!(found[0], found[1], "the residual of row {row} at {bias:?}");
                near(
                    found[0].resistive,
                    sign * g * v,
                    "the residual of row {row}",
                );
                near(found[0].reactive, 0.0, "no charge");
            }
            for (row, col) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let found = jacobians.each_ref().map(|jacobian| jacobian[&(row, col)]);
                assert_eq!(found[0], found[1], "the entry ({row}, {col}) at {bias:?}");
                near(
                    found[0].resistive,
                    if row == col { g } else { -g },
                    "the entry ({row}, {col})",
                );
                near(found[0].reactive, 0.0, "no capacitance");
            }
            for device in devices.iter_mut() {
                let report = device.check_jacobian(&bias, Tolerance::default()).unwrap();
                assert!(report.passed(), "{report:?}");
            }
        }
    }

    // The C computes the value once, in setup_instance, over the parameter
    // and the temperature the declaration names, and eval reads it stored.
    let c = codegen::c_source_text(
        "declared_resistor.va",
        DECLARED_RESISTOR,
        &Options::default(),
    )
    .unwrap();
    let setup = c.find("static void m0_setup_instance(").unwrap();
    let eval = c.find("static uint32_t m0_eval(").unwrap();
    let stored = c.find("in->s_g = ").expect("the conductance is stored");
    assert!(
        setup < stored && stored < eval,
        "stored by setup_instance:\n{c}"
    );
    // The declared value of x is read by the initial block within the setup
    // block, so x alone needs no instance storage.
    assert!(c.contains("double s_g;"));
    assert!(!c.contains("double s_x;"));
    let body = &c[eval..];
    assert!(
        body.contains("in->s_g"),
        "eval reads the stored value:\n{body}"
    );
    assert!(
        !body.contains("in->p_p") && !body.contains("in->temperature"),
        "and names neither again:\n{body}"
    );
}

#[test]
fn a_model_with_only_model_parameter_declarations_initializes_from_them() {
    let scratch = Scratch::new("codegen-initial-model");
    let output = scratch.path().join("model-parameters.osdi");
    // k is a model parameter, and the blocks read whether the model line
    // gave it: the conductance is k * $temperature, and 1 more where it did.
    let source = concat!(
        "`include \"disciplines.vams\"\n",
        "module thermal(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  parameter real k = 2.0;\n",
        "  real g, given;\n",
        "  analog initial g = k * $temperature;\n",
        "  analog initial given = $param_given(k);\n",
        "  analog I(a, b) <+ (g + given) * V(a, b);\n",
        "endmodule\n",
    );
    codegen::compile_source("thermal.va", source, &output, &Options::default()).unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(param_names(descriptor), ["m", "k"]);
    assert_eq!(descriptor.raw().num_instance_params, 1);
    // The closed form with the effective default, which nothing gave, and
    // with the model parameter.
    let mut device = Device::setup(descriptor, 350.0, &[], &[]).unwrap();
    check_conductance(
        &mut device,
        2.0 * 350.0,
        [1.0, -1.0],
        "the default of k, which nothing gave",
    );
    let mut device = Device::setup(descriptor, 300.15, &[("k", 0.5)], &[]).unwrap();
    check_conductance(
        &mut device,
        0.5 * 300.15 + 1.0,
        [1.0, -1.0],
        "k on the model line",
    );

    // An empty initial block gives no value to set up, and compiles all the
    // same.
    let output = scratch.path().join("empty.osdi");
    let source = concat!(
        "`include \"disciplines.vams\"\n",
        "module empty(a, b);\n",
        "  inout a, b;\n",
        "  electrical a, b;\n",
        "  real x;\n",
        "  analog initial ;\n",
        "  analog initial begin end\n",
        "  analog I(a, b) <+ V(a, b) / 1k;\n",
        "endmodule\n",
    );
    let c = codegen::c_source_text("empty.va", source, &Options::default()).unwrap();
    assert!(!c.contains("double s_") && !c.contains("in->s_"), "{c}");
    codegen::compile_source("empty.va", source, &output, &Options::default()).unwrap();
    let library = Library::open(&output).unwrap();
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    check_conductance(&mut device, 1e-3, [1.0, 0.0], "the empty block");
}

#[test]
fn every_module_of_a_file_becomes_a_descriptor() {
    let scratch = Scratch::new("codegen-modules");
    let output = scratch.path().join("pair.osdi");
    let compiled = codegen::compile_source(
        "pair.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module first(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  parameter real g = 1m;\n",
            "  analog I(p, n) <+ g * V(p, n);\n",
            "endmodule\n",
            "module second(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  parameter real c = 1p;\n",
            "  analog I(p, n) <+ c * ddt(V(p, n));\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    )
    .unwrap();
    assert_eq!(compiled.modules, ["first", "second"]);
    let library = Library::open(&output).unwrap();
    assert_eq!(library.len(), 2);
    let first = library.descriptor(0).unwrap();
    assert_eq!(first.name(), Some("first"));
    assert_eq!(param_names(first), ["m", "g"]);
    assert_eq!(flags(first), ["resist const"; 4]);
    let second = library.descriptor(1).unwrap();
    assert_eq!(second.name(), Some("second"));
    assert_eq!(param_names(second), ["m", "c"]);
    assert_eq!(flags(second), ["react const"; 4]);
    // Each descriptor drives its own data: the same instance storage is not
    // shared, and each evaluates as it declares.
    let mut device = Device::setup(first, 300.15, &[("g", 2e-3)], &[]).unwrap();
    let mut point = device.evaluate(&[1.5, 0.0]).unwrap();
    near(
        point.residuals().unwrap()[0].resistive,
        3e-3,
        "the conductance of the first",
    );
    let mut device = Device::setup(second, 300.15, &[("c", 2e-12)], &[]).unwrap();
    let mut point = device.evaluate(&[1.5, 0.0]).unwrap();
    near(
        point.residuals().unwrap()[0].reactive,
        3e-12,
        "the charge of the second",
    );
}

#[test]
fn the_no_op_callbacks_are_written_once_per_library_and_shared_by_its_descriptors() {
    let c = codegen::c_source_text("mixed.va", MIXED_NOISE, &Options::default()).unwrap();
    // One limiting no-op for the library, which both slots of each of the
    // four descriptors name: one definition and eight references, and no
    // module a pair of its own.
    assert_eq!(occurrences(&c, "compactc_no_limit"), 9, "{c}");
    assert_eq!(occurrences(&c, "static void compactc_no_limit("), 1, "{c}");
    assert_eq!(
        occurrences(
            &c,
            "        compactc_no_limit, compactc_no_limit, /* §5.1.31, §5.1.32 */"
        ),
        4,
        "{c}"
    );
    for module in 0..4 {
        let pair = format!("m{module}_load_limit_rhs");
        assert!(!c.contains(&pair), "{pair} is still written:\n{c}");
    }
    // One noise no-op, a definition and the two references of the modules
    // without a source; each module with a source has a load_noise of its
    // own, which its descriptor names.
    assert_eq!(occurrences(&c, "compactc_no_noise"), 3, "{c}");
    assert_eq!(occurrences(&c, "static void compactc_no_noise("), 1, "{c}");
    for (module, load) in [(0, "compactc_no_noise"), (1, "compactc_no_noise")] {
        let slot = format!("        {load}, m{module}_load_residual_resist, m{module}_load_residual_react, /* §5.1.27-5.1.29 */");
        assert_eq!(occurrences(&c, &slot), 1, "{slot:?}:\n{c}");
        assert!(
            !c.contains(&format!("static void m{module}_load_noise(")),
            "{c}"
        );
    }
    for module in [2, 3] {
        let slot = format!("        m{module}_load_noise, m{module}_load_residual_resist, m{module}_load_residual_react, /* §5.1.27-5.1.29 */");
        assert_eq!(occurrences(&c, &slot), 1, "{slot:?}:\n{c}");
        assert_eq!(
            occurrences(&c, &format!("static void m{module}_load_noise(")),
            1,
            "{c}"
        );
    }
    // Both are the library's own: static, so no symbol leaves the library,
    // and the exports of §2.1 and §4.1.1 are as they were.
    assert!(c.contains("uint32_t OSDI_NUM_DESCRIPTORS = 4u;"), "{c}");
    assert!(c.contains("OsdiDescriptor OSDI_DESCRIPTORS[4] = {"), "{c}");
    assert!(
        c.contains("void (*osdi_log)(void *handle, char *msg, unsigned int lvl) = 0;"),
        "{c}"
    );
}

#[test]
fn the_shared_no_ops_write_nothing_and_each_module_with_noise_keeps_its_densities() {
    let scratch = Scratch::new("codegen-shared-no-ops");
    let output = scratch.path().join("mixed.osdi");
    let compiled =
        codegen::compile_source("mixed.va", MIXED_NOISE, &output, &Options::default()).unwrap();
    assert_eq!(
        compiled.modules,
        ["quiet_r", "quiet_c", "thermal_r", "flicker_r"]
    );
    let library = Library::open(&output).unwrap();
    let descriptors: Vec<_> = library.descriptors().collect();
    assert_eq!(
        descriptors
            .iter()
            .map(|descriptor| descriptor.name())
            .collect::<Vec<_>>(),
        [
            Some("quiet_r"),
            Some("quiet_c"),
            Some("thermal_r"),
            Some("flicker_r")
        ]
    );
    // Every slot of every descriptor is populated, as of one module alone;
    // the limiting slots all name the one function of the library.
    for descriptor in &descriptors {
        let raw = descriptor.raw();
        for present in [
            raw.load_noise.is_some(),
            raw.load_residual_resist.is_some(),
            raw.load_residual_react.is_some(),
            raw.load_limit_rhs_resist.is_some(),
            raw.load_limit_rhs_react.is_some(),
            raw.load_spice_rhs_dc.is_some(),
            raw.load_spice_rhs_tran.is_some(),
            raw.load_jacobian_resist.is_some(),
            raw.load_jacobian_react.is_some(),
            raw.load_jacobian_tran.is_some(),
        ] {
            assert!(present, "{}", descriptor.name().unwrap());
        }
        assert!(
            fn_addr_eq(
                raw.load_limit_rhs_resist.unwrap(),
                raw.load_limit_rhs_react.unwrap()
            ),
            "{}: both limiting slots name one function",
            descriptor.name().unwrap()
        );
        assert!(fn_addr_eq(
            raw.load_limit_rhs_resist.unwrap(),
            descriptors[0].raw().load_limit_rhs_resist.unwrap()
        ));
    }
    assert!(library.lim_functions().is_empty());
    // The noise: the two modules without a source name one function, which
    // the two with a source do not name; those name two of their own. The
    // tables and the metadata say the same.
    let quiet = descriptors[0].raw().load_noise.unwrap();
    let load_noise = |index: usize| descriptors[index].raw().load_noise.unwrap();
    assert!(fn_addr_eq(load_noise(1), quiet));
    assert!(!fn_addr_eq(load_noise(2), quiet));
    assert!(!fn_addr_eq(load_noise(3), quiet));
    assert!(!fn_addr_eq(load_noise(2), load_noise(3)));
    for (descriptor, sources) in descriptors.iter().zip([0, 0, 1, 1]) {
        assert_eq!(descriptor.raw().num_noise_src, sources);
        assert_eq!(descriptor.noise_sources().len() as u32, sources);
        for node in descriptor.nodes() {
            assert_eq!(node.raw().resist_limit_rhs_off, NO_OFFSET);
            assert_eq!(node.raw().react_limit_rhs_off, NO_OFFSET);
        }
    }
    assert_eq!(
        descriptors[2].noise_sources().next().unwrap().name(),
        Some("thermal")
    );
    assert_eq!(
        descriptors[3].noise_sources().next().unwrap().name(),
        Some("flicker")
    );
    // Through a module without a source, the three callbacks write nothing:
    // destinations filled with a sentinel come back as they went in.
    let raw = descriptors[0].raw();
    let mut model = zeroed(raw.model_size);
    let mut instance = zeroed(raw.instance_size);
    let model = model.as_mut_ptr().cast::<c_void>();
    let instance = instance.as_mut_ptr().cast::<c_void>();
    let (mut rhs, mut densities, mut logarithms) = ([SENTINEL; 4], [SENTINEL; 4], [SENTINEL; 4]);
    // SAFETY: §3 asks zero-filled, aligned storage of the sizes of the
    // descriptor for the model and the instance. Each destination is valid
    // for four doubles, which covers the two unknowns the limiting loads
    // address and the `num_noise_src` doubles load_noise writes, of which
    // this descriptor has none.
    unsafe {
        raw.load_limit_rhs_resist.unwrap()(instance, model, rhs.as_mut_ptr());
        raw.load_limit_rhs_react.unwrap()(instance, model, rhs.as_mut_ptr());
        raw.load_noise.unwrap()(
            instance,
            model,
            1.0e3,
            densities.as_mut_ptr(),
            logarithms.as_mut_ptr(),
        );
    }
    assert_eq!(rhs, [SENTINEL; 4], "the limiting loads");
    assert_eq!(densities, [SENTINEL; 4], "load_noise");
    assert_eq!(logarithms, [SENTINEL; 4], "ln_noise_dens");
    // Each module with a source writes the density it declares, from its
    // own parameters, and one without a source asks the library for nothing.
    let (kf, ef) = (1e-12, 1.3);
    for (temperature, r) in [(300.15, 1.0e3), (350.0, 2.5e3)] {
        let mut device = Device::setup(descriptors[2], temperature, &[("r", r)], &[]).unwrap();
        let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
        for freq in [1.0, 1.0e4] {
            let written = point.noise_densities(freq).unwrap();
            assert_eq!(written.len(), 1);
            near(
                written[0],
                4.0 * P_K * temperature / r,
                "at {temperature} K, {r} Ohm: the thermal noise of thermal_r",
            );
        }
        let mut device = Device::setup(
            descriptors[3],
            temperature,
            &[("r", r), ("kf", kf), ("ef", ef)],
            &[],
        )
        .unwrap();
        let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
        for freq in [1.0, 1.0e4] {
            let written = point.noise_densities(freq).unwrap();
            assert_eq!(written.len(), 1);
            near(
                written[0],
                kf * freq.powf(-ef),
                "at {freq} Hz: the flicker noise of flicker_r",
            );
        }
    }
    let mut device = Device::setup(descriptors[1], 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    assert_eq!(point.noise_densities(1.0).unwrap(), Vec::<f64>::new());
}

#[test]
fn a_library_in_which_every_module_has_a_noise_source_still_compiles_and_loads() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "`include \"constants.vams\"\n",
        "module first(p, n);\n",
        "  inout p, n;\n",
        "  electrical p, n;\n",
        "  parameter real r = 1k;\n",
        "  analog I(p, n) <+ V(p, n) / r + white_noise(4.0 * `P_K * $temperature / r, \"thermal\");\n",
        "endmodule\n",
        "module second(p, n);\n",
        "  inout p, n;\n",
        "  electrical p, n;\n",
        "  parameter real c = 1p;\n",
        "  analog I(p, n) <+ c * ddt(V(p, n)) + white_noise(1e-24, \"white\");\n",
        "endmodule\n",
    );
    // No module needs the noise no-op, so none is written; the limiting
    // no-op is still the one of the library.
    let c = codegen::c_source_text("pair.va", text, &Options::default()).unwrap();
    assert!(!c.contains("compactc_no_noise"), "{c}");
    assert_eq!(occurrences(&c, "compactc_no_limit"), 5, "{c}");
    let scratch = Scratch::new("codegen-all-noisy");
    let output = scratch.path().join("pair.osdi");
    let compiled = codegen::compile_source("pair.va", text, &output, &Options::default()).unwrap();
    assert_eq!(compiled.modules, ["first", "second"]);
    let library = Library::open(&output).unwrap();
    assert_eq!(library.len(), 2);
    let first = library.descriptor(0).unwrap();
    let second = library.descriptor(1).unwrap();
    for descriptor in [first, second] {
        let raw = descriptor.raw();
        for present in [
            raw.load_noise.is_some(),
            raw.load_residual_resist.is_some(),
            raw.load_residual_react.is_some(),
            raw.load_limit_rhs_resist.is_some(),
            raw.load_limit_rhs_react.is_some(),
            raw.load_spice_rhs_dc.is_some(),
            raw.load_spice_rhs_tran.is_some(),
            raw.load_jacobian_resist.is_some(),
            raw.load_jacobian_react.is_some(),
            raw.load_jacobian_tran.is_some(),
        ] {
            assert!(present, "{}", descriptor.name().unwrap());
        }
        assert_eq!(raw.num_noise_src, 1);
    }
    assert!(!fn_addr_eq(
        first.raw().load_noise.unwrap(),
        second.raw().load_noise.unwrap()
    ));
    let mut device = Device::setup(first, 300.15, &[("r", 2.0e3)], &[]).unwrap();
    let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
    let written = point.noise_densities(1.0).unwrap();
    assert_eq!(written.len(), 1);
    near(
        written[0],
        4.0 * P_K * 300.15 / 2.0e3,
        "the thermal noise of the first",
    );
    let mut device = Device::setup(second, 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    let written = point.noise_densities(1.0e3).unwrap();
    assert_eq!(written.len(), 1);
    near(written[0], 1e-24, "the white noise of the second");
}

#[test]
fn a_source_error_fails_the_compilation_with_its_location_and_leaves_no_library() {
    let scratch = Scratch::new("codegen-errors");
    let output = scratch.path().join("model.osdi");
    let compile = |name: &str, text: &str| {
        let result = codegen::compile_source(name, text, &output, &Options::default());
        assert!(
            !output.exists(),
            "a failed compilation leaves nothing at {}",
            output.display()
        );
        let Err(Error::Source(rendered)) = &result else {
            panic!("{name} does not compile: {result:?}");
        };
        let c = codegen::c_source_text(name, text, &Options::default());
        assert!(
            matches!(c, Err(Error::Source(_))),
            "{name}: the C alone reports it too"
        );
        rendered.clone()
    };

    // The flow through an entire port is a different quantity from a
    // two-terminal branch current. Preserve its source location.
    let port = "`include \"disciplines.vams\"\nmodule m(p,n);\n  inout p,n; electrical p,n;\n  analog I(n) <+ I(<p>);\nendmodule\n";
    let rendered = compile("port.va", port);
    assert!(
        rendered.contains("port.va:4:18: error:") && rendered.contains("flow probe through a port"),
        "{rendered}"
    );
    let quiet = Options {
        max_diagnostics: 0,
        ..Options::default()
    };
    assert!(matches!(
        codegen::c_source_text("port.va", port, &quiet),
        Err(Error::Source(_))
    ));

    // Each stage of the front end, with the file, line and column.
    let rendered = compile(
        "syntax.va",
        "`include \"disciplines.vams\"\nmodule m(p, n);\n  inout p, n;\n  electrical p, n;\n  analog I(p, n) <+ ;\nendmodule\n",
    );
    assert!(
        rendered.contains("syntax.va:5:21: error: expected the value contributed to the branch"),
        "{rendered}"
    );
    let rendered = compile(
        "undeclared.va",
        "`include \"disciplines.vams\"\nmodule m(p, n);\n  inout p, n;\n  electrical p, n;\n  analog I(p, n) <+ V(p, n) / r;\nendmodule\n",
    );
    assert!(
        rendered.contains("undeclared.va:5:31: error:"),
        "{rendered}"
    );
    let rendered = compile(
        "missing.va",
        "`include \"disciplines.vams\"\n`include \"no_such_header.vams\"\nmodule m(p, n);\nendmodule\n",
    );
    assert!(
        rendered
            .contains("missing.va:2:1: error: cannot find include file \"no_such_header.vams\""),
        "{rendered}"
    );

    // What the code generation does not write: a port declared as ground,
    // and an attribute value it does not know.
    let rendered = compile(
        "grounded.va",
        "`include \"disciplines.vams\"\nmodule m(p, n);\n  inout p, n;\n  electrical p, n;\n  ground p;\n  analog I(p, n) <+ V(p, n) / 1k;\nendmodule\n",
    );
    assert!(
        rendered.contains("grounded.va:5:10: error: the port `p` is declared as ground"),
        "{rendered}"
    );
    let rendered = compile(
        "typed.va",
        "`include \"disciplines.vams\"\nmodule m(p, n);\n  inout p, n;\n  electrical p, n;\n  (* type = \"weird\" *) parameter real r = 1k;\n  analog I(p, n) <+ V(p, n) / r;\nendmodule\n",
    );
    assert!(
        rendered
            .contains("typed.va:5:6: error: the attribute `type` of the parameter `r` is `weird`"),
        "{rendered}"
    );

    // A noise function where no noise source stands: assigned to a variable,
    // inside `ddt` or another function, multiplied by another noise
    // function, or contributed to a potential. Each is reported where the
    // call stands, with the file, line and column.
    let framed = |body: &str| {
        format!(
            "`include \"disciplines.vams\"\nmodule m(p, n);\n  inout p, n;\n  electrical p, n;\n  parameter real r = 1k;\n  real x;\n  analog begin\n    {}\n  end\nendmodule\n",
            body
        )
    };
    let stray = "`white_noise` is a noise function";
    for (name, body, needle, message) in [
        (
            "assigned.va",
            "x = white_noise(r);",
            "white_noise(r)",
            stray,
        ),
        (
            "derived.va",
            "I(p, n) <+ V(p, n) / r + ddt(white_noise(r));",
            "white_noise(r)",
            stray,
        ),
        (
            "function.va",
            "I(p, n) <+ V(p, n) / r + sqrt(white_noise(r));",
            "white_noise(r)",
            stray,
        ),
        (
            "product.va",
            "I(p, n) <+ V(p, n) / r + white_noise(r) * flicker_noise(r, 1.0);",
            "white_noise(r) * flicker_noise(r, 1.0)",
            "two noise functions are multiplied",
        ),
        (
            "potential.va",
            "V(p, n) <+ r * I(p, n) + white_noise(r);",
            "white_noise(r)",
            "a noise source is contributed to the flow of a branch, not to its potential",
        ),
    ] {
        let text = framed(body);
        let rendered = compile(name, &text);
        let (line, column) = place(&text, needle);
        let at = format!("{line}:{column}: error: {message}");
        assert!(
            rendered.contains(&at),
            "{name}: {at:?} is not in:\n{rendered}"
        );
    }

    // Initial-block diagnostics point to the unsupported statement or expression.
    for (name, body, needle, message) in [
        (
            "initial-task.va",
            "analog initial $display(x);",
            "$display(x);",
            "the lowering does not support `$display` in an `analog initial` block yet",
        ),
        (
            "initial-access.va",
            "analog initial x = V(p, n);",
            "V(p, n)",
            "an access function shall not be used in an `analog initial` block",
        ),
        (
            "initial-operator.va",
            "analog initial x = ddt(1.0);",
            "ddt(1.0)",
            "the analog operator `ddt` shall not be used in an `analog initial` block",
        ),
        (
            "initial-contribution.va",
            "analog initial I(p, n) <+ 1.0;",
            "I(p, n) <+ 1.0;",
            "a contribution shall not stand in an `analog initial` block",
        ),
        (
            "declared-access.va",
            "real y = V(p, n);",
            "V(p, n)",
            "an access function shall not be used in the initial value of a variable declaration",
        ),
        (
            "declared-operator.va",
            "real y = ddt(1.0);",
            "ddt(1.0)",
            "the analog operator `ddt` shall not be used in the initial value of a variable declaration",
        ),
        (
            "declared-variable.va",
            "real y = x + 1.0;",
            "x + 1.0",
            "`x` is a variable and shall not be read in the initial value of a variable declaration: the value is in place before any assignment runs, so it shall be a constant or parameter expression",
        ),
        (
            "declared-net.va",
            "electrical c = 0;",
            "0",
            "the semantic stage does not lower an initial value in the declaration of a net: the interface gives an unknown no starting value, so the solver would never read it",
        ),
    ] {
        let text = format!(
            "`include \"disciplines.vams\"\nmodule m(p, n);\n  inout p, n;\n  electrical p, n;\n  real x;\n  {body}\n  analog I(p, n) <+ 1.0;\nendmodule\n"
        );
        let rendered = compile(name, &text);
        let (line, column) = place(&text, needle);
        let at = format!("{line}:{column}: error: {message}");
        assert!(
            rendered.contains(&at),
            "{name}: {at:?} is not in:\n{rendered}"
        );
    }

    // The path is free again once a good source compiles to it.
    codegen::compile_source("resistor.va", RESISTOR, &output, &Options::default()).unwrap();
    assert!(output.is_file());
}

#[test]
fn a_missing_or_failing_toolchain_fails_with_a_useful_error_and_leaves_no_library() {
    let scratch = Scratch::new("codegen-toolchain");
    let output = scratch.path().join("model.osdi");

    let options = Options {
        compiler: Some("compactc-no-such-compiler".into()),
        ..Options::default()
    };
    let error = codegen::compile_source("resistor.va", RESISTOR, &output, &options)
        .err()
        .unwrap();
    let Error::Toolchain(message) = &error else {
        panic!("{error:?}");
    };
    assert!(
        message.contains("no C compiler could be run (tried compactc-no-such-compiler)"),
        "{message}"
    );
    assert!(message.contains("set CC or Options::compiler"), "{message}");
    assert_eq!(error.to_string(), message.clone());
    assert!(!output.exists());

    // A compiler that runs and fails: its own words are the error.
    let options = Options {
        compiler: Some("false".into()),
        ..Options::default()
    };
    let error = codegen::compile_source("resistor.va", RESISTOR, &output, &options)
        .err()
        .unwrap();
    let Error::Toolchain(message) = &error else {
        panic!("{error:?}");
    };
    assert!(
        message.contains("the C compiler false failed (exit status 1)"),
        "{message}"
    );
    assert!(message.contains(" -o "), "the command is named: {message}");
    assert!(!output.exists());
    // Nothing of the compilation is left beside the output either.
    let left: Vec<_> = std::fs::read_dir(scratch.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // An output in a directory that is not, named as such.
    let output = scratch.path().join("no-such-dir").join("model.osdi");
    let error = codegen::compile_source("resistor.va", RESISTOR, &output, &Options::default())
        .err()
        .unwrap();
    assert!(
        matches!(&error, Error::Write { path, source } if path == &output
            && source.kind() == std::io::ErrorKind::NotFound),
        "{error:?}"
    );
    assert!(
        error.to_string().contains("no-such-dir"),
        "{}",
        error.to_string()
    );
}

#[test]
fn the_c_source_alone_names_the_model_and_its_routines() {
    let c = codegen::c_source_text("resistor.va", RESISTOR, &Options::default()).unwrap();
    assert!(
        c.starts_with("/* Generated by compactc from resistor.va."),
        "{c}"
    );
    for text in [
        "#include <math.h>",
        // Clang 11 and Apple Clang 12 reject the exceptions clause. The
        // compiler of the standalone C must decide whether to enable it.
        concat!(
            "#if defined(__clang__) && (defined(__apple_build_version__) \\\n",
            "    ? __clang_major__ >= 13 : __clang_major__ >= 12)\n",
            "#pragma clang fp exceptions(maytrap)\n",
            "#endif"
        ),
        "typedef struct m0_Model {",
        "typedef struct m0_Instance {",
        "static void *m0_access(",
        "static void m0_setup_model(",
        "static void m0_setup_instance(",
        "static uint32_t m0_eval(",
        "static void m0_load_jacobian_tran(",
        "OsdiDescriptor OSDI_DESCRIPTORS[1] = {",
        // The message slot of §4.1.1, which ngspice needs of a library.
        "void (*osdi_log)(void *handle, char *msg, unsigned int lvl) = 0;",
        "compactc_limexp",
    ] {
        assert!(c.contains(text), "{text:?} is not in the C:\n{c}");
    }
    assert!(!c.contains("sqrt("), "the resistor calls no function:\n{c}");
    // The diode computes what stands under an arm only when the arm runs:
    // each `sqrt` is under an `if` of the values computed in order, or in the
    // function of a value that its reader calls, and the selections are
    // ternaries.
    let c = codegen::c_source_text("diode.va", DIODE, &Options::default()).unwrap();
    let sqrts: Vec<_> = c.match_indices("sqrt(").collect();
    assert!(!sqrts.is_empty(), "the diode takes a square root:\n{c}");
    for (at, _) in sqrts {
        let function = c[..at].rfind("\nstatic ").expect("a function");
        let body = &c[function + 1..at];
        let header = body.lines().next().unwrap();
        // The line that opens the block the `sqrt` stands in.
        let statement = body.lines().last().unwrap();
        let guarded = statement.starts_with("        ")
            && body
                .lines()
                .rfind(|line| line.starts_with("    ") && !line.starts_with("     "))
                .is_some_and(|line| line.starts_with("    if ("));
        assert!(
            header.contains(" double m0_v") || guarded,
            "the sqrt is computed only when its arm runs:\n{c}"
        );
    }
    assert!(c.contains(" ? "), "an arm is chosen by a ternary:\n{c}");
}

/// The shared libraries the generated library needs, as the platform's
/// toolchain lists them: none when the platform has no tool for it.
fn needed(path: &Path) -> Option<Vec<String>> {
    let readelf = Command::new("readelf").arg("-d").arg(path).output().ok()?;
    if !readelf.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&readelf.stdout);
    Some(
        text.lines()
            .filter_map(|line| {
                let rest = line.trim().strip_prefix("0x")?;
                let (_tag, needed) = rest.split_once("(NEEDED)")?;
                let needed = needed.trim();
                needed
                    .strip_prefix("Shared library:")
                    .map(|name| name.trim().trim_matches(['[', ']']).to_owned())
            })
            .collect(),
    )
}

#[test]
fn the_libraries_depend_only_on_the_c_runtime_and_libm() {
    let libraries = libraries();
    let Some(first) = needed(&libraries.resistor) else {
        eprintln!("skipping: no readelf lists the shared libraries on this platform");
        return;
    };
    assert!(!first.is_empty(), "the resistor needs the C runtime");
    for (name, path) in [
        ("resistor", &libraries.resistor),
        ("initialized_resistor", &libraries.initialized_resistor),
        ("declared_resistor", &libraries.declared_resistor),
        ("capacitor", &libraries.capacitor),
        ("diode", &libraries.diode),
    ] {
        let needed = needed(path).unwrap();
        assert!(!needed.is_empty(), "{name} needs the C runtime");
        for library in &needed {
            let runtime = ["libc.so", "libm.so", "ld-linux", "linux-vdso", "linux-gnu"]
                .iter()
                .any(|prefix| library.starts_with(prefix));
            assert!(
                runtime,
                "{name} needs {library}, which is not the C runtime or libm"
            );
        }
        eprintln!("{name} needs {}", needed.join(", "));
    }
}

#[test]
fn model_text_stays_out_of_the_c_syntax_and_names_survive_it() {
    let scratch = Scratch::new("codegen-hostile");
    let output = scratch.path().join("hostile.osdi");
    codegen::compile_source(
        "hostile.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module \\m*/??/ (p, \\n*/x );\n",
            "  inout p, \\n*/x ;\n",
            "  electrical p, \\n*/x ;\n",
            "  parameter real \\r*/??! = 1.0;\n",
            "  analog begin\n",
            "    I(p, \\n*/x ) <+ $simparam(\"gain*/nominal\");\n",
            "    I(p, \\n*/x ) <+ V(p, \\n*/x ) / \\r*/??! ;\n",
            "    I(p, \\n*/x ) <+ white_noise(1.0, \"a*/ #error x /*\");\n",
            "    I(p, \\n*/x ) <+ white_noise(2.0, \"drain??!\");\n",
            "    I(p, \\n*/x ) <+ white_noise(3.0, \"*??/\\n/\");\n",
            "  end\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.name(), Some("m*/??/"));
    assert_eq!(node_names(descriptor), ["p", "n*/x"]);
    assert_eq!(param_names(descriptor), ["m", "r*/??!"]);
    let mut device =
        Device::setup_with(descriptor, 300.15, &[], &[], &[("gain*/nominal", 3.0)]).unwrap();
    let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
    assert_eq!(point.residuals().unwrap()[0].resistive, 3.0);
    let sources: Vec<_> = descriptor.noise_sources().collect();
    let names: Vec<_> = sources.iter().map(|source| source.name()).collect();
    assert_eq!(
        names,
        [Some("a*/ #error x /*"), Some("drain??!"), Some("*??/\n/")]
    );
}

#[test]
fn a_noise_source_keeps_the_positive_terminal_its_contribution_names() {
    let scratch = Scratch::new("codegen-orientation");
    let output = scratch.path().join("oriented.osdi");
    codegen::compile_source(
        "oriented.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module oriented(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  analog begin\n",
            "    I(p, n) <+ V(p, n);\n",
            "    I(p, n) <+ white_noise(1.0, \"forward\");\n",
            "    I(n, p) <+ white_noise(1.0, \"reverse\");\n",
            "  end\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let nodes: Vec<_> = descriptor
        .noise_sources()
        .map(|source| source.nodes())
        .collect();
    let pair = |node_1, node_2| OsdiNodePair { node_1, node_2 };
    assert_eq!(nodes, [pair(0, 1), pair(1, 0)]);
}

const SMOOTH_ABS: &str = include_str!("fixtures/analog/smooth_abs.va");
const HORNER: &str = include_str!("fixtures/analog/horner.va");
const SOFT_STEP: &str = include_str!("fixtures/analog/soft_step.va");
const FOR_SERIES: &str = include_str!("fixtures/analog/for_series.va");
const REPEAT_SERIES: &str = include_str!("fixtures/analog/repeat_series.va");
const WHILE_SERIES: &str = include_str!("fixtures/analog/while_series.va");

/// The conductance of every fixture, `g` at its default.
const FIXTURE_G: f64 = 1e-3;

/// The fixtures with analog functions and loops, each over `v = V(p, n)`
/// with the defaults of its parameters (`g` = 1e-3): the current it
/// contributes and the slope of that current, as closed forms the test
/// computes on its own, and the biases to check them at, on both sides of
/// every condition the model holds and away from its kinks.
type Law = (
    &'static str,
    &'static str,
    fn(f64) -> f64,
    fn(f64) -> f64,
    &'static [f64],
);

fn fixture_laws() -> Vec<Law> {
    vec![
        (
            "smooth_abs",
            SMOOTH_ABS,
            |v| {
                let a = 0.2;
                FIXTURE_G
                    * if v > a {
                        2.0 * v
                    } else if v < -a {
                        -2.0 * v
                    } else {
                        (v * v + a * a) / (2.0 * a) + v * v / a
                    }
            },
            |v| {
                let a = 0.2;
                FIXTURE_G
                    * if v > a {
                        2.0
                    } else if v < -a {
                        -2.0
                    } else {
                        3.0 * v / a
                    }
            },
            &[-0.6, -0.1, 0.05, 0.5],
        ),
        (
            "horner",
            HORNER,
            |v| {
                let (c0, c1, c2, c3, k) = (0.5, 1.0, 0.25, 0.125, 0.5);
                FIXTURE_G * (c0 + c1 * v + c2 * v * v + c3 * v * v * v) + k * v * v.abs()
            },
            |v| {
                let (c1, c2, c3, k) = (1.0, 0.25, 0.125, 0.5);
                FIXTURE_G * (c1 + 2.0 * c2 * v + 3.0 * c3 * v * v) + 2.0 * k * v.abs()
            },
            &[-0.7, -0.3, 0.25, 0.8],
        ),
        (
            "soft_step",
            SOFT_STEP,
            |v| {
                let step = |x: f64| (1.0 + (x + 0.5).exp()).ln() - (1.0 + (-x + 0.5).exp()).ln();
                FIXTURE_G * (step(v) + 0.5 * step(2.0 * v))
            },
            |v| {
                let sigmoid = |x: f64| 1.0 / (1.0 + (-x).exp());
                let slope = |x: f64| sigmoid(x + 0.5) + sigmoid(-x + 0.5);
                FIXTURE_G * (slope(v) + slope(2.0 * v))
            },
            &[-1.5, -0.4, 0.6, 2.0],
        ),
        (
            "for_series",
            FOR_SERIES,
            |v| FIXTURE_G * (0..5).map(|i| v.powi(i) / (i + 1) as f64).sum::<f64>(),
            |v| {
                FIXTURE_G
                    * (1..5)
                        .map(|i| i as f64 * v.powi(i - 1) / (i + 1) as f64)
                        .sum::<f64>()
            },
            &[-0.7, -0.3, 0.1, 0.8],
        ),
        (
            "repeat_series",
            REPEAT_SERIES,
            |v| FIXTURE_G * ((0..4).map(|i| (v / 2.0).powi(i)).sum::<f64>() - 2.0),
            |v| {
                FIXTURE_G
                    * (1..4)
                        .map(|i| i as f64 * (v / 2.0).powi(i - 1) / 2.0)
                        .sum::<f64>()
            },
            &[-0.7, -0.3, 0.1, 0.8],
        ),
        (
            "while_series",
            WHILE_SERIES,
            |v| FIXTURE_G * (0..6).map(|i| (-v).powi(i) / (i + 1) as f64).sum::<f64>(),
            |v| {
                FIXTURE_G
                    * (1..6)
                        .map(|i| -(-v).powi(i - 1) * i as f64 / (i + 1) as f64)
                        .sum::<f64>()
            },
            &[-0.7, -0.3, 0.1, 0.8],
        ),
    ]
}

#[test]
fn the_function_and_loop_fixtures_compile_and_their_stamps_pass_the_finite_difference_check() {
    let scratch = Scratch::new("codegen_functions_loops");
    for (name, text, current, slope, biases) in fixture_laws() {
        let output = scratch.path().join(format!("{name}.osdi"));
        codegen::compile_source(&format!("{name}.va"), text, &output, &Options::default())
            .unwrap_or_else(|err| panic!("{name} compiles: {err}"));
        let library = Library::open(&output).unwrap();
        let descriptor = library.descriptor(0).unwrap();
        assert_eq!(node_names(descriptor), ["p", "n"], "{name}");
        let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
        for v in biases {
            let bias = [*v, 0.0];
            let mut point = device.evaluate(&bias).unwrap();
            // The tolerance: every residual and every entry within 1e-12
            // relative of its closed form.
            let residuals = point.residuals().unwrap();
            near(
                residuals[0].resistive,
                current(*v),
                &format!("{name} at {v}: the current leaving p"),
            );
            near(
                residuals[1].resistive,
                -current(*v),
                &format!("{name} at {v}: the current entering n"),
            );
            let entries = point.jacobian_entries(1.0).unwrap();
            assert_eq!(entries.len(), 4, "{name}");
            for (index, entry) in entries.iter().enumerate() {
                let sign = if index == 0 || index == 3 { 1.0 } else { -1.0 };
                near(
                    entry.resistive,
                    sign * slope(*v),
                    &format!("{name} at {v}: the conductance of entry {index}"),
                );
                near(
                    entry.reactive,
                    0.0,
                    &format!("{name} at {v}: no capacitance"),
                );
            }
            // The finite differences of the residuals agree with the stamp
            // at every entry and both parts, with the default tolerance.
            let report = device.check_jacobian(&bias, Tolerance::default()).unwrap();
            assert!(report.passed(), "{name} at {v}: {report:?}");
            assert_eq!(report.checked, 8, "{name}");
        }
    }
}

/// Compile a two-terminal model and check both the branch current and its
/// voltage derivative in the loaded library.
fn check_call(name: &str, declarations: &str, body: &str, points: &[(f64, f64, f64)]) {
    let text = format!(
        "`include \"disciplines.vams\"\nmodule m(p,n); inout p,n; electrical p,n;
         real v, y; integer flag, i;
         {declarations}
         analog begin v = V(p,n); {body} I(p,n) <+ y; end
         endmodule"
    );
    let (_scratch, library) = compiled(name, &text);
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(param_names(descriptor), ["m"]);
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for &(v, current, slope) in points {
        let mut point = device.evaluate(&[v, 0.0]).unwrap();
        near(point.residuals().unwrap()[0].resistive, current, name);
        near(
            point.jacobian_entries(1.0).unwrap()[0].resistive,
            slope,
            name,
        );
    }
}

#[test]
fn repeat_evaluates_a_call_in_its_count_once() {
    check_call(
        "repeat_count",
        "analog function integer twice;
           inout count; integer count; parameter integer factor = 2 from [1:4];
           begin count = count + 1; twice = factor * count; end
         endfunction",
        "i = 1; y = 0; repeat (twice(i)) y = y + v; y = y + i;",
        &[(-2.0, -6.0, 4.0), (2.0, 10.0, 4.0)],
    );
}

#[test]
fn nested_calls_copy_outputs_to_the_current_invocation() {
    check_call(
        "nested_outputs",
        "analog function real bump;
           input x; inout t; output q; real x,t,q;
           begin t = t + x; q = 2*x; bump = t; end
         endfunction
         analog function real outer;
           input x; real x,t,q,r;
           begin t = 2*x; r = bump(x,t,q); outer = t + 2*r + 4*q; end
         endfunction",
        "y = outer(v);",
        &[(-2.0, -34.0, 17.0), (2.0, 34.0, 17.0)],
    );
}

#[test]
fn each_execution_of_a_call_starts_with_a_zero_result() {
    check_call(
        "return_value",
        "analog function real only_pos; input x; real x;
           begin if (x > 0) only_pos = x; end endfunction",
        "y = 0; repeat (2) begin y = y + only_pos(v); v = -v; end",
        &[(-2.0, 2.0, -1.0), (2.0, 2.0, 1.0)],
    );
}

const CLEAR_FLAG: &str = "analog function integer clear_flag;
    input x; output f; integer x,f; begin f = 0; clear_flag = x; end endfunction";

#[test]
fn a_conditional_tests_its_condition_once() {
    check_call(
        "conditional_output",
        CLEAR_FLAG,
        "flag = v > 0; y = flag ? clear_flag(3,flag) * v : 9*v; y = y + flag;",
        &[(-2.0, -18.0, 9.0), (2.0, 6.0, 3.0)],
    );
}

#[test]
fn logical_operands_short_circuit_calls_and_normalize_their_result() {
    for (name, operator, points) in [
        ("logical_and", "&&", [(-2.0, -2.0, 1.0), (2.0, 4.0, 2.0)]),
        ("logical_or", "||", [(-2.0, -4.0, 2.0), (2.0, 6.0, 3.0)]),
    ] {
        check_call(
            name,
            CLEAR_FLAG,
            &format!("flag = 1; i = (v > 0) {operator} clear_flag(7,flag); y = (2*i + flag)*v;"),
            &points,
        );
    }
}

#[test]
fn case_reads_the_selector_once_and_stops_at_the_first_matching_label() {
    check_call(
        "case_labels",
        CLEAR_FLAG,
        "flag = v; case (flag)
            default: y = 5*v;
            1, clear_flag(2,flag): y = 3*v;
            clear_flag(3,flag): y = 4*v;
         endcase
         y = y + flag;",
        &[
            (1.0, 4.0, 3.0),
            (2.0, 6.0, 3.0),
            (3.0, 12.0, 4.0),
            (4.0, 20.0, 5.0),
        ],
    );
}

#[test]
fn local_parameters_shadow_model_parameters_in_the_loaded_device() {
    let (_scratch, library) = compiled(
        "local_parameters",
        "`include \"disciplines.vams\"\nmodule m(p,n); inout p,n; electrical p,n;
         parameter real m = 3;
         (* type = \"instance\" *) parameter real w = 1;
         analog function real scale; input x; real x;
           parameter real m = 2*w from (0:inf), va_m = m + 1;
           begin scale = (va_m + $param_given(m))*x; end
         endfunction
         analog begin : evaluate
           parameter real t = m;
           I(p,n) <+ t*V(p,n) + scale(V(p,n));
         end
         endmodule",
    );
    let descriptor = library.descriptor(0).unwrap();
    // The local va_m does not occupy the public alias for the declared m.
    assert_eq!(param_names(descriptor), ["w", "m", "va_m"]);
    // The local bound follows the instance override but has no parameter
    // ID in OSDI's public table.
    assert_eq!(
        Device::setup(descriptor, 300.15, &[], &[("w", -1.0)]).err(),
        Some(EvalError::Setup {
            stage: "setup_instance",
            flags: eval_ret::FATAL,
            errors: vec![],
            messages: vec![],
        })
    );
    for (model, instance, slope) in [
        (vec![], vec![], 6.0),
        (vec![("va_m", 5.0)], vec![("w", 3.0), ("m", 2.0)], 24.0),
    ] {
        let mut device = Device::setup(descriptor, 300.15, &model, &instance).unwrap();
        let mut point = device.evaluate(&[2.0, 0.0]).unwrap();
        near(
            point.residuals().unwrap()[0].resistive,
            2.0 * slope,
            "current",
        );
        near(
            point.jacobian_entries(1.0).unwrap()[0].resistive,
            slope,
            "slope",
        );
    }
}

#[test]
fn functions_and_constant_loop_counts_can_be_initialized_at_instance_setup() {
    let (_scratch, library) = compiled(
        "initialized_calls",
        "`include \"disciplines.vams\"\nmodule m(p,n); inout p,n; electrical p,n;
         parameter real k = 3;
         analog function real scale; input x; real x;
           parameter real k = 2*k from (0:10);
           begin scale = k*x; end
         endfunction
         integer count; real g, y;
         analog initial begin count = 2; g = scale(1); end
         analog begin y = 0; repeat (count) y = y + g*V(p,n); I(p,n) <+ y; end
         endmodule",
    );
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(param_names(descriptor), ["m", "k"]);
    let mut device = Device::setup(descriptor, 300.15, &[("k", 4.0)], &[]).unwrap();
    let mut point = device.evaluate(&[2.0, 0.0]).unwrap();
    near(point.residuals().unwrap()[0].resistive, 32.0, "current");
    near(
        point.jacobian_entries(1.0).unwrap()[0].resistive,
        16.0,
        "slope",
    );
    assert_eq!(
        Device::setup(descriptor, 300.15, &[("k", 6.0)], &[]).err(),
        Some(EvalError::Setup {
            stage: "setup_instance",
            flags: eval_ret::FATAL,
            errors: vec![],
            messages: vec![],
        })
    );
}

#[test]
fn an_unwritten_inout_preserves_writes_by_another_argument() {
    let functions = "analog function real twice; inout a; real a;
          begin a = 2*a; twice = a; end endfunction
        analog function real keep_first; inout a; input x; real a,x;
          begin keep_first = x; end endfunction
        analog function real keep_last; input x; inout a; real a,x;
          begin keep_last = x; end endfunction";
    for (name, call) in [
        ("first_inout", "keep_first(y,twice(y))"),
        ("last_inout", "keep_last(twice(y),y)"),
    ] {
        check_call(
            name,
            functions,
            &format!("y=v; i={call};"),
            &[(2.0, 4.0, 2.0)],
        );
    }
}

#[test]
fn inout_copy_back_follows_nested_assignments_on_the_executed_path() {
    // Copy-in rounds y to an integer. Only a write, even one that leaves
    // the integer unchanged, should round the caller's real variable.
    check_call(
        "conditional_inout",
        "analog function integer touch; inout a; input write_it; integer a,write_it;
           begin if (write_it) a = a; touch = a; end endfunction
         analog function integer forward_it; inout b; input write_it; integer b,write_it;
           begin forward_it = touch(b,write_it); end endfunction",
        "y=v+0.25; i=forward_it(y,v<0); y=y+v;",
        &[(-2.0, -4.0, 1.0), (2.0, 4.25, 2.0)],
    );
}

#[test]
fn inout_write_tracking_restarts_each_time_a_call_site_executes() {
    check_call(
        "repeated_inout",
        "real a;
         analog function real assign_first; inout x; input assign_it; integer x,assign_it;
           begin if (assign_it) x=2*x; assign_first=x; end endfunction",
        "flag=1; y=0; repeat (2) begin a=v+0.25; i=assign_first(a,flag); y=y+a; flag=0; end",
        &[(2.0, 6.25, 1.0), (-2.0, -5.75, 1.0)],
    );
}

#[test]
fn intrinsic_arguments_keep_the_value_seen_at_evaluation() {
    check_call(
        "intrinsic_arguments",
        "analog function integer inc; inout a; integer a;
           begin a=a+1; inc=1; end endfunction",
        "i=0; y=min((inc(i) ? i : 0), (inc(i) ? i : 0))*v;",
        &[(-2.0, -2.0, 1.0), (2.0, 2.0, 1.0)],
    );
}

#[test]
fn analog_operators_require_evaluation_of_logical_and_conditional_operands() {
    for (name, expression, slope) in [
        ("eager_and", "0 && clear_flag(limexp(v),flag)", 1.0),
        ("eager_or", "(limexp(v)>0) || clear_flag(1,flag)", 2.0),
        (
            "eager_conditional",
            "flag ? flag : clear_flag(ddx(v,V(p)),flag)",
            2.0,
        ),
        (
            "eager_condition",
            "limexp(v)>0 ? clear_flag(1,flag) : clear_flag(2,flag)",
            2.0,
        ),
    ] {
        check_call(
            name,
            CLEAR_FLAG,
            &format!("flag=1; i={expression}; y=(1+i+4*flag)*v;"),
            &[(2.0, 2.0 * slope, slope)],
        );
    }
}

#[test]
fn fractional_repeat_counts_use_integer_assignment_rounding() {
    for (name, count, iterations) in [
        ("below_half", "2.49", 2.0),
        ("half", "2.5", 3.0),
        ("above_half", "2.75", 3.0),
        ("negative", "-2.5", 0.0),
    ] {
        check_call(
            name,
            "",
            &format!("y=v; repeat ({count}) y=y+v;"),
            &[(2.0, 2.0 * (1.0 + iterations), 1.0 + iterations)],
        );
    }
}

#[test]
fn a_fixed_thermal_voltage_can_determine_a_loop_count() {
    check_call(
        "thermal_voltage_bound",
        "",
        "y=v; repeat ($vt(300) > 0.025 && $vt(300) < 0.026 ? 2 : 0) y=y+v;",
        &[(2.0, 6.0, 3.0)],
    );
}

#[test]
fn a_loop_tests_its_condition_before_and_after_each_iteration() {
    check_call(
        "condition_calls",
        "analog function integer next_test; inout a; integer a;
           begin a=a+1; next_test=a<3; end endfunction",
        "y=v; for (i=0;next_test(i);flag=2*i) y=y+v; y=y+i+flag;",
        &[(2.0, 13.0, 3.0)],
    );
}

#[test]
fn a_function_of_a_parameter_can_guard_a_charge_contribution() {
    let (_scratch, library) = compiled(
        "charge_guard",
        "`include \"disciplines.vams\"\nmodule m(p,n); inout p,n; electrical p,n;
         parameter real enabled=1; real previous;
         analog function integer positive; input x; output y; real x,y;
           begin y=x; positive=x>0; end endfunction
         analog begin previous=V(p,n);
           if (positive(enabled, previous)) I(p,n) <+ ddt(V(p,n));
         end endmodule",
    );
    let descriptor = library.descriptor(0).unwrap();
    for (enabled, capacitance) in [(-1.0, 0.0), (1.0, 1.0)] {
        let mut device = Device::setup(descriptor, 300.15, &[("enabled", enabled)], &[]).unwrap();
        let mut point = device.evaluate(&[2.0, 0.0]).unwrap();
        near(
            point.residuals().unwrap()[0].reactive,
            2.0 * capacitance,
            "charge",
        );
        near(
            point.jacobian_entries(1.0).unwrap()[0].reactive,
            capacitance,
            "capacitance",
        );
    }
}

#[test]
fn a_noise_call_preserves_the_values_of_earlier_operands() {
    let (_scratch, library) = compiled(
        "noise_arguments",
        "`include \"disciplines.vams\"\nmodule m(p,n); inout p,n; electrical p,n;
         integer i;
         analog function integer inc; inout a; integer a;
           begin a=a+1; inc=1; end endfunction
         analog begin i=0;
           I(p,n) <+ i*V(p,n) + white_noise(i)
                     + flicker_noise(inc(i) ? i : 0, inc(i) ? i : 0);
         end endmodule",
    );
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[2.0, 0.0]).unwrap();
    near(
        point.residuals().unwrap()[0].resistive,
        0.0,
        "current before the calls",
    );
    let densities = point.noise_densities(2.0).unwrap();
    near(densities[0], 0.0, "white noise before the calls");
    near(densities[1], 0.25, "flicker power 1, exponent 2");
}

/// The currents, the entries of the Jacobian and the noise densities of the
/// noisy resistor at 1 V, as the instance `m` multiplies it: `None` leaves
/// the multiplier alone.
fn noisy_resistor_at(m: Option<(&str, f64)>) -> (Vec<Values>, Vec<Values>, Vec<f64>) {
    let library = Library::open(&libraries().noisy_resistor).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let instance: Vec<(&str, f64)> = m.into_iter().collect();
    let mut device = Device::setup(descriptor, 300.15, &[("kf", 1e-12)], &instance).unwrap();
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    let residuals = point.residuals().unwrap();
    let jacobian = point.jacobian().unwrap();
    let entries = [(0, 0), (0, 1), (1, 0), (1, 1)]
        .map(|pair| jacobian[&pair])
        .to_vec();
    let noise = point.noise_densities(1.0).unwrap();
    (residuals, entries, noise)
}

#[test]
fn the_multiplier_of_the_instance_scales_the_currents_the_charges_and_the_noise() {
    let library = Library::open(&libraries().noisy_resistor).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    // Every descriptor declares `m` as an instance parameter, and an
    // instance the line gave none has the multiplier one.
    assert_eq!(
        param_names(descriptor),
        ["m", "r", "kf", "ef", "k", "c", "g"]
    );
    let m = descriptor.param_opvar().next().unwrap();
    assert_eq!((m.kind(), m.ty()), (param::KIND_INST, param::TY_REAL));
    assert_eq!(
        (
            descriptor.raw().num_params,
            descriptor.raw().num_instance_params
        ),
        (7, 1)
    );
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    assert_eq!(device.instance_parameter("m").unwrap(), 1.0);
    let mut device = Device::setup(descriptor, 300.15, &[], &[("m", 3.0)]).unwrap();
    assert_eq!(device.instance_parameter("m").unwrap(), 3.0);
    // A multiplier of three is three devices in parallel: the currents, the
    // charges and the noise powers are three times those of one device.
    let (single_residuals, single_entries, single_noise) = noisy_resistor_at(None);
    let (triple_residuals, triple_entries, triple_noise) = noisy_resistor_at(Some(("m", 3.0)));
    for (single, triple) in single_residuals.iter().zip(&triple_residuals) {
        near(triple.resistive, 3.0 * single.resistive, "the current");
        near(triple.reactive, 3.0 * single.reactive, "the charge");
    }
    for (single, triple) in single_entries.iter().zip(&triple_entries) {
        near(triple.resistive, 3.0 * single.resistive, "dI/dV");
        near(triple.reactive, 3.0 * single.reactive, "dQ/dV");
    }
    assert_eq!(single_noise.len(), 5);
    for (single, triple) in single_noise.iter().zip(&triple_noise) {
        near(*triple, 3.0 * single, "the noise density");
    }
}

#[test]
fn a_fixture_reads_gmin_and_a_parameter_the_simulator_does_not_supply() {
    let scratch = Scratch::new("codegen-simparam");
    let output = scratch.path().join("gmin_resistor.osdi");
    codegen::compile_source(
        "gmin_resistor.va",
        GMIN_RESISTOR,
        &output,
        &Options::default(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(node_names(descriptor), ["p", "n"]);
    assert_eq!(param_names(descriptor), ["m", "r"]);
    let conductance = |model: &[(&str, f64)], params: &[(&str, f64)]| {
        let mut device = Device::setup_with(descriptor, 300.15, model, &[], params)?;
        let mut point = device.evaluate(&[1.0, 0.0])?;
        Ok(point.residuals()?[0].resistive)
    };
    // The supplied value for the first, the default for the second.
    near(
        conductance(&[], &[("gmin", 1e-9)]).unwrap(),
        1e-9 + 1e-3,
        "`gmin` supplied, `sourceScaleFactor` defaulted",
    );
    near(
        conductance(
            &[("r", 2.0e3)],
            &[("gmin", 1e-6), ("sourceScaleFactor", 2.0)],
        )
        .unwrap(),
        1e-6 + 1e-3,
        "both supplied",
    );
    near(
        conductance(&[], &[("reltol", 1e-3), ("gmin", 1e-12)]).unwrap(),
        1e-12 + 1e-3,
        "other parameters of the table are not read",
    );
    // NaN is a supplied value for both a required and a defaulted name.
    for params in [
        vec![("gmin", f64::NAN)],
        vec![("gmin", 0.0), ("sourceScaleFactor", f64::NAN)],
    ] {
        assert!(conductance(&[], &params).unwrap().is_nan());
    }
    // A missing parameter without a default fails setup, and the message
    // names it: the fatal flag of §6.6.2, as no init error of §6.8 carries
    // a name.
    let missing = "the simulator supplies no simulation parameter of that name, and the call gives no default";
    for params in [vec![], vec![("sourceScaleFactor", 1.0)]] {
        let error = conductance(&[], &params).err().unwrap();
        let EvalError::Setup {
            stage,
            flags,
            errors,
            messages,
        } = &error
        else {
            panic!("{error:?}")
        };
        assert_eq!(
            (*stage, *flags, errors.len()),
            ("setup_instance", eval_ret::FATAL, 0)
        );
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert_eq!(messages[0].1, log::LVL_FATAL);
        assert!(
            messages[0].0.contains("$simparam(\"gmin\")") && messages[0].0.contains(missing),
            "{}",
            messages[0].0
        );
        assert!(error.to_string().contains("gmin"), "{error}");
    }
}

#[test]
fn the_hierarchical_name_conversion_prints_the_module_name_in_every_message_task() {
    let scratch = Scratch::new("codegen-module-name");
    let output = scratch.path().join("named.osdi");
    // An escaped identifier with percent signs: the name that replaces `%m`
    // is text, never a format.
    let source = r#"`include "disciplines.vams"
module \named%s%n (p, n);
  inout p, n;
  electrical p, n;
  parameter integer stop = 0;
  analog begin
    I(p, n) <+ V(p, n);
    if (stop == 1) $fatal("%m");
    if (stop == 2) $fatal(0, "%M %g %m %d", 1.25, 7);
    $strobe("%m");
    $display("%g %M %d", 1.25, 7);
    $write("%m%M%m");
    $info("%%m %%M %%%m");
    $warning("%M", 3);
    $error("a %m", " b %M");
  end
endmodule
"#;
    codegen::compile_source("named.va", source, &output, &Options::default()).unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    device.evaluate(&[1.0, 0.0]).unwrap();
    device.evaluate(&[1.0, 0.0]).unwrap();
    let name = "named%s%n";
    assert_eq!(
        device.messages(),
        [
            (format!("{name}\n"), log::LVL_DISPLAY),
            (format!("1.25 {name} 7\n"), log::LVL_DISPLAY),
            (name.repeat(3), log::LVL_DISPLAY),
            (format!("%m %M %{name}\n"), log::LVL_INFO),
            (format!("{name}3\n"), log::LVL_WARN),
            (format!("a {name} b {name}\n"), log::LVL_ERR),
        ]
    );
    for (stop, expected) in [
        (1.0, format!("{name}\n")),
        (2.0, format!("{name} 1.25 {name} 7\n")),
    ] {
        let mut device = Device::setup(descriptor, 300.15, &[("stop", stop)], &[]).unwrap();
        assert!(device.evaluate(&[1.0, 0.0]).is_err());
        assert_eq!(device.messages(), [(expected, log::LVL_FATAL)]);
    }
}

#[test]
fn a_repeated_hierarchical_name_conversion_does_not_repeat_the_module_name() {
    let name = "a_module_with_a_name_long_enough_to_count";
    let occurrences = |conversions: usize| {
        let source = format!(
            "`include \"disciplines.vams\"\n\
             module {name}(p, n);\n\
             inout p, n;\n\
             electrical p, n;\n\
             analog begin\n\
             I(p, n) <+ V(p, n);\n\
             $strobe(\"{}\");\n\
             end\n\
             endmodule\n",
            "%m".repeat(conversions)
        );
        let c = codegen::c_source_text("named.va", &source, &Options::default()).unwrap();
        c.matches(name).count()
    };
    assert_eq!(occurrences(100), occurrences(1));
}

#[test]
fn the_message_tasks_report_their_level_and_text_once_the_solution_holds() {
    let scratch = Scratch::new("codegen-messages");
    let output = scratch.path().join("reporter.osdi");
    codegen::compile_source("reporter.va", REPORTER, &output, &Options::default()).unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    // The rule: a task reports when two evaluations in a row see the same
    // solution, so the first evaluation at a bias reports nothing.
    {
        let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
        near(point.residuals().unwrap()[0].resistive, 1e-3, "the current");
        assert_eq!(point.flags(), 0);
    }
    assert!(device.messages().is_empty(), "{:?}", device.messages());
    // The second evaluation at the same bias reports, each task with the
    // level of §6.7 and the formats of 9.4.3: `%g`, the exponential notation
    // and the width of C, a real rounded by `%d`, a literal percent sign.
    {
        let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
        near(point.residuals().unwrap()[0].resistive, 1e-3, "the current");
    }
    assert_eq!(
        device.messages(),
        [
            ("strobe: v=1 id=1.000000e-03\n".to_owned(), log::LVL_DISPLAY),
            (
                "display: 7% of 1,   0.0 and 3\n".to_owned(),
                log::LVL_DISPLAY
            ),
            ("warning: r=1000\n".to_owned(), log::LVL_WARN),
            ("error: id=0.001\n".to_owned(), log::LVL_ERR),
        ]
    );
    // A third evaluation at the same bias reports nothing more; a new bias
    // starts over, and reports at its own second evaluation.
    device.evaluate(&[1.0, 0.0]).unwrap();
    assert_eq!(device.messages().len(), 4);
    device.evaluate(&[0.5, 0.0]).unwrap();
    assert_eq!(
        device.messages().len(),
        4,
        "a new solution reports nothing yet"
    );
    device.evaluate(&[0.5, 0.0]).unwrap();
    assert_eq!(
        device.messages()[4..],
        [
            (
                "strobe: v=0.5 id=5.000000e-04\n".to_owned(),
                log::LVL_DISPLAY
            ),
            (
                "display: 7% of 0.5,   0.0 and 3\n".to_owned(),
                log::LVL_DISPLAY
            ),
            ("warning: r=1000\n".to_owned(), log::LVL_WARN),
            ("error: id=0.0005\n".to_owned(), log::LVL_ERR),
        ]
    );

    // `$fatal` reports at once, whatever the iteration, and returns the
    // fatal flag: a bad parameter stops the evaluation with the model's own
    // message, which is logged once for the instance.
    let mut device = Device::setup(descriptor, 300.15, &[("r", -1.0)], &[]).unwrap();
    let error = device.evaluate(&[1.0, 0.0]).err().unwrap();
    assert_eq!(error, EvalError::Evaluation(eval_ret::FATAL));
    assert_eq!(
        device.messages(),
        [("fatal: r=-1 is not positive\n".to_owned(), log::LVL_FATAL)]
    );
    assert!(device.evaluate(&[1.0, 0.0]).err().is_some());
    // The other tasks report at the second evaluation, as the rule says;
    // the fatal message is not repeated.
    let fatals: Vec<_> = device
        .messages()
        .iter()
        .filter(|(_, level)| *level == log::LVL_FATAL)
        .collect();
    assert_eq!(
        fatals.len(),
        1,
        "once per instance: {:?}",
        device.messages()
    );

    // `$finish` and `$stop` follow the rule, and return their flags with
    // the evaluation, which stands.
    let output = scratch.path().join("finisher.osdi");
    codegen::compile_source(
        "finisher.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module finisher(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  analog begin\n",
            "    I(p, n) <+ V(p, n);\n",
            "    if (V(p, n) > 0.5) $finish;\n",
            "    if (V(p, n) < -0.5) $stop(2);\n",
            "  end\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let point = device.evaluate(&[1.0, 0.0]).unwrap();
    assert_eq!(point.flags(), 0, "the first evaluation reports nothing");
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    assert_eq!(point.flags(), eval_ret::FINISH);
    near(
        point.residuals().unwrap()[0].resistive,
        1.0,
        "the evaluation stands",
    );
    let point = device.evaluate(&[0.0, 0.0]).unwrap();
    assert_eq!(point.flags(), 0);
    let point = device.evaluate(&[-1.0, 0.0]).unwrap();
    assert_eq!(point.flags(), 0, "a new solution reports nothing yet");
    let point = device.evaluate(&[-1.0, 0.0]).unwrap();
    assert_eq!(point.flags(), eval_ret::STOP);
}

#[test]
fn a_task_under_a_condition_reports_where_the_condition_holds() {
    let scratch = Scratch::new("codegen-conditional-message");
    let output = scratch.path().join("guard.osdi");
    codegen::compile_source(
        "guard.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module guard(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  analog begin\n",
            "    I(p, n) <+ V(p, n);\n",
            "    if (V(p, n) > 0.5) begin\n",
            "      $display(\"high %g\", V(p, n));\n",
            "    end else begin\n",
            "      $display(\"low %g\", V(p, n));\n",
            "    end\n",
            "  end\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    device.evaluate(&[1.0, 0.0]).unwrap();
    device.evaluate(&[1.0, 0.0]).unwrap();
    assert_eq!(
        device.messages(),
        [("high 1\n".to_owned(), log::LVL_DISPLAY)]
    );
    device.evaluate(&[0.25, 0.0]).unwrap();
    device.evaluate(&[0.25, 0.0]).unwrap();
    assert_eq!(
        device.messages()[1..],
        [("low 0.25\n".to_owned(), log::LVL_DISPLAY)]
    );
    // The C names the levels of the tasks and the slot they go through.
    let c = codegen::c_source_text("reporter.va", REPORTER, &Options::default()).unwrap();
    for text in [
        "void (*osdi_log)(void *handle, char *msg, unsigned int lvl) = 0;",
        "compactc_log(handle, msg, OSDI_LOG_LVL_DISPLAY,",
        "compactc_log(handle, msg, OSDI_LOG_LVL_WARN,",
        "compactc_log(handle, msg, OSDI_LOG_LVL_ERR,",
        "compactc_log(handle, msg, OSDI_LOG_LVL_FATAL,",
        "in->repeated = same;",
    ] {
        assert!(c.contains(text), "{text:?} is not in the C");
    }
}

/// Compile a small two-terminal model and open its descriptor through the
/// same entry point as the fixtures.
fn inline_model(
    scratch: &Scratch,
    declarations: &str,
    statements: &str,
    options: &Options,
) -> Library {
    let text = format!(
        "`include \"disciplines.vams\"\nmodule dut(p,n);\ninout p,n; electrical p,n;\n\
         {declarations}\nanalog begin\n{statements}\nend\nendmodule\n"
    );
    let path = scratch.path().join("dut.osdi");
    codegen::compile_source("dut.va", &text, &path, options).unwrap();
    Library::open(&path).unwrap()
}

#[test]
fn a_task_in_a_loop_captures_function_arguments_before_copy_back() {
    let scratch = Scratch::new("loop-task-arguments");
    let library = inline_model(
        &scratch,
        r#"analog function real twice; inout a; real a;
             begin a = 2*a; twice = a; end endfunction
           analog function real report_step; inout x; real x;
             begin $display("%g to %g", x, twice(x)); report_step = x; end endfunction
           real value, result;"#,
        "value = V(p,n); repeat (2) result = report_step(value); I(p,n) <+ result;",
        &Options::default(),
    );
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
    for gain in [1.0, 4.0, 1.0] {
        let mut point = device.evaluate(&[2.0, 0.0]).unwrap();
        near(
            point.residuals().unwrap()[0].resistive,
            gain * 2.0,
            "current",
        );
        near(
            point.jacobian_entries(1.0).unwrap()[0].resistive,
            gain,
            "slope",
        );
    }
    assert_eq!(
        device.messages(),
        [
            ("2 to 4\n".to_owned(), log::LVL_DISPLAY),
            ("4 to 8\n".to_owned(), log::LVL_DISPLAY),
        ]
    );
}

#[test]
fn a_call_in_a_finish_number_runs_before_the_fatal_message() {
    let scratch = Scratch::new("fatal-argument");
    let library = inline_model(
        &scratch,
        "integer i;
         analog function integer inc; inout n; integer n;
           begin n = n + 1; inc = n; end endfunction",
        r#"i = 0; $fatal(inc(i), "after %d", i);"#,
        &Options::default(),
    );
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
    assert_eq!(
        device.evaluate(&[0.0, 0.0]).err(),
        Some(EvalError::Evaluation(eval_ret::FATAL))
    );
    assert_eq!(
        device.messages(),
        [("after 1\n".to_owned(), log::LVL_FATAL)]
    );
}

#[test]
fn nested_task_arguments_follow_the_outer_task_and_the_fatal_latch() {
    let scratch = Scratch::new("nested-task-phase");
    let library = inline_model(
        &scratch,
        r#"analog function integer bump; inout n; integer n;
             begin n = n + 1; bump = n; end endfunction
           analog function integer report; input early; integer early, n;
             begin
               n = 0;
               if (early) $fatal(1, "early");
               $fatal(bump(n), "after %d", n);
               report = n;
             end endfunction"#,
        r#"$display("count %d", report(V(p,n) > 0));"#,
        &strict_c_options(),
    );
    for (bias, fatal, count) in [(1.0, "early\n", 0), (-1.0, "after 1\n", 1)] {
        let mut device = Device::setup(library.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
        assert_eq!(device.evaluate(&[bias, 0.0]).unwrap().flags(), 0);
        assert!(device.messages().is_empty());
        // At the first repeat only the first fatal reached can evaluate its arguments.
        for voltage in [bias, -bias, -bias] {
            assert_eq!(
                device.evaluate(&[voltage, 0.0]).err(),
                Some(EvalError::Evaluation(eval_ret::FATAL)),
            );
        }
        assert_eq!(
            device.messages(),
            [
                (fatal.to_owned(), log::LVL_FATAL),
                (format!("count {count}\n"), log::LVL_DISPLAY),
                ("count 0\n".to_owned(), log::LVL_DISPLAY),
            ],
        );
    }
}

#[test]
fn a_simulation_parameter_is_required_when_its_function_is_called() {
    let scratch = Scratch::new("function-simparam");
    let functions = r#"analog function real required_gain; input x; real x;
                         required_gain = x * $simparam("gain"); endfunction
                       analog function real optional_gain; input x; real x;
                         optional_gain = x * $simparam("gain", 3); endfunction"#;
    for (function, required) in [("optional_gain", false), ("required_gain", true)] {
        let library = inline_model(
            &scratch,
            functions,
            &format!("I(p,n) <+ {function}(V(p,n));"),
            &Options::default(),
        );
        let descriptor = library.descriptor(0).unwrap();
        let without = Device::setup(descriptor, 300.0, &[], &[]);
        if required {
            let error = without.err().expect("gain is required");
            assert!(error.to_string().contains("gain"), "{error}");
        } else {
            let mut device = without.unwrap();
            near(
                device.evaluate(&[2.0, 0.0]).unwrap().residuals().unwrap()[0].resistive,
                6.0,
                "default gain",
            );
        }
        let mut device = Device::setup_with(descriptor, 300.0, &[], &[], &[("gain", 4.0)]).unwrap();
        near(
            device.evaluate(&[2.0, 0.0]).unwrap().residuals().unwrap()[0].resistive,
            8.0,
            "supplied gain",
        );
    }
}

#[test]
fn a_simparam_skips_all_function_evaluation_when_the_value_is_supplied() {
    let scratch = Scratch::new("simparam-fallback-call");
    let library = inline_model(
        &scratch,
        r#"integer i; real y;
           analog function integer bump; inout n; integer n;
             begin n = n + 1; bump = n; end endfunction
           analog function integer checked; input x, d; integer x, d;
             checked = x + 7 % d; endfunction"#,
        r#"i = 0;
           y = $simparam("gain", checked(bump(i), V(p,n) > 0));
           I(p,n) <+ (i+y)*V(p,n);"#,
        &strict_c_options(),
    );
    let descriptor = library.descriptor(0).unwrap();
    for (params, gain) in [(&[("gain", 4.0)][..], 4.0), (&[][..], 2.0)] {
        let mut device = Device::setup_with(descriptor, 300.0, &[], &[], params).unwrap();
        for bias in [2.0, -2.0] {
            if params.is_empty() && bias < 0.0 {
                assert_eq!(
                    device.evaluate(&[bias, 0.0]).err(),
                    Some(EvalError::Evaluation(eval_ret::FATAL)),
                );
            } else {
                let mut point = device.evaluate(&[bias, 0.0]).unwrap();
                assert_eq!(point.flags(), 0);
                near(
                    point.residuals().unwrap()[0].resistive,
                    gain * bias,
                    "current",
                );
                near(
                    point.jacobian_entries(1.0).unwrap()[0].resistive,
                    gain,
                    "slope",
                );
            }
        }
    }
}

#[test]
fn a_task_reading_branch_current_waits_for_that_current_to_repeat() {
    let scratch = Scratch::new("task-branch-current");
    let library = inline_model(
        &scratch,
        "branch (p,n) load;",
        r#"I(load) <+ V(load);
           $display("i=%g", I(load));"#,
        &Options::default(),
    );
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
    for current in [0.25, 0.5] {
        device.evaluate(&[1.0, 0.0, current]).unwrap();
    }
    assert!(device.messages().is_empty());
    device.evaluate(&[1.0, 0.0, 0.5]).unwrap();
    assert_eq!(
        device.messages(),
        [("i=0.5\n".to_owned(), log::LVL_DISPLAY)]
    );
}

#[test]
fn task_guards_and_arguments_read_values_saved_at_instance_setup() {
    let scratch = Scratch::new("initial-task-inputs");
    let library = inline_model(
        &scratch,
        r#"real enabled, value;
           analog initial begin
             enabled = $simparam("report", 0.0);
             value = $mfactor * $simparam("gain");
           end"#,
        r#"if (enabled) $display("value=%g", value);"#,
        &Options::default(),
    );
    let descriptor = library.descriptor(0).unwrap();
    for (params, reports) in [
        (vec![("gain", 4.0), ("report", 1.0)], true),
        (vec![("gain", 4.0)], false),
    ] {
        let mut device =
            Device::setup_with(descriptor, 300.0, &[], &[("m", 3.0)], &params).unwrap();
        device.evaluate(&[1.0, 0.0]).unwrap();
        assert!(device.messages().is_empty());
        device.evaluate(&[1.0, 0.0]).unwrap();
        if reports {
            assert_eq!(
                device.messages(),
                [("value=12\n".to_owned(), log::LVL_DISPLAY)]
            );
        } else {
            assert!(device.messages().is_empty());
        }
    }
    let error = Device::setup(descriptor, 300.0, &[], &[])
        .err()
        .expect("gain is required at instance setup");
    assert!(matches!(
        error,
        EvalError::Setup {
            stage: "setup_instance",
            flags: eval_ret::FATAL,
            ..
        }
    ));
    assert!(error.to_string().contains("gain"));
}

#[test]
fn an_unconditional_fatal_formats_32_bit_integers_and_logs_once() {
    let scratch = Scratch::new("codegen-unconditional-fatal");
    let library = inline_model(
        &scratch,
        "",
        r#"$fatal(1, "%h %H %o %d", -1, -1, -1, -1);"#,
        &Options::default(),
    );
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    for bias in [0.0, 1.0, 1.0] {
        assert_eq!(
            device.evaluate(&[bias, 0.0]).err(),
            Some(EvalError::Evaluation(eval_ret::FATAL))
        );
    }
    assert_eq!(
        device.messages(),
        [(
            "ffffffff ffffffff 37777777777 -1\n".to_owned(),
            log::LVL_FATAL
        )]
    );
}

#[test]
fn fatal_latches_across_bias_changes_and_combines_with_finish_and_stop() {
    let scratch = Scratch::new("codegen-fatal-flags");
    let library = inline_model(
        &scratch,
        "",
        r#"
        if (V(p,n) > 0) $fatal(1, "positive");
        $finish;
        $stop;
    "#,
        &Options::default(),
    );
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    for (bias, expected) in [
        (1.0, eval_ret::FATAL),
        (1.0, eval_ret::FATAL | eval_ret::FINISH | eval_ret::STOP),
        (-1.0, eval_ret::FATAL),
    ] {
        assert_eq!(
            device.evaluate(&[bias, 0.0]).err(),
            Some(EvalError::Evaluation(expected))
        );
    }
    assert_eq!(
        device.messages(),
        [("positive\n".to_owned(), log::LVL_FATAL)]
    );
}

#[test]
fn a_finish_reports_executed_integer_errors_in_the_same_evaluation() {
    let scratch = Scratch::new("task-integer-errors");
    for remainder in ["7 % d", "rem7(d)"] {
        let library = inline_model(
            &scratch,
            "parameter integer d = 0;
             analog function integer rem7; input x; integer x; rem7 = 7 % x; endfunction",
            &format!(
                r#"
        I(p,n) <+ (V(p,n) > 1) && (7 % d);
        $display("%d", (V(p,n) > 0) && $simparam("gain", {remainder}));
        $finish;
        "#
            ),
            &Options::default(),
        );
        let descriptor = library.descriptor(0).unwrap();
        let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
        // At 2 V the contribution fails immediately. At 1 V only the task
        // argument fails, on the first repeat when the task actually runs.
        // At 0 V both remainders short-circuit, including after a prior error.
        for (bias, first, repeated) in [
            (2.0, eval_ret::FATAL, eval_ret::FINISH | eval_ret::FATAL),
            (1.0, 0, eval_ret::FINISH | eval_ret::FATAL),
            (0.0, 0, eval_ret::FINISH),
        ] {
            for expected in [first, repeated] {
                let flags = match device.evaluate(&[bias, 0.0]) {
                    Ok(point) => point.flags(),
                    Err(EvalError::Evaluation(flags)) => flags,
                    Err(error) => panic!("unexpected evaluation error: {error}"),
                };
                assert_eq!(flags, expected, "at {bias} V");
            }
        }
        // An enabled task reads the supplied gain and skips its failing default.
        let mut device =
            Device::setup_with(descriptor, 300.15, &[], &[], &[("gain", 0.0)]).unwrap();
        for expected in [0, eval_ret::FINISH] {
            assert_eq!(device.evaluate(&[1.0, 0.0]).unwrap().flags(), expected);
        }
    }
}

#[test]
fn declared_m_and_the_instance_multiplier_have_independent_storage_and_access() {
    let scratch = Scratch::new("codegen-explicit-m");
    let library = inline_model(
        &scratch,
        r#"
        parameter real m = 2;
        (* type="instance" *) parameter integer M = 3;
        parameter real VA_M = 5;
    "#,
        "I(p,n) <+ V(p,n) * (m + M + VA_M);",
        &Options::default(),
    );
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(param_names(descriptor), ["va_m__", "m", "va_m_", "VA_M"]);
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    assert_eq!(
        device.evaluate(&[1.0, 0.0]).unwrap().residuals().unwrap()[0].resistive,
        10.0
    );
    let mut device = Device::setup(
        descriptor,
        300.15,
        &[("va_m_", 7.5)],
        &[("va_m__", 4.0), ("m", 2.0)],
    )
    .unwrap();
    assert_eq!(device.model_parameter("va_m_").unwrap(), 7.5);
    assert_eq!(device.instance_parameter("va_m__").unwrap(), 4.0);
    assert_eq!(
        device.evaluate(&[1.0, 0.0]).unwrap().residuals().unwrap()[0].resistive,
        33.0
    );
}

#[test]
fn inactive_task_arguments_and_nested_conditions_leave_the_floating_point_environment_alone() {
    let scratch = Scratch::new("codegen-task-fenv");
    // Use the platform's FE_INVALID, including on arm64.
    let probe = scratch.write("exceptions.c", "#include <fenv.h>\n\
        int take_invalid(void) { int flag = fetestexcept(FE_INVALID); feclearexcept(FE_INVALID); return flag; }\n");
    let library = inline_model(
        &scratch,
        "",
        r#"
        if (V(p,n) == -2) $display("first evaluation is silent: %g", sqrt(V(p,n)));
        if (V(p,n) > 0) begin
            $display("sqrt %g", sqrt(V(p,n)));
            if (sqrt(V(p,n)) > 0) $display("nested");
        end
    "#,
        &Options {
            c_flags: vec![probe.into_os_string()],
            ..Options::default()
        },
    );
    // SAFETY: this is the library just compiled with the C probe above.
    let probe = unsafe { libloading::Library::new(scratch.path().join("dut.osdi")) }.unwrap();
    let take_invalid =
        unsafe { probe.get::<unsafe extern "C" fn() -> std::ffi::c_int>(b"take_invalid") }.unwrap();
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    for bias in [-2.0, -1.0, -1.0, 4.0, 4.0] {
        // SAFETY: take_invalid takes no arguments and touches this thread's FP status.
        unsafe { take_invalid() };
        device.evaluate(&[bias, 0.0]).unwrap();
        assert_eq!(unsafe { take_invalid() }, 0, "bias {bias}");
    }
    assert_eq!(
        device.messages(),
        [
            ("sqrt 2\n".to_owned(), log::LVL_DISPLAY),
            ("nested\n".to_owned(), log::LVL_DISPLAY),
        ]
    );
}

/// The tolerance of a stamp checked under a residual of a few units whose
/// slope is zero: the absolute bound clears the rounding of the residual
/// in a difference over the step of the check, about 1e-10.
fn flat() -> Tolerance {
    Tolerance {
        absolute: 1e-9,
        ..Tolerance::default()
    }
}

/// A model with an internal node per expression: `I(cN, p) <+ e;` makes the
/// residual of `cN` the value of `e`, which the integer parameters k, operand, a,
/// s and d feed, and the defaults of whose parameters q to i take the same
/// operators over the same constants.
const INTEGER_OPS: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "module integer_ops(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  electrical c1, c2, c3, c4, c5, c6, c7, c8, c9, c10, c11, c12, c13, c14, c15, c16,\n",
    "    c17, c18, c19, c20, c21, c22, c23, c24, c25, c26, c27, c28, c29, c30, c31;\n",
    "  integer big;\n",
    "  parameter integer k = 2147483647;\n",
    "  parameter integer operand = 3;\n",
    "  parameter integer a = -7;\n",
    "  parameter integer s = 1;\n",
    "  parameter integer d = 2;\n",
    "  parameter integer q = a / operand;\n",
    "  parameter integer r = a % operand;\n",
    "  parameter integer t = q * r;\n",
    "  parameter integer u = 2147483647 * 2147483647;\n",
    "  parameter integer v = 2147483647 + 1;\n",
    "  parameter integer w = -2147483648 / -1;\n",
    "  parameter integer x = -2147483648 % -1;\n",
    "  parameter integer y = 1 / 0;\n",
    "  parameter integer z = 1 << 31;\n",
    "  parameter integer h = -1 >> 1;\n",
    "  parameter integer j = ~operand;\n",
    "  parameter integer i = 2 ** operand;\n",
    "  analog begin\n",
    "    big = 1e10;\n",
    "    I(c1, p) <+ -a;\n",
    "    I(c2, p) <+ ~operand;\n",
    "    I(c3, p) <+ k + 1;\n",
    "    I(c4, p) <+ k - operand;\n",
    "    I(c5, p) <+ k * k;\n",
    "    I(c6, p) <+ a / operand;\n",
    "    I(c7, p) <+ a % operand;\n",
    "    I(c8, p) <+ 2 ** operand;\n",
    "    I(c9, p) <+ 2 ** 31;\n",
    "    I(c10, p) <+ (a < operand);\n",
    "    I(c11, p) <+ (k === operand);\n",
    "    I(c12, p) <+ (k !== operand);\n",
    "    I(c13, p) <+ (k && operand);\n",
    "    I(c14, p) <+ (0 || operand);\n",
    "    I(c15, p) <+ (k & operand);\n",
    "    I(c16, p) <+ (k | operand);\n",
    "    I(c17, p) <+ (k ^ operand);\n",
    "    I(c18, p) <+ (k ~^ operand);\n",
    "    I(c19, p) <+ (1 << s);\n",
    "    I(c20, p) <+ (-1 >> s);\n",
    "    I(c21, p) <+ (k % d);\n",
    "    I(c22, p) <+ (-2147483648 / d);\n",
    "    I(c23, p) <+ -(-2147483648);\n",
    "    I(c24, p) <+ -v;\n",
    "    I(c25, p) <+ ((k + 1) < 0);\n",
    "    I(c26, p) <+ ((k + 1) * 1.0 == -2147483648.0);\n",
    "    I(c27, p) <+ ((k * k) + 0.5);\n",
    "    I(c28, p) <+ ((k + 1) + 0.5);\n",
    "    I(c29, p) <+ a / 2.0;\n",
    "    I(c30, p) <+ 7 / 2 * 1.0;\n",
    "    I(c31, p) <+ (big & 1) + (big >> 31);\n",
    "  end\n",
    "endmodule\n",
);

/// Models whose analog block holds an integer operator that may have no
/// value at run time: a remainder by zero and a power by a negative
/// exponent, each alone, under a logical operator that settles without it,
/// and as the default of a parameter.
const NO_VALUE: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "module remainder(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  parameter integer d = 2;\n",
    "  parameter integer r = 7 % d from [0:5];\n",
    "  analog I(p, n) <+ 7 % d;\n",
    "endmodule\n",
    "module short_circuit(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  parameter integer d = 2;\n",
    "  analog I(p, n) <+ (0 && (7 % d)) + 2 * (1 || (7 % d));\n",
    "endmodule\n",
    "module power(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  parameter integer e = 3;\n",
    "  parameter integer q = 2 ** e;\n",
    "  analog I(p, n) <+ 2 ** e;\n",
    "endmodule\n",
);

/// A bias-dependent integer expression, alone and added to a real term:
/// the comparison of the voltage with 0.5 V chooses the arm, and the
/// bit-wise operator takes the value of the arm that runs.
const JUMPS: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "module jump(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  analog I(p, n) <+ ((V(p, n) > 0.5) ? 3 : 7) & 5;\n",
    "endmodule\n",
    "module slope(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  analog I(p, n) <+ (((V(p, n) > 0.5) ? 3 : 7) & 5) + 2.0 * V(p, n);\n",
    "endmodule\n",
);

/// What the semantic stage folds the integer defaults of `text` to, by
/// name: the constant expressions of the language, evaluated at compile
/// time.
fn folded_defaults(text: &str) -> Vec<(String, i32)> {
    use compactc::{preproc, sema, syntax};
    let out = preproc::preprocess_source("m.va", text, &preproc::Options::default()).unwrap();
    let parsed = syntax::parse(&out, &syntax::Options::default());
    let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = &analyzed.modules()[0];
    module
        .params
        .iter()
        .filter(|param| param.ty == compactc::sema::Type::Integer)
        .map(|param| {
            let sema::Number::Int(value) = param.value.expect("a constant default") else {
                panic!("{} is an integer", param.name.name)
            };
            (param.name.name.clone(), value as i32)
        })
        .collect()
}

/// The resistive residual of each unknown of `descriptor`, named, as the
/// device gives them at the bias of zeros.
fn residuals_by_name(device: &mut Device<'_>, descriptor: Descriptor<'_>) -> Vec<(String, f64)> {
    let unknowns = device.unknowns().to_vec();
    let bias = vec![0.0; unknowns.len()];
    let mut point = device.evaluate(&bias).unwrap();
    let residuals = point.residuals().unwrap();
    let names = node_names(descriptor);
    unknowns
        .iter()
        .zip(residuals)
        .map(|(&unknown, values)| (names[unknown].clone(), values.resistive))
        .collect()
}

fn strict_c_options() -> Options {
    Options {
        c_flags: ["-Wall", "-Wextra", "-Werror", "-Wshadow"]
            .map(|flag| flag.into())
            .to_vec(),
        ..Options::default()
    }
}

#[test]
fn integer_operators_give_the_same_signed_results_in_defaults_and_in_a_loaded_library() {
    let c = codegen::c_source_text("integer_ops.va", INTEGER_OPS, &Options::default()).unwrap();
    // The integer operators are written to the helpers of the integers,
    // never as real arithmetic: no remainder of libm, no truncation.
    for text in [
        "compactc_rem(",
        "compactc_pow(",
        "compactc_div(",
        "compactc_shl(",
        "compactc_xnor(",
        "compactc_eq(",
        "flags |= OSDI_EVAL_FATAL;",
        "return flags;",
    ] {
        assert!(c.contains(text), "{text:?} is not in the C:\n{c}");
    }
    assert!(!c.contains("fmod("), "{c}");
    assert!(!c.contains("trunc("), "{c}");

    let scratch = Scratch::new("codegen-integers");
    let output = scratch.path().join("integer_ops.osdi");
    codegen::compile_source("integer_ops.va", INTEGER_OPS, &output, &strict_c_options())
        .unwrap_or_else(|err| panic!("integer_ops compiles: {err}"));
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();

    // With nothing given, the defaults are the constant expressions the
    // semantic stage folds, evaluated by the setup of the loaded library.
    let folded = folded_defaults(INTEGER_OPS);
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for (name, expected) in &folded {
        assert_eq!(
            device.model_parameter(name).unwrap(),
            f64::from(*expected),
            "the default of {name}"
        );
    }
    let default = folded
        .iter()
        .cloned()
        .collect::<std::collections::BTreeMap<_, _>>();
    // The analog block gives the same results as the defaults over the
    // same operands, and every operator its exact integer.
    let values = residuals_by_name(&mut device, descriptor);
    let value = |node: &str| {
        values
            .iter()
            .find(|(name, _)| name == node)
            .map_or_else(|| panic!("{node} is an unknown"), |(_, value)| *value)
    };
    for (node, parameter) in [("c6", "q"), ("c7", "r"), ("c8", "i"), ("c9", "z")] {
        assert_eq!(value(node), f64::from(default[parameter]), "{node}");
    }
    let int = |expected: i32| f64::from(expected);
    for (node, expected) in [
        ("c1", int(7)),
        ("c2", int(-4)),
        ("c3", int(i32::MIN)),
        ("c4", int(i32::MAX - 3)),
        ("c5", int(1)),
        ("c10", int(1)),
        ("c11", int(0)),
        ("c12", int(1)),
        ("c13", int(1)),
        ("c14", int(1)),
        ("c15", int(3)),
        ("c16", int(i32::MAX)),
        ("c17", int(i32::MAX - 3)),
        ("c18", int(-2147483645)),
        ("c19", int(2)),
        ("c20", int(i32::MAX)),
        ("c21", int(1)),
        ("c22", int(-1073741824)),
        ("c23", int(i32::MIN)),
        ("c24", int(i32::MIN)),
        ("c25", int(1)),
        ("c26", int(1)),
        ("c27", 1.5),
        ("c28", -2147483647.5),
        ("c29", -3.5),
        ("c30", 3.0),
        // A real no integer of 32 bits holds, rounded into the integer
        // variable, saturates at assignment.
        ("c31", int(1)),
    ] {
        assert_eq!(value(node), expected, "{node}");
    }
    for (name, expected) in [
        ("q", -2),
        ("r", -1),
        ("t", 2),
        ("u", 1),
        ("v", i32::MIN),
        ("w", i32::MIN),
        ("x", 0),
        ("y", 0),
        ("z", i32::MIN),
        ("h", i32::MAX),
        ("j", -4),
        ("i", 8),
    ] {
        assert_eq!(default[name], expected, "the folded default of {name}");
    }

    // A dependent default follows the operand it is given: operand = 2 makes
    // q = -7 / 2 truncate to -3, and the analog block agree.
    let mut device = Device::setup(descriptor, 300.15, &[("operand", 2.0)], &[]).unwrap();
    assert_eq!(device.model_parameter("q").unwrap(), -3.0);
    assert_eq!(device.model_parameter("r").unwrap(), -1.0);
    assert_eq!(device.model_parameter("t").unwrap(), 3.0);
    assert_eq!(device.model_parameter("i").unwrap(), 4.0);
    let values = residuals_by_name(&mut device, descriptor);
    let value = |node: &str| {
        values
            .iter()
            .find(|(name, _)| name == node)
            .map_or_else(|| panic!("{node} is an unknown"), |(_, value)| *value)
    };
    for (node, expected) in [("c6", -3.0), ("c7", -1.0), ("c8", 4.0), ("c10", 1.0)] {
        assert_eq!(value(node), expected, "{node}");
    }
    // The folded default with operand = 2 is the same: the constant expression
    // takes the value the parameter was given.
    let with_two = INTEGER_OPS.replace(
        "parameter integer operand = 3;",
        "parameter integer operand = 2;",
    );
    for (name, expected) in folded_defaults(&with_two) {
        if matches!(name.as_str(), "q" | "r" | "t" | "i") {
            assert_eq!(
                device.model_parameter(&name).unwrap(),
                f64::from(expected),
                "{name} with operand = 2"
            );
        }
    }

    // The counts 0, 31, 32 and -1 of a shift read at evaluation.
    for (count, left, right) in [
        (0, 1, -1),
        (1, 2, i32::MAX),
        (30, 0x4000_0000, 3),
        (31, i32::MIN, 1),
        (32, 0, 0),
        (33, 0, 0),
        (-1, 0, 0),
        (i32::MIN, 0, 0),
    ] {
        let mut device =
            Device::setup(descriptor, 300.15, &[("s", f64::from(count))], &[]).unwrap();
        let values = residuals_by_name(&mut device, descriptor);
        let value = |node: &str| {
            values
                .iter()
                .find(|(name, _)| name == node)
                .map_or_else(|| panic!("{node} is an unknown"), |(_, value)| *value)
        };
        assert_eq!(value("c19"), f64::from(left), "1 << {count}");
        assert_eq!(value("c20"), f64::from(right), "-1 >> {count}");
    }
    // The divisor that is not zero, and the quotient by zero and the one
    // that wraps.
    for (divisor, remainder, quotient) in [
        (2, 1, -1073741824),
        (-1, 0, i32::MIN),
        (3, 1, -715827882),
        (i32::MIN, i32::MAX, 1),
    ] {
        let mut device =
            Device::setup(descriptor, 300.15, &[("d", f64::from(divisor))], &[]).unwrap();
        let values = residuals_by_name(&mut device, descriptor);
        let value = |node: &str| {
            values
                .iter()
                .find(|(name, _)| name == node)
                .map_or_else(|| panic!("{node} is an unknown"), |(_, value)| *value)
        };
        assert_eq!(value("c21"), f64::from(remainder), "k % {divisor}");
        assert_eq!(value("c22"), f64::from(quotient), "-2147483648 / {divisor}");
    }
    // A remainder by zero at run time fails the evaluation, which says so
    // with the fatal flag of the interface.
    let mut device = Device::setup(descriptor, 300.15, &[("d", 0.0)], &[]).unwrap();
    let unknowns = device.unknowns().len();
    assert_eq!(
        device.evaluate(&vec![0.0; unknowns]).err(),
        Some(EvalError::Evaluation(eval_ret::FATAL))
    );
}

#[test]
fn an_integer_operator_without_a_value_is_reported_at_setup_and_at_evaluation() {
    let scratch = Scratch::new("codegen-no-value");
    let output = scratch.path().join("no_value.osdi");
    codegen::compile_source("no_value.va", NO_VALUE, &output, &Options::default()).unwrap();
    let library = Library::open(&output).unwrap();
    assert_eq!(library.len(), 3);

    // A remainder by a divisor that is not zero has a value, and the
    // default of the parameter that takes it too.
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(param_names(descriptor), ["m", "d", "r"]);
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    assert_eq!(device.model_parameter("r").unwrap(), 1.0);
    let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
    assert_eq!(point.residuals().unwrap()[0].resistive, 1.0);
    let mut device = Device::setup(descriptor, 300.15, &[("d", -1.0)], &[]).unwrap();
    assert_eq!(device.model_parameter("r").unwrap(), 0.0);
    let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
    assert_eq!(point.residuals().unwrap()[0].resistive, 0.0);

    // A divisor of zero on the model line leaves the default without a
    // value: the setup reports the parameter, as it reports one outside its
    // ranges, the error the interface has for a parameter. The value the
    // failed default leaves, the least integer, is outside the range of the
    // parameter, which is reported too: two errors of the one parameter.
    let bounds = || SetupError {
        code: init_error::OUT_OF_BOUNDS,
        parameter_id: Some(2),
    };
    assert_eq!(
        Device::setup(descriptor, 300.15, &[("d", 0.0)], &[]).err(),
        Some(EvalError::Setup {
            stage: "setup_model",
            flags: 0,
            errors: vec![bounds(), bounds()],
            messages: Vec::new(),
        })
    );
    // Given, the parameter takes no default; the evaluation of the
    // remainder by zero fails.
    let mut device = Device::setup(descriptor, 300.15, &[("d", 0.0), ("r", 5.0)], &[]).unwrap();
    assert_eq!(device.model_parameter("r").unwrap(), 5.0);
    assert_eq!(
        device.evaluate(&[0.0, 0.0]).err(),
        Some(EvalError::Evaluation(eval_ret::FATAL))
    );

    // Under a logical operator that settles without it, the remainder is
    // not evaluated: no error, and the value of the expression.
    let descriptor = library.descriptor(1).unwrap();
    for divisor in [0.0, 2.0, 3.0] {
        let mut device = Device::setup(descriptor, 300.15, &[("d", divisor)], &[]).unwrap();
        let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
        assert_eq!(
            point.residuals().unwrap()[0].resistive,
            2.0,
            "d = {divisor}"
        );
        let report = device.check_jacobian(&[0.0, 0.0], flat()).unwrap();
        assert!(report.passed(), "{report:?}");
    }

    // A power by a negative exponent has no integer value either.
    let descriptor = library.descriptor(2).unwrap();
    assert_eq!(param_names(descriptor), ["m", "e", "q"]);
    for (exponent, power) in [
        (0.0, 1.0),
        (3.0, 8.0),
        (31.0, f64::from(i32::MIN)),
        (32.0, 0.0),
    ] {
        let mut device = Device::setup(descriptor, 300.15, &[("e", exponent)], &[]).unwrap();
        assert_eq!(
            device.model_parameter("q").unwrap(),
            power,
            "2 ** {exponent}"
        );
        let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
        assert_eq!(
            point.residuals().unwrap()[0].resistive,
            power,
            "2 ** {exponent}"
        );
    }
    assert_eq!(
        Device::setup(descriptor, 300.15, &[("e", -1.0)], &[]).err(),
        Some(out_of_bounds(2))
    );
    let mut device = Device::setup(descriptor, 300.15, &[("e", -1.0), ("q", 4.0)], &[]).unwrap();
    assert_eq!(
        device.evaluate(&[0.0, 0.0]).err(),
        Some(EvalError::Evaluation(eval_ret::FATAL))
    );

    // A constant default that takes a remainder by zero is a diagnostic,
    // with where it stands, and no library is written.
    let scratch = Scratch::new("codegen-constant-by-zero");
    let output = scratch.path().join("by_zero.osdi");
    let compiled = codegen::compile_source(
        "by_zero.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module by_zero(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  parameter integer r = 7 % (3 - 3);\n",
            "  analog I(p, n) <+ r;\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    );
    let error = match compiled {
        Err(error) => error,
        Ok(compiled) => panic!("a remainder by zero is an error, yet made {compiled:?}"),
    };
    let Error::Source(message) = error else {
        panic!("a source error, found {error:?}")
    };
    assert!(
        message.contains("error: an integer remainder is taken by zero"),
        "{message}"
    );
    assert!(!output.exists());
}

#[test]
fn a_negative_constant_contribution_has_opposite_terminal_residuals() {
    let source = r#"`include "disciplines.vams"
module negative(p,n);
    inout electrical p,n;
    analog I(p,n) <+ -1;
endmodule"#;
    let scratch = Scratch::new("codegen-negative");
    let output = scratch.path().join("negative.osdi");
    codegen::compile_source("negative.va", source, &output, &strict_c_options()).unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    assert_eq!(
        residuals_by_name(&mut device, descriptor),
        [("p".to_owned(), -1.0), ("n".to_owned(), 1.0)]
    );
}

#[test]
fn integer_failures_follow_statement_and_expression_execution_in_both_evaluators() {
    use compactc::{ad, preproc, sema, syntax};

    // Expected failure with en=0 and en=1. The contribution consumes x
    // only for en=1; the assignment itself may already have failed.
    for (statement, failures) in [
        ("x = 7 % d;", [true, true]),
        ("x = 7 % d; x = 1;", [true, true]),
        ("if (en) x = 7 % d;", [false, true]),
        ("x = en && (7 % d);", [false, true]),
        ("x = en || (7 % d);", [true, false]),
        ("x = en ? 2 ** (d-1) : 1; x = 0;", [false, true]),
        ("if (en) x = 1; else if (7 % d) x = 1;", [true, false]),
        ("if (en) begin if (7 % d) x = 1; end x = 0;", [false, true]),
        ("case (en) 0, 7 % d: x = 1; endcase", [false, true]),
    ] {
        let source = format!(
            r#"`include "disciplines.vams"
module assignments(p,n);
    inout electrical p,n;
    parameter integer en=0, d=0;
    integer x;
    analog begin
        {statement}
        I(p,n) <+ en && x;
    end
endmodule"#
        );
        let out =
            preproc::preprocess_source("assignments.va", &source, &Default::default()).unwrap();
        let parsed = syntax::parse(&out, &Default::default());
        let analyzed = sema::analyze(parsed.items(), &Default::default());
        assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
        let module = &analyzed.modules()[0];
        let lowered = ad::lower(module, &Default::default());
        assert!(!lowered.has_errors(), "{}", lowered.render(&out));
        let (_scratch, library) = compiled("assignments", &source);
        let descriptor = library.descriptor(0).unwrap();
        for (enable, failed) in [(0.0, failures[0]), (1.0, failures[1])] {
            let mut inputs = ad::Inputs::new();
            inputs.set(ad::Input::Param(module.param("en").unwrap()), enable);
            inputs.set(ad::Input::Param(module.param("d").unwrap()), 0.0);
            assert_eq!(
                lowered.evaluate(&inputs).failed(),
                failed,
                "{statement} en={enable}"
            );
            let mut device = Device::setup(descriptor, 300.15, &[("en", enable)], &[]).unwrap();
            assert_eq!(
                device.evaluate(&[0.0, 0.0]).err(),
                failed.then_some(EvalError::Evaluation(eval_ret::FATAL)),
                "{statement} en={enable}"
            );
        }
    }
}

#[test]
fn fallible_integer_assignments_run_in_their_own_setup_or_evaluation_phase() {
    use compactc::{ad, preproc, sema, syntax};

    let source = r#"`include "disciplines.vams"
module phases(p,n);
    inout electrical p,n;
    parameter integer en=0;
    (* type="instance" *) parameter integer d=2;
    integer unused, divisor;
    analog initial begin
        if (en) unused = 7 % d;
        divisor = d + en;
    end
    analog begin
        unused = 7 % divisor;
        I(p,n) <+ 1;
    end
endmodule"#;
    let out = preproc::preprocess_source("phases.va", source, &Default::default()).unwrap();
    let parsed = syntax::parse(&out, &Default::default());
    let analyzed = sema::analyze(parsed.items(), &Default::default());
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = &analyzed.modules()[0];
    let lowered = ad::lower(module, &Default::default());
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));

    let (_scratch, library) = compiled("phases", source);
    let descriptor = library.descriptor(0).unwrap();
    for (enable, divisor) in [(1.0, 0.0), (0.0, 0.0), (1.0, 2.0)] {
        let mut inputs = ad::Inputs::new();
        inputs.set(ad::Input::Param(module.param("en").unwrap()), enable);
        inputs.set(ad::Input::Param(module.param("d").unwrap()), divisor);
        assert_eq!(lowered.evaluate(&inputs).failed(), divisor == 0.0);

        let device = Device::setup(descriptor, 300.15, &[("en", enable)], &[("d", divisor)]);
        if enable != 0.0 && divisor == 0.0 {
            assert_eq!(
                device.err(),
                Some(EvalError::Setup {
                    stage: "setup_instance",
                    flags: eval_ret::FATAL,
                    errors: vec![],
                    messages: Vec::new(),
                })
            );
        } else {
            assert_eq!(
                device.unwrap().evaluate(&[0.0, 0.0]).err(),
                (divisor == 0.0).then_some(EvalError::Evaluation(eval_ret::FATAL))
            );
        }
    }
}

#[test]
fn an_integer_error_in_a_declared_value_fails_the_setup_of_the_instance() {
    use compactc::{ad, preproc, sema, syntax};

    // A declared value is computed in the setup phase, before the initial
    // blocks: a remainder by zero there has no value and fails the setup
    // with the fatal flag, as an initial block does.
    let source = r#"`include "disciplines.vams"
module declared(p,n);
    inout electrical p,n;
    (* type="instance" *) parameter integer d=2;
    integer q = 7 % d;
    analog I(p,n) <+ q;
endmodule"#;
    let out = preproc::preprocess_source("declared.va", source, &Default::default()).unwrap();
    let parsed = syntax::parse(&out, &Default::default());
    let analyzed = sema::analyze(parsed.items(), &Default::default());
    assert!(!analyzed.has_errors(), "{}", analyzed.render(&out));
    let module = &analyzed.modules()[0];
    let lowered = ad::lower(module, &Default::default());
    assert!(!lowered.has_errors(), "{}", lowered.render(&out));

    let (_scratch, library) = compiled("declared", source);
    let descriptor = library.descriptor(0).unwrap();
    for divisor in [0.0, 2.0] {
        let mut inputs = ad::Inputs::new();
        inputs.set(ad::Input::Param(module.param("d").unwrap()), divisor);
        assert_eq!(lowered.evaluate(&inputs).failed(), divisor == 0.0);

        let device = Device::setup(descriptor, 300.15, &[("d", divisor)], &[]);
        if divisor == 0.0 {
            assert_eq!(
                device.err(),
                Some(EvalError::Setup {
                    stage: "setup_instance",
                    flags: eval_ret::FATAL,
                    errors: vec![],
                    messages: Vec::new(),
                })
            );
        } else {
            // 7 % 2 is 1: a current source of 1 A from p to n.
            let mut device = device.unwrap();
            let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
            let residuals = point.residuals().unwrap();
            near(residuals[0].resistive, 1.0, "the current leaves p");
            near(residuals[1].resistive, -1.0, "the current enters n");
            near(residuals[0].reactive, 0.0, "no charge");
        }
    }
}

#[test]
fn integer_checks_run_only_with_the_default_or_bound_that_contains_them() {
    let source = r#"`include "disciplines.vams"
module bounds(p,n);
    inout electrical p,n;
    parameter integer d=2, use_default=0, use_bound=0;
    parameter integer q = use_default && (7 % d) from [0:(use_bound ? 7 % d : 4)];
    analog I(p,n) <+ q;
endmodule"#;
    let (_scratch, library) = compiled("bounds", source);
    let descriptor = library.descriptor(0).unwrap();
    let d = ("d", 0.0);
    let default = ("use_default", 1.0);
    let bound = ("use_bound", 1.0);
    let given = ("q", 2.0);
    for (params, expected) in [(vec![d], 0.0), (vec![d, default, given], 2.0)] {
        let mut device = Device::setup(descriptor, 300.15, &params, &[]).unwrap();
        let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
        assert_eq!(point.residuals().unwrap()[0].resistive, expected);
    }
    for params in [vec![d, default], vec![d, bound, given]] {
        assert_eq!(
            Device::setup(descriptor, 300.15, &params, &[]).err(),
            Some(out_of_bounds(4))
        );
    }
}

#[test]
fn integer_failure_checks_stay_shared_through_repeated_selections() {
    let mut params = String::new();
    let mut choices = String::new();
    for i in 0..8 {
        params.push_str(&format!("parameter integer f{i}=0;\n"));
        choices.push_str(&format!("x = f{i} ? x+1 : x-1;\n"));
    }
    let emit = |op| {
        let source = format!(
            r#"`include "disciplines.vams"
module shared(p,n);
    inout electrical p,n;
    parameter integer d=2;
    {params}
    integer x;
    analog begin
        x = 7 {op} d;
        {choices}
        I(p,n) <+ x;
    end
endmodule"#
        );
        codegen::c_source_text("shared.va", &source, &Options::default())
            .unwrap()
            .len()
    };
    // The two models need the same choices and parameter setup. Checking
    // one remainder at its assignment should add only a few lines.
    let division = emit('/');
    let remainder = emit('%');
    assert!(
        remainder <= division + 1024,
        "division {division} bytes, remainder {remainder} bytes"
    );
}

#[test]
fn a_real_default_of_an_integer_parameter_rounds_and_saturates_where_no_integer_holds_it() {
    let scratch = Scratch::new("codegen-saturate");
    let output = scratch.path().join("saturate.osdi");
    codegen::compile_source(
        "saturate.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module saturate(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  parameter real r = 2.5;\n",
            "  parameter integer x = r;\n",
            "  integer local_value;\n",
            "  analog begin\n",
            "    local_value = r;\n",
            "    I(p) <+ +local_value + 0.25;\n",
            "    I(n) <+ (local_value == x) + 2 * (local_value === x)\n",
            "      + 4 * (local_value > x) + 8 * (local_value < x);\n",
            "  end\n",
            "endmodule\n",
        ),
        &output,
        &Options::default(),
    )
    .unwrap();
    let library = Library::open(&output).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    // The default: 2.5 rounds away from zero.
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    assert_eq!(device.model_parameter("x").unwrap(), 3.0);
    // The default is computed again from the value r is given, rounding to
    // the nearest integer away from zero, and saturating at the ends of the
    // integers of 32 bits: the half-integers just past either end included.
    for (given, expected) in [
        (-2.5, -3),
        (2147483647.4, i32::MAX),
        (2147483647.5, i32::MAX),
        (-2147483648.4, i32::MIN),
        (-2147483648.5, i32::MIN),
        (-2147483648.6, i32::MIN),
        (1e300, i32::MAX),
        (-1e300, i32::MIN),
    ] {
        let mut device = Device::setup(descriptor, 300.15, &[("r", given)], &[]).unwrap();
        assert_eq!(
            device.model_parameter("x").unwrap(),
            f64::from(expected),
            "r = {given}"
        );
        let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
        let residuals = point.residuals().unwrap();
        assert_eq!(residuals[0].resistive, f64::from(expected) + 0.25);
        assert_eq!(residuals[1].resistive, 3.0);
    }
    // Given, the parameter takes no default.
    let mut device = Device::setup(descriptor, 300.15, &[("r", 1e300), ("x", 7.0)], &[]).unwrap();
    assert_eq!(device.model_parameter("x").unwrap(), 7.0);
}

#[test]
fn a_bias_dependent_integer_expression_jumps_with_no_slope_inside_its_intervals() {
    let scratch = Scratch::new("codegen-jumps");
    let output = scratch.path().join("jumps.osdi");
    codegen::compile_source("jumps.va", JUMPS, &output, &Options::default()).unwrap();
    let library = Library::open(&output).unwrap();
    // The residual on both sides of the jump, and the slope inside each
    // interval: zero for the integer expression alone, and that of the real
    // term added to it. Each finite difference steps by 0.1 V about a bias
    // at 0.2 V or 0.8 V, and `check_jacobian` by at most 1024 times the
    // cube root of the epsilon, 0.006 V: every perturbation stays within
    // its interval, on one side of 0.5 V.
    for (index, slope) in [(0, 0.0), (1, 2.0)] {
        let descriptor = library.descriptor(index).unwrap();
        let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
        let residual = |device: &mut Device<'_>, v: f64| {
            let mut point = device.evaluate(&[v, 0.0]).unwrap();
            point.residuals().unwrap()[0].resistive
        };
        for (v, chosen) in [(0.2, 5.0), (0.8, 1.0)] {
            assert_eq!(residual(&mut device, v), chosen + slope * v, "at {v} V");
            // The stamp: the slope of the real term alone, the same on
            // both sides of the jump.
            let mut point = device.evaluate(&[v, 0.0]).unwrap();
            let jacobian = point.jacobian().unwrap();
            assert_eq!(jacobian.len(), if slope == 0.0 { 0 } else { 4 }, "at {v} V");
            for (row, col) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let sign = if row == col { 1.0 } else { -1.0 };
                assert_eq!(
                    jacobian.get(&(row, col)).map(|values| values.resistive),
                    (slope != 0.0).then_some(sign * slope),
                    "({row}, {col}) at {v} V"
                );
            }
            // The finite differences inside the interval, on both sides of
            // the bias, and the check of the stamp against them.
            let h = 0.1;
            let left = (residual(&mut device, v) - residual(&mut device, v - h)) / h;
            let right = (residual(&mut device, v + h) - residual(&mut device, v)) / h;
            let middle = (residual(&mut device, v + h) - residual(&mut device, v - h)) / (2.0 * h);
            for (found, what) in [(left, "backward"), (right, "forward"), (middle, "central")] {
                close(found, slope, 1e-9, &format!("{what} difference at {v} V"));
            }
            let report = device.check_jacobian(&[v, 0.0], flat()).unwrap();
            assert!(report.passed(), "at {v} V: {report:?}");
            assert_eq!(report.checked, 8);
        }
        // Across the jump, the residual differs.
        close(
            residual(&mut device, 0.6) - residual(&mut device, 0.4),
            -4.0 + slope * 0.2,
            1e-9,
            "the residual across the jump",
        );
    }
}

#[test]
fn noise_preserves_real_arithmetic_and_integer_grouping() {
    let source = r#"`include "disciplines.vams"
module noisy_limits(a,b,c,d,g);
    inout electrical a,b,c,d,g;
    parameter integer lo = -2147483648, hi = 2147483647;
    analog begin
        I(a,g) <+ white_noise(1.0) - lo;
        I(b,g) <+ white_noise(1.0) + hi + 1;
        I(c,g) <+ white_noise(1.0) + (hi + 1);
        I(d,g) <+ hi + white_noise(1.0) + 1;
    end
endmodule"#;
    let (_scratch, library) = compiled("noisy_limits", source);
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.noise_sources().len(), 4);
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let values = residuals_by_name(&mut device, descriptor);
    for (node, expected) in [
        ("a", 2147483648.0),
        ("b", 2147483648.0),
        ("c", -2147483648.0),
        ("d", 2147483648.0),
    ] {
        assert!(
            values.contains(&(node.to_owned(), expected)),
            "{node}: {values:?}"
        );
    }
}

#[test]
fn decimal_integer_assignments_agree_with_adding_zero() {
    let source = r#"`include "disciplines.vams"
module decimal_limits(a,b,c,g);
    inout electrical a,b,c,g;
    integer x;
    analog begin
        x = -2147483648;
        I(a,g) <+ x == x + 0;
        x = 0;
        I(b,g) <+ x == x + 0;
        x = 2147483647;
        I(c,g) <+ x == x + 0;
    end
endmodule"#;
    let (_scratch, library) = compiled("decimal_limits", source);
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let values = residuals_by_name(&mut device, descriptor);
    for node in ["a", "b", "c"] {
        assert!(
            values.contains(&(node.to_owned(), 1.0)),
            "{node}: {values:?}"
        );
    }
}

#[test]
fn literal_bits_and_abs_of_the_minimum_agree_in_defaults_and_in_a_loaded_library() {
    let source = r#"`include "disciplines.vams"
module bits(c1,c2,c3,c4,c5,c6,c7,c8,c9,c10,c11,g);
    inout electrical c1,c2,c3,c4,c5,c6,c7,c8,c9,c10,c11,g;
    parameter integer m = -2147483648;
    parameter integer masked = 1 & 32'h8000_0000;
    parameter integer smasked = 1 & 32'sh8000_0000;
    parameter integer high = 32'h8000_0000 >> 31;
    parameter integer magnitude = abs(m);
    parameter real scale = 1.0;
    parameter real promoted = 32'h8000_0000 * scale from [0:32'h8000_0000];
    parameter real signed_promoted = 32'sh8000_0000 * scale exclude 32'h8000_0000;
    integer x;
    analog begin
        x = abs(m);
        I(c1,g) <+ 1 & 32'h8000_0000;
        I(c2,g) <+ 1 & 32'sh8000_0000;
        I(c3,g) <+ 32'h8000_0000 >> 31;
        I(c4,g) <+ x;
        I(c5,g) <+ x + 0;
        I(c6,g) <+ x == x + 0;
        I(c7,g) <+ x === 2147483647;
        I(c8,g) <+ abs(m) < 0;
        I(c9,g) <+ 32'h8000_0000 * scale;
        I(c10,g) <+ 33'h0_8000_0000 * scale;
        I(c11,g) <+ 32'sh8000_0000 * scale;
    end
endmodule"#;
    let folded = folded_defaults(source);
    let (_scratch, library) = compiled("bits", source);
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for (name, expected) in [
        ("masked", 0),
        ("smasked", 0),
        ("high", 1),
        ("magnitude", i32::MIN),
    ] {
        assert!(folded.contains(&(name.to_owned(), expected)), "{name}");
        assert_eq!(
            device.model_parameter(name).unwrap(),
            f64::from(expected),
            "{name}"
        );
    }
    let min = f64::from(i32::MIN);
    assert_eq!(device.model_parameter("promoted").unwrap(), -min);
    assert_eq!(device.model_parameter("signed_promoted").unwrap(), min);
    let values = residuals_by_name(&mut device, descriptor);
    for (node, expected) in [
        ("c1", 0.0),
        ("c2", 0.0),
        ("c3", 1.0),
        ("c4", min),
        ("c5", min),
        ("c6", 1.0),
        ("c7", 0.0),
        ("c8", 1.0),
        ("c9", -min),
        ("c10", -min),
        ("c11", min),
    ] {
        assert!(
            values.contains(&(node.to_owned(), expected)),
            "{node}: {values:?}"
        );
    }
}

#[test]
fn loop_counts_follow_signed_integer_arithmetic() {
    // 7/2 truncates to 3, so the count is 3*2 - 1 + 7%4 = 8; real division
    // would give 9. The sum past the largest integer wraps to a negative one.
    check_call(
        "integer_loop_count",
        "integer j;",
        "j = 7 / 2; y = 0; repeat (j*2 - 1 + 7 % 4) y = y + v;
         i = 2147483647; i = i + 1;
         for (j = 0; j < (i < 0 ? 2 : 5); j = j + 1) y = y + v;",
        &[(-2.0, -20.0, 10.0), (2.0, 20.0, 10.0)],
    );
}

#[test]
fn a_scoped_parameter_reports_an_integer_operator_without_a_value() {
    let fatal_setup = Some(EvalError::Setup {
        stage: "setup_instance",
        flags: eval_ret::FATAL,
        errors: vec![],
        messages: vec![],
    });
    for (name, declaration) in [
        (
            "local_bound",
            "parameter integer k = 1 from [0 : 7 % d + 10];",
        ),
        (
            "local_default",
            "parameter integer k = 1 + 7 % d from [0:10];",
        ),
    ] {
        let (_scratch, library) = compiled(
            name,
            &format!(
                "`include \"disciplines.vams\"\nmodule m(p,n); inout p,n; electrical p,n;
                 parameter integer d = 3;
                 analog begin : b
                   {declaration}
                   I(p,n) <+ k*V(p,n);
                 end
                 endmodule"
            ),
        );
        let descriptor = library.descriptor(0).unwrap();
        Device::setup(descriptor, 300.15, &[("d", 2.0)], &[]).unwrap();
        assert_eq!(
            Device::setup(descriptor, 300.15, &[("d", 0.0)], &[]).err(),
            fatal_setup,
            "{name}"
        );
    }
    // With no range there is no bound to check, and setup still reports the
    // initializer.
    let (_scratch, library) = compiled(
        "local_unbounded",
        "`include \"disciplines.vams\"\nmodule m(p,n); inout p,n; electrical p,n;
         parameter integer d = 3;
         analog begin : b
           parameter integer k = 7 % d;
           I(p,n) <+ k*V(p,n);
         end
         endmodule",
    );
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(
        Device::setup(descriptor, 300.15, &[("d", 0.0)], &[]).err(),
        fatal_setup
    );
}

// ---- `$port_connected`, `$bound_step`, `$discontinuity` and the `$` math functions ----

#[test]
fn port_connected_reads_the_terminals_the_simulator_connected() {
    let scratch = Scratch::new("codegen-port-connected");
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module dut(p, n);\n",
        "  inout p, n;\n",
        "  electrical p, n;\n",
        "  analog begin\n",
        "    if ($port_connected(n)) begin\n",
        "      I(p, n) <+ V(p, n);\n",
        "    end else begin\n",
        "      I(p) <+ 0.5 * V(p);\n",
        "    end\n",
        "    $display(\"n is connected: %d\", $port_connected(n));\n",
        "  end\n",
        "endmodule\n",
    );
    let c = codegen::c_source_text("ports.va", text, &strict_c_options()).unwrap();
    // The flag is set from the count of terminals, the second port being the
    // second terminal, and read where the model asks.
    for written in [
        "bool connected_n;",
        "in->connected_n = (1u < num_terminals);",
        "(double)(c->in->connected_n)",
    ] {
        assert!(c.contains(written), "{written:?} is not in the C:\n{c}");
    }
    assert!(!c.contains("(void)num_terminals;"));
    let path = scratch.path().join("ports.osdi");
    codegen::compile_source("ports.va", text, &path, &strict_c_options()).unwrap();
    let library = Library::open(&path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    // Two flow sources, to `n` and to the ground, so no current unknown.
    assert_eq!(node_names(descriptor), ["p", "n"]);
    // Through `Device`, the simulator connected every terminal.
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    near(point.residuals().unwrap()[0].resistive, 1.0, "n connected");
    device.evaluate(&[1.0, 0.0]).unwrap();
    assert_eq!(
        device.messages(),
        [("n is connected: 1\n".to_owned(), log::LVL_DISPLAY)]
    );

    // A simulator that leaves `n` open tells `setup_instance` so, with one
    // terminal: the flag is clear, the branch to `n` contributes nothing
    // and the other half of the model runs. A second instance, with both
    // terminals, is the device `Device` set up.
    let raw = descriptor.raw();
    let mut model = zeroed(raw.model_size);
    let model = model.as_mut_ptr().cast();
    let mut instances = [zeroed(raw.instance_size), zeroed(raw.instance_size)];
    let mut end = null_mut();
    let mut params = OsdiSimParas {
        names: &raw mut end,
        vals: null_mut(),
        names_str: &raw mut end,
        vals_str: null_mut(),
    };
    let mut result = OsdiInitInfo {
        flags: 0,
        num_errors: 0,
        errors: null_mut(),
    };
    // SAFETY: the model and instance buffers are aligned, zeroed and sized
    // by the descriptor. The empty parameter lists are null-terminated.
    unsafe { raw.setup_model.unwrap()(null_mut(), model, &mut params, &mut result) };
    assert_eq!((result.flags, result.num_errors), (0, 0));
    let mapping = raw.node_mapping_offset as usize;
    for (instance, terminals) in instances.iter_mut().zip([1u32, 2u32]) {
        let inst = instance.as_mut_ptr().cast::<c_void>();
        // SAFETY: the mapping holds two indices, the two unknowns of the
        // descriptor, and addresses the bias given to eval below.
        unsafe {
            raw.setup_instance.unwrap()(
                null_mut(),
                inst,
                model,
                300.15,
                terminals,
                &mut params,
                &mut result,
            );
            assert_eq!((result.flags, result.num_errors), (0, 0));
            inst.byte_add(mapping).cast::<[u32; 2]>().write([0, 1]);
        }
    }
    for (index, expected) in [(0, 0.5), (1, 1.0), (0, 0.5)] {
        let inst = instances[index].as_mut_ptr().cast();
        // The load adds to its destination.
        let mut current = [0.0; 2];
        let mut bias = [1.0, 0.0];
        let mut info = OsdiSimInfo {
            paras: params,
            abstime: 0.0,
            prev_solve: bias.as_mut_ptr(),
            prev_state: null_mut(),
            next_state: null_mut(),
            flags: calc::RESIST_RESIDUAL | calc::ANALYSIS_DC | calc::ANALYSIS_STATIC,
        };
        // SAFETY: both instances were set up on this model; the device has
        // no states and its two nodes map into the bias.
        unsafe {
            assert_eq!(raw.eval.unwrap()(null_mut(), inst, model, &mut info), 0);
            raw.load_residual_resist.unwrap()(inst, model, current.as_mut_ptr());
        }
        near(current[0], expected, "the current at p");
    }

    // The flags are set before the `analog initial` blocks run, so a value
    // computed at setup may read them.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module dut(p,n);\ninout p,n; electrical p,n;\n",
        "  real g;\n",
        "  analog initial g = $port_connected(n) ? 1.0 : 0.5;\n",
        "  analog I(p,n) <+ g * V(p,n);\n",
        "endmodule\n",
    );
    let c = codegen::c_source_text("initial.va", text, &Options::default()).unwrap();
    let (flag, setup) = (
        c.find("in->connected_n = (1u < num_terminals);").unwrap(),
        c.find("in->s_g = ").unwrap(),
    );
    assert!(
        flag < setup,
        "the flag is set before the initial block computes:\n{c}"
    );
    let path = scratch.path().join("initial.osdi");
    codegen::compile_source("initial.va", text, &path, &Options::default()).unwrap();
    let library = Library::open(&path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    near(
        point.residuals().unwrap()[0].resistive,
        1.0,
        "the setup conductance",
    );
}

#[test]
fn the_step_bound_is_stored_through_the_offset_the_descriptor_names() {
    let scratch = Scratch::new("codegen-bound-step");
    let model = |statements: &str| {
        format!(
            "`include \"disciplines.vams\"\nmodule dut(p,n);\ninout p,n; electrical p,n;\n\
             analog begin\n{statements}\nend\nendmodule\n"
        )
    };
    let compile = |name: &str, statements: &str| {
        let path = scratch.path().join(format!("{name}.osdi"));
        let text = model(statements);
        let c = codegen::c_source_text(&format!("{name}.va"), &text, &strict_c_options()).unwrap();
        codegen::compile_source(&format!("{name}.va"), &text, &path, &strict_c_options()).unwrap();
        (Library::open(&path).unwrap(), c)
    };
    // Every evaluation starts with no bound, and each call that runs lowers it.
    let (library, c) = compile(
        "bounded",
        r#"
        I(p,n) <+ V(p,n);
        $bound_step(1e-6);
        if (V(p,n) > 0.5) $bound_step(1e-7 * V(p,n));
        if (V(p,n) < -0.5) $bound_step(1e-8);
    "#,
    );
    for written in [
        "double bound_step;",
        "in->bound_step = INFINITY;",
        "if ((info->flags & OSDI_ANALYSIS_TRAN) != 0u) {",
        "do { /* $bound_step */",
    ] {
        assert!(c.contains(written), "{written:?} is not in the C:\n{c}");
    }
    assert!(c.contains("/* §5.1.20: the step bound of $bound_step, or none */"));
    let descriptor = library.descriptor(0).unwrap();
    let raw = descriptor.raw();
    assert_ne!(raw.bound_step_offset, NO_OFFSET);
    assert!(raw
        .bound_step_offset
        .is_multiple_of(align_of::<f64>() as u32));
    assert!(raw.bound_step_offset as usize + size_of::<f64>() <= raw.instance_size as usize);
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for (bias, expected) in [
        (0.25, 1e-6),
        (1.0, 1e-7),
        (4.0, 4e-7),
        (-1.0, 1e-8),
        (0.0, 1e-6),
    ] {
        let mut point = device.evaluate_transient(&[bias, 0.0]).unwrap();
        near(
            point.bound_step().expect("a step bound"),
            expected,
            "the step bound",
        );
        near(
            point.residuals().unwrap()[0].resistive,
            bias,
            "the current stands",
        );
        assert_eq!(point.flags(), 0);
    }
    // A call that does not run binds nothing: the slot is infinite, and no
    // rule of repeat applies to the step, which every evaluation sets.
    let (library, _) = compile(
        "never",
        r#"
        I(p,n) <+ V(p,n);
        if (V(p,n) > 1e3) $bound_step(1e-6);
    "#,
    );
    let descriptor = library.descriptor(0).unwrap();
    assert_ne!(descriptor.raw().bound_step_offset, NO_OFFSET);
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    // The bound of an evaluation that runs the call does not survive the
    // next one, which runs none.
    for (bias, expected) in [
        (1.0, f64::INFINITY),
        (2e3, 1e-6),
        (1.0, f64::INFINITY),
        (1.0, f64::INFINITY),
    ] {
        let point = device.evaluate_transient(&[bias, 0.0]).unwrap();
        assert_eq!(point.bound_step(), Some(expected), "at {bias} V");
    }
    // A module without `$bound_step` names no offset, and gives no bound.
    let (library, c) = compile("plain", "I(p,n) <+ V(p,n);");
    assert!(!c.contains("bound_step = INFINITY"));
    assert!(c.contains("OSDI_NO_OFFSET, /* §5.1.20: the step bound of $bound_step, or none */"));
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.raw().bound_step_offset, NO_OFFSET);
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    assert_eq!(device.evaluate(&[1.0, 0.0]).unwrap().bound_step(), None);
}

#[test]
fn a_step_bound_and_its_checks_run_in_a_time_domain_analysis_alone() {
    let scratch = Scratch::new("codegen-bound-step-analysis");
    for remainder in ["7 % (V(p,n) > 0.5)", "rem7(V(p,n) > 0.5)"] {
        let library = inline_model(
            &scratch,
            "analog function integer rem7; input x; integer x; rem7 = 7 % x; endfunction",
            &format!(
                r#"
        I(p,n) <+ V(p,n);
        $bound_step(1n * ({remainder} + 1));
    "#
            ),
            &strict_c_options(),
        );
        let descriptor = library.descriptor(0).unwrap();
        let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
        let point = device.evaluate_transient(&[1.0, 0.0]).unwrap();
        assert_eq!(point.bound_step(), Some(1e-9));
        // The same instance at DC: no bound is left over, and the remainder by
        // zero of the hint is not fatal.
        for bias in [-1.0, 1.0] {
            let point = device.evaluate(&[bias, 0.0]).unwrap();
            assert_eq!(point.bound_step(), Some(f64::INFINITY), "at {bias} V");
            assert_eq!(point.flags(), 0, "at {bias} V");
        }
        // A transient analysis runs the argument, and so its check.
        assert_eq!(
            device.evaluate_transient(&[-1.0, 0.0]).err(),
            Some(EvalError::Evaluation(eval_ret::FATAL)),
        );
    }
}

#[test]
fn a_negative_step_bound_binds_nothing_and_zero_stands() {
    let scratch = Scratch::new("codegen-bound-step-sign");
    let library = inline_model(
        &scratch,
        "",
        "I(p,n) <+ V(p,n);\n$bound_step(1n * V(p,n));",
        &strict_c_options(),
    );
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for (bias, expected) in [(2.0, 2e-9), (-1.0, f64::INFINITY), (0.0, 0.0)] {
        let point = device.evaluate_transient(&[bias, 0.0]).unwrap();
        assert_eq!(point.bound_step(), Some(expected), "at {bias} V");
        assert_eq!(point.flags(), 0);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_library_loads_in_a_process_that_has_not_loaded_libm() {
    let scratch = Scratch::new("codegen-libm");
    inline_model(
        &scratch,
        "",
        "I(p,n) <+ exp(V(p,n)) + pow(V(p,n), 1.5) + min(V(p,n), 1.0);",
        &Options::default(),
    );
    // A C host that links libc and libdl alone.
    let source = scratch.path().join("host.c");
    std::fs::write(
        &source,
        "#include <dlfcn.h>\n#include <stdio.h>\n\
         int main(int argc, char **argv) {\n\
         if (argc > 1 && dlopen(argv[1], RTLD_NOW)) return 0;\n\
         puts(dlerror());\n\
         return 1;\n}\n",
    )
    .unwrap();
    let host = scratch.path().join("host");
    let built = std::process::Command::new("cc")
        .arg("-o")
        .arg(&host)
        .arg(&source)
        .arg("-ldl")
        .status()
        .unwrap();
    assert!(built.success());
    let run = std::process::Command::new(&host)
        .arg(scratch.path().join("dut.osdi"))
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
}

#[test]
fn discontinuity_compiles_to_nothing_the_simulator_sees() {
    let scratch = Scratch::new("codegen-discontinuity");
    let library = inline_model(
        &scratch,
        "",
        r#"
        I(p,n) <+ V(p,n);
        $discontinuity;
        if (V(p,n) > 0) $discontinuity(3);
    "#,
        &strict_c_options(),
    );
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for bias in [1.0, 1.0, -1.0] {
        let mut point = device.evaluate(&[bias, 0.0]).unwrap();
        near(point.residuals().unwrap()[0].resistive, bias, "the current");
        assert_eq!(point.flags(), 0);
        assert_eq!(point.bound_step(), None);
    }
    assert!(device.messages().is_empty());
    // Nothing of it reaches the interface: no message, no flag, no step
    // bound, and no rule of repeat to decide when to report.
    let text = concat!(
        "`include \"disciplines.vams\"\nmodule dut(p,n);\ninout p,n; electrical p,n;\n",
        "analog begin\nI(p,n) <+ V(p,n);\n$discontinuity;\n$discontinuity(3);\nend\nendmodule\n",
    );
    let c = codegen::c_source_text("dut.va", text, &Options::default()).unwrap();
    assert!(!c.contains("repeated"));
    assert!(!c.contains("bound_step = INFINITY"));
    // The prelude defines the message slot's helper; nothing here calls it.
    assert_eq!(c.matches("compactc_log(handle").count(), 0);
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.raw().bound_step_offset, NO_OFFSET);
}

#[test]
fn a_dollar_spelled_mathematical_function_compiles_as_its_keyword() {
    let scratch = Scratch::new("codegen-dollar-math");
    let library = inline_model(
        &scratch,
        "parameter real g = $sqrt(4.0);",
        "I(p,n) <+ V(p,n) * g * $ln(2.0) + V(p,n) * $log10(100.0);",
        &strict_c_options(),
    );
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    device.evaluate(&[1.0, 0.0]).unwrap();
    assert_eq!(device.model_parameter("g").unwrap(), 2.0);
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    near(
        point.residuals().unwrap()[0].resistive,
        2.0 * 2.0_f64.ln() + 2.0,
        "the current",
    );
    let text = concat!(
        "`include \"disciplines.vams\"\nmodule dut(p,n);\ninout p,n; electrical p,n;\n",
        "parameter real g = $sqrt(4.0);\n",
        "analog I(p,n) <+ V(p,n) * g * $ln(2.0);\nendmodule\n",
    );
    let c = codegen::c_source_text("dut.va", text, &Options::default()).unwrap();
    // The C is that of the keyword: libm, and no `$` anywhere.
    assert!(c.contains("sqrt(") && c.contains("log("), "{c}");
    assert!(!c.contains("$ln") && !c.contains("$sqrt"), "{c}");
}

#[test]
fn a_call_in_bound_step_is_inlined_inside_a_loop() {
    let scratch = Scratch::new("codegen-bound-step-call");
    // The call writes its `inout` argument, so the bound and the current
    // show that it ran once for each iteration.
    let library = inline_model(
        &scratch,
        r#"analog function real shrink; inout n; input x; real n, x;
             begin n = n + 1; shrink = 1e-9 * x / n; end endfunction
           real count;"#,
        "count = 0; repeat (2) $bound_step(shrink(count, V(p,n))); I(p,n) <+ count*V(p,n);",
        &Options::default(),
    );
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate_transient(&[4.0, 0.0]).unwrap();
    near(point.bound_step().expect("a step bound"), 2e-9, "bound");
    near(point.residuals().unwrap()[0].resistive, 8.0, "current");
    let mut point = device.evaluate(&[4.0, 0.0]).unwrap();
    assert_eq!(point.bound_step(), Some(f64::INFINITY));
    near(point.residuals().unwrap()[0].resistive, 0.0, "DC current");
}

#[test]
fn a_declared_initial_value_counts_a_loop_and_reads_a_block_parameter() {
    check_call(
        "initial_values",
        "integer k = 3;",
        "y = 0; repeat (k) y = y + v;
         begin : b
           parameter real g = 2.0;
           real h = 2*g;
           y = y + h*v;
         end",
        &[(-2.0, -14.0, 7.0), (2.0, 14.0, 7.0)],
    );
}

#[test]
fn the_mosfet_and_function_and_loop_models_share_one_osdi_library() {
    let scratch = Scratch::new("codegen-mixed-models");
    let output = scratch.path().join("mixed_models.osdi");
    let source = format!("{MOSFET}\n{HORNER}\n{FOR_SERIES}");
    let compiled =
        codegen::compile_source("mixed_models.va", &source, &output, &Options::default()).unwrap();
    assert_eq!(compiled.modules, ["mosfet", "horner", "for_series"]);
    let library = Library::open(&output).unwrap();
    assert_eq!(library.len(), 3);

    // Saturation for the MOSFET, a positive bias for the cubic, and the
    // series at one volt, all with the models' default parameters.
    for (index, (name, bias, column, current, slope)) in [
        ("mosfet", &[3.0, 2.0, 0.0, 0.0][..], 1, 4e-4, 4e-4),
        ("horner", &[2.0, 0.0], 0, 2.0045, 2.0035),
        (
            "for_series",
            &[1.0, 0.0],
            0,
            FIXTURE_G * (1.0 + 0.5 + 1.0 / 3.0 + 0.25 + 0.2),
            FIXTURE_G * (0.5 + 2.0 / 3.0 + 0.75 + 0.8),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let descriptor = library.descriptor(index).unwrap();
        assert_eq!(descriptor.name(), Some(name));
        let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
        let mut point = device.evaluate(bias).unwrap();
        near(
            point.residuals().unwrap()[0].resistive,
            current,
            &format!("{name} current"),
        );
        near(
            point.jacobian().unwrap()[&(0, column)].resistive,
            slope,
            &format!("{name} slope"),
        );
    }
}

/// The four-terminal MOSFET of `mosfet.va` as the test computes it on its
/// own: the square law of the drain, with `kp w / l` as its `beta`, in the
/// voltages at the terminal that acts as the source, and the three overlap
/// capacitances as constant charges.
struct SquareLaw {
    beta: f64,
    gamma: f64,
    phi: f64,
    lambda: f64,
    /// The gate to source, gate to drain and gate to bulk capacitances.
    overlaps: [f64; 3],
}

/// The residuals at the (d, g, s, b) voltages of a bias, and the resistive
/// and the reactive part of every entry of its Jacobian, by row and column.
#[derive(Debug)]
struct SquareLawValues {
    resist: [f64; 4],
    charge: [f64; 4],
    jacobian_resist: [[f64; 4]; 4],
    jacobian_react: [[f64; 4]; 4],
}

impl SquareLaw {
    /// The values at the voltages of a channel of sign `pol`, +1 for an
    /// n-channel and -1 for a p-channel, whose threshold `vto` is the one
    /// of its model card, negative for a p-channel.
    fn values(&self, pol: f64, vto: f64, [vd, vg, vs, vb]: [f64; 4]) -> SquareLawValues {
        // The terminal at the lower potential in the channel's sign acts
        // as the source, the other one as the drain; `dir` says whether
        // the current runs from the drain to the source or back.
        let (dir, x, y, vx, vy) = if pol * (vd - vs) >= 0.0 {
            (1.0, 2, 0, vs, vd)
        } else {
            (-1.0, 0, 2, vd, vs)
        };
        let (vgs, vds, vbs) = (pol * (vg - vx), pol * (vy - vx), pol * (vb - vx));
        let root = (self.phi - vbs).sqrt();
        let vth = pol * vto + self.gamma * (root - self.phi.sqrt());
        let vov = vgs - vth;
        let (id, slope_vov, slope_vds) = if vov <= 0.0 {
            (0.0, 0.0, 0.0)
        } else if vds < vov {
            (
                self.beta * (vov - vds / 2.0) * vds * (1.0 + self.lambda * vds),
                self.beta * vds * (1.0 + self.lambda * vds),
                self.beta
                    * ((vov - vds) * (1.0 + self.lambda * vds)
                        + (vov - vds / 2.0) * vds * self.lambda),
            )
        } else {
            (
                self.beta / 2.0 * vov * vov * (1.0 + self.lambda * vds),
                self.beta * vov * (1.0 + self.lambda * vds),
                self.beta / 2.0 * vov * vov * self.lambda,
            )
        };
        // The current the branch (d, s) carries, and its slope to every
        // terminal: the threshold moves with the body bias through the
        // source, which is why the source column carries both slopes.
        let branch = dir * pol * id;
        let body = self.gamma / (2.0 * root);
        let mut slope = [0.0; 4];
        slope[1] = dir * slope_vov;
        slope[3] = dir * slope_vov * body;
        slope[y] = dir * slope_vds;
        slope[x] = -dir * (slope_vov * (1.0 + body) + slope_vds);
        let mut jacobian_resist = [[0.0; 4]; 4];
        jacobian_resist[0] = slope;
        jacobian_resist[2] = slope.map(|value| -value);
        let [cgs, cgd, cgb] = self.overlaps;
        let mut jacobian_react = [[0.0; 4]; 4];
        jacobian_react[1] = [-cgd, cgs + cgd + cgb, -cgs, -cgb];
        jacobian_react[0] = [cgd, -cgd, 0.0, 0.0];
        jacobian_react[2] = [0.0, -cgs, cgs, 0.0];
        jacobian_react[3] = [0.0, -cgb, 0.0, cgb];
        SquareLawValues {
            resist: [branch, 0.0, -branch, 0.0],
            charge: [
                -cgd * (vg - vd),
                cgs * (vg - vs) + cgd * (vg - vd) + cgb * (vg - vb),
                -cgs * (vg - vs),
                -cgb * (vg - vb),
            ],
            jacobian_resist,
            jacobian_react,
        }
    }
}

#[test]
fn the_mosfet_matches_the_square_law_and_its_jacobian_the_finite_differences() {
    let library = Library::open(&libraries().mosfet).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let law = SquareLaw {
        beta: 100e-6 * 10e-6 / 1e-6,
        gamma: 0.4,
        phi: 0.6,
        lambda: 0.02,
        overlaps: [2e-10 * 10e-6, 3e-10 * 10e-6, 4e-10 * 1e-6],
    };
    for (pol, vto) in [(1.0, 0.6), (-1.0, -0.6)] {
        let mut device = Device::setup(
            descriptor,
            300.15,
            &[
                ("type", pol),
                ("vto", vto),
                ("kp", 100e-6),
                ("gamma", law.gamma),
                ("phi", law.phi),
                ("lambda", law.lambda),
                ("cgso", 2e-10),
                ("cgdo", 3e-10),
                ("cgbo", 4e-10),
            ],
            &[("w", 10e-6), ("l", 1e-6)],
        )
        .unwrap();
        assert_eq!(device.unknowns(), [0, 1, 2, 3]);
        assert!(device.collapsed().is_empty());
        // Interior points of cutoff, triode and saturation, in the sign of
        // the channel: the drain to source voltage, the gate to source
        // voltage and the reverse body bias, at zero body bias and at 2 V.
        for (vds, vgs, vbs) in [
            (3.0, 0.3, 0.0),
            (3.0, 0.8, 2.0),
            (0.6, 3.0, 0.0),
            (0.5, 3.0, 2.0),
            (3.0, 1.5, 0.0),
            (3.0, 1.5, 2.0),
        ] {
            // Forward, the drain at the higher potential in the sign of the
            // channel, and reversed.
            for reversed in [false, true] {
                let mut bias = [0.0, vgs, 0.0, -vbs];
                if reversed {
                    bias[2] = vds;
                } else {
                    bias[0] = vds;
                }
                let bias = bias.map(|value| pol * value);
                let expected = law.values(pol, vto, bias);
                let mut point = device.evaluate(&bias).unwrap();
                let residual = point.residuals().unwrap();
                for (node, what) in ["drain", "gate", "source", "bulk"].into_iter().enumerate() {
                    near(
                        residual[node].resistive,
                        expected.resist[node],
                        &format!("at {bias:?}: the current at the {what}"),
                    );
                    near(
                        residual[node].reactive,
                        expected.charge[node],
                        &format!("at {bias:?}: the charge at the {what}"),
                    );
                }
                let jacobian = point.jacobian().unwrap();
                assert_eq!(jacobian.len(), 14);
                for row in 0..4 {
                    for col in 0..4 {
                        for (part, expected) in [
                            (Part::Resistive, expected.jacobian_resist[row][col]),
                            (Part::Reactive, expected.jacobian_react[row][col]),
                        ] {
                            let found = jacobian.get(&(row, col)).map_or(0.0, |entry| match part {
                                Part::Resistive => entry.resistive,
                                Part::Reactive => entry.reactive,
                            });
                            near(
                                found,
                                expected,
                                &format!("at {bias:?}: the {part:?} entry at ({row}, {col})"),
                            );
                        }
                    }
                }
                // The finite differences of both parts agree with the stamp
                // at every one of the sixteen pairs: the four unknowns are
                // rows and columns, and none is collapsed.
                let report = device.check_jacobian(&bias, Tolerance::default()).unwrap();
                assert!(report.passed(), "at {bias:?}: {report:?}");
                assert_eq!(report.checked, 4 * 4 * 2);
            }
        }
    }
}

/// The number of lines of the longest function body of `c`, from the line
/// that opens it to the brace that closes it.
fn longest_function(c: &str) -> usize {
    let (mut longest, mut open) = (0, None);
    for (number, line) in c.lines().enumerate() {
        if line.starts_with("static ") && line.ends_with(") {") {
            open = Some(number);
        } else if line == "}" {
            if let Some(start) = open.take() {
                longest = longest.max(number - start + 1);
            }
        }
    }
    longest
}

/// The C of the EKV 2.6 fixture was 85,493 bytes in 2,304 lines when these
/// bounds were set. A change that passes them makes every large model slower
/// to build, so raise them only for a reason.
#[test]
fn the_generated_c_of_the_ekv_model_stays_within_its_size() {
    let c = codegen::c_source_text("ekv26.va", EKV, &Options::default()).unwrap();
    assert!(c.len() <= 100_000, "{} bytes of C", c.len());
    assert!(c.lines().count() <= 2_700, "{} lines", c.lines().count());
}

#[test]
fn no_function_of_the_generated_c_grows_with_the_analog_block() {
    let scratch = Scratch::new("codegen-long-block");
    // A chain that every evaluation computes, one under a condition and one
    // that only an operating-point output reads, each longer than one
    // function holds.
    let model = |steps: usize| {
        let chain =
            |name: &str, factor: f64| format!("{name} = {factor}*{name} + V(p,n);\n").repeat(steps);
        format!(
            "x = 0; y = 0; z = 0;\n{}if (V(p,n) > 0) begin\n{}end\n{}I(p,n) <+ x + y;",
            chain("x", 0.5),
            chain("y", 0.75),
            chain("z", 0.25)
        )
    };
    let c = |steps| {
        let text = format!(
            "`include \"disciplines.vams\"\nmodule dut(p,n);\ninout p,n; electrical p,n;\n\
             real x, y; (* desc = \"z\" *) real z;\nanalog begin\n{}\nend\nendmodule\n",
            model(steps)
        );
        codegen::c_source_text("dut.va", &text, &Options::default()).unwrap()
    };
    let source = c(1_000);
    assert_eq!(
        longest_function(&source),
        longest_function(&c(3_000)),
        "lines of the longest function"
    );
    // Both schedules must be exercised, even when the DAG shares values.
    assert!(source.contains("\nstatic COMPACTC_NOINLINE void m0_values_0("));
    assert!(
        source
            .matches("static COMPACTC_NOINLINE double m0_v")
            .count()
            >= 1_000
    );

    let declarations = "real x, y; (* desc = \"z\" *) real z;";
    let library = inline_model(&scratch, declarations, &model(1_000), &strict_c_options());
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    // The chains converge to twice and four times the voltage. Only the
    // first contributes at negative bias.
    for (voltage, expected) in [(1.0, 6.0), (-1.0, -2.0), (3.0, 18.0)] {
        let mut point = device.evaluate(&[voltage, 0.0]).unwrap();
        near(
            point.residuals().unwrap()[0].resistive,
            expected,
            "the current",
        );
    }
}

/// `if (c) x = f(x);` reads the earlier `x` whichever way `c` goes, so the
/// values before it are computed in order, as those without a condition are,
/// and not each by a function its reader calls.
#[test]
fn values_updated_under_conditions_are_computed_in_order() {
    let scratch = Scratch::new("conditional-updates");
    let body = "x = V(p,n);\n\
                x = 3.0*x + 1.0;\n\
                if (V(p,n) > 0) x = 2.0*x;\n\
                if (V(p,n) > 1) begin if (V(p,n) > 2) x = x + 5.0; else x = x - 1.0; end\n\
                I(p,n) <+ x;";
    let text = format!(
        "`include \"disciplines.vams\"\nmodule dut(p,n);\ninout p,n; electrical p,n;\n\
         real x;\nanalog begin\n{body}\nend\nendmodule\n"
    );
    let c = codegen::c_source_text("dut.va", &text, &Options::default()).unwrap();
    assert!(!c.contains(" double m0_v"), "a value has a function:\n{c}");

    let library = inline_model(&scratch, "real x;", body, &strict_c_options());
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    for (voltage, current, conductance) in [
        (-1.0, -2.0, 3.0),
        (0.5, 5.0, 6.0),
        (1.5, 10.0, 6.0),
        (3.0, 25.0, 6.0),
    ] {
        let mut point = device.evaluate(&[voltage, 0.0]).unwrap();
        near(
            point.residuals().unwrap()[0].resistive,
            current,
            "the current",
        );
        let entries = point.jacobian().unwrap();
        near(entries[&(0, 0)].resistive, conductance, "the conductance");
    }
}

/// A guard shared by two readers may be shortened only where every condition
/// left in it is still read where the source reads it: here the square root is
/// reached only under `a`.
#[test]
fn a_shortened_guard_tests_no_condition_the_source_does_not_read() {
    let scratch = Scratch::new("guard-reachability");
    let library = inline_model(
        &scratch,
        "integer a, b; real x;",
        "a = V(p,n) > 1;
         b = V(p,n) > 2;
         x = 1.0 + V(p,n)*V(p,n);
         I(p,n) <+ a ? ((sqrt(V(p,n)) > 0) ? (b ? 2*x : 5) : 6) : (b ? 3*x : 7);",
        &strict_c_options(),
    );
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    // SAFETY: `feclearexcept` and `fetestexcept` only touch the
    // floating-point flags of this thread.
    unsafe { feclearexcept(FE_INVALID) };
    let mut point = device.evaluate(&[-1.0, 0.0]).unwrap();
    assert_eq!(unsafe { fetestexcept(FE_INVALID) }, 0, "sqrt(-1) ran");
    near(point.residuals().unwrap()[0].resistive, 7.0, "the current");
}

/// `FE_INVALID` of `<fenv.h>`: bit 0 on both x86-64 and AArch64.
const FE_INVALID: std::ffi::c_int = 0x01;

extern "C" {
    fn feclearexcept(excepts: std::ffi::c_int) -> std::ffi::c_int;
    fn fetestexcept(excepts: std::ffi::c_int) -> std::ffi::c_int;
}

/// A constant contribution leaves nothing to compute in order, and so no
/// function that would not use its argument.
#[test]
fn a_constant_current_writes_no_empty_function() {
    let scratch = Scratch::new("constant-current");
    let text = "`include \"disciplines.vams\"\nmodule dut(p);\ninout p; electrical p;\n\
                analog I(p) <+ 1.0;\nendmodule\n";
    let path = scratch.path().join("dut.osdi");
    codegen::compile_source("dut.va", text, &path, &strict_c_options()).unwrap();
    let library = Library::open(&path).unwrap();
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[0.0]).unwrap();
    near(point.residuals().unwrap()[0].resistive, 1.0, "the current");
}

/// Count comparisons on guard lines, including all arms of each conjunction.
fn assert_value_helpers_have_bounded_guards(c: &str) {
    for helper in c.split(" void m0_values_").skip(1) {
        let (body, _) = helper.split_once("\n}").unwrap();
        let comparisons: usize = body
            .lines()
            .filter(|line| line.trim_start().starts_with("if ("))
            .map(|line| line.matches(" == 0.0").count() + line.matches(" != 0.0").count())
            .sum();
        assert!(
            comparisons <= 256,
            "{} has {comparisons} guard comparisons",
            body.lines().next().unwrap()
        );
    }
}

/// Each value of a sequence of overrides is read under every condition after
/// it. Bound both the total code and the work inside any one value helper.
#[test]
fn successive_overrides_generate_code_linear_in_their_number() {
    let scratch = Scratch::new("successive-overrides");
    let declarations = "integer k; real x;";
    let body =
        |steps| format!("x = 0; for (k=1; k<={steps}; k=k+1) if (V(p,n)>k) x=k; I(p,n) <+ x;");
    let source = |steps| {
        let text = format!(
            "`include \"disciplines.vams\"\nmodule dut(p,n);\ninout p,n; electrical p,n;\n\
             {declarations}\nanalog begin\n{}\nend\nendmodule\n",
            body(steps)
        );
        codegen::c_source_text("dut.va", &text, &Options::default()).unwrap()
    };
    let long = source(1024);
    let (short_len, long_len) = (source(512).len(), long.len());
    assert!(
        long_len < 5 * short_len / 2,
        "{short_len} bytes, then {long_len}"
    );
    assert_value_helpers_have_bounded_guards(&long);

    let library = inline_model(&scratch, declarations, &body(128), &strict_c_options());
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    for (voltage, current) in [(-1.0, 0.0), (3.5, 3.0), (100.5, 100.0), (500.0, 128.0)] {
        let mut point = device.evaluate(&[voltage, 0.0]).unwrap();
        near(
            point.residuals().unwrap()[0].resistive,
            current,
            "the current",
        );
    }
}

/// The shared square root has 24 alternative paths of 12 comparisons
/// each. Even one guard can exceed the space available in an empty helper.
#[test]
fn a_single_oversized_guard_keeps_value_helpers_bounded() {
    let mut body = String::from("x = sqrt(V(p,n)); y = 0;\n");
    for path in 0..24 {
        let mut value = String::from("x");
        for arm in 0..12 {
            let threshold = 12 * path + arm;
            value = format!("(V(p,n) > {threshold} ? {value} : 0.0)");
        }
        body.push_str(&format!("y = y + {value};\n"));
    }
    body.push_str("I(p,n) <+ y;");
    let text = format!(
        "`include \"disciplines.vams\"\nmodule dut(p,n); inout electrical p,n;\n\
         real x,y; analog begin {body} end endmodule"
    );
    let c = codegen::c_source_text("dut.va", &text, &Options::default()).unwrap();
    assert_value_helpers_have_bounded_guards(&c);

    let scratch = Scratch::new("oversized-guard");
    let library = inline_model(&scratch, "real x,y;", &body, &strict_c_options());
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    // SAFETY: these functions clear and read only this thread's FP flags.
    unsafe { feclearexcept(FE_INVALID) };
    for (voltage, current) in [(-1.0, 0.0), (100.0, 80.0), (400.0, 480.0)] {
        let mut point = device.evaluate(&[voltage, 0.0]).unwrap();
        near(
            point.residuals().unwrap()[0].resistive,
            current,
            "the current",
        );
    }
    assert_eq!(unsafe { fetestexcept(FE_INVALID) }, 0, "sqrt(-1) ran");
}

#[test]
fn repeated_checks_and_step_bounds_stay_in_bounded_functions() {
    let declarations = "parameter integer modulus = 7; integer acc;";
    let checks = |count| "acc = (acc + 3) % modulus;\n".repeat(count);
    let bounds = |count| {
        (1..=count)
            .rev()
            .map(|i| format!("if (V(p,n) > 0) $bound_step({i} + V(p,n));\n"))
            .collect::<String>()
    };
    for count in [128, 384] {
        for (name, body) in [("checks", checks(count)), ("bounds", bounds(count))] {
            let model = format!(
                "`include \"disciplines.vams\"\nmodule dut(p,n); inout electrical p,n;
                 {declarations}
                 analog begin acc = 0;\n{body}I(p,n) <+ acc; end endmodule"
            );
            let c = codegen::c_source_text("dut.va", &model, &Options::default()).unwrap();
            let eval = c.split_once("static uint32_t m0_eval(").unwrap().1;
            let lines = eval.split_once("\n}").unwrap().0.lines().count() + 1;
            assert!(lines <= 64, "{count} {name}: {lines} lines in eval");
            assert!(longest_function(&c) <= 270, "{count} {name}");
        }
    }

    // A failing check in the last helper must reach the caller.
    let scratch = Scratch::new("chunked-checks");
    let body = format!(
        "acc = 0; {} acc = 7 % (V(p,n) > 0); I(p,n) <+ 1;",
        checks(128)
    );
    let library = inline_model(&scratch, declarations, &body, &strict_c_options());
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    device.evaluate(&[1.0, 0.0]).unwrap();
    assert_eq!(
        device.evaluate(&[-1.0, 0.0]).err(),
        Some(EvalError::Evaluation(eval_ret::FATAL))
    );

    // The tightest bound is in the last helper and only applies in transient.
    let scratch = Scratch::new("chunked-bounds");
    let library = inline_model(&scratch, "", &bounds(128), &strict_c_options());
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    assert_eq!(
        device.evaluate(&[1.0, 0.0]).unwrap().bound_step(),
        Some(f64::INFINITY)
    );
    for (bias, bound) in [(1.0, 2.0), (-1.0, f64::INFINITY), (3.0, 4.0)] {
        assert_eq!(
            device
                .evaluate_transient(&[bias, 0.0])
                .unwrap()
                .bound_step(),
            Some(bound)
        );
    }
}

// ---- `$limit` ----

/// The thermal voltage of the junction fixtures at 300.15 K, `$vt`.
fn vte() -> f64 {
    P_K * 300.15 / P_Q
}

/// The current of the junction fixtures at `vd`, its slope, and the charge:
/// `is (exp(vd / vte) - 1)` over the plain exponential, and `cjo vd`.
fn junction(vd: f64) -> (f64, f64, f64) {
    let exponential = (vd / vte()).exp();
    (
        1e-14 * (exponential - 1.0),
        1e-14 * exponential / vte(),
        1e-12 * vd,
    )
}

/// The critical voltage of the junction fixtures, as 9.17.3 gives it.
fn vcrit() -> f64 {
    vte() * (vte() / (2f64.sqrt() * 1e-14)).ln()
}

/// One call the library made of a limiting function.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Call {
    /// The function the library named.
    name: &'static str,
    /// Whether the library asked for an initial value (OSDI v0.3 §6.5.10).
    init: bool,
    /// The value of the access function in this iteration.
    new: f64,
    /// The value the state slot held.
    old: f64,
    arg1: f64,
    arg2: Option<f64>,
}

thread_local! {
    static CALLS: RefCell<Vec<Call>> = const { RefCell::new(Vec::new()) };
    /// The largest change `pnjlim` lets through: beyond it the value moves
    /// halfway from the old to the new, and says it limited.
    static STEP: Cell<f64> = const { Cell::new(f64::INFINITY) };
    /// The value `pnjlim` gives when asked for an initial one.
    static INITIAL: Cell<f64> = const { Cell::new(0.0) };
}

/// A limiting function that moves halfway from the old value to the new one
/// when the two are further apart than `STEP`, and gives `INITIAL` for an
/// initial value: the simplest function with the contract of §4.2.
unsafe extern "C" fn pnjlim(
    init: bool,
    limit: *mut bool,
    new: f64,
    old: f64,
    arg1: f64,
    arg2: f64,
) -> f64 {
    unsafe {
        reduce(
            limit,
            Call {
                name: "pnjlim",
                init,
                new,
                old,
                arg1,
                arg2: Some(arg2),
            },
        )
    }
}

unsafe extern "C" fn reduce_fet(
    init: bool,
    limit: *mut bool,
    new: f64,
    old: f64,
    arg1: f64,
) -> f64 {
    unsafe {
        reduce(
            limit,
            Call {
                name: "fetlim",
                init,
                new,
                old,
                arg1,
                arg2: None,
            },
        )
    }
}

unsafe fn reduce(limit: *mut bool, call: Call) -> f64 {
    CALLS.with(|calls| calls.borrow_mut().push(call));
    let Call { init, new, old, .. } = call;
    let (value, limited) = if init {
        (INITIAL.with(Cell::get), true)
    } else if (new - old).abs() > STEP.with(Cell::get) {
        (old + 0.5 * (new - old), true)
    } else {
        (new, false)
    };
    unsafe { *limit = limited };
    value
}

/// Both callbacks return the access value and leave the flag clear.
unsafe extern "C" fn identity(
    init: bool,
    limit: *mut bool,
    new: f64,
    old: f64,
    arg1: f64,
    arg2: f64,
) -> f64 {
    CALLS.with(|calls| {
        calls.borrow_mut().push(Call {
            name: "identity",
            init,
            new,
            old,
            arg1,
            arg2: Some(arg2),
        })
    });
    unsafe { *limit = false };
    new
}

unsafe extern "C" fn fetlim(init: bool, limit: *mut bool, new: f64, old: f64, arg1: f64) -> f64 {
    CALLS.with(|calls| {
        calls.borrow_mut().push(Call {
            name: "fetlim",
            init,
            new,
            old,
            arg1,
            arg2: None,
        })
    });
    unsafe { *limit = false };
    new
}

/// `pnjlim` as the LRM writes it, `spicepnjlim` of 9.17.3: above the
/// critical voltage and a change wider than two thermal voltages, the old
/// value plus a thermal voltage times the logarithm of the change, or the
/// critical voltage where that has no value; from an old value that is not
/// positive, the thermal voltage times the logarithm of the new one over it.
unsafe extern "C" fn spicepnjlim(
    init: bool,
    limit: *mut bool,
    new: f64,
    old: f64,
    vt: f64,
    vcrit: f64,
) -> f64 {
    CALLS.with(|calls| {
        calls.borrow_mut().push(Call {
            name: "pnjlim",
            init,
            new,
            old,
            arg1: vt,
            arg2: Some(vcrit),
        })
    });
    let mut value = new;
    let mut limited = false;
    if init {
        (value, limited) = (INITIAL.with(Cell::get), true);
    } else if new > vcrit && (new - old).abs() > vt + vt {
        value = if old > 0.0 {
            let arg = 1.0 + (new - old) / vt;
            if arg > 0.0 {
                old + vt * arg.ln()
            } else {
                vcrit
            }
        } else {
            vt * (new / vt).ln()
        };
        limited = true;
    }
    unsafe { *limit = limited };
    value
}

/// The calls the library made since the last look.
fn calls() -> Vec<Call> {
    CALLS.with(|calls| std::mem::take(&mut *calls.borrow_mut()))
}

fn step(value: f64) {
    STEP.with(|step| step.set(value));
}

fn initial(value: f64) {
    INITIAL.with(|initial| initial.set(value));
}

/// The names of the limiting functions of the library, with the number of
/// their arguments and whether a callback is installed.
fn limiters(library: &Library) -> Vec<(String, u32, bool)> {
    library
        .lim_functions()
        .iter()
        .map(|entry| {
            let name = unsafe { CStr::from_ptr(entry.name) }
                .to_string_lossy()
                .into_owned();
            (name, entry.num_args, !entry.func_ptr.is_null())
        })
        .collect()
}

/// A module over `a` and `c` whose current follows `vd1` and whose charge
/// follows `vd2`: the two lines that set them are `limit`.
fn twice(limit: &str) -> String {
    format!(
        concat!(
            "`include \"disciplines.vams\"\n",
            "`include \"constants.vams\"\n",
            "module twice(a, c);\n",
            "  inout a, c;\n",
            "  electrical a, c;\n",
            "  parameter real is = 1e-14;\n",
            "  parameter real vth = 0.5;\n",
            "  real vd1, vd2, vte, vcrit;\n",
            "  analog begin\n",
            "    vte = $vt;\n",
            "    vcrit = vte * ln(vte / (sqrt(2.0) * is));\n",
            "{limit}",
            "    I(a, c) <+ 1e-3 * vd1;\n",
            "    I(a, c) <+ ddt(1e-6 * vd2);\n",
            "  end\n",
            "endmodule\n",
        ),
        limit = limit,
    )
}

const TWO_CALLS: &str = concat!(
    "    vd1 = $limit(V(a, c), \"pnjlim\", vte, vcrit);\n",
    "    vd2 = $limit(V(a, c), \"fetlim\", vth);\n",
);

#[test]
fn limit_compiles_to_the_limiting_table_with_a_state_slot_per_call() {
    let scratch = Scratch::new("codegen-limit-table");
    let compile = |name: &str, text: &str| {
        let path = scratch.path().join(format!("{name}.osdi"));
        let c = codegen::c_source_text(&format!("{name}.va"), text, &strict_c_options()).unwrap();
        codegen::compile_source(&format!("{name}.va"), text, &path, &strict_c_options())
            .unwrap_or_else(|err| panic!("{name} compiles: {err}"));
        (Library::open(&path).unwrap(), c)
    };
    // One call: the table names its function with the number of its
    // arguments and a pointer the simulator fills in, the descriptor names
    // as many state slots, and every node whose residual reads the call
    // names its two terms of the limiting right-hand side.
    let (library, c) = compile("limited_diode", LIMITED_DIODE);
    for written in [
        "uint32_t OSDI_LIM_TABLE_LEN = 1u;",
        "OsdiLimFunction OSDI_LIM_TABLE[1] = {",
        "    { \"pnjlim\", 2u, 0 }, /* limited_diode */",
        "typedef double (*OsdiLimFn2)(bool init, bool *limit, double new_val, double old_val, double arg1, double arg2);",
        "    uint32_t state_idx[1]; /* §5.1.19: where the simulator keeps the $limit state, one slot per call */",
        "    double resist_limit_rhs[2]; /* §5.4.6: the resistive term of the limiting right-hand side */",
        "    double react_limit_rhs[2]; /* §5.4.7: the reactive term of the limiting right-hand side */",
        "        1u, (uint32_t)offsetof(m0_Instance, state_idx), /* §5.1.18, §5.1.19 */",
        "        m0_load_limit_rhs_resist, m0_load_limit_rhs_react, /* §5.1.31, §5.1.32 */",
        "    do { /* $limit(pnjlim), state slot 0 */",
        "    if ((info->flags & OSDI_CALC_RESIST_LIM_RHS) != 0u) {",
        "    if ((info->flags & OSDI_CALC_REACT_LIM_RHS) != 0u) {",
        "            if (limited) { flags |= OSDI_EVAL_LIM; } /* §6.6.1 */",
        "            info->next_state[in->state_idx[0]] = c->lim",
    ] {
        assert!(c.contains(written), "{written:?} is not in the C:\n{c}");
    }
    // The callback is called with the value of the access function, then
    // the value of the state slot, then the arguments (§4.2).
    let call = c
        .lines()
        .find(|line| line.contains("= ((OsdiLimFn2)OSDI_LIM_TABLE[0].func_ptr)("))
        .expect("the call");
    assert!(
        call.contains(".func_ptr)((info->flags & OSDI_INIT_LIM) != 0u, &limited, a"),
        "{call}"
    );
    assert!(
        call.contains(", info->prev_state[in->state_idx[0]], a"),
        "{call}"
    );
    assert_eq!(limiters(&library), [("pnjlim".to_owned(), 2, false)]);
    assert!(
        !library.set_limit_function("fetlim", LimitCallback::One(fetlim)),
        "no fetlim here"
    );
    let descriptor = library.descriptor(0).unwrap();
    let raw = descriptor.raw();
    assert_eq!(raw.num_states, 1);
    assert_ne!(raw.state_idx_off, NO_OFFSET);
    assert!(raw.load_limit_rhs_resist.is_some());
    assert!(raw.load_limit_rhs_react.is_some());
    for node in descriptor.nodes() {
        assert_ne!(node.raw().resist_limit_rhs_off, NO_OFFSET);
        assert_ne!(node.raw().react_limit_rhs_off, NO_OFFSET);
    }
    // Two calls: two entries in the order of the calls, and two slots.
    let (library, c) = compile("twice", &twice(TWO_CALLS));
    assert!(c.contains("    { \"pnjlim\", 2u, 0 }, /* twice */"));
    assert!(c.contains("    { \"fetlim\", 1u, 0 }, /* twice */"));
    assert!(c.contains("uint32_t OSDI_LIM_TABLE_LEN = 2u;"));
    assert_eq!(
        limiters(&library),
        [
            ("pnjlim".to_owned(), 2, false),
            ("fetlim".to_owned(), 1, false)
        ]
    );
    assert_eq!(library.descriptor(0).unwrap().raw().num_states, 2);
    let before = library.lim_functions();
    assert!(!library.set_limit_function("fetlim", LimitCallback::Two(pnjlim)));
    assert!(!library.set_limit_function("pnjlim", LimitCallback::One(fetlim)));
    let other = Library::open(library.path()).unwrap();
    assert!(other.set_limit_function("fetlim", LimitCallback::One(fetlim)));
    assert!(before[1].func_ptr.is_null());
    assert!(!library.lim_functions()[1].func_ptr.is_null());
    let call = c
        .lines()
        .find(|line| line.contains("= ((OsdiLimFn1)OSDI_LIM_TABLE[1].func_ptr)"))
        .unwrap();
    assert!(!call.contains(", 0.0"), "{call}");

    // Without a `$limit` the library exports no table, the descriptor
    // names no slot and the nodes no term, and the limiting loads are the
    // no-op of the library.
    let (library, c) = compile("unlimited_diode", UNLIMITED_DIODE);
    for absent in [
        "OSDI_LIM_TABLE",
        "OsdiLimFunction",
        "OSDI_ENABLE_LIM",
        "uint32_t state_idx[",
        "resist_limit_rhs[",
    ] {
        assert!(!c.contains(absent), "{absent} is in the C:\n{c}");
    }
    assert!(c.contains(
        "/* The limiting right-hand side (§3.8, §3.9): no device has a $limit function. */"
    ));
    assert!(c.contains("        0u, OSDI_NO_OFFSET, /* §5.1.18, §5.1.19: no state */"));
    assert!(c.contains("        compactc_no_limit, compactc_no_limit, /* §5.1.31, §5.1.32 */"));
    assert!(c.contains("OSDI_NO_OFFSET, OSDI_NO_OFFSET, false },"));
    assert!(limiters(&library).is_empty());
    let descriptor = library.descriptor(0).unwrap();
    let raw = descriptor.raw();
    assert_eq!((raw.num_states, raw.state_idx_off), (0, NO_OFFSET));
    assert!(raw.load_limit_rhs_resist.is_some());
    for node in descriptor.nodes() {
        assert_eq!(node.raw().resist_limit_rhs_off, NO_OFFSET);
        assert_eq!(node.raw().react_limit_rhs_off, NO_OFFSET);
    }
    // A library where one module has a `$limit` and another has none: the
    // table holds the one call, and the module without keeps the no-op.
    let (library, c) = compile(
        "mixed_limit",
        &format!("{LIMITED_DIODE}\n{UNLIMITED_DIODE}"),
    );
    assert!(c.contains(
        "/* The limiting right-hand side (§3.8, §3.9): for a module without a $limit function. */"
    ));
    assert_eq!(limiters(&library).len(), 1);
    let with = library.descriptor(0).unwrap().raw();
    let without = library.descriptor(1).unwrap().raw();
    assert_eq!((with.num_states, without.num_states), (1, 0));
    assert!(!fn_addr_eq(
        with.load_limit_rhs_resist.unwrap(),
        without.load_limit_rhs_resist.unwrap(),
    ));
}

#[test]
fn each_module_of_a_library_calls_its_own_entries_of_the_limiting_table() {
    // The table is the library's and the state slots are a module's: the
    // second module's call is entry 1 of the table and state slot 0.
    let module = |name: &str, function: &str, args: &str| {
        format!(
            concat!(
                "module {}(a, c);\n",
                "  inout a, c;\n",
                "  electrical a, c;\n",
                "  analog I(a, c) <+ 1e-3 * $limit(V(a, c), \"{}\", {});\n",
                "endmodule\n",
            ),
            name, function, args
        )
    };
    let pn = module("a_mod", "pnjlim", "0.025, 0.6");
    let fet = module("b_mod", "fetlim", "0.5");
    let scratch = Scratch::new("codegen-limit-modules");
    for (case, modules, functions) in [
        ("pn-first", [&pn, &fet], ["pnjlim", "fetlim"]),
        ("fet-first", [&fet, &pn], ["fetlim", "pnjlim"]),
    ] {
        let text = format!(
            "`include \"disciplines.vams\"\n{}{}",
            modules[0], modules[1]
        );
        let c = codegen::c_source_text("pair.va", &text, &strict_c_options()).unwrap();
        for (entry, function) in functions.iter().enumerate() {
            let body = c
                .split_once(&format!("static uint32_t m{entry}_eval("))
                .unwrap()
                .1;
            let call = body
                .lines()
                .find(|line| line.contains("].func_ptr)((info->flags"))
                .unwrap();
            assert!(
                call.contains(&format!("OSDI_LIM_TABLE[{entry}].func_ptr)("))
                    && call.contains("info->prev_state[in->state_idx[0]]"),
                "{function}: {call}"
            );
        }
        // Each callback installed alone limits the module naming it, only.
        for (installed, function) in functions.iter().enumerate() {
            let path = scratch.path().join(format!("{case}-{function}.osdi"));
            codegen::compile_source("pair.va", &text, &path, &strict_c_options()).unwrap();
            let library = Library::open(&path).unwrap();
            let callback = if *function == "pnjlim" {
                LimitCallback::Two(pnjlim)
            } else {
                LimitCallback::One(fetlim)
            };
            assert!(library.set_limit_function(function, callback));
            for index in 0..2 {
                let descriptor = library.descriptor(index).unwrap();
                let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
                calls();
                drop(device.evaluate_limited(&[0.8, 0.0], false).unwrap());
                let called: Vec<_> = calls().iter().map(|call| call.name).collect();
                let expected: &[&str] = if index == installed {
                    std::slice::from_ref(function)
                } else {
                    &[]
                };
                assert_eq!(called, expected, "{case}: module {index}");
            }
        }
    }
}

#[test]
fn without_a_callback_or_the_flag_a_limit_gives_the_access_function() {
    // Limiting off (§6.5.9): no state is read, and the model is the one
    // without `$limit`, as `Device::evaluate` always evaluated it.
    let (_scratch, library) = compiled("limited-diode", LIMITED_DIODE);
    let (_plain, unlimited) = compiled("unlimited-diode", UNLIMITED_DIODE);
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    let mut plain = Device::setup(unlimited.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    assert_eq!(device.state(), [0.0]);
    for bias in [[0.3, 0.0], [0.65, 0.2], [-1.0, 0.0]] {
        let mut point = device.evaluate(&bias).unwrap();
        let mut expected = plain.evaluate(&bias).unwrap();
        assert_eq!(point.flags(), 0);
        assert!(!point.limited());
        let residuals = point.residuals().unwrap();
        let reference = expected.residuals().unwrap();
        near(
            residuals[0].resistive,
            reference[0].resistive,
            "the current",
        );
        near(residuals[0].reactive, reference[0].reactive, "the charge");
        assert_eq!(point.jacobian().unwrap(), expected.jacobian().unwrap());
        assert!(point
            .stored_limit_rhs()
            .iter()
            .all(|v| v == &Values::default()));
        assert_eq!(device.state(), [0.0]);
    }
    device.set_state(&[0.75]).unwrap();
    // A restored value survives both disabled limiting and a missing callback.
    assert_eq!(device.evaluate(&[0.65, 0.2]).unwrap().state(), [0.75]);
    let mut point = device.evaluate_limited(&[0.65, 0.2], false).unwrap();
    let mut expected = plain.evaluate(&[0.65, 0.2]).unwrap();
    assert!(!point.limited());
    assert!(calls().is_empty());
    near(
        point.residuals().unwrap()[0].resistive,
        expected.residuals().unwrap()[0].resistive,
        "the current",
    );
    let mut rhs = [0.0; 3];
    let mut reference = [0.0; 3];
    point.load_spice_rhs(&mut rhs, Some(1.5)).unwrap();
    expected.load_spice_rhs(&mut reference, Some(1.5)).unwrap();
    for (found, expected) in rhs.iter().zip(reference) {
        near(*found, expected, "the SPICE right-hand side");
    }
    assert_eq!(device.state(), [0.75]);
    // A device without `$limit` has no state to set.
    assert!(plain.state().is_empty());
    assert_eq!(
        plain.set_state(&[1.0]),
        Err(EvalError::StateCount {
            expected: 0,
            actual: 1
        })
    );
}

#[test]
fn a_limiting_function_that_changes_nothing_leaves_the_stamp_of_the_model_without_limit() {
    // A callback that returns the value it is given: the converged point of
    // 9.17.3, where `$limit` is the value of its access function. The
    // currents, the charges and the Jacobian are those of the model without
    // `$limit`, the terms of the limiting right-hand side are zero, and no
    // flag says the solution moved.
    let (_scratch, library) = compiled("limited-diode", LIMITED_DIODE);
    let (_plain, unlimited) = compiled("unlimited-diode", UNLIMITED_DIODE);
    assert!(library.set_limit_function("pnjlim", LimitCallback::Two(identity)));
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    let mut plain = Device::setup(unlimited.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    // The first evaluation reads the zero the slot starts at; each one
    // after reads what the one before wrote.
    let mut previous = 0.0;
    for bias in [[0.3, 0.0], [0.65, 0.2], [-1.0, 0.0]] {
        let mut point = device.evaluate_limited(&bias, false).unwrap();
        let mut expected = plain.evaluate(&bias).unwrap();
        assert_eq!(point.flags(), 0);
        assert!(!point.limited());
        assert_eq!(point.residuals().unwrap(), expected.residuals().unwrap());
        assert_eq!(point.jacobian().unwrap(), expected.jacobian().unwrap());
        for alpha in [None, Some(1.0), Some(2.5)] {
            let mut rhs = [0.0; 3];
            let mut reference = [0.0; 3];
            point.load_spice_rhs(&mut rhs, alpha).unwrap();
            expected.load_spice_rhs(&mut reference, alpha).unwrap();
            assert_eq!(rhs, reference, "the SPICE right-hand side at {bias:?}");
        }
        let (mut r, mut q) = ([0.0; 3], [0.0; 3]);
        point.load_limit_rhs(&mut r, &mut q).unwrap();
        assert_eq!((r, q), ([0.0; 3], [0.0; 3]));
        assert!(point
            .stored_limit_rhs()
            .iter()
            .all(|v| v == &Values::default()));
        // The call was made with the bias and the state, and its value is
        // the state of the next iteration.
        assert_eq!(
            calls(),
            [Call {
                name: "identity",
                init: false,
                new: bias[0] - bias[1],
                old: previous,
                arg1: vte(),
                arg2: Some(vcrit()),
            }],
            "at {bias:?}"
        );
        assert_eq!(device.state(), [bias[0] - bias[1]]);
        previous = bias[0] - bias[1];
    }
}

#[test]
fn a_reducing_limiting_function_moves_the_linearization_to_the_limited_value() {
    let (_scratch, library) = compiled("limited-diode", LIMITED_DIODE);
    assert!(library.set_limit_function("pnjlim", LimitCallback::Two(pnjlim)));
    step(0.1);
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    // The state starts at zero, so a change from zero wider than the step
    // is halved: the model is evaluated at 0.4 V for a bias of 0.8 V.
    let bias = [0.8, 0.0];
    let point = device.evaluate_limited(&bias, false).unwrap();
    assert!(point.limited());
    assert_eq!(point.flags(), eval_ret::LIM);
    assert_eq!(point.state(), [0.4]);
    assert_eq!(
        calls(),
        [Call {
            name: "pnjlim",
            init: false,
            new: 0.8,
            old: 0.0,
            arg1: vte(),
            arg2: Some(vcrit()),
        }]
    );
    drop(point);
    // The next iteration reads that state: from 0.4, halfway to 0.8 is 0.6.
    drop(device.evaluate_limited(&bias, false).unwrap());
    assert_eq!(calls().len(), 1);
    assert_eq!(device.state().len(), 1);
    near(
        device.state()[0],
        0.6,
        "the state after the second iteration",
    );
    // A state the caller restores is the one read (§5.10.4).
    device.set_state(&[0.5]).unwrap();
    assert_eq!(device.state(), [0.5]);
    assert_eq!(
        device.set_state(&[0.5, 0.5]),
        Err(EvalError::StateCount {
            expected: 1,
            actual: 2
        })
    );
    let mut point = device.evaluate_limited(&bias, false).unwrap();
    // From 0.5, halfway to 0.8 is 0.65: the model is evaluated there, and
    // the change the function made is -0.15 V.
    let (limited, delta) = (0.65, 0.65 - 0.8);
    assert_eq!(point.state().len(), 1);
    near(point.state()[0], limited, "the state after the call");
    let made = calls();
    assert_eq!((made.len(), made[0].old, made[0].new), (1, 0.5, 0.8));
    let (current, slope, charge) = junction(limited);
    // The residuals at the limited value: the current and the charge of
    // the junction at 0.65 V, leaving a and entering c.
    let residuals = point.residuals().unwrap();
    near(
        residuals[0].resistive,
        current,
        "the current at the limited voltage",
    );
    near(
        residuals[1].resistive,
        -current,
        "the current at the limited voltage",
    );
    near(
        residuals[0].reactive,
        charge,
        "the charge at the limited voltage",
    );
    near(
        residuals[1].reactive,
        -charge,
        "the charge at the limited voltage",
    );
    // The Jacobian there: the slope of the current and the capacitance.
    let jacobian = point.jacobian().unwrap();
    near(
        jacobian[&(0, 0)].resistive,
        slope,
        "dI/dV at the limited voltage",
    );
    near(
        jacobian[&(0, 1)].resistive,
        -slope,
        "dI/dV at the limited voltage",
    );
    near(jacobian[&(0, 0)].reactive, 1e-12, "dQ/dV");
    // The terms of the limiting right-hand side (§2.4): the derivative of
    // each residual with respect to the call, times the change, by hand.
    let stored = point.stored_limit_rhs();
    for (found, resistive, reactive) in [
        (stored[0], slope * delta, 1e-12 * delta),
        (stored[1], -slope * delta, -1e-12 * delta),
    ] {
        near(found.resistive, resistive, "the resistive term");
        near(found.reactive, reactive, "the reactive term");
    }
    let (mut r, mut q) = ([0.0; 3], [0.0; 3]);
    point.load_limit_rhs(&mut r, &mut q).unwrap();
    near(
        r[0],
        slope * delta,
        "the resistive term through the mapping",
    );
    near(
        r[1],
        -slope * delta,
        "the resistive term through the mapping",
    );
    near(q[0], 1e-12 * delta, "the reactive term through the mapping");
    near(
        q[1],
        -1e-12 * delta,
        "the reactive term through the mapping",
    );
    assert_eq!((r[2], q[2]), (0.0, 0.0), "the ground row");
    // The SPICE right-hand side is J x plus the terms minus the residual:
    // for the current, g (0.8 + delta) - I(0.65), the linearization taken
    // from the limited value; and with the reactive part times alpha, the
    // same for the charge.
    let mut rhs = [0.0; 3];
    point.load_spice_rhs(&mut rhs, None).unwrap();
    let resistive = slope * limited - current;
    near(rhs[0], resistive, "the SPICE right-hand side at a");
    near(rhs[1], -resistive, "the SPICE right-hand side at c");
    assert_eq!(rhs[2], 0.0);
    let mut rhs = [0.0; 3];
    point.load_spice_rhs(&mut rhs, Some(2.0)).unwrap();
    near(
        rhs[0],
        resistive + 2.0 * charge,
        "the transient right-hand side at a",
    );
    near(
        rhs[1],
        -resistive - 2.0 * charge,
        "the transient right-hand side at c",
    );
    drop(point);
    // The finite differences of the residuals agree with the Jacobian at
    // every bias: limiting off, the model is evaluated at a plain voltage.
    let report = device.check_jacobian(&bias, Tolerance::default()).unwrap();
    assert!(report.passed(), "{report:?}");

    // With INIT_LIM (§6.5.10) the function is asked for an initial value,
    // which is what the model is evaluated at and what the state holds.
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    initial(0.1);
    let point = device.evaluate_limited(&bias, true).unwrap();
    assert!(point.limited());
    assert_eq!(point.state(), [0.1]);
    assert!(
        calls()[0].init,
        "the first evaluation asks for an initial value"
    );
    drop(point);
    let point = device.evaluate_limited(&bias, false).unwrap();
    assert!(!calls()[0].init);
    assert_eq!(
        point.state()[0],
        0.1 + 0.5 * (0.8 - 0.1),
        "from the initial value, halfway"
    );
    drop(point);
    step(f64::INFINITY);
    initial(0.0);
}

#[test]
fn a_newton_iteration_with_limiting_reaches_the_point_the_equations_satisfy() {
    // The junction in series with 1 kOhm across 5 V, as a simulator solves
    // it: each iteration evaluates the device where the limiting function
    // puts the voltage, and takes the SPICE right-hand side from there
    // (§2.4). With `pnjlim` of 9.17.3 the iteration reaches the one point
    // the equations satisfy, where the function limits nothing more and the
    // flag of §6.6.1 is clear.
    let (_scratch, library) = compiled("limited-diode", LIMITED_DIODE);
    assert!(library.set_limit_function("pnjlim", LimitCallback::Two(spicepnjlim)));
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    let (source, resistance) = (5.0, 1e3);
    // The point itself, by bisection on the current: the source less the
    // drop over the resistance is the junction's voltage.
    let (mut low, mut high) = (0.0, source);
    for _ in 0..200 {
        let middle = 0.5 * (low + high);
        if junction(middle).0 > (source - middle) / resistance {
            high = middle;
        } else {
            low = middle;
        }
    }
    let solved = 0.5 * (low + high);
    let mut b = 0.0;
    let mut iterations = 0;
    loop {
        iterations += 1;
        assert!(iterations < 100, "no convergence from {b}");
        let state = device.state()[0];
        let mut point = device.evaluate_limited(&[b, 0.0], iterations == 1).unwrap();
        // The source and the resistance add their J x - I: the source
        // voltage over the resistance, and the node's own conductance.
        let mut rhs = [0.0; 3];
        point.load_spice_rhs(&mut rhs, None).unwrap();
        let conductance = point.jacobian().unwrap()[&(0, 0)].resistive;
        let next = (rhs[0] + source / resistance) / (conductance + 1.0 / resistance);
        eprintln!(
            "iteration {iterations}: b = {b:e}, state {state:e}, limited {}",
            point.limited()
        );
        let settled = !point.limited() && (next - b).abs() <= 1e-12 * b.abs().max(1.0);
        drop(point);
        b = next;
        if settled {
            break;
        }
    }
    near(b, solved, "the operating point with limiting");
    near(
        device.state()[0],
        solved,
        "the state at the operating point",
    );
    near(
        junction(b).0,
        junction(solved).0,
        "the current at the operating point",
    );
    assert!(iterations > 5, "{iterations}");
}

#[test]
fn a_lazy_limit_argument_can_read_a_shared_residual_value() {
    let scratch = Scratch::new("shared-limit-argument");
    let library = inline_model(
        &scratch,
        "real x, arg, v;",
        r#"x = V(p,n) * V(p,n);
           arg = x + 4.0;
           v = $limit(V(p,n), "fetlim", arg);
           I(p,n) <+ x + v + (V(p,n) > 0.0 ? arg : 0.0);"#,
        &strict_c_options(),
    );
    assert!(library.set_limit_function("fetlim", LimitCallback::One(fetlim)));
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    let bias = [2.0, 0.0];
    let mut point = device.evaluate(&bias).unwrap();
    near(point.residuals().unwrap()[0].resistive, 14.0, "the current");
    device.evaluate_limited(&bias, false).unwrap();
    let recorded = calls();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].arg1, 8.0);
}

#[test]
fn a_limit_runs_where_the_conditions_that_lead_to_it_hold() {
    // Under a condition of the bias and under one of a parameter: where it
    // does not hold the call is not made, nothing is written to the state,
    // and the model is the one without `$limit` there.
    let text = twice(concat!(
        "    if (V(a, c) > 0.5) vd1 = $limit(V(a, c), \"fetlim\", vth); else vd1 = V(a, c);\n",
        "    if (vth > 0.25) vd2 = $limit(V(a, c), \"fetlim\", vth); else vd2 = V(a, c);\n",
    ));
    let (_scratch, library) = compiled("conditional-limit", &text);
    assert!(library.set_limit_function("fetlim", LimitCallback::One(fetlim)));
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    assert_eq!(library.descriptor(0).unwrap().raw().num_states, 2);

    // Below half a volt the first call does not run; the second does.
    let mut point = device.evaluate_limited(&[0.3, 0.0], false).unwrap();
    assert!(!point.limited());
    assert_eq!(calls().len(), 1);
    near(point.residuals().unwrap()[0].resistive, 3e-4, "the current");
    assert_eq!(device.state(), [0.0, 0.3]);
    // Above it, both run.
    let mut point = device.evaluate_limited(&[0.8, 0.0], false).unwrap();
    assert_eq!(calls().len(), 2);
    near(point.residuals().unwrap()[0].resistive, 8e-4, "the current");
    near(point.residuals().unwrap()[0].reactive, 8e-7, "the charge");
    assert_eq!(device.state(), [0.8, 0.8]);
    // Below again: the call that does not run keeps what its slot held.
    drop(device.evaluate_limited(&[0.3, 0.0], false).unwrap());
    assert_eq!(calls().len(), 1);
    assert_eq!(device.state(), [0.8, 0.3]);
    // With the parameter below its threshold the second call never runs.
    let mut device =
        Device::setup(library.descriptor(0).unwrap(), 300.15, &[("vth", 0.1)], &[]).unwrap();
    let mut point = device.evaluate_limited(&[0.8, 0.0], false).unwrap();
    assert_eq!(calls().len(), 1);
    near(
        point.residuals().unwrap()[0].reactive,
        8e-7,
        "the unlimited charge",
    );
    assert!(point
        .stored_limit_rhs()
        .iter()
        .all(|v| v == &Values::default()));
    drop(point);
    assert_eq!(device.state(), [0.8, 0.0]);
}

#[test]
fn operating_point_outputs_share_the_value_of_a_single_limiting_call() {
    let source = r#"`include "disciplines.vams"
        module meter(p, n);
          inout p, n; electrical p, n;
          (* units="V" *) real sample;
          (* units="V^2" *) real low, high;
          analog begin
            sample = $limit(V(p,n), "pnjlim", 0.025, 2.0 * V(p,n));
            if (V(p,n) < 0.5) low = sample * sample;
            if (V(p,n) > 0.25) high = sample * sample;
          end
        endmodule"#;
    let scratch = Scratch::new("limit-opvar");
    let output = scratch.path().join("meter.osdi");
    codegen::compile_source("meter.va", source, &output, &strict_c_options()).unwrap();
    let library = Library::open(&output).unwrap();
    assert!(library.set_limit_function("pnjlim", LimitCallback::Two(pnjlim)));
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    step(0.0);
    for (bias, previous) in [(0.25, 0.0), (0.375, 0.125), (0.75, 0.25)] {
        let mut point = device.evaluate_limited(&[bias, 0.0], false).unwrap();
        let sample = 0.5 * (bias + previous);
        assert_eq!(point.opvar("sample").unwrap(), sample);
        assert_eq!(
            point.opvar("low").unwrap(),
            if bias < 0.5 { sample * sample } else { 0.0 }
        );
        assert_eq!(
            point.opvar("high").unwrap(),
            if bias > 0.25 { sample * sample } else { 0.0 }
        );
        assert_eq!(point.state(), [sample]);
        assert_eq!(
            calls(),
            [Call {
                name: "pnjlim",
                init: false,
                new: bias,
                old: previous,
                arg1: 0.025,
                arg2: Some(2.0 * bias)
            }]
        );
    }
    step(f64::INFINITY);
}

#[test]
fn limits_in_task_arguments_wait_for_the_task_phase() {
    let source = r#"`include "disciplines.vams"
        module phases(p, n);
          inout p, n; electrical p, n;
          analog begin
            I(p,n) <+ V(p,n);
            $bound_step($limit(V(p,n), "fetlim", 0.5));
            $strobe("sample=%g", $limit(V(p,n), "fetlim", 0.25));
          end
        endmodule"#;
    let (_scratch, library) = compiled("task-limits", source);
    assert!(library.set_limit_function("fetlim", LimitCallback::One(reduce_fet)));
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    step(0.0);
    device.set_state(&[0.1, 0.2]).unwrap();
    let bias = [0.8, 0.0];
    let first = device.evaluate_limited(&bias, false).unwrap();
    assert_eq!(first.flags(), 0);
    assert_eq!(first.bound_step(), Some(f64::INFINITY));
    assert_eq!(first.state(), [0.1, 0.2]);
    assert!(calls().is_empty());
    let repeated = device.evaluate_limited(&bias, false).unwrap();
    assert!(repeated.limited());
    assert_eq!(repeated.state(), [0.1, 0.5]);
    let made = calls();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].arg1, 0.25);
    let later = device.evaluate_limited(&bias, false).unwrap();
    assert_eq!(later.flags(), 0);
    assert_eq!(later.state(), [0.1, 0.5]);
    assert!(calls().is_empty());
    assert_eq!(
        device.evaluate_transient(&bias).unwrap().bound_step(),
        Some(0.8)
    );
    step(f64::INFINITY);
}

#[test]
fn two_calls_in_one_macro_expansion_keep_independent_state() {
    let source = r#"`include "disciplines.vams"
        `define PAIR(v) ($limit(v,"fetlim",0.5) + $limit(v,"fetlim",0.5))
        module pair(p, n);
          inout p, n; electrical p, n;
          analog I(p,n) <+ `PAIR(V(p,n));
        endmodule"#;
    let (_scratch, library) = compiled("macro-limits", source);
    assert_eq!(library.lim_functions().len(), 2);
    assert!(library.set_limit_function("fetlim", LimitCallback::One(reduce_fet)));
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    device.set_state(&[0.0, 0.5]).unwrap();
    step(0.0);
    let mut point = device.evaluate_limited(&[1.0, 0.0], false).unwrap();
    assert_eq!(point.state(), [0.5, 0.75]);
    assert_eq!(
        calls().iter().map(|call| call.old).collect::<Vec<_>>(),
        [0.0, 0.5]
    );
    assert_eq!(point.residuals().unwrap()[0].resistive, 1.25);
    step(f64::INFINITY);
}

#[test]
fn two_calls_on_one_branch_keep_a_state_and_a_callback_each() {
    let (_scratch, library) = compiled("twice", &twice(TWO_CALLS));
    assert!(library.set_limit_function("pnjlim", LimitCallback::Two(pnjlim)));
    assert!(library.set_limit_function("fetlim", LimitCallback::One(fetlim)));
    step(0.1);
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate_limited(&[0.8, 0.0], false).unwrap();
    assert!(point.limited());
    // Each call saw the bias and the zero its own slot held, and each
    // wrote its own value: `pnjlim` moved halfway, `fetlim` did not move.
    assert_eq!(
        calls(),
        [
            Call {
                name: "pnjlim",
                init: false,
                new: 0.8,
                old: 0.0,
                arg1: vte(),
                arg2: Some(vcrit()),
            },
            Call {
                name: "fetlim",
                init: false,
                new: 0.8,
                old: 0.0,
                arg1: 0.5,
                arg2: None,
            }
        ]
    );
    // The current is taken at 0.4 V with a change of -0.4 V, and the
    // charge at 0.8 V with no change.
    let residuals = point.residuals().unwrap();
    near(
        residuals[0].resistive,
        4e-4,
        "the current at the limited voltage",
    );
    near(residuals[0].reactive, 8e-7, "the charge");
    let stored = point.stored_limit_rhs();
    near(
        stored[0].resistive,
        -4e-4,
        "the resistive term of the first call",
    );
    near(
        stored[1].resistive,
        4e-4,
        "the resistive term of the first call",
    );
    assert_eq!((stored[0].reactive, stored[1].reactive), (0.0, 0.0));
    // g (0.8 - 0.4) - I(0.4) = 0 for the current, and for the charge
    // alpha times its J x and its term alone, which §3.11 adds without the
    // charge itself: alpha c 0.8 with no change.
    let mut rhs = [0.0; 3];
    point.load_spice_rhs(&mut rhs, Some(1.0)).unwrap();
    near(rhs[0], 8e-7, "the SPICE right-hand side at a");
    near(rhs[1], -8e-7, "the SPICE right-hand side at c");
    drop(point);
    assert_eq!(device.state(), [0.4, 0.8]);
    step(f64::INFINITY);
}

#[test]
fn a_reverse_access_in_a_limit_is_negated_before_the_call() {
    // `$limit(V(c, a), ...)`: the callback limits the access function in
    // the orientation it is written in, the negation of the branch signal,
    // and the Jacobian passes through both the call and the negation.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module rev(a, c);\n",
        "  inout a, c;\n",
        "  electrical a, c;\n",
        "  analog I(a, c) <+ $limit(V(c, a), \"fetlim\", 0.5);\n",
        "endmodule\n",
    );
    let (_scratch, library) = compiled("reverse-limit", text);
    assert!(library.set_limit_function("fetlim", LimitCallback::One(reduce_fet)));
    step(0.1);
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    // V(c, a) is -0.5 V; from a state of zero, halfway is -0.25 V.
    let mut point = device.evaluate_limited(&[0.75, 0.25], false).unwrap();
    assert!(point.limited());
    assert_eq!(
        calls(),
        [Call {
            name: "fetlim",
            init: false,
            new: -0.5,
            old: 0.0,
            arg1: 0.5,
            arg2: None,
        }]
    );
    let residuals = point.residuals().unwrap();
    near(
        residuals[0].resistive,
        -0.25,
        "the current at the limited voltage",
    );
    near(
        residuals[1].resistive,
        0.25,
        "the current at the limited voltage",
    );
    // The change is +0.25 V in the orientation of the call, and the
    // derivative of the current with respect to the call is one.
    let stored = point.stored_limit_rhs();
    near(stored[0].resistive, 0.25, "the resistive term at a");
    near(stored[1].resistive, -0.25, "the resistive term at c");
    // J x with the terms minus the residual is the linearization at the
    // limited value: g (-0.25) - I(-0.25) = 0 for a unit conductance.
    let mut rhs = [0.0; 3];
    point.load_spice_rhs(&mut rhs, None).unwrap();
    assert_eq!((rhs[0], rhs[1]), (0.0, 0.0));
    drop(point);
    step(f64::INFINITY);
}

#[test]
fn a_limit_in_a_loop_runs_under_the_conditions_of_its_iteration() {
    // The loop unrolls one call twice, under two conditions: the second
    // iteration runs where the first does not, so each has its own guard
    // and state slot.
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module looped(a, c);\n",
        "  inout a, c;\n",
        "  electrical a, c;\n",
        "  integer i;\n",
        "  real x;\n",
        "  analog begin\n",
        "    x = 0.0;\n",
        "    for (i = 0; i < 2; i = i + 1)\n",
        "      if (V(a, c) > 0.5 - 0.25 * i) x = x + $limit(V(a, c), \"fetlim\", 0.5);\n",
        "    I(a, c) <+ 1e-3 * x;\n",
        "  end\n",
        "endmodule\n",
    );
    let (_scratch, library) = compiled("looped-limit", text);
    assert!(library.set_limit_function("fetlim", LimitCallback::One(fetlim)));
    assert_eq!(library.descriptor(0).unwrap().raw().num_states, 2);

    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    for (bias, ran, current) in [(0.3, 1, 3e-4), (0.8, 2, 1.6e-3)] {
        let mut point = device.evaluate_limited(&[bias, 0.0], false).unwrap();
        assert_eq!(calls().len(), ran, "at {bias} V");
        near(
            point.residuals().unwrap()[0].resistive,
            current,
            "the current",
        );
    }
}

#[test]
fn an_argument_of_a_limit_may_call_an_analog_function() {
    let text = concat!(
        "`include \"disciplines.vams\"\n",
        "module called(a, c);\n",
        "  inout a, c;\n",
        "  electrical a, c;\n",
        "  analog function real half;\n",
        "    input x;\n",
        "    real x;\n",
        "    half = 0.5 * x;\n",
        "  endfunction\n",
        "  analog I(a, c) <+ 1e-3 * $limit(V(a, c), \"fetlim\", half(1.0));\n",
        "endmodule\n",
    );
    let (_scratch, library) = compiled("called-limit", text);
    assert!(library.set_limit_function("fetlim", LimitCallback::One(fetlim)));
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    drop(device.evaluate_limited(&[0.8, 0.0], false).unwrap());
    assert_eq!(calls()[0].arg1, 0.5);
}

/// One `eval` through the descriptor of a module over `a` and `c` with one
/// state slot, at 1 V with a stored value of 0.25: gives the flags it
/// returned, the value the slot holds after it and the resistive current.
fn raw_eval(library: &Library, sim_params: &[(&str, f64)], flags: u32) -> (u32, f64, f64) {
    let raw = library.descriptor(0).unwrap().raw();
    assert_eq!(raw.num_states, 1);
    let mut model = zeroed(raw.model_size);
    let model = model.as_mut_ptr().cast();
    let mut instance = zeroed(raw.instance_size);
    let inst = instance.as_mut_ptr().cast::<c_void>();
    // Setup is given every parameter the modules read; `eval` those of the
    // caller alone.
    let threshold = CString::new("noise_threshold").unwrap();
    let mut end = null_mut();
    let mut setup_names = [threshold.as_ptr().cast_mut(), null_mut()];
    let mut setup_values = [0.5];
    let mut setup_params = OsdiSimParas {
        names: setup_names.as_mut_ptr(),
        vals: setup_values.as_mut_ptr(),
        names_str: &raw mut end,
        vals_str: null_mut(),
    };
    let names: Vec<CString> = sim_params
        .iter()
        .map(|(name, _)| CString::new(*name).unwrap())
        .collect();
    let mut names: Vec<_> = names.iter().map(|name| name.as_ptr().cast_mut()).collect();
    names.push(null_mut());
    let mut values: Vec<f64> = sim_params.iter().map(|&(_, value)| value).collect();
    let params = OsdiSimParas {
        names: names.as_mut_ptr(),
        vals: values.as_mut_ptr(),
        names_str: &raw mut end,
        vals_str: null_mut(),
    };
    let mut result = OsdiInitInfo {
        flags: 0,
        num_errors: 0,
        errors: null_mut(),
    };
    let mut bias = [1.0, 0.0];
    let (mut previous, mut next, mut current) = ([0.25], [0.25], [0.0; 2]);
    // SAFETY: the model and instance buffers are aligned, zeroed and sized by
    // the descriptor, the parameter lists are null-terminated, the mapping
    // holds the two unknowns and the one state slot indexes one double.
    let returned = unsafe {
        raw.setup_model.unwrap()(null_mut(), model, &mut setup_params, &mut result);
        raw.setup_instance.unwrap()(
            null_mut(),
            inst,
            model,
            300.15,
            raw.num_terminals,
            &mut setup_params,
            &mut result,
        );
        assert_eq!((result.flags, result.num_errors), (0, 0));
        inst.byte_add(raw.node_mapping_offset as usize)
            .cast::<[u32; 2]>()
            .write([0, 1]);
        inst.byte_add(raw.state_idx_off as usize)
            .cast::<u32>()
            .write(0);
        let mut info = OsdiSimInfo {
            paras: params,
            abstime: 0.0,
            prev_solve: bias.as_mut_ptr(),
            prev_state: previous.as_mut_ptr(),
            next_state: next.as_mut_ptr(),
            flags: calc::RESIST_RESIDUAL | calc::ANALYSIS_DC | calc::ANALYSIS_STATIC | flags,
        };
        let returned = raw.eval.unwrap()(null_mut(), inst, model, &mut info);
        raw.load_residual_resist.unwrap()(inst, model, current.as_mut_ptr());
        returned
    };
    (returned, next[0], current[0])
}

#[test]
fn a_noise_argument_checks_its_table_slope_only_when_noise_is_requested() {
    // raw_eval sets (a, c) to (1, 0). Only the outer partial needs the
    // second isoline, whose inner range starts at 1.
    let (_scratch, library) = compiled(
        "noise-slope",
        r#"`include "disciplines.vams"
        module noisy(a, c);
          inout a, c; electrical a, c;
          analog I(a, c) <+ $limit(V(a, c), "fetlim", 0.5) + white_noise(
            ddx($table_model(V(a), V(c), '{1,1,2,2}, '{0,2,1,2}, '{4,8,6,10}, "E,E"), V(a)));
        endmodule"#,
    );
    assert_eq!(raw_eval(&library, &[], 0).0, 0);
    assert_eq!(raw_eval(&library, &[], calc::NOISE).0, eval_ret::FATAL);
}

#[test]
fn a_table_slope_is_checked_only_for_the_derivative_that_is_requested() {
    // At (1, 0) the first isoline gives 4. The outer slope needs the second.
    const TABLE: &str = r#"'{1,1,2,2}, '{0,2,1,2}, '{4,8,6,10}, "E,E")"#;
    let limited = r#"$limit(V(a, c), "fetlim", 0.5)"#;
    for (name, body, current, fatal) in [
        (
            "resistive",
            format!("I(a) <+ $table_model(V(a), V(c), {TABLE} + 0*{limited};"),
            4.0,
            calc::RESIST_JACOBIAN,
        ),
        (
            "reactive",
            format!("I(a) <+ {limited} + ddt($table_model(V(a), V(c), {TABLE});"),
            1.0,
            calc::REACT_JACOBIAN,
        ),
        (
            "limited",
            format!("I(a) <+ $table_model({limited}, V(c), {TABLE};"),
            4.0,
            calc::RESIST_JACOBIAN | calc::RESIST_LIM_RHS,
        ),
        (
            "limited-charge",
            format!("I(a) <+ ddt($table_model({limited}, V(c), {TABLE});"),
            0.0,
            calc::REACT_JACOBIAN | calc::REACT_LIM_RHS,
        ),
    ] {
        let source = format!(
            "`include \"disciplines.vams\"\nmodule slopes(a, c);\n  inout a, c; electrical a, c;\n  analog {body}\nendmodule\n"
        );
        let (_scratch, library) = compiled(name, &source);
        for flag in [
            0,
            calc::REACT_RESIDUAL,
            calc::RESIST_JACOBIAN,
            calc::REACT_JACOBIAN,
            calc::RESIST_LIM_RHS,
            calc::REACT_LIM_RHS,
            calc::NOISE,
        ] {
            let (returned, _, value) = raw_eval(&library, &[], flag);
            assert_eq!(value, current, "{name} with flag {flag}");
            let expected = if fatal & flag != 0 {
                eval_ret::FATAL
            } else {
                0
            };
            assert_eq!(returned, expected, "{name} with flag {flag}");
        }
    }
}

#[test]
fn a_limit_in_a_noise_argument_runs_where_noise_is_computed() {
    let module = |body: &str| {
        format!(
            concat!(
                "`include \"disciplines.vams\"\n",
                "module noisy(a, c);\n",
                "  inout a, c;\n",
                "  electrical a, c;\n",
                "  real v;\n",
                "  analog begin\n",
                "{}",
                "  end\n",
                "endmodule\n",
            ),
            body
        )
    };
    let limited = calc::ENABLE_LIM;
    let noisy = calc::ENABLE_LIM | calc::NOISE;

    let (_scratch, library) = compiled(
        "noise-limit",
        &module(
            "    I(a, c) <+ V(a, c) + white_noise($limit(V(a, c), \"fetlim\", 0.5), \"test\");\n",
        ),
    );
    assert!(library.set_limit_function("fetlim", LimitCallback::One(reduce_fet)));
    step(0.25);
    calls();
    assert_eq!(raw_eval(&library, &[], limited), (0, 0.25, 1.0));
    assert!(calls().is_empty());
    assert_eq!(raw_eval(&library, &[], noisy), (eval_ret::LIM, 0.625, 1.0));
    assert_eq!(calls().len(), 1);

    // The arguments of such a call are noise arguments too.
    let (_scratch, library) = compiled(
        "noise-limit-simparam",
        &module(concat!(
            "    I(a, c) <+ V(a, c) + white_noise(",
            "$limit(V(a, c), \"fetlim\", $simparam(\"noise_threshold\")), \"test\");\n",
        )),
    );
    assert!(library.set_limit_function("fetlim", LimitCallback::One(reduce_fet)));
    assert_eq!(raw_eval(&library, &[], 0), (0, 0.25, 1.0));
    assert_eq!(raw_eval(&library, &[], limited), (0, 0.25, 1.0));
    assert_eq!(raw_eval(&library, &[], calc::NOISE).0, eval_ret::FATAL);
    let supplied = [("noise_threshold", 0.5)];
    assert_eq!(
        raw_eval(&library, &supplied, noisy),
        (eval_ret::LIM, 0.625, 1.0)
    );
    calls();

    // A call the residual reads too runs either way, once, and noise reuses it.
    let (_scratch, library) = compiled(
        "noise-shared-limit",
        &module(concat!(
            "    v = $limit(V(a, c), \"fetlim\", 0.5);\n",
            "    I(a, c) <+ v + white_noise(v, \"test\");\n",
        )),
    );
    assert!(library.set_limit_function("fetlim", LimitCallback::One(reduce_fet)));
    for flags in [limited, noisy] {
        let (returned, state, _) = raw_eval(&library, &[], flags);
        assert_eq!((returned, state), (eval_ret::LIM, 0.625));
        assert_eq!(calls().len(), 1);
    }
}

#[test]
fn the_transient_load_scales_the_sum_of_the_charge_terms_once() {
    // At a small step alpha * C is large, and the two terms of a branch
    // charge nearly cancel. Scaling each term leaves a rounding error of
    // alpha * C * v in the current, enough to stop Newton from converging;
    // the terms are summed first and the sum is scaled (#172).
    let (_scratch, library) = compiled(
        "charge-terms",
        "`include \"disciplines.vams\"\n\
         module charge_terms(p, n);\n\
             inout p, n;\n\
             electrical p, n;\n\
             parameter real c = 1.3e-13;\n\
             analog I(p, n) <+ c * ddt(V(p, n));\n\
         endmodule\n",
    );
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let (c, alpha) = (1.3e-13, 3.7e19);
    for bias in [[1.0000001, 0.5], [0.7, 0.1], [3.3, 3.2999999]] {
        let mut point = device.evaluate(&bias).unwrap();
        let mut rhs = [0.0; 3];
        point.load_spice_rhs(&mut rhs, Some(alpha)).unwrap();
        let charge = c * bias[0] + -c * bias[1];
        assert_eq!(rhs[..2], [alpha * charge, alpha * -charge], "at {bias:?}");
    }
}
