//! A synthetic OSDI v0.3 device library, compiled by the tests from these
//! declarations.
//!
//! `compactc_probe` is not a compact model. It is a two-terminal probe built
//! so that every part of the OSDI v0.3 interface has a caller with known
//! closed-form values: three nodes of which two are terminals, one collapsible
//! pair, one operating point variable, one instance parameter with an alias,
//! four model parameters, seven Jacobian entries with resistive and reactive
//! components, and the `osdi_log` callback.
//!
//! Between `p` and the internal node `mid` sits a resistance `rs`, which is
//! zero when the pair `(p, mid)` is collapsed. Between `mid` and `n` a
//! conductance is in parallel with a capacitor, with `v = v(mid) - v(n)`:
//!
//! ```text
//! i = gm v + beta v^3        di/dv = gm + 3 beta v^2
//! q = c v + cj v^2           dq/dv = c + 2 cj v
//! ```
//!
//! Both Jacobians differentiate the stored residuals (OSDI v0.3 §2.4).
//! Resistive current leaves the node, and the reactive part is the charge
//! whose time derivative leaves it. SPICE receives Jx minus the current.
//! The external RC test in `osdi_loader.rs` checks both stored signs.
//! ngspice 42 and 47 constrain the SPICE RHS and the transient charge,
//! but changing the stored current sign and compensating in the SPICE
//! load leaves the operating point unchanged. The layout test shows them
//! reading the parameter table as the instance parameters, then the model
//! parameters, then the operating point variables, with `num_params` counting
//! both kinds of parameter, which gives the table length of §5.1.15.
//!
//! Compiling with `--cfg malformed="nodes"`, `"size"`, `"offset"`, `"names"`
//! or `"eval"` breaks the descriptor for loader tests. Other variants
//! exercise bad offsets, indices, missing loads, faulty Jacobian stamps
//! and a kink in the residual. `--cfg ground` also grounds the internal node.
//! `--cfg unused="bound_step"` marks that offset unused, as a module
//! without `$bound_step` does (§5.1.20).
//! `--cfg shared_output` shares a current and charge slot.
//! `--cfg rhs_flags` makes the SPICE loads depend on the eval flags.
//! `--cfg malformed="no_react_loads"` omits the reactive residual and limit
//! loads, and `"no_loads"` the resistive ones too.

#[path = "../../src/osdi/abi.rs"]
mod abi;

use std::ffi::{CStr, c_char, c_void};
use std::mem::{offset_of, size_of};

use abi::{
    NO_OFFSET, OsdiDescriptor, OsdiInitError, OsdiInitErrorPayload, OsdiInitInfo,
    OsdiJacobianEntry, OsdiLogFn, OsdiNode, OsdiNodePair, OsdiParamOpvar, OsdiSimInfo,
    OsdiSimParas, VERSION_MAJOR_CURR, VERSION_MINOR_CURR, access_flag, init_error,
    jacobian_entry, log, param,
};

extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
}

/// A table of the descriptor. Raw pointers keep a plain `static` from being
/// shared; these tables never change once the library is loaded.
pub struct Frozen<T>(pub T);
// SAFETY: the wrapped tables are never written after initialisation.
unsafe impl<T> Sync for Frozen<T> {}

/// The exported version (§2.1, §6.1).
#[no_mangle]
pub static OSDI_VERSION_MAJOR: u32 = VERSION_MAJOR_CURR;
#[no_mangle]
pub static OSDI_VERSION_MINOR: u32 = VERSION_MINOR_CURR;
/// The device descriptors, one `OsdiDescriptor` per entry (§2.1).
#[no_mangle]
pub static OSDI_DESCRIPTORS: Frozen<[OsdiDescriptor; 1]> = Frozen([PROBE.0]);
#[no_mangle]
pub static OSDI_NUM_DESCRIPTORS: u32 = 1;
/// The simulator installs its message handler here (§4.1.1).
#[no_mangle]
pub static mut osdi_log: Option<OsdiLogFn> = None;

