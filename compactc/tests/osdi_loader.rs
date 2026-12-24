//! Loads the synthetic fixture in-process and drives it through the OSDI v0.3
//! routines, asserting the closed-form values of `compactc_probe`.

mod common;

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use common::Scratch;
use compactc::osdi::{
    access_flag, calc, init_error, jacobian_entry, log, param, AccessFn, Descriptor,
    DescriptorProblem, EvalFn, Library, LoadError, LoadJacobianAlphaFn, LoadJacobianResistFn,
    LoadResidualFn, LoadSpiceRhsDcFn, LoadSpiceRhsTranFn, OsdiInitInfo, OsdiNodePair, OsdiSimInfo,
    OsdiSimParas, SetupInstanceFn, SetupModelFn, Version, NO_OFFSET,
};

/// The probe's nodes, as indices into its `nodes` list.
const P: usize = 0;
const N: usize = 1;
const MID: usize = 2;

/// The probe's parameters and operating point variable, as indices into its
/// `param_opvar` list.
const RS: u32 = 0;
const GM: u32 = 1;
const BETA: u32 = 2;
const C: u32 = 3;
const CJ: u32 = 4;
const ID: u32 = 5;

/// The row and column of each of the probe's Jacobian entries.
const ENTRY: [(usize, usize); 7] = [
    (P, P),
    (P, MID),
    (MID, P),
    (MID, MID),
    (MID, N),
    (N, MID),
    (N, N),
];

extern "C" {
    fn free(pointer: *mut c_void);
}

thread_local! {
    static MESSAGES: RefCell<Vec<(String, u32)>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "C" fn record(_handle: *mut c_void, message: *mut c_char, level: u32) {
    // SAFETY: §4.1.1 gives a NUL-terminated message that the simulator owns.
    unsafe {
        let text = CStr::from_ptr(message).to_string_lossy().into_owned();
        free(message.cast());
        MESSAGES.with(|messages| messages.borrow_mut().push((text, level)));
    }
}

fn messages() -> Vec<(String, u32)> {
    MESSAGES.with(|messages| std::mem::take(&mut *messages.borrow_mut()))
}

fn fixture_source() -> PathBuf {
    common::crate_dir()
        .join("tests")
        .join("fixtures")
        .join("synthetic.rs")
}

/// Builds the synthetic fixture once for this test binary.
fn fixture() -> &'static Path {
    static FIXTURE: OnceLock<(Scratch, PathBuf)> = OnceLock::new();
    &FIXTURE
        .get_or_init(|| {
            let scratch = Scratch::new("fixture");
            let library = common::compile(scratch.path(), "synthetic", &fixture_source(), &[]);
            (scratch, library)
        })
        .1
}

/// Builds the fixture with one part of its descriptor broken.
fn malformed(problem: &str) -> (Scratch, PathBuf) {
    let scratch = Scratch::new("malformed");
    let cfg = format!("malformed=\"{problem}\"");
    let library = common::compile(scratch.path(), problem, &fixture_source(), &[&cfg]);
    (scratch, library)
}

/// Builds a library that exports nothing but an OSDI version.
fn version_only(scratch: &Scratch, name: &str, major: u32, minor: u32) -> PathBuf {
    let source = common::write_source(
        scratch.path(),
        name,
        &format!(
            "#[no_mangle] pub static OSDI_VERSION_MAJOR: u32 = {major};\n\
             #[no_mangle] pub static OSDI_VERSION_MINOR: u32 = {minor};\n"
        ),
    );
    common::compile(scratch.path(), name, &source, &[])
}

/// Zeroed, 8-byte aligned memory of `size` bytes, as a simulator allocates
/// device data (§3).
fn zeroed(size: u32) -> Vec<u64> {
    vec![0; (size as usize).div_ceil(8)]
}

/// The model and instance data of one probe, and the routine addresses of its
/// descriptor.
struct Device {
    access: AccessFn,
    setup_model: SetupModelFn,
    setup_instance: SetupInstanceFn,
    eval: EvalFn,
    load_residual_resist: LoadResidualFn,
    load_residual_react: LoadResidualFn,
    load_spice_rhs_dc: LoadSpiceRhsDcFn,
    load_spice_rhs_tran: LoadSpiceRhsTranFn,
    load_jacobian_resist: LoadJacobianResistFn,
    load_jacobian_react: LoadJacobianAlphaFn,
    load_jacobian_tran: LoadJacobianAlphaFn,
    model: Vec<u64>,
    instance: Vec<u64>,
}

