//! Loads the synthetic fixture in-process and drives it through the OSDI v0.3
//! routines, asserting the closed-form values of `compactc_probe`.

mod common;

use std::path::PathBuf;

use common::Scratch;
use compactc::osdi::{
    eval_ret, init_error, jacobian_entry, log, param, DescriptorProblem, Device, EvalError,
    Finding, Library, LoadError, OsdiNodePair, Part, SetupError, Tolerance, Version, NO_OFFSET,
};

/// The probe's nodes, as indices into its `nodes` list.
const P: usize = 0;
const N: usize = 1;
const MID: usize = 2;

/// The probe's parameters and operating point variable, as indices into its
/// `param_opvar` list.
const RS: u32 = 0;
const C: u32 = 3;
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

fn fixture_source() -> PathBuf {
    common::crate_dir()
        .join("tests")
        .join("fixtures")
        .join("synthetic.rs")
}

/// Builds the synthetic fixture in a scratch directory owned by the test.
fn fixture() -> (Scratch, PathBuf) {
    let scratch = Scratch::new("fixture");
    let library = common::compile(scratch.path(), "synthetic", &fixture_source(), &[]);
    (scratch, library)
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
    let source = scratch.write(
        &format!("{name}.rs"),
        &format!(
            "#[no_mangle] pub static OSDI_VERSION_MAJOR: u32 = {major};\n\
             #[no_mangle] pub static OSDI_VERSION_MINOR: u32 = {minor};\n"
        ),
    );
    common::compile(scratch.path(), name, &source, &[])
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
        resist: [series, -current, current - series],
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

#[test]
fn the_fixture_loads_with_its_version_and_metadata() {
    let (_scratch, path) = fixture();
    let library = Library::open(&path).unwrap();
    assert_eq!(library.path(), path);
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
    assert!(raw.load_noise.is_some());
    assert!(raw.load_limit_rhs_resist.is_some());
    assert!(raw.load_limit_rhs_react.is_some());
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
fn opening_a_library_preserves_an_installed_log_callback() {
    use compactc::osdi::{symbol, OsdiLogFn};
    use std::ffi::{c_char, c_void};

    unsafe extern "C" fn installed(_: *mut c_void, _: *mut c_char, _: u32) {}

    let scratch = Scratch::new("installed-log");
    let path = common::compile(scratch.path(), "preset_log", &fixture_source(), &[]);
    // SAFETY: this private fixture exports a writable §4.1.1
    // slot. The raw handle keeps it mapped and no device is running.
    unsafe {
        let raw = libloading::Library::new(&path).unwrap();
        let slot = *raw
            .get::<*mut Option<OsdiLogFn>>(symbol::LOG.as_bytes())
            .unwrap();
        *slot = Some(installed);
        let _library = Library::open(&path).unwrap();
        let current = (*slot).unwrap();
        assert!(std::ptr::fn_addr_eq(current, installed as OsdiLogFn));
    }
}

#[test]
fn the_setup_routines_initialise_the_model_and_the_instance() {
    let (_scratch, path) = fixture();
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device =
        Device::setup(descriptor, 300.15, &[("rs", 250.0), ("cj", 4e-7)], &[]).unwrap();

    close(device.model_parameter("gm").unwrap(), 1e-3, "default gm");
    close(device.model_parameter("beta").unwrap(), 0.0, "default beta");
    close(device.model_parameter("c").unwrap(), 0.0, "default c");
    close(device.model_parameter("cj").unwrap(), 4e-7, "given cj");
    close(device.model_parameter("rser").unwrap(), 250.0, "model rs");
    // An unset instance parameter is copied from the model (§3.3).
    close(
        device.instance_parameter("rs").unwrap(),
        250.0,
        "instance rs",
    );
    assert_eq!(device.collapsed(), [false]);
    assert_eq!(
        device.messages(),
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
fn the_step_bound_belongs_to_the_evaluated_bias() {
    let (_scratch, path) = fixture();
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for (bias, expected) in [([1.0, 0.5], 1.5e-3), ([1.0, 1.0], 2e-3)] {
        let point = device.evaluate(&bias).unwrap();
        close(point.bound_step().unwrap(), expected, "step bound");
        assert!(device
            .check_jacobian(&bias, Tolerance::default())
            .unwrap()
            .passed());
    }
}

#[test]
fn eval_residuals_jacobian_and_operating_point_match_the_closed_forms() {
    let (_scratch, path) = fixture();
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    const GM_VALUE: f64 = 2e-3;
    const BETA_VALUE: f64 = 1e-2;
    const C_VALUE: f64 = 3e-6;
    const CJ_VALUE: f64 = 4e-7;
    const RS_VALUE: f64 = 500.0;
    const VOLTAGES: [f64; 3] = [1.1, 0.2, 0.7];
    let mut device = Device::setup(
        descriptor,
        300.15,
        &[
            ("gm", GM_VALUE),
            ("beta", BETA_VALUE),
            ("c", C_VALUE),
            ("cj", CJ_VALUE),
        ],
        &[("rser", RS_VALUE)],
    )
    .unwrap();
    let mut point = device.evaluate(&VOLTAGES).unwrap();
    let expected = values(RS_VALUE, GM_VALUE, BETA_VALUE, C_VALUE, CJ_VALUE, VOLTAGES);
    for (index, value) in point.stored_residuals().iter().enumerate() {
        close(
            value.resistive,
            expected.resist[index],
            "resistive residual",
        );
        close(value.reactive, expected.react[index], "charge");
    }
    close(
        point.opvar("id").unwrap(),
        expected.id,
        "operating point variable id",
    );

    let mut r = [0.0; 12];
    let mut q = [0.0; 12];
    r[5] = 7.0;
    q[5] = 7.0;
    for multiplier in [1.0, 2.0] {
        point.load_residuals(&mut r, &mut q).unwrap();
        for node in [P, N, MID] {
            close(
                r[node],
                multiplier * expected.resist[node],
                "loaded current",
            );
            close(q[node], multiplier * expected.react[node], "loaded charge");
        }
        assert_eq!([r[5], q[5]], [7.0, 7.0], "unmapped slots");
    }
    assert_eq!(
        point.load_residuals(&mut r[..1], &mut q),
        Err(EvalError::ShortDestination)
    );

    let alpha = std::f64::consts::TAU * 1e3;
    for scale in [0.0, alpha] {
        let entries = point.jacobian_entries(scale).unwrap();
        assert_eq!(entries.len(), ENTRY.len());
        for (index, entry) in entries.iter().enumerate() {
            close(
                entry.resistive,
                expected.jacobian_resist[index],
                "resistive entry",
            );
            close(
                entry.reactive,
                scale * expected.jacobian_react[index],
                "reactive entry",
            );
        }
    }
    let transient = point.transient_jacobian(alpha).unwrap();
    for (index, &entry) in transient.iter().enumerate() {
        close(
            entry,
            expected.jacobian_resist[index] + alpha * expected.jacobian_react[index],
            "transient entry",
        );
    }
}

#[test]
fn paired_loads_write_nothing_unless_both_can_run() {
    for (problem, residual, limit) in [
        (
            "no_react_loads",
            "load_residual_react",
            "load_limit_rhs_react",
        ),
        ("no_loads", "load_residual_resist", "load_limit_rhs_resist"),
    ] {
        let (_scratch, path) = malformed(problem);
        let library = Library::open(path).unwrap();
        let descriptor = library.descriptor(0).unwrap();
        let mut device = Device::setup(descriptor, 300.15, &[], &[("rs", 400.0)]).unwrap();
        let mut point = device.evaluate(&[1.0, 0.0, 0.5]).unwrap();
        let mut r = [7.0; 4];
        let mut q = [7.0; 4];
        assert_eq!(
            point.load_residuals(&mut r, &mut q),
            Err(EvalError::MissingCallback(residual))
        );
        assert_eq!(
            point.load_limit_rhs(&mut r, &mut q),
            Err(EvalError::MissingCallback(limit))
        );
        // A short slice, here without the ground slot, is reported first.
        for (r_len, q_len) in [(3, 4), (4, 3)] {
            let short = Err(EvalError::ShortDestination);
            assert_eq!(
                point.load_residuals(&mut r[..r_len], &mut q[..q_len]),
                short
            );
            assert_eq!(
                point.load_limit_rhs(&mut r[..r_len], &mut q[..q_len]),
                short
            );
        }
        assert_eq!((r, q), ([7.0; 4], [7.0; 4]));
    }
}

#[test]
fn the_spice_rhs_loads_add_jacobian_times_solution_minus_residual() {
    let scratch = Scratch::new("rhs-flags");
    let path = common::compile(
        scratch.path(),
        "rhs_flags",
        &fixture_source(),
        &["rhs_flags"],
    );
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    const VOLTAGES: [f64; 3] = [0.9, -0.1, 0.6];
    let mut device = Device::setup(
        descriptor,
        300.15,
        &[("gm", 3e-3), ("beta", 2e-2), ("c", 2e-6), ("cj", 1e-6)],
        &[("rs", 400.0)],
    )
    .unwrap();
    let mut point = device.evaluate(&VOLTAGES).unwrap();
    let expected = values(400.0, 3e-3, 2e-2, 2e-6, 1e-6, VOLTAGES);
    let alpha = 5e6;
    let transient: [f64; 7] = std::array::from_fn(|index| {
        expected.jacobian_resist[index] + alpha * expected.jacobian_react[index]
    });
    for (alpha, jacobian) in [(None, expected.jacobian_resist), (Some(alpha), transient)] {
        let mut rhs = vec![0.0; 12];
        rhs[3] = 4.0;
        point.load_spice_rhs(&mut rhs, alpha).unwrap();
        let dense = dense(jacobian);
        for row in [P, N, MID] {
            let product: f64 = (0..3)
                .map(|column| dense[row][column] * VOLTAGES[column])
                .sum();
            close(
                rhs[row],
                product - expected.resist[row],
                "SPICE right-hand side of row {row}",
            );
        }
        assert_eq!(rhs[3], 4.0, "the load leaves other entries alone");
    }
}

#[test]
fn a_collapsed_instance_has_no_series_branch() {
    let (_scratch, path) = fixture();
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    const VOLTAGES: [f64; 3] = [1.0, 0.0, 1.0];
    let mut device = Device::setup(descriptor, 300.15, &[("rs", 100.0)], &[("rs", 0.0)]).unwrap();
    assert_eq!(device.collapsed(), [true]);
    assert_eq!(device.unknowns(), [P, N]);
    assert_eq!(device.index(MID), Some(P));
    let mut point = device.evaluate(&VOLTAGES[..2]).unwrap();

    let expected = values(0.0, 1e-3, 0.0, 0.0, 0.0, VOLTAGES);
    let stored = point.stored_residuals();
    close(stored[P].resistive, 0.0, "no series current leaves p");
    close(
        stored[MID].resistive,
        expected.resist[MID],
        "the branch current leaves mid",
    );
    close(
        point.residuals().unwrap()[P].resistive,
        expected.resist[MID],
        "combined current",
    );
    let entries = point.jacobian_entries(1.0).unwrap();
    assert!(entries[..3].iter().all(|entry| entry.resistive == 0.0));
    close(
        entries[3].resistive,
        expected.jacobian_resist[3],
        "the conductance entry",
    );
    let matrix = point.jacobian().unwrap();
    assert_eq!(matrix.len(), 4);
    close(
        matrix[&(P, P)].resistive,
        expected.jacobian_resist[3],
        "combined conductance",
    );
}

#[test]
fn out_of_bounds_parameters_are_reported() {
    let (_scratch, path) = fixture();
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();

    // The messages the setup logged before it failed stay with the error.
    let logged = |messages: &[(&str, u32)]| {
        messages
            .iter()
            .map(|(text, level)| (text.to_string(), *level))
            .collect::<Vec<_>>()
    };
    for (model, instance, stage, id, messages) in [
        (vec![("c", -1e-6)], vec![], "setup_model", C, logged(&[])),
        (
            vec![],
            vec![("rs", -1.0)],
            "setup_instance",
            RS,
            logged(&[("compactc_probe: setup_model", log::LVL_INFO)]),
        ),
    ] {
        assert_eq!(
            Device::setup(descriptor, 300.15, &model, &instance).err(),
            Some(EvalError::Setup {
                stage,
                flags: 0,
                errors: vec![SetupError {
                    code: init_error::OUT_OF_BOUNDS,
                    parameter_id: Some(id)
                }],
                messages,
            })
        );
    }
    // The message names what went wrong in the error's text.
    let error = Device::setup(descriptor, 300.15, &[], &[("rs", -1.0)])
        .err()
        .unwrap();
    assert!(
        error.to_string().ends_with("; compactc_probe: setup_model"),
        "{}",
        error
    );
    assert_eq!(
        Device::setup(descriptor, 300.15, &[("unknown", 1.0)], &[]).err(),
        Some(EvalError::UnknownParameter("unknown".into()))
    );
    for (model, instance, name) in [
        (vec![("id", 0.0)], vec![], "id"),
        (vec![], vec![("gm", 1.0)], "gm"),
    ] {
        assert_eq!(
            Device::setup(descriptor, 300.15, &model, &instance).err(),
            Some(EvalError::InvalidParameter(name.into()))
        );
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
    let source = scratch.write("plain.rs", "#[no_mangle] pub static UNRELATED: u32 = 1;\n");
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
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[0.5, 0.0]).unwrap();
    close(point.residuals().unwrap()[P].resistive, 5e-4, "current");
    assert_eq!(point.bound_step(), None);
}

#[test]
fn internal_state_advances_in_dc_and_transient_without_limiting() {
    let scratch = Scratch::new("stateful");
    let path = common::compile(scratch.path(), "stateful", &fixture_source(), &["stateful"]);
    let library = Library::open(&path).unwrap();
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    let bias = [0.5, 0.0];
    assert_eq!(device.evaluate(&bias).unwrap().state(), [1.0]);
    assert_eq!(
        device.evaluate(&[-0.5, 0.0]).err(),
        Some(EvalError::Evaluation(eval_ret::FATAL))
    );
    assert_eq!(device.state(), [1.0]);
    assert_eq!(device.evaluate_transient(&bias).unwrap().state(), [2.0]);
}

#[test]
fn a_jacobian_check_holds_the_incoming_state_and_restores_it() {
    let scratch = Scratch::new("state-check");
    let path = common::compile(
        scratch.path(),
        "state_check",
        &fixture_source(),
        &["stateful", "state_current"],
    );
    let library = Library::open(&path).unwrap();
    let mut device = Device::setup(library.descriptor(0).unwrap(), 300.15, &[], &[]).unwrap();
    device.set_state(&[0.75]).unwrap();
    let report = device
        .check_jacobian(&[0.5, 0.0], Tolerance::default())
        .unwrap();
    assert!(report.passed(), "{report:?}");
    assert_eq!(device.state(), [0.75]);
    // The center evaluates and a probe below zero is rejected.
    assert_eq!(
        device
            .check_jacobian(&[0.0, 0.0], Tolerance::default())
            .err(),
        Some(EvalError::Evaluation(eval_ret::FATAL))
    );
    assert_eq!(device.state(), [0.75]);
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

#[test]
fn an_external_v03_library_agrees_on_both_residual_signs() {
    let Some(compiler) = std::env::var_os("OPENVAF_BIN") else {
        eprintln!("skipping: set OPENVAF_BIN to an external OSDI v0.3 compiler");
        return;
    };
    let scratch = Scratch::new("external");
    let model = scratch.write(
        "probe.va",
        concat!(
            include_str!("../include/disciplines.vams"),
            r#"
module compactc_rc(p,n);
    inout p,n;
    electrical p,n;
    parameter integer scale = 1 from [1:10];
    parameter real g = 1m from (0:inf);
    parameter real c = 3u from [0:inf);
    analog begin
        I(p,n) <+ scale*g*V(p,n) + 1m*V(p,n)*V(p,n)*V(p,n);
        I(p,n) <+ ddt(c*V(p,n) + 400n*V(p,n)*V(p,n));
    end
endmodule
"#
        ),
    );
    let path = scratch.path().join("probe.osdi");
    let output = std::process::Command::new(compiler)
        .arg("-o")
        .arg(&path)
        .arg(model)
        .output()
        .expect("run OPENVAF_BIN");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let library = match Library::open(path) {
        Err(LoadError::UnsupportedVersion { found, .. }) => {
            eprintln!("skipping: OPENVAF_BIN emitted OSDI {found}, need 0.3");
            return;
        }
        result => result.unwrap(),
    };
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(
        Device::setup(descriptor, 300.15, &[("scale", 1.5)], &[]).err(),
        Some(EvalError::InvalidParameter("scale".into()))
    );
    let mut device = Device::setup(descriptor, 300.15, &[("scale", 2.0)], &[]).unwrap();
    assert_eq!(device.model_parameter("scale").unwrap(), 2.0);
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    let stored = point.stored_residuals();
    let jacobian = point.jacobian().unwrap();
    close(stored[P].resistive, 3e-3, "current");
    close(stored[P].reactive, 3.4e-6, "charge");
    close(jacobian[&(P, P)].resistive, 5e-3, "conductance");
    close(jacobian[&(P, P)].reactive, 3.8e-6, "capacitance");
    for bias in [[1.0, 0.0], [0.1, 0.5]] {
        let report = device.check_jacobian(&bias, Default::default()).unwrap();
        assert!(report.passed(), "{report:?}");
    }
}

#[test]
fn finite_differences_cover_both_parts_including_unlisted_pairs() {
    let (_scratch, path) = fixture();
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    for rs in [500.0, 0.0] {
        let mut device = Device::setup(
            descriptor,
            300.15,
            &[("gm", 2e-3), ("beta", 1e-2), ("c", 3e-6), ("cj", 4e-7)],
            &[("rser", rs)],
        )
        .unwrap();
        let n = if rs == 0.0 { 2 } else { 3 };
        assert_eq!(device.unknowns().len(), n);
        for (bias, absolute) in [
            ([1.1, 0.2, 0.7], Tolerance::default().absolute),
            ([-0.6, 0.2, -0.7], Tolerance::default().absolute),
            ([0.0; 3], Tolerance::default().absolute),
            // On the high-current branch the default absolute tolerance
            // is below the resolution of a perturbation of a zero stamp.
            ([12.0, -3.0, 8.0], 1e-13),
        ] {
            let tolerance = Tolerance {
                absolute,
                ..Tolerance::default()
            };
            let report = device.check_jacobian(&bias[..n], tolerance).unwrap();
            assert!(report.passed(), "{report:?}");
            assert_eq!(report.checked, 2 * n * n);
        }
        if rs != 0.0 {
            let report = device
                .check_jacobian(&[12.0, -3.0, 8.0], Tolerance::default())
                .unwrap();
            assert!(
                report.details.iter().any(|detail| detail.row == "n"
                    && detail.column == "p"
                    && detail.part == Part::Resistive
                    && detail.finding == Finding::Inconclusive),
                "{report:?}"
            );
        }
    }
}

#[test]
fn each_part_of_the_jacobian_is_held_to_its_own_tolerance() {
    let (_scratch, path) = fixture();
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(
        descriptor,
        300.15,
        &[("gm", 2e-3), ("beta", 1e-2), ("c", 3e-6), ("cj", 4e-7)],
        &[("rser", 500.0)],
    )
    .unwrap();
    let bias = [1.1, 0.2, 0.7];
    // Nothing but an exact quotient meets a zero bound, and anything meets a
    // huge one.
    let exact = Tolerance {
        absolute: 0.0,
        relative: 0.0,
    };
    let any = Tolerance {
        absolute: 1e30,
        relative: 0.0,
    };
    for (resistive, reactive, part) in [(exact, any, Part::Resistive), (any, exact, Part::Reactive)]
    {
        let report = device
            .check_jacobian_by_part(&bias, resistive, reactive)
            .unwrap();
        assert_eq!(report.tolerance, resistive);
        assert_eq!(report.reactive_tolerance, reactive);
        assert!(!report.details.is_empty(), "{report:?}");
        assert!(
            report.details.iter().all(|detail| detail.part == part),
            "{report:?}"
        );
    }
    let negative = Tolerance {
        absolute: -1.0,
        relative: 0.0,
    };
    assert_eq!(
        device.check_jacobian_by_part(&bias, any, negative).err(),
        Some(EvalError::InvalidTolerance)
    );
}

#[test]
fn current_and_charge_can_share_an_output_slot() {
    let scratch = Scratch::new("shared-output");
    let path = common::compile(
        scratch.path(),
        "shared_output",
        &fixture_source(),
        &["shared_output"],
    );
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let node = descriptor.nodes().nth(N).unwrap().raw();
    assert_eq!(node.resist_residual_off, node.react_residual_off);
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let bias = [1.0, 0.0];
    let point = device.evaluate(&bias).unwrap();
    let stored = point.stored_residuals();
    close(stored[N].resistive, -1e-3, "stored current");
    close(stored[N].reactive, -1e-3, "stored charge");
    let report = device.check_jacobian(&bias, Tolerance::default()).unwrap();
    assert!(report.passed(), "{report:?}");
}

#[test]
fn rounded_samples_cannot_clear_a_missing_stamp() {
    let (_scratch, path) = malformed("rounded_derivative");
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[("rs", 500.0)]).unwrap();
    let report = device
        .check_jacobian(&[0.0; 3], Tolerance::default())
        .unwrap();
    assert!(!report.passed(), "{report:?}");
    assert!(
        report.details.iter().any(|detail| detail.row == "p"
            && detail.column == "n"
            && detail.part == Part::Resistive
            && matches!(
                detail.finding,
                Finding::Inconclusive | Finding::MissingEntry
            )),
        "{report:?}"
    );
    let looser = Tolerance {
        absolute: 1e-10,
        ..Tolerance::default()
    };
    let report = device.check_jacobian(&[0.0; 3], looser).unwrap();
    assert!(report.passed(), "{report:?}");
}

#[test]
fn faulty_stamps_report_the_pair_values_and_bias() {
    let bias = [1.1, 0.2, 0.7];
    for (fault, part, row, column, finding, stamp, difference) in [
        (
            "sign",
            Part::Reactive,
            "mid",
            "n",
            Finding::Mismatch,
            3e-6,
            -3e-6,
        ),
        (
            "missing",
            Part::Resistive,
            "n",
            "n",
            Finding::MissingEntry,
            0.0,
            1e-3,
        ),
        (
            "swapped",
            Part::Resistive,
            "n",
            "mid",
            Finding::Mismatch,
            -2e-3,
            -1e-3,
        ),
    ] {
        let (_scratch, path) = malformed(fault);
        let library = Library::open(path).unwrap();
        let descriptor = library.descriptor(0).unwrap();
        let mut device =
            Device::setup(descriptor, 300.15, &[("c", 3e-6)], &[("rs", 500.0)]).unwrap();
        let report = device.check_jacobian(&bias, Default::default()).unwrap();
        assert_eq!(report.bias, bias);
        assert!(
            !report.passed() && report.failures > 0,
            "{fault}: {report:?}"
        );
        let entry = report
            .details
            .iter()
            .find(|d| d.row == row && d.column == column && d.part == part)
            .unwrap_or_else(|| panic!("{fault}: {report:?}"));
        assert_eq!(entry.finding, finding);
        close(entry.jacobian, stamp, fault);
        assert!((entry.difference - difference).abs() <= entry.tolerance);
        assert!((entry.difference - stamp).abs() > entry.tolerance);
    }
}

#[test]
fn matching_centered_slopes_at_a_kink_do_not_pass() {
    let (_scratch, path) = malformed("kink");
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[("rs", 500.0)]).unwrap();
    for vp in [0.0, 1e-7] {
        let report = device
            .check_jacobian(&[vp, 0.0, 0.0], Default::default())
            .unwrap();
        assert!(!report.passed());
        assert!(
            report.details.iter().any(|d| d.row == "p"
                && d.column == "p"
                && d.part == Part::Resistive
                && d.finding == Finding::Inconclusive),
            "{report:?}"
        );
    }
}

#[test]
fn collapsing_a_chain_to_the_reference_fixes_it_at_zero() {
    let scratch = Scratch::new("ground");
    let path = common::compile(scratch.path(), "ground", &fixture_source(), &["ground"]);
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device =
        Device::setup(descriptor, 300.15, &[("c", 3e-6), ("beta", 2e-3)], &[]).unwrap();
    assert_eq!(device.unknowns(), [N]);
    assert_eq!((device.index(P), device.index(MID)), (None, None));
    let mut point = device.evaluate(&[0.5]).unwrap();
    let residual = point.residuals().unwrap();
    assert_eq!(residual.len(), 1);
    close(residual[0].resistive, 7.5e-4, "current to ground");
    close(residual[0].reactive, 1.5e-6, "charge");
    assert_eq!(point.jacobian().unwrap().len(), 1);
    // n now occupies slot 0 and p and mid both occupy ground (slot 1).
    // For a cubic current, Jx - I = 2 beta v^3.
    let mut rhs = [0.0; 2];
    point.load_spice_rhs(&mut rhs, None).unwrap();
    close(rhs[0], 5e-4, "SPICE RHS at n");
    close(rhs[1], -5e-4, "SPICE RHS at ground");
    let report = device.check_jacobian(&[0.5], Default::default()).unwrap();
    assert!(report.passed(), "{report:?}");
}

#[test]
fn unsafe_layouts_and_unavailable_loads_return_errors() {
    for fault in [
        "residual",
        "react_ptr",
        "no_react_ptr",
        "misaligned",
        "overlap",
        "output_overlaps_pointer",
        "jac_node",
        "collapse_node",
        "states",
        "null_load",
        "eval_flags",
    ] {
        let (_scratch, path) = malformed(fault);
        let library = Library::open(path).unwrap();
        let descriptor = library.descriptor(0).unwrap();
        let result = Device::setup(descriptor, 300.15, &[], &[])
            .and_then(|mut d| d.check_jacobian(&[1.0, 0.0], Default::default()));
        let err = result.unwrap_err();
        match fault {
            "jac_node" | "collapse_node" => assert_eq!(err, EvalError::InvalidNode(3)),
            // A state index where the node mapping lives (§5.1.19).
            "states" => assert_eq!(err, EvalError::InvalidOffset("node_mapping_offset", 0)),
            "eval_flags" => assert_eq!(err, EvalError::Evaluation(eval_ret::FATAL)),
            "null_load" => assert_eq!(err, EvalError::MissingCallback("load_jacobian_react")),
            _ => assert!(
                matches!(err, EvalError::InvalidOffset(..)),
                "{fault}: {err}"
            ),
        }
    }
}

#[test]
fn invalid_samples_cannot_pass_the_check() {
    let (_scratch, path) = fixture();
    let library = Library::open(path).unwrap();
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for n in [1, 3] {
        assert_eq!(
            device.evaluate(&vec![0.0; n]).err(),
            Some(EvalError::VoltageCount {
                expected: 2,
                actual: n
            })
        );
    }
    assert_eq!(
        device.evaluate(&[f64::NAN, 0.0]).err(),
        Some(EvalError::InvalidBias)
    );
    for relative in [f64::INFINITY, f64::NAN, -1.0] {
        let tolerance = Tolerance {
            absolute: 0.0,
            relative,
        };
        assert_eq!(
            device.check_jacobian(&[0.0, 0.0], tolerance).err(),
            Some(EvalError::InvalidTolerance)
        );
    }
    // Finite voltages can still overflow an intermediate in the library.
    let mut device = Device::setup(descriptor, 300.15, &[("beta", 1.0)], &[]).unwrap();
    let report = device
        .check_jacobian(&[1e110, 0.0], Tolerance::default())
        .unwrap();
    assert!(!report.passed() && report.inconclusive > 0);
}