const P: u32 = 0;
const N: u32 = 1;
const MID: u32 = 2;

const RS: u32 = 0;
const GM: u32 = 1;
const BETA: u32 = 2;
const C: u32 = 3;
const CJ: u32 = 4;
const ID: u32 = 5;

const ENTRIES: usize = 7;
// Omit the final (n,n) stamp from both the descriptor and the loads.
const STAMPS: usize = if cfg!(malformed = "missing") { NN } else { ENTRIES };
const MM: usize = 3;
const MN: usize = 4;
const NM: usize = 5;
const NN: usize = 6;

#[repr(C)]
struct Model {
    gm: f64,
    beta: f64,
    c: f64,
    cj: f64,
    rs: f64,
    given: [bool; 5],
}

#[repr(C)]
struct Instance {
    node_mapping: [u32; 3],
    jacobian_ptr_resist: [*mut f64; ENTRIES],
    react_ptr: [*mut f64; ENTRIES],
    bound_step: f64,
    rs: f64,
    rs_given: bool,
    collapsed: [bool; 2],
    state_idx: u32,
    eval_flags: u32,
    resist_residual: [f64; 3],
    react_residual: [f64; 3],
    jacobian_resist: [f64; ENTRIES],
    jacobian_react: [f64; ENTRIES],
    id: f64,
}

const fn text(text: &'static CStr) -> *const c_char {
    text.as_ptr()
}

const fn node(name: &'static CStr, resist: usize, react: Option<usize>) -> OsdiNode {
    OsdiNode {
        name: text(name),
        units: text(c"V"),
        residual_units: text(c"A"),
        resist_residual_off: resist as u32,
        react_residual_off: match react {
            Some(offset) => offset as u32,
            None => NO_OFFSET,
        },
        resist_limit_rhs_off: NO_OFFSET,
        react_limit_rhs_off: NO_OFFSET,
        is_flow: false,
    }
}

const fn entry(row: u32, column: u32, react: Option<usize>, flags: u32) -> OsdiJacobianEntry {
    OsdiJacobianEntry {
        nodes: OsdiNodePair {
            node_1: row,
            node_2: column,
        },
        react_ptr_off: match react {
            Some(MM) if cfg!(malformed = "no_react_ptr") => NO_OFFSET,
            Some(MM) if cfg!(malformed = "react_ptr") => size_of::<Instance>() as u32,
            Some(MM) if cfg!(malformed = "overlap") => offset_of!(Instance, node_mapping) as u32,
            Some(index) => (offset_of!(Instance, react_ptr) + index * size_of::<*mut f64>()) as u32,
            None => NO_OFFSET,
        },
        flags,
    }
}

const fn param<const NAMES: usize>(
    names: &'static [*const c_char; NAMES],
    description: &'static CStr,
    units: &'static CStr,
    flags: u32,
) -> OsdiParamOpvar {
    OsdiParamOpvar {
        name: names.as_ptr(),
        num_alias: (NAMES - 1) as u32,
        description: text(description),
        units: text(units),
        flags,
        len: 0,
    }
}

const RESIST: u32 = jacobian_entry::RESIST;
const REACT: u32 = jacobian_entry::REACT;
const RESIST_CONST: u32 = jacobian_entry::RESIST_CONST;
const REAL: u32 = param::TY_REAL;

const RESIDUAL: usize = offset_of!(Instance, resist_residual);
const CHARGE: usize = offset_of!(Instance, react_residual);

static NODES: Frozen<[OsdiNode; 3]> = Frozen([
    node(
        c"p",
        if cfg!(malformed = "residual") {
            size_of::<Instance>()
        } else if cfg!(malformed = "output_overlaps_pointer") {
            offset_of!(Instance, react_ptr) + MM * size_of::<*mut f64>()
        } else {
            RESIDUAL
        },
        None,
    ),
    node(
        c"n",
        RESIDUAL + size_of::<f64>(),
        Some(if cfg!(shared_output) { RESIDUAL } else { CHARGE } + size_of::<f64>()),
    ),
    node(
        c"mid",
        RESIDUAL + 2 * size_of::<f64>(),
        Some(CHARGE + 2 * size_of::<f64>()),
    ),
]);