impl Device {
    /// Allocates the data of one probe and takes its descriptor's routines.
    fn new(descriptor: &Descriptor<'_>) -> Self {
        let raw = descriptor.raw();
        assert!(raw.load_noise.is_some());
        assert!(raw.load_limit_rhs_resist.is_some());
        assert!(raw.load_limit_rhs_react.is_some());
        Self {
            access: raw.access.unwrap(),
            setup_model: raw.setup_model.unwrap(),
            setup_instance: raw.setup_instance.unwrap(),
            eval: raw.eval.unwrap(),
            load_residual_resist: raw.load_residual_resist.unwrap(),
            load_residual_react: raw.load_residual_react.unwrap(),
            load_spice_rhs_dc: raw.load_spice_rhs_dc.unwrap(),
            load_spice_rhs_tran: raw.load_spice_rhs_tran.unwrap(),
            load_jacobian_resist: raw.load_jacobian_resist.unwrap(),
            load_jacobian_react: raw.load_jacobian_react.unwrap(),
            load_jacobian_tran: raw.load_jacobian_tran.unwrap(),
            model: zeroed(raw.model_size),
            instance: zeroed(raw.instance_size),
        }
    }

    fn model(&mut self) -> *mut c_void {
        self.model.as_mut_ptr().cast()
    }

    fn instance(&mut self) -> *mut c_void {
        self.instance.as_mut_ptr().cast()
    }

    /// The instance data at `offset` bytes, cast to `T`.
    fn at<T>(&mut self, offset: u32) -> *mut T {
        assert!(offset != NO_OFFSET);
        // SAFETY: the descriptor's offsets lie inside the instance data, which
        // the loader checked.
        unsafe {
            self.instance
                .as_mut_ptr()
                .cast::<u8>()
                .add(offset as usize)
                .cast()
        }
    }

    /// Writes `value` into the model's value of parameter `id` (§3.1).
    fn set_model(&mut self, id: u32, value: f64) {
        // SAFETY: §3.1 gives `access` the model data and returns the value's address.
        let pointer =
            unsafe { (self.access)(std::ptr::null_mut(), self.model(), id, access_flag::SET) };
        // SAFETY: the pointer addresses the parameter's value in the model data.
        unsafe { pointer.cast::<f64>().write(value) };
    }

    /// Writes `value` into the instance's value of parameter `id` (§3.1,
    /// `ACCESS_FLAG_INSTANCE`).
    fn set_instance(&mut self, id: u32, value: f64) {
        // SAFETY: as for `set_model`, with the instance data.
        let pointer = unsafe {
            (self.access)(
                self.instance(),
                self.model(),
                id,
                access_flag::SET | access_flag::INSTANCE,
            )
        };
        // SAFETY: the pointer addresses the parameter's value in the instance data.
        unsafe { pointer.cast::<f64>().write(value) };
    }

    /// Reads the instance's value of parameter or operating point variable
    /// `id` (§3.1).
    fn get(&mut self, id: u32) -> f64 {
        // SAFETY: as for `set_model`.
        let pointer =
            unsafe { (self.access)(self.instance(), self.model(), id, access_flag::READ) };
        assert!(!pointer.is_null(), "access returned null for id {id}");
        // SAFETY: the pointer addresses the parameter's value.
        unsafe { pointer.cast::<f64>().read() }
    }

    /// Reads the model's value of parameter `id` (§3.1).
    fn get_model(&mut self, id: u32) -> f64 {
        // SAFETY: as for `set_model`.
        let pointer =
            unsafe { (self.access)(std::ptr::null_mut(), self.model(), id, access_flag::READ) };
        assert!(!pointer.is_null(), "access returned null for id {id}");
        // SAFETY: the pointer addresses the parameter's value.
        unsafe { pointer.cast::<f64>().read() }
    }

    /// Reads the instance's `rs`, an instance parameter (§3.1).
    fn get_instance(&mut self, id: u32) -> f64 {
        // SAFETY: as for `set_instance`, reading.
        let pointer =
            unsafe { (self.access)(self.instance(), self.model(), id, access_flag::INSTANCE) };
        assert!(!pointer.is_null(), "access returned null for id {id}");
        // SAFETY: the pointer addresses the parameter's value.
        unsafe { pointer.cast::<f64>().read() }
    }