static JACOBIAN: Frozen<[OsdiJacobianEntry; ENTRIES]> = Frozen([
    entry(P, if cfg!(malformed = "jac_node") { 3 } else { P }, None, RESIST | RESIST_CONST),
    entry(P, MID, None, RESIST | RESIST_CONST),
    entry(MID, P, None, RESIST | RESIST_CONST),
    entry(MID, MID, Some(MM), RESIST | REACT),
    if cfg!(malformed = "swapped") {
        entry(N, MID, Some(MN), RESIST | REACT)
    } else {
        entry(MID, N, Some(MN), RESIST | REACT)
    },
    entry(N, MID, Some(NM), RESIST | REACT),
    entry(N, N, Some(NN), RESIST | REACT),
]);

static COLLAPSIBLE: Frozen<[OsdiNodePair; 2]> = Frozen([
    OsdiNodePair { node_1: P, node_2: if cfg!(malformed = "collapse_node") { 3 } else { MID } },
    OsdiNodePair { node_1: MID, node_2: u32::MAX },
]);

static ID_NAMES: Frozen<[*const c_char; 1]> = Frozen([text(c"id")]);
static RS_NAMES: Frozen<[*const c_char; 2]> = Frozen([text(c"rs"), text(c"rser")]);
static GM_NAMES: Frozen<[*const c_char; 1]> = Frozen([text(c"gm")]);
static BETA_NAMES: Frozen<[*const c_char; 1]> = Frozen([text(c"beta")]);
static C_NAMES: Frozen<[*const c_char; 1]> = Frozen([text(c"c")]);
static CJ_NAMES: Frozen<[*const c_char; 1]> = Frozen([text(c"cj")]);

static PARAMS: Frozen<[OsdiParamOpvar; 6]> = Frozen([
    param(&RS_NAMES.0, c"series resistance", c"Ohm", param::KIND_INST | REAL),
    param(&GM_NAMES.0, c"small-signal conductance", c"S", param::KIND_MODEL | REAL),
    param(&BETA_NAMES.0, c"cubic conductance", c"A/V^3", param::KIND_MODEL | REAL),
    param(&C_NAMES.0, c"capacitance", c"F", param::KIND_MODEL | REAL),
    param(&CJ_NAMES.0, c"charge curvature", c"F/V", param::KIND_MODEL | REAL),
    param(&ID_NAMES.0, c"current through the probe", c"A", param::KIND_OPVAR | REAL),
]);

/// A parameter table whose entries have no names.
static NAMELESS: Frozen<[OsdiParamOpvar; 6]> = Frozen(
    [OsdiParamOpvar {
        name: std::ptr::null(),
        num_alias: 0,
        description: std::ptr::null(),
        units: std::ptr::null(),
        flags: REAL,
        len: 0,
    }; 6],
);

static PROBE: Frozen<OsdiDescriptor> = Frozen(OsdiDescriptor {
    name: text(c"compactc_probe"),
    num_nodes: 3,
    num_terminals: 2,
    nodes: if cfg!(malformed = "nodes") {
        std::ptr::null()
    } else {
        NODES.0.as_ptr()
    },
    num_jacobian_entries: STAMPS as u32,
    jacobian_entries: JACOBIAN.0.as_ptr(),
    num_collapsible: if cfg!(ground) { 2 } else { 1 },
    collapsible: COLLAPSIBLE.0.as_ptr(),
    collapsed_offset: offset_of!(Instance, collapsed) as u32,
    noise_sources: std::ptr::null(),
    num_noise_src: 0,
    num_params: 5,
    num_instance_params: 1,
    num_opvars: 1,
    param_opvar: if cfg!(malformed = "names") {
        NAMELESS.0.as_ptr()
    } else {
        PARAMS.0.as_ptr()
    },
    node_mapping_offset: if cfg!(malformed = "offset") {
        NO_OFFSET
    } else if cfg!(malformed = "misaligned") {
        1
    } else {
        offset_of!(Instance, node_mapping) as u32
    },
    jacobian_ptr_resist_offset: offset_of!(Instance, jacobian_ptr_resist) as u32,
    num_states: if cfg!(any(stateful, malformed = "states")) {
        1
    } else {
        0
    },
    state_idx_off: if cfg!(stateful) {
        offset_of!(Instance, state_idx) as u32
    } else if cfg!(malformed = "states") {
        0
    } else {
        NO_OFFSET
    },
    bound_step_offset: if cfg!(unused = "bound_step") {
        NO_OFFSET
    } else {
        offset_of!(Instance, bound_step) as u32
    },
    instance_size: if cfg!(malformed = "size") {
        8
    } else {
        size_of::<Instance>() as u32
    },
    model_size: size_of::<Model>() as u32,
    access: Some(access),
    setup_model: Some(setup_model),
    setup_instance: Some(setup_instance),
    eval: if cfg!(malformed = "eval") { None } else { Some(eval) },
    load_noise: Some(load_noise),
    load_residual_resist: if cfg!(malformed = "no_loads") { None } else { Some(load_residual_resist) },
    load_residual_react: if cfg!(any(malformed = "no_loads", malformed = "no_react_loads")) { None } else { Some(load_residual_react) },
    load_limit_rhs_resist: if cfg!(malformed = "no_loads") { None } else { Some(load_limits) },
    load_limit_rhs_react: if cfg!(any(malformed = "no_loads", malformed = "no_react_loads")) { None } else { Some(load_limits) },
    load_spice_rhs_dc: Some(load_spice_rhs_dc),
    load_spice_rhs_tran: Some(load_spice_rhs_tran),
    load_jacobian_resist: Some(load_jacobian_resist),
    load_jacobian_react: if cfg!(malformed = "null_load") { None } else { Some(load_jacobian_react) },
    load_jacobian_tran: Some(load_jacobian_tran),
});

/// Reports `message` through the `osdi_log` callback (§4.1), if installed.
///
/// The message is allocated as the interface requires: the simulator owns and
/// frees it.
unsafe fn report(handle: *mut c_void, level: u32, message: &str) {
    // SAFETY: the slot is read in place; its value is the simulator's function.
    let log = unsafe { std::ptr::read(std::ptr::addr_of!(osdi_log)) };
    let Some(log) = log else { return };
    // SAFETY: `calloc` returns zeroed memory for the message and its terminator.
    let buffer = unsafe { calloc(1, message.len() + 1) }.cast::<u8>();
    if buffer.is_null() {
        return;
    }
    // SAFETY: the buffer holds `message.len() + 1` zeroed bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(message.as_ptr(), buffer, message.len());
        log(handle, buffer.cast(), level)
    }
}

/// Fills `res` with one out-of-bounds error for parameter `parameter` (§5.7,
/// §5.8, §6.8).
unsafe fn out_of_bounds(res: *mut OsdiInitInfo, parameter: u32) {
    // SAFETY: §3.2 gives `res` as writable for one `OsdiInitInfo`; the error
    // list is allocated as §5.7.3 describes, for the simulator to free.
    unsafe {
        (*res).flags = 0;
        (*res).num_errors = 1;
        (*res).errors = calloc(1, size_of::<OsdiInitError>()).cast::<OsdiInitError>();
        (*res).errors.write(OsdiInitError {
            code: init_error::OUT_OF_BOUNDS,
            payload: OsdiInitErrorPayload { parameter_id: parameter },
        });
    }
}