    /// Runs `setup_model` and `setup_instance` and returns what they reported.
    fn setup(&mut self, temperature: f64, terminals: u32) -> (OsdiInitInfo, OsdiInitInfo) {
        let mut sim_params = OsdiSimParas {
            names: std::ptr::null_mut(),
            vals: std::ptr::null_mut(),
            names_str: std::ptr::null_mut(),
            vals_str: std::ptr::null_mut(),
        };
        let mut model = init_info();
        let mut instance = init_info();
        // SAFETY: §3.2 and §3.3 give the arguments their types.
        unsafe {
            (self.setup_model)(
                std::ptr::null_mut(),
                self.model(),
                &mut sim_params,
                &mut model,
            );
            (self.setup_instance)(
                std::ptr::null_mut(),
                self.instance(),
                self.model(),
                temperature,
                terminals,
                &mut sim_params,
                &mut instance,
            );
        }
        (model, instance)
    }

    /// Gives the simulator's node mapping and matrix entries to the instance,
    /// as §2.3 requires before `eval` (§5.1.16, §5.1.17, §5.5.2).
    fn connect(
        &mut self,
        descriptor: &Descriptor<'_>,
        mapping: [u32; 3],
        matrix: &mut [f64; 7],
        reactive: &mut [f64; 7],
    ) {
        let raw = descriptor.raw();
        // SAFETY: the arrays the offsets address lie inside the instance data
        // and hold one entry per node or Jacobian entry (§5.1.16, §5.1.17).
        unsafe {
            for (slot, index) in mapping.into_iter().enumerate() {
                self.at::<u32>(raw.node_mapping_offset)
                    .add(slot)
                    .write(index);
            }
            for (index, entry) in descriptor.jacobian_entries().iter().enumerate() {
                self.at::<*mut f64>(raw.jacobian_ptr_resist_offset)
                    .add(index)
                    .write(&mut matrix[index]);
                if entry.react_ptr_off != NO_OFFSET {
                    self.at::<*mut f64>(entry.react_ptr_off)
                        .write(&mut reactive[index]);
                }
            }
        }
    }

    /// Runs `eval` on the solution `solution` and returns its flags.
    fn evaluate(&mut self, solution: &mut [f64]) -> u32 {
        let mut info = OsdiSimInfo {
            paras: OsdiSimParas {
                names: std::ptr::null_mut(),
                vals: std::ptr::null_mut(),
                names_str: std::ptr::null_mut(),
                vals_str: std::ptr::null_mut(),
            },
            abstime: 0.0,
            prev_solve: solution.as_mut_ptr(),
            prev_state: std::ptr::null_mut(),
            next_state: std::ptr::null_mut(),
            flags: calc::RESIST_RESIDUAL
                | calc::REACT_RESIDUAL
                | calc::RESIST_JACOBIAN
                | calc::REACT_JACOBIAN
                | calc::OP,
        };
        // SAFETY: §3.4 gives `info` its type, and `connect` stored the mapping.
        unsafe {
            (self.eval)(
                std::ptr::null_mut(),
                self.instance(),
                self.model(),
                &mut info,
            )
        }
    }
}

/// An `OsdiInitInfo` as a simulator hands it to a setup routine.
fn init_info() -> OsdiInitInfo {
    OsdiInitInfo {
        flags: 0,
        num_errors: 0,
        errors: std::ptr::null_mut(),
    }
}

/// The probe's residuals, Jacobian entries and operating point variable at the
/// node voltages `v` (p, n, mid), from the equations in the fixture's
/// documentation.
#[derive(Debug)]
struct Values {
    resist: [f64; 3],
    react: [f64; 3],
    jacobian_resist: [f64; 7],
    jacobian_react: [f64; 7],
    id: f64,
}