unsafe extern "C" fn access(
    inst: *mut c_void,
    model: *mut c_void,
    id: u32,
    flags: u32,
) -> *mut c_void {
    let instance = flags & access_flag::INSTANCE != 0;
    let set = flags & access_flag::SET != 0;
    // SAFETY: §3.1 gives `model` as the model data of this descriptor, and
    // `inst` as its instance data whenever `ACCESS_FLAG_INSTANCE` is set.
    unsafe {
        let model = model.cast::<Model>().as_mut();
        let inst = inst.cast::<Instance>().as_mut();
            match (id, instance, model, inst) {
            (ID, _, _, Some(inst)) => (&mut inst.id as *mut f64).cast::<c_void>(),
            (RS, true, _, Some(inst)) => {
                inst.rs_given |= set;
                (&mut inst.rs as *mut f64).cast::<c_void>()
            }
            (RS, false, Some(model), _) => {
                model.given[0] |= set;
                (&mut model.rs as *mut f64).cast::<c_void>()
            }
            (GM..=CJ, _, Some(model), _) => {
                let value = match id {
                    GM => &mut model.gm,
                    BETA => &mut model.beta,
                    C => &mut model.c,
                    _ => &mut model.cj,
                };
                model.given[(id - GM + 1) as usize] |= set;
                (value as *mut f64).cast::<c_void>()
            }
            _ => std::ptr::null_mut(),
        }
    }
}

unsafe extern "C" fn setup_model(
    handle: *mut c_void,
    model: *mut c_void,
    _sim_params: *mut OsdiSimParas,
    res: *mut OsdiInitInfo,
) {
    // SAFETY: §3.2 gives `model` and `res` as the model data and the result.
    unsafe {
        let model = &mut *model.cast::<Model>();
        if !model.given[1] {
            model.gm = 1e-3;
        }
        if !model.given[2] {
            model.beta = 0.0;
        }
        if !model.given[3] {
            model.c = 0.0;
        }
        if !model.given[4] {
            model.cj = 0.0;
        }
        if model.c < 0.0 {
            out_of_bounds(res, C);
            return;
        }
        (*res).flags = 0;
        (*res).num_errors = 0;
        (*res).errors = std::ptr::null_mut();
        report(handle, log::LVL_INFO, "compactc_probe: setup_model");
    }
}

unsafe extern "C" fn setup_instance(
    handle: *mut c_void,
    inst: *mut c_void,
    model: *mut c_void,
    temperature: f64,
    num_terminals: u32,
    _sim_params: *mut OsdiSimParas,
    res: *mut OsdiInitInfo,
) {
    // SAFETY: §3.3 gives `inst`, `model` and `res` as this descriptor's
    // instance data, model data and result.
    unsafe {
        let inst = &mut *inst.cast::<Instance>();
        let model = &*model.cast::<Model>();
        if !inst.rs_given {
            inst.rs = model.rs;
        }
        if inst.rs < 0.0 {
            out_of_bounds(res, RS);
            return;
        }
        inst.collapsed[0] = inst.rs == 0.0;
        inst.collapsed[1] = cfg!(ground);
        (*res).flags = 0;
        (*res).num_errors = 0;
        (*res).errors = std::ptr::null_mut();
        let message = format!("compactc_probe: setup_instance t={temperature} n={num_terminals}");
        report(handle, log::LVL_INFO, &message);
    }
}