fn values(rs: f64, gm: f64, beta: f64, c: f64, cj: f64, v: [f64; 3]) -> Values {
    let (series, series_slope) = if rs == 0.0 {
        (0.0, 0.0)
    } else {
        ((v[P] - v[MID]) / rs, 1.0 / rs)
    };
    let branch = v[MID] - v[N];
    let current = gm * branch + beta * branch.powi(3);
    let slope = gm + 3.0 * beta * branch * branch;
    let charge = c * branch + cj * branch * branch;
    let capacitance = c + 2.0 * cj * branch;
    Values {
        resist: [-series, current, series - current],
        react: [0.0, -charge, charge],
        jacobian_resist: [
            series_slope,
            -series_slope,
            -series_slope,
            series_slope + slope,
            -slope,
            -slope,
            slope,
        ],
        jacobian_react: [
            0.0,
            0.0,
            0.0,
            capacitance,
            -capacitance,
            -capacitance,
            capacitance,
        ],
        id: current,
    }
}

/// The dense 3x3 matrix of the probe's Jacobian entries.
fn dense(jacobian: [f64; 7]) -> [[f64; 3]; 3] {
    let mut dense = [[0.0; 3]; 3];
    for (index, (row, column)) in ENTRY.into_iter().enumerate() {
        dense[row][column] = jacobian[index];
    }
    dense
}

fn close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1e-12 * expected.abs().max(1e-30),
        "{what}: {actual} is not {expected}"
    );
}

/// A solution vector that holds `voltages` at the indices of `mapping`.
fn solution(mapping: [u32; 3], voltages: [f64; 3]) -> Vec<f64> {
    let mut solution = vec![0.0; mapping.iter().copied().max().unwrap() as usize + 1];
    for node in [P, N, MID] {
        solution[mapping[node] as usize] = voltages[node];
    }
    solution
}

#[test]
fn the_fixture_loads_with_its_version_and_metadata() {
    let library = Library::open(fixture()).unwrap();
    assert_eq!(library.path(), fixture());
    assert_eq!(library.version(), Version::V0_3);
    assert_eq!(library.version().to_string(), "0.3");
    assert_eq!(library.len(), 1);
    assert!(!library.is_empty());
    assert!(library.descriptor(1).is_none());
    assert!(library.lim_functions().is_empty());

    let descriptors: Vec<_> = library.descriptors().collect();
    assert_eq!(descriptors.len(), 1);
    let descriptor = descriptors[0];
    assert!(std::ptr::eq(
        descriptor.raw(),
        library.descriptor(0).unwrap().raw()
    ));
    assert_eq!(descriptor.name(), Some("compactc_probe"));
    let raw = descriptor.raw();
    assert_eq!(raw.num_nodes, 3);
    assert_eq!(raw.num_terminals, 2);
    assert_eq!(raw.num_jacobian_entries, 7);
    assert_eq!(raw.num_collapsible, 1);
    assert_eq!(raw.num_noise_src, 0);
    assert_eq!(raw.num_params, 5);
    assert_eq!(raw.num_instance_params, 1);
    assert_eq!(raw.num_opvars, 1);
    assert_eq!(raw.num_states, 0);
    assert!(raw.model_size > 0);
    assert!(raw.instance_size > raw.model_size);
    assert!(raw.noise_sources.is_null());
    for offset in [
        raw.collapsed_offset,
        raw.node_mapping_offset,
        raw.jacobian_ptr_resist_offset,
        raw.bound_step_offset,
    ] {
        assert!(offset < raw.instance_size);
    }
    // No states, so nothing to index (§5.1.19).
    assert_eq!(raw.state_idx_off, NO_OFFSET);

    let nodes: Vec<_> = descriptor.nodes().collect();
    assert_eq!(nodes.len(), 3);
    let names: Vec<_> = nodes.iter().map(|node| node.name()).collect();
    assert_eq!(names, [Some("p"), Some("n"), Some("mid")]);
    let resist = [0, 8, 16].map(|delta| nodes[P].raw().resist_residual_off + delta);
    let charge = nodes[N].raw().react_residual_off;
    let react = [NO_OFFSET, charge, charge + 8];
    for (index, node) in nodes.iter().enumerate() {
        assert_eq!(node.units(), Some("V"));
        assert_eq!(node.residual_units(), Some("A"));
        assert!(!node.raw().is_flow);
        assert_eq!(node.raw().resist_residual_off, resist[index]);
        assert_eq!(node.raw().react_residual_off, react[index]);
        assert_eq!(node.raw().resist_limit_rhs_off, NO_OFFSET);
        assert_eq!(node.raw().react_limit_rhs_off, NO_OFFSET);
    }
    assert_ne!(charge, nodes[P].raw().resist_residual_off);

    let constant = jacobian_entry::RESIST | jacobian_entry::RESIST_CONST;
    let both = jacobian_entry::RESIST | jacobian_entry::REACT;
    let entries = descriptor.jacobian_entries();
    assert_eq!(entries.len(), 7);
    for (index, entry) in entries.iter().enumerate() {
        assert_eq!(
            (entry.nodes.node_1 as usize, entry.nodes.node_2 as usize),
            ENTRY[index]
        );
        assert_eq!(
            entry.flags,
            if index < 3 { constant } else { both },
            "entry {index}"
        );
        if index < 3 {
            assert_eq!(entry.react_ptr_off, NO_OFFSET);
        } else {
            assert!(entry.react_ptr_off < raw.instance_size);
        }
    }
    assert_eq!(
        descriptor.collapsible(),
        [OsdiNodePair {
            node_1: P as u32,
            node_2: MID as u32,
        }]
    );

    let params: Vec<_> = descriptor.param_opvar().collect();
    assert_eq!(params.len(), 6);
    let kinds = [
        param::KIND_INST,
        param::KIND_MODEL,
        param::KIND_MODEL,
        param::KIND_MODEL,
        param::KIND_MODEL,
        param::KIND_OPVAR,
    ];
    let names = ["rs", "gm", "beta", "c", "cj", "id"];
    let units = ["Ohm", "S", "A/V^3", "F", "F/V", "A"];
    for (index, entry) in params.iter().enumerate() {
        assert_eq!(entry.kind(), kinds[index], "entry {index}");
        assert_eq!(entry.ty(), param::TY_REAL);
        assert_eq!(entry.array_len(), 0);
        assert_eq!(entry.name(), Some(names[index]));
        assert_eq!(entry.units(), Some(units[index]));
        assert!(entry.description().is_some());
        assert_eq!(entry.names().len(), if index == 0 { 2 } else { 1 });
    }
    assert_eq!(
        params[RS as usize].names().collect::<Vec<_>>(),
        [Some("rs"), Some("rser")]
    );
    assert_eq!(params[RS as usize].description(), Some("series resistance"));
    assert_eq!(
        params[ID as usize].flags(),
        param::KIND_OPVAR | param::TY_REAL
    );
}

#[test]
fn the_setup_routines_initialise_the_model_and_the_instance() {
    let library = Library::open(fixture()).unwrap();
    assert!(library.set_log_callback(record));
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::new(&descriptor);
    device.set_model(RS, 250.0);
    device.set_model(CJ, 4e-7);

    let (model, instance) = device.setup(300.15, 2);

    assert_eq!(model.flags, 0);
    assert_eq!(model.num_errors, 0);
    assert!(model.errors.is_null());
    assert_eq!(instance.flags, 0);
    assert_eq!(instance.num_errors, 0);
    assert!(instance.errors.is_null());
    close(device.get_model(GM), 1e-3, "default gm");
    close(device.get_model(BETA), 0.0, "default beta");
    close(device.get_model(C), 0.0, "default c");
    close(device.get_model(CJ), 4e-7, "given cj");
    close(device.get_model(RS), 250.0, "model rs");
    // An instance parameter that the instance did not set is copied from the
    // model (§3.3).
    close(device.get_instance(RS), 250.0, "instance rs");
    // SAFETY: the offsets address the instance data, which is still allocated.
    unsafe {
        assert!(!device.at::<bool>(descriptor.raw().collapsed_offset).read());
        close(
            device.at::<f64>(descriptor.raw().bound_step_offset).read(),
            f64::from(u32::MAX),
            "unbounded step",
        );
    }
    assert_eq!(
        messages(),
        [
            ("compactc_probe: setup_model".to_owned(), log::LVL_INFO),
            (
                "compactc_probe: setup_instance t=300.15 n=2".to_owned(),
                log::LVL_INFO
            ),
        ]
    );
}