unsafe extern "C" fn eval(
    _handle: *mut c_void,
    inst: *mut c_void,
    model: *mut c_void,
    info: *mut OsdiSimInfo,
) -> u32 {
    if cfg!(malformed = "eval_flags") {
        return abi::eval_ret::FATAL;
    }
    // SAFETY: §3.4 gives `inst` and `model` as this descriptor's data and
    // `info` as the simulator's `OsdiSimInfo`; §5.1.16 has the simulator store
    // the node mapping before calling.
    unsafe {
        let inst = &mut *inst.cast::<Instance>();
        let model = &*model.cast::<Model>();
        let info = &*info;
        let solution = |node: usize| *info.prev_solve.add(inst.node_mapping[node] as usize);
        let (vp, vn, vm) = (solution(0), solution(1), solution(2));
        // Exercise a model with internal state independent of limiting.
        // Negative bias rejects the iteration after writing a trial value.
        if cfg!(stateful) {
            if info.prev_state.is_null() || info.next_state.is_null() {
                return abi::eval_ret::FATAL;
            }
            let index = inst.state_idx as usize;
            *info.next_state.add(index) = *info.prev_state.add(index) + 1.0;
            if vp < 0.0 {
                return abi::eval_ret::FATAL;
            }
        }
        inst.bound_step = 1e-3 * (1.0 + vn.abs());
        let (series, series_slope) = if inst.collapsed[0] || inst.rs <= 0.0 {
            (0.0, 0.0)
        } else {
            ((vp - vm) / inst.rs, 1.0 / inst.rs)
        };
        let v = vm - vn;
        let current = model.gm * v + model.beta * v * v * v;
        let slope = model.gm + 3.0 * model.beta * v * v;
        let charge = model.c * v + model.cj * v * v;
        let capacitance = model.c + 2.0 * model.cj * v;
        let (charge, capacitance) = if cfg!(shared_output) {
            (current, slope)
        } else {
            (charge, capacitance)
        };
        inst.resist_residual = [series, -current, current - series];
        inst.react_residual = [0.0, -charge, charge];
        inst.jacobian_resist = [
            series_slope,
            -series_slope,
            -series_slope,
            series_slope + slope,
            -slope,
            -slope,
            slope,
        ];
        inst.jacobian_react = [0.0, 0.0, 0.0, capacitance, -capacitance, -capacitance, capacitance];
        if cfg!(state_current) {
            // A current that follows the incoming state, which no entry of
            // the Jacobian differentiates.
            let extra = *info.prev_state.add(inst.state_idx as usize);
            inst.resist_residual[0] += extra;
            inst.resist_residual[2] -= extra;
        }
        if cfg!(malformed = "sign") {
            inst.jacobian_react[MN] *= -1.0;
        }
        if cfg!(malformed = "kink") {
            inst.resist_residual[0] += vp.abs();
        }
        if cfg!(malformed = "rounded_derivative") {
            let extra = 1.0 + 1e-12 * vn;
            inst.resist_residual[0] += extra;
            inst.resist_residual[2] -= extra;
        }
        inst.eval_flags = info.flags;
        inst.id = current;
    }
    0
}

unsafe extern "C" fn load_noise(
    _inst: *mut c_void,
    _model: *mut c_void,
    _freq: f64,
    _noise_dens: *mut f64,
    _ln_noise_dens: *mut f64,
) {
}

/// Adds the residual of every node, or every node's charge, to `dst` (§3.6,
/// §3.7).
unsafe fn add_residuals(inst: *mut c_void, dst: *mut f64, reactive: bool) {
    // SAFETY: the load functions receive this descriptor's instance data and
    // the simulator's right-hand side, indexed by the node mapping.
    unsafe {
        let inst = &*inst.cast::<Instance>();
        for node in 0..3 {
            let value = if reactive {
                inst.react_residual[node]
            } else {
                inst.resist_residual[node]
            };
            *dst.add(inst.node_mapping[node] as usize) += value;
        }
    }
}

unsafe extern "C" fn load_residual_resist(inst: *mut c_void, _model: *mut c_void, dst: *mut f64) {
    // SAFETY: as for `add_residuals`.
    unsafe { add_residuals(inst, dst, false) }
}

unsafe extern "C" fn load_residual_react(inst: *mut c_void, _model: *mut c_void, dst: *mut f64) {
    // SAFETY: as for `add_residuals`.
    unsafe { add_residuals(inst, dst, true) }
}

unsafe extern "C" fn load_limits(inst: *mut c_void, _model: *mut c_void, dst: *mut f64) {
    // The probe uses no $limit function, so its $limit residuals are zero (§3.8, §3.9).
    let _ = (inst, dst);
}