#[test]
fn eval_residuals_jacobian_and_operating_point_match_the_closed_forms() {
    let library = Library::open(fixture()).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    const GM_VALUE: f64 = 2e-3;
    const BETA_VALUE: f64 = 1e-2;
    const C_VALUE: f64 = 3e-6;
    const CJ_VALUE: f64 = 4e-7;
    const RS_VALUE: f64 = 500.0;
    const VOLTAGES: [f64; 3] = [1.1, 0.2, 0.7];
    const MAPPING: [u32; 3] = [5, 0, 9];

    let mut device = Device::new(&descriptor);
    device.set_model(GM, GM_VALUE);
    device.set_model(BETA, BETA_VALUE);
    device.set_model(C, C_VALUE);
    device.set_model(CJ, CJ_VALUE);
    device.set_instance(RS, RS_VALUE);
    device.setup(300.15, 2);

    let mut matrix = [0.0; 7];
    let mut reactive = [0.0; 7];
    device.connect(&descriptor, MAPPING, &mut matrix, &mut reactive);
    let mut solution = solution(MAPPING, VOLTAGES);
    assert_eq!(device.evaluate(&mut solution), 0);

    let expected = values(RS_VALUE, GM_VALUE, BETA_VALUE, C_VALUE, CJ_VALUE, VOLTAGES);
    for (index, node) in descriptor.nodes().enumerate() {
        // SAFETY: the node's offsets address the instance data (§5.4.4, §5.4.5).
        unsafe {
            close(
                device.at::<f64>(node.raw().resist_residual_off).read(),
                expected.resist[index],
                "resistive residual of node {index}",
            );
            if node.raw().react_residual_off != NO_OFFSET {
                close(
                    device.at::<f64>(node.raw().react_residual_off).read(),
                    expected.react[index],
                    "charge on node {index}",
                );
            }
        }
    }
    close(device.get(ID), expected.id, "operating point variable id");

    for (load, residual) in [
        (device.load_residual_resist, expected.resist),
        (device.load_residual_react, expected.react),
    ] {
        let mut rhs = vec![0.0; 12];
        rhs[1] = 7.0;
        // SAFETY: §3.6 and §3.7 give the arguments their types.
        unsafe { load(device.instance(), device.model(), rhs.as_mut_ptr()) };
        for node in [P, N, MID] {
            close(
                rhs[MAPPING[node] as usize],
                residual[node],
                "loaded residual",
            );
        }
        assert_eq!(rhs[1], 7.0, "the load adds to the right-hand side");
    }

    let alpha = std::f64::consts::TAU * 1e3;
    // SAFETY: §3.12-§3.14 give the arguments their types; `connect` stored the
    // matrix entries.
    unsafe {
        (device.load_jacobian_resist)(device.instance(), device.model());
        for index in 0..7 {
            close(
                matrix[index],
                expected.jacobian_resist[index],
                "resistive entry {index}",
            );
            assert_eq!(
                reactive[index], 0.0,
                "entry {index} before the reactive load"
            );
        }
        (device.load_jacobian_react)(device.instance(), device.model(), alpha);
        for index in 0..7 {
            close(
                matrix[index],
                expected.jacobian_resist[index],
                "resistive entry {index} after the reactive load",
            );
            close(
                reactive[index],
                alpha * expected.jacobian_react[index],
                "reactive entry {index}",
            );
        }
        matrix.fill(0.0);
        (device.load_jacobian_tran)(device.instance(), device.model(), alpha);
        for index in 0..7 {
            close(
                matrix[index],
                expected.jacobian_resist[index] + alpha * expected.jacobian_react[index],
                "transient entry {index}",
            );
        }
    }
}