/// The dense 3x3 Jacobian `j[row][column]` of the resistive entries plus
/// `alpha` times the reactive ones.
unsafe fn dense_jacobian(inst: &Instance, alpha: f64) -> [[f64; 3]; 3] {
    let mut dense = [[0.0; 3]; 3];
    for index in 0..STAMPS {
        let row = JACOBIAN.0[index].nodes.node_1 as usize;
        let column = JACOBIAN.0[index].nodes.node_2 as usize;
        dense[row][column] =
            inst.jacobian_resist[index] + alpha * inst.jacobian_react[index];
    }
    dense
}

/// Adds the SPICE right-hand side of (2.2) to `dst` (§3.10, §3.11): `J x`
/// minus the stored KCL residual `F`.
unsafe fn add_spice_rhs(
    inst: *mut c_void,
    dst: *mut f64,
    prev_solve: *const f64,
    alpha: Option<f64>,
) {
    // SAFETY: the load functions receive this descriptor's instance data, the
    // simulator's right-hand side and its previous solution.
    unsafe {
        let inst = &*inst.cast::<Instance>();
        let required = abi::calc::RESIST_LIM_RHS
            | if alpha.is_some() { abi::calc::REACT_LIM_RHS } else { 0 };
        if cfg!(rhs_flags) && inst.eval_flags & (required | abi::calc::ENABLE_LIM) != required {
            return;
        }
        let jacobian = dense_jacobian(inst, alpha.unwrap_or(0.0));
        for row in 0..3 {
            let mut value = 0.0;
            for column in 0..3 {
                value += jacobian[row][column] * *prev_solve.add(inst.node_mapping[column] as usize);
            }
            *dst.add(inst.node_mapping[row] as usize) += value - inst.resist_residual[row];
        }
    }
}

unsafe extern "C" fn load_spice_rhs_dc(
    inst: *mut c_void,
    _model: *mut c_void,
    dst: *mut f64,
    prev_solve: *const f64,
) {
    // SAFETY: as for `add_spice_rhs`.
    unsafe { add_spice_rhs(inst, dst, prev_solve, None) }
}

unsafe extern "C" fn load_spice_rhs_tran(
    inst: *mut c_void,
    _model: *mut c_void,
    dst: *mut f64,
    prev_solve: *const f64,
    alpha: f64,
) {
    // SAFETY: as for `add_spice_rhs`.
    unsafe { add_spice_rhs(inst, dst, prev_solve, Some(alpha)) }
}

const REACTIVE: [usize; 4] = [MM, MN, NM, NN];

unsafe extern "C" fn load_jacobian_resist(inst: *mut c_void, _model: *mut c_void) {
    // SAFETY: the simulator stored one pointer per entry before calling (§5.1.17).
    unsafe {
        let inst = &*inst.cast::<Instance>();
        for index in 0..STAMPS {
            *inst.jacobian_ptr_resist[index] += inst.jacobian_resist[index];
        }
    }
}

unsafe extern "C" fn load_jacobian_react(inst: *mut c_void, _model: *mut c_void, alpha: f64) {
    // SAFETY: the simulator stored the reactive pointers before calling (§5.5.2).
    unsafe {
        let inst = &*inst.cast::<Instance>();
        for index in REACTIVE.into_iter().filter(|&i| i < STAMPS) {
            *inst.react_ptr[index] += alpha * inst.jacobian_react[index];
        }
    }
}

unsafe extern "C" fn load_jacobian_tran(inst: *mut c_void, _model: *mut c_void, alpha: f64) {
    // SAFETY: as for `load_jacobian_resist`.
    unsafe {
        let inst = &*inst.cast::<Instance>();
        for index in 0..STAMPS {
            *inst.jacobian_ptr_resist[index] +=
                inst.jacobian_resist[index] + alpha * inst.jacobian_react[index];
        }
    }
}