#[test]
fn the_spice_rhs_loads_add_jacobian_times_solution_minus_residual() {
    let library = Library::open(fixture()).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    const VOLTAGES: [f64; 3] = [0.9, -0.1, 0.6];
    const MAPPING: [u32; 3] = [5, 0, 9];

    let mut device = Device::new(&descriptor);
    device.set_model(GM, 3e-3);
    device.set_model(BETA, 2e-2);
    device.set_model(C, 2e-6);
    device.set_model(CJ, 1e-6);
    device.set_instance(RS, 400.0);
    device.setup(300.15, 2);
    let mut matrix = [0.0; 7];
    let mut reactive = [0.0; 7];
    device.connect(&descriptor, MAPPING, &mut matrix, &mut reactive);
    let mut solution = solution(MAPPING, VOLTAGES);
    assert_eq!(device.evaluate(&mut solution), 0);

    let expected = values(400.0, 3e-3, 2e-2, 2e-6, 1e-6, VOLTAGES);
    let alpha = 5e6;
    let transient: [f64; 7] = std::array::from_fn(|index| {
        expected.jacobian_resist[index] + alpha * expected.jacobian_react[index]
    });
    for (alpha, jacobian) in [(None, expected.jacobian_resist), (Some(alpha), transient)] {
        let mut rhs = vec![0.0; 12];
        rhs[3] = 4.0;
        // SAFETY: §3.10 and §3.11 give the arguments their types.
        unsafe {
            match alpha {
                None => (device.load_spice_rhs_dc)(
                    device.instance(),
                    device.model(),
                    rhs.as_mut_ptr(),
                    solution.as_ptr(),
                ),
                Some(alpha) => (device.load_spice_rhs_tran)(
                    device.instance(),
                    device.model(),
                    rhs.as_mut_ptr(),
                    solution.as_ptr(),
                    alpha,
                ),
            }
        }
        let dense = dense(jacobian);
        for row in [P, N, MID] {
            let product: f64 = (0..3)
                .map(|column| dense[row][column] * VOLTAGES[column])
                .sum();
            close(
                rhs[MAPPING[row] as usize],
                product + expected.resist[row],
                "SPICE right-hand side of row {row}",
            );
        }
        assert_eq!(rhs[3], 4.0, "the load leaves other entries alone");
    }
}

#[test]
fn a_collapsed_instance_has_no_series_branch() {
    let library = Library::open(fixture()).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    const VOLTAGES: [f64; 3] = [1.0, 0.0, 1.0];
    // A collapsed pair shares one circuit node, so p and mid map alike.
    const MAPPING: [u32; 3] = [5, 0, 5];

    let mut device = Device::new(&descriptor);
    device.set_instance(RS, 0.0);
    device.setup(300.15, 2);
    // SAFETY: the offset addresses the instance data.
    assert!(unsafe { device.at::<bool>(descriptor.raw().collapsed_offset).read() });

    let mut matrix = [0.0; 7];
    let mut reactive = [0.0; 7];
    device.connect(&descriptor, MAPPING, &mut matrix, &mut reactive);
    let mut solution = solution(MAPPING, VOLTAGES);
    assert_eq!(device.evaluate(&mut solution), 0);

    let expected = values(0.0, 1e-3, 0.0, 0.0, 0.0, VOLTAGES);
    let nodes: Vec<_> = descriptor.nodes().collect();
    // SAFETY: the node offsets address the instance data.
    unsafe {
        close(
            device.at::<f64>(nodes[P].raw().resist_residual_off).read(),
            0.0,
            "no series current leaves p",
        );
        close(
            device
                .at::<f64>(nodes[MID].raw().resist_residual_off)
                .read(),
            expected.resist[MID],
            "the current through the branch leaves mid",
        );
        (device.load_jacobian_resist)(device.instance(), device.model());
    }
    assert!(matrix[..3] == [0.0; 3], "no series entries: {:?}", matrix);
    close(
        matrix[3],
        expected.jacobian_resist[3],
        "the conductance entry",
    );
}

#[test]
fn out_of_bounds_parameters_are_reported() {
    let library = Library::open(fixture()).unwrap();
    let descriptor = library.descriptor(0).unwrap();

    let mut device = Device::new(&descriptor);
    device.set_model(C, -1e-6);
    let (model, instance) = device.setup(300.15, 2);
    // SAFETY: §5.7.3: `errors` addresses `num_errors` errors for the simulator to free.
    unsafe {
        assert_eq!(model.num_errors, 1);
        assert_eq!((*model.errors).code, init_error::OUT_OF_BOUNDS);
        assert_eq!((*model.errors).payload.parameter_id, C);
        free(model.errors.cast());
        assert_eq!(instance.num_errors, 0);
    }

    let mut device = Device::new(&descriptor);
    device.set_instance(RS, -1.0);
    let (model, instance) = device.setup(300.15, 2);
    // SAFETY: as above.
    unsafe {
        assert_eq!(model.num_errors, 0);
        assert_eq!(instance.num_errors, 1);
        assert_eq!((*instance.errors).code, init_error::OUT_OF_BOUNDS);
        assert_eq!((*instance.errors).payload.parameter_id, RS);
        free(instance.errors.cast());
    }
}

#[test]
fn an_unsupported_version_is_rejected_before_anything_else_is_read() {
    let scratch = Scratch::new("versions");
    for (name, major, minor) in [
        ("minor_above", 0, 4),
        ("major_above", 1, 3),
        ("major_below", 0, 2),
        ("major_only", 1, 0),
        ("far", 7, 0),
    ] {
        let library = version_only(&scratch, name, major, minor);
        let err = Library::open(&library).unwrap_err();
        let LoadError::UnsupportedVersion {
            path,
            found,
            supported,
        } = &err
        else {
            panic!("{err}")
        };
        assert_eq!(path, &library);
        assert_eq!(*found, Version { major, minor });
        assert_eq!(*supported, Version::V0_3);
        let text = err.to_string();
        assert!(
            text.contains(&format!(
                "declares OSDI version {major}.{minor} but this loader supports only version 0.3"
            )),
            "{text}"
        );
        assert!(std::error::Error::source(&err).is_none());
    }
    // The version is all those libraries export: with a supported version the
    // next missing symbol is what the loader reports.
    let supported = version_only(&scratch, "supported", 0, 3);
    let err = Library::open(&supported).unwrap_err();
    assert!(matches!(
        &err,
        LoadError::MissingSymbol {
            path,
            symbol: "OSDI_NUM_DESCRIPTORS",
        } if path == &supported
    ));
}

#[test]
fn a_library_without_the_exported_symbols_is_rejected() {
    let scratch = Scratch::new("no-symbols");
    let source = common::write_source(
        scratch.path(),
        "plain",
        "#[no_mangle] pub static UNRELATED: u32 = 1;\n",
    );
    let library = common::compile(scratch.path(), "plain", &source, &[]);
    let err = Library::open(&library).unwrap_err();
    assert!(matches!(
        &err,
        LoadError::MissingSymbol {
            path,
            symbol: "OSDI_VERSION_MAJOR",
        } if path == &library
    ));
    assert!(
        err.to_string().ends_with(
            "does not export OSDI_VERSION_MAJOR, which every OSDI library exports (OSDI v0.3 §2.1)"
        ),
        "{err}"
    );
    assert!(std::error::Error::source(&err).is_none());

    for path in [fixture_source(), scratch.path().join("absent.so")] {
        let err = Library::open(&path).unwrap_err();
        assert!(matches!(&err, LoadError::Open { path: opened, .. } if opened == &path));
        assert!(err.to_string().starts_with("cannot load "), "{err}");
        assert!(std::error::Error::source(&err).is_some());
    }
}

#[test]
fn a_descriptor_that_leaves_optional_offsets_unused_loads() {
    let scratch = Scratch::new("unused");
    let library = common::compile(
        scratch.path(),
        "unused",
        &fixture_source(),
        &["unused=\"bound_step\""],
    );
    let library = Library::open(&library).unwrap();
    let descriptor = library.descriptors().next().unwrap();
    let raw = descriptor.raw();
    assert_eq!(raw.bound_step_offset, NO_OFFSET);
    assert_eq!((raw.num_states, raw.state_idx_off), (0, NO_OFFSET));
}

#[test]
fn a_malformed_descriptor_is_rejected() {
    for (problem, expected, text) in [
        (
            "nodes",
            DescriptorProblem::Nodes,
            "its node list is a null pointer although it has nodes",
        ),
        (
            "size",
            DescriptorProblem::InstanceSize,
            "its instance data is too small for what the simulator and eval write into it",
        ),
        (
            "offset",
            DescriptorProblem::MissingOffset("node_mapping_offset"),
            "its node_mapping_offset is unused (UINT32_MAX) although the device needs it",
        ),
        (
            "names",
            DescriptorProblem::ParamNames,
            "a parameter or operating point variable has a null pointer for its names",
        ),
        (
            "eval",
            DescriptorProblem::Callback("eval"),
            "its eval callback is null",
        ),
    ] {
        let (_scratch, library) = malformed(problem);
        let err = Library::open(&library).unwrap_err();
        assert!(matches!(
            &err,
            LoadError::InvalidDescriptor {
                path,
                index: 0,
                problem,
            } if path == &library && problem == &expected
        ));
        assert!(
            err.to_string()
                .ends_with(&format!(": descriptor 0 is invalid: {text}")),
            "{err}"
        );
        assert!(std::error::Error::source(&err).is_none());
    }
}
