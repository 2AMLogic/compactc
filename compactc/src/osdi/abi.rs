//! ABI declarations for OSDI v0.3.
//!
//! Original Rust declarations of the interface that *OSDI: Open Source Device
//! Interface, Specification, Working Draft, Version 0.3* (SemiMod GmbH, July
//! 27, 2022) describes in its sections 2 to 6. Every item cites the section it
//! comes from. The names of the exported symbols, the field order of the
//! structures and the callback signatures are the binary interface itself and
//! are kept as specified; the rest is written from the prose description.
//!
//! The module uses only `core`, so a test fixture can compile these same
//! declarations into a shared library.

#![forbid(unsafe_code)]

use core::ffi::{c_char, c_void};

/// The current OSDI version (§6.1, `OSDI_VERSION_MAJOR_CURR`).
pub const VERSION_MAJOR_CURR: u32 = 0;
/// The current OSDI version (§6.1, `OSDI_VERSION_MINOR_CURR`).
pub const VERSION_MINOR_CURR: u32 = 3;

/// Value of an offset field that is present but unused (§5.1.20, §5.4.4-5.4.7,
/// §5.5.2: "set to `UINT32_MAX`").
pub const NO_OFFSET: u32 = u32::MAX;

/// Names of the exported symbols. Every library exports the four of §2.1 as
/// `u32`, `u32`, `u32` and `OsdiDescriptor[OSDI_NUM_DESCRIPTORS]`: one
/// descriptor per Verilog-A module, stored in the array itself. The two of §4
/// are optional.
pub mod symbol {
    /// `OSDI_VERSION_MAJOR` (§2.1).
    pub const VERSION_MAJOR: &str = "OSDI_VERSION_MAJOR";
    /// `OSDI_VERSION_MINOR` (§2.1).
    pub const VERSION_MINOR: &str = "OSDI_VERSION_MINOR";
    /// `OSDI_NUM_DESCRIPTORS` (§2.1).
    pub const NUM_DESCRIPTORS: &str = "OSDI_NUM_DESCRIPTORS";
    /// `OSDI_DESCRIPTORS` (§2.1).
    pub const DESCRIPTORS: &str = "OSDI_DESCRIPTORS";
    /// `osdi_log` (§4.1.1): a function pointer the simulator writes. §4
    /// leaves it optional, and a library that emits no message needs none;
    /// ngspice 47 refuses to instantiate a device of a library that does not
    /// export it (measured, 2026-12-27), so [`crate::codegen`] exports it
    /// and sends the messages of its tasks through it.
    pub const LOG: &str = "osdi_log";
    /// `OSDI_LIM_TABLE_LEN` (§4.2.1); absent means 0.
    pub const LIM_TABLE_LEN: &str = "OSDI_LIM_TABLE_LEN";
    /// `OSDI_LIM_TABLE` (§4.2.2).
    pub const LIM_TABLE: &str = "OSDI_LIM_TABLE";
}

/// An OSDI version as exported by a library (§2.1, §6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Version {
    /// `OSDI_VERSION_MAJOR`.
    pub major: u32,
    /// `OSDI_VERSION_MINOR`.
    pub minor: u32,
}

impl Version {
    /// The version these declarations implement (§6.1).
    pub const V0_3: Self = Self {
        major: VERSION_MAJOR_CURR,
        minor: VERSION_MINOR_CURR,
    };

    /// Whether a simulator implementing `simulator` must load a library of
    /// version `self` (§2.1): the major version must match, and while the major
    /// version is 0 the minor version must match exactly; from major version 1
    /// on, any minor version up to the simulator's is accepted.
    pub fn is_supported_by(self, simulator: Self) -> bool {
        if self.major != simulator.major {
            return false;
        }
        if self.major == 0 {
            self.minor == simulator.minor
        } else {
            self.minor <= simulator.minor
        }
    }
}

impl core::fmt::Display for Version {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// Two nodes given by their index in the descriptor's `nodes` list (§5.6).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OsdiNodePair {
    /// The first node of the pair: the row of a Jacobian entry (§5.5.1), the
    /// positive node of a noise source (§5.2.2).
    pub node_1: u32,
    /// The second node of the pair: the column of a Jacobian entry (§5.5.1),
    /// the negative node of a noise source (§5.2.2), or `u32::MAX` for the
    /// global reference node of a collapsible pair (§5.1.8).
    pub node_2: u32,
}

/// Metadata of one unknown of a device (§5.4).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OsdiNode {
    /// The node name, a net name for potentials (§5.4.1).
    pub name: *const c_char,
    /// Units of the unknown (§5.4.2).
    pub units: *const c_char,
    /// Units of the node's residual (§5.4.3).
    pub residual_units: *const c_char,
    /// Byte offset of the node's resistive residual in the instance data, or
    /// [`NO_OFFSET`] when it has none (§5.4.4).
    pub resist_residual_off: u32,
    /// Byte offset of the node's reactive residual (a charge) in the instance
    /// data, or [`NO_OFFSET`] when it has none (§5.4.5).
    pub react_residual_off: u32,
    /// Byte offset of the node's resistive `$limit` residual, or [`NO_OFFSET`]
    /// (§5.4.6).
    pub resist_limit_rhs_off: u32,
    /// Byte offset of the node's reactive `$limit` residual, or [`NO_OFFSET`]
    /// (§5.4.7).
    pub react_limit_rhs_off: u32,
    /// Whether the unknown is a flow (a current) rather than a potential
    /// (§5.4.8).
    pub is_flow: bool,
}

/// Flags of [`OsdiJacobianEntry::flags`] (§6.4).
pub mod jacobian_entry {
    /// The resistive component does not depend on the operating point (§6.4.1).
    pub const RESIST_CONST: u32 = 1;
    /// The reactive component does not depend on the operating point (§6.4.2).
    pub const REACT_CONST: u32 = 2;
    /// The entry has a resistive component (§6.4.3).
    pub const RESIST: u32 = 4;
    /// The entry has a reactive component (§6.4.4).
    pub const REACT: u32 = 8;
}

/// One non-zero Jacobian entry (§5.5).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OsdiJacobianEntry {
    /// Row (`node_1`) and column (`node_2`) of the entry, as node indices
    /// (§5.5.1).
    pub nodes: OsdiNodePair,
    /// Byte offset, in the instance data, of the `double *` that holds the
    /// reactive value of the entry; [`NO_OFFSET`] when it has no reactive
    /// component (§5.5.2).
    pub react_ptr_off: u32,
    /// Properties of the entry; see [`jacobian_entry`] (§5.5.3).
    pub flags: u32,
}

/// One uncorrelated noise source (§5.2): one call of a noise function of
/// Verilog-A, connected to a single pair of nodes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OsdiNoiseSource {
    /// The name given in Verilog-A, or null when none was (§5.2.1).
    pub name: *const c_char,
    /// The nodes the source is connected to (§5.2.2), by index in `nodes`:
    /// `node_1` is the node with a positive contribution.
    pub nodes: OsdiNodePair,
}

/// Flags of [`OsdiParamOpvar::flags`] (§6.2).
pub mod param {
    /// Mask selecting the basic type (§6.2.1).
    pub const TY_MASK: u32 = 3;
    /// A `real`: stored as `f64` (§6.2.2).
    pub const TY_REAL: u32 = 0;
    /// An `integer`: stored as `i32` (§6.2.3).
    pub const TY_INT: u32 = 1;
    /// A `string`: stored as a null-terminated UTF-8 `char *` (§6.2.4).
    pub const TY_STR: u32 = 2;
    /// Mask selecting the kind of object (§6.2.5).
    pub const KIND_MASK: u32 = 3 << 30;
    /// A model parameter (§6.2.6).
    pub const KIND_MODEL: u32 = 0 << 30;
    /// An instance parameter (§6.2.7).
    pub const KIND_INST: u32 = 1 << 30;
    /// An operating point variable (§6.2.8).
    pub const KIND_OPVAR: u32 = 2 << 30;
}

/// Metadata of a parameter or operating point variable (§5.3).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OsdiParamOpvar {
    /// `1 + num_alias` identifiers: the canonical name, then its aliases
    /// (§5.3.1).
    pub name: *const *const c_char,
    /// The number of aliases (§5.3.2).
    pub num_alias: u32,
    /// The description attribute, or null (§5.3.3).
    pub description: *const c_char,
    /// The units attribute, or null (§5.3.4).
    pub units: *const c_char,
    /// Type and kind of the object; see [`param`] (§5.3.5).
    pub flags: u32,
    /// The total length of an array, or 0 for a scalar (§5.3.6).
    pub len: u32,
}

/// Error codes of [`OsdiInitError::code`] (§6.8).
pub mod init_error {
    /// A parameter is outside the bounds set in Verilog-A (§6.8.1).
    pub const OUT_OF_BOUNDS: u32 = 1;
}

/// The payload of an [`OsdiInitError`], selected by its code (§5.9).
#[repr(C)]
#[derive(Clone, Copy)]
pub union OsdiInitErrorPayload {
    /// Index of the offending parameter in the `param_opvar` list; used with
    /// [`init_error::OUT_OF_BOUNDS`] (§5.9.1).
    pub parameter_id: u32,
}

/// One error raised while setting up a model or an instance (§5.8).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct OsdiInitError {
    /// The kind of error; see [`init_error`] (§5.8.1).
    pub code: u32,
    /// Additional information (§5.8.2).
    pub payload: OsdiInitErrorPayload,
}

/// Flags of [`OsdiInitInfo::flags`] (§6.6).
pub mod eval_ret {
    /// A `$limit` function reduced a potential change; the simulator must not
    /// let the simulation converge (§6.6.1).
    pub const LIM: u32 = 1;
    /// A fatal error occurred; the simulator must abort (§6.6.2).
    pub const FATAL: u32 = 2;
    /// `$finish` was called (§6.6.3).
    pub const FINISH: u32 = 4;
    /// `$stop` was called (§6.6.4).
    pub const STOP: u32 = 8;
}

/// What `setup_model` and `setup_instance` report back (§5.7).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OsdiInitInfo {
    /// Flags that control the simulation flow; see [`eval_ret`] (§5.7.1).
    pub flags: u32,
    /// The number of errors (§5.7.2).
    pub num_errors: u32,
    /// `num_errors` errors, allocated by the library; the simulator frees the
    /// memory (§5.7.3).
    pub errors: *mut OsdiInitError,
}

/// Simulation parameters as returned by `$simparam` and `$simparam$str`
/// (§5.11).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OsdiSimParas {
    /// Names of the real-valued parameters, terminated by a null pointer
    /// (§5.11.1).
    pub names: *mut *mut c_char,
    /// The value of each entry of `names`, at the same index (§5.11.2).
    pub vals: *mut f64,
    /// Names of the string-valued parameters, terminated by a null pointer
    /// (§5.11.3).
    pub names_str: *mut *mut c_char,
    /// The value of each entry of `names_str`, at the same index (§5.11.4).
    pub vals_str: *mut *mut c_char,
}

/// What the simulator passes to `eval` (§5.10).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct OsdiSimInfo {
    /// The simulation parameters (§5.10.1).
    pub paras: OsdiSimParas,
    /// The value of `$abstime`; 0 for DC and small-signal analyses (§5.10.2).
    pub abstime: f64,
    /// The solution of the previous iteration, indexed through the node
    /// mapping (§5.10.3).
    pub prev_solve: *mut f64,
    /// Storage the instance reads its state from, at the indices of `state_idx`
    /// (§5.10.4).
    pub prev_state: *mut f64,
    /// Storage the instance writes its state to; may equal `prev_state`
    /// (§5.10.5).
    pub next_state: *mut f64,
    /// What to calculate; see [`calc`] (§5.10.6).
    pub flags: u32,
}

/// Flags of [`OsdiSimInfo::flags`], the `eval` argument (§6.5).
pub mod calc {
    /// Calculate the resistive residual (§6.5.1).
    pub const RESIST_RESIDUAL: u32 = 1;
    /// Calculate the reactive residual (§6.5.2).
    pub const REACT_RESIDUAL: u32 = 2;
    /// Calculate the resistive Jacobian entries (§6.5.3).
    pub const RESIST_JACOBIAN: u32 = 4;
    /// Calculate the reactive Jacobian entries (§6.5.4).
    pub const REACT_JACOBIAN: u32 = 8;
    /// Calculate the noise source arguments (§6.5.5).
    pub const NOISE: u32 = 16;
    /// Calculate the operating point variables (§6.5.6).
    pub const OP: u32 = 32;
    /// Calculate the resistive `$limit` residual (§6.5.7).
    pub const RESIST_LIM_RHS: u32 = 64;
    /// Calculate the reactive `$limit` residual (§6.5.8).
    pub const REACT_LIM_RHS: u32 = 128;
    /// Apply `$limit` functions (§6.5.9).
    pub const ENABLE_LIM: u32 = 256;
    /// Pass `true` as the `init` argument of `$limit` callbacks (§6.5.10).
    pub const INIT_LIM: u32 = 512;
    /// `analysis("noise")` returns 1 (§6.5.17).
    pub const ANALYSIS_NOISE: u32 = 1024;
    /// `analysis("dc")` returns 1 (§6.5.11).
    pub const ANALYSIS_DC: u32 = 2048;
    /// `analysis("ac")` returns 1 (§6.5.12).
    pub const ANALYSIS_AC: u32 = 4096;
    /// `analysis("tran")` returns 1 (§6.5.13).
    pub const ANALYSIS_TRAN: u32 = 8192;
    /// `analysis("ic")` returns 1 (§6.5.14).
    pub const ANALYSIS_IC: u32 = 16384;
    /// `analysis("static")` returns 1 (§6.5.15).
    pub const ANALYSIS_STATIC: u32 = 32768;
    /// `analysis("nodeset")` returns 1 (§6.5.16).
    pub const ANALYSIS_NODESET: u32 = 65536;
}

/// `access` (§3.1): returns the address of `param_opvar[id]`'s value.
pub type AccessFn =
    unsafe extern "C" fn(inst: *mut c_void, model: *mut c_void, id: u32, flags: u32) -> *mut c_void;

/// Flags of the `flags` argument of `access` (§6.3).
pub mod access_flag {
    /// The pointer will be read (§6.3.1).
    pub const READ: u32 = 0;
    /// The pointer will be written (§6.3.2).
    pub const SET: u32 = 1;
    /// Address the instance's value of an instance parameter instead of the
    /// model's (§6.3.3).
    pub const INSTANCE: u32 = 4;
}

/// `setup_model` (§3.2).
pub type SetupModelFn = unsafe extern "C" fn(
    handle: *mut c_void,
    model: *mut c_void,
    sim_params: *mut OsdiSimParas,
    res: *mut OsdiInitInfo,
);

/// `setup_instance` (§3.3).
pub type SetupInstanceFn = unsafe extern "C" fn(
    handle: *mut c_void,
    inst: *mut c_void,
    model: *mut c_void,
    temperature: f64,
    num_terminals: u32,
    sim_params: *mut OsdiSimParas,
    res: *mut OsdiInitInfo,
);

/// `eval` (§3.4): calculates the residuals, Jacobian entries and operating
/// point variables, and returns the flags of [`eval_ret`].
pub type EvalFn = unsafe extern "C" fn(
    handle: *mut c_void,
    inst: *mut c_void,
    model: *mut c_void,
    info: *mut OsdiSimInfo,
) -> u32;

/// `load_noise` (§3.5): writes into `noise_dens` the density of each noise
/// source at the frequency `freq`, and into `ln_noise_dens` its natural
/// logarithm, two arrays of `num_noise_src` doubles, from the arguments
/// `eval` calculated with [`calc::NOISE`]. ngspice 42 and 47 pass no array
/// of doubles for `ln_noise_dens` (measured, 2026-12-27): a library that
/// writes through that pointer crashes ngspice 47 and hangs 42, so
/// [`crate::codegen`] leaves it alone unless asked to.
pub type LoadNoiseFn = unsafe extern "C" fn(
    inst: *mut c_void,
    model: *mut c_void,
    freq: f64,
    noise_dens: *mut f64,
    ln_noise_dens: *mut f64,
);

/// `load_residual_resist` (§3.6), `load_residual_react` (§3.7),
/// `load_limit_rhs_resist` (§3.8) and `load_limit_rhs_react` (§3.9): adds the
/// residuals to the simulator's right-hand side through the node mapping.
pub type LoadResidualFn =
    unsafe extern "C" fn(inst: *mut c_void, model: *mut c_void, dst: *mut f64);

/// `load_spice_rhs_dc` (§3.10).
pub type LoadSpiceRhsDcFn = unsafe extern "C" fn(
    inst: *mut c_void,
    model: *mut c_void,
    dst: *mut f64,
    prev_solve: *const f64,
);

/// `load_spice_rhs_tran` (§3.11).
pub type LoadSpiceRhsTranFn = unsafe extern "C" fn(
    inst: *mut c_void,
    model: *mut c_void,
    dst: *mut f64,
    prev_solve: *const f64,
    alpha: f64,
);

/// `load_jacobian_resist` (§3.12): adds to the entries addressed by
/// `jacobian_ptr_resist`; takes no destination.
pub type LoadJacobianResistFn = unsafe extern "C" fn(inst: *mut c_void, model: *mut c_void);

/// `load_jacobian_react` (§3.13) and `load_jacobian_tran` (§3.14): as
/// [`LoadJacobianResistFn`], multiplying every reactive value by `alpha`.
pub type LoadJacobianAlphaFn =
    unsafe extern "C" fn(inst: *mut c_void, model: *mut c_void, alpha: f64);

/// The `osdi_log` callback (§4.1.1). The library formats the message and the
/// simulator owns its allocation, unless `lvl` has [`log::FMT_ERR`] set, in
/// which case `msg` is a constant (§4.1).
pub type OsdiLogFn = unsafe extern "C" fn(handle: *mut c_void, msg: *mut c_char, lvl: u32);

/// Flags of the `lvl` argument of [`OsdiLogFn`] (§6.7). The levels are
/// taken as the whole value a library gives a level of its own; this crate
/// compares them as they are and masks nothing.
pub mod log {
    /// Mask selecting the level (§6.7.1).
    pub const LVL_MASK: u32 = 8;
    /// `$debug` (§6.7.2).
    pub const LVL_DEBUG: u32 = 0;
    /// `$strobe`, `$display`, `$write` (§6.7.3).
    pub const LVL_DISPLAY: u32 = 1;
    /// `$info` (§6.7.4).
    pub const LVL_INFO: u32 = 2;
    /// `$warning` (§6.7.5).
    pub const LVL_WARN: u32 = 3;
    /// `$error` (§6.7.6).
    pub const LVL_ERR: u32 = 4;
    /// `$fatal` (§6.7.7).
    pub const LVL_FATAL: u32 = 5;
    /// Formatting failed and `msg` is the unprocessed constant format string
    /// (§6.7.8).
    pub const FMT_ERR: u32 = 16;
}

/// The `func_ptr` of an [`OsdiLimFunction`] with `num_args` of 2 (§4.2): the
/// built-in `$limit` callback. Other arities take `num_args` trailing `f64`
/// arguments. The result is the value of `$limit`; `limit` is set to `true`
/// when `new_val` is not returned, and `init` asks for an initial value.
///
/// The two values come in the order of the worked example of §8, the value
/// of the branch in the current iteration first and the stored one of the
/// iteration before next: that is what ngspice 47 reads (measured,
/// 2026-12-28). The prose of §4.2 names them the other way round, `old_val`
/// before `new_val`, and in that order the simulator limits from the wrong
/// value and a diode limited with `pnjlim` settles where its equations are
/// not satisfied.
pub type LimFn = unsafe extern "C" fn(
    init: bool,
    limit: *mut bool,
    new_val: f64,
    old_val: f64,
    arg1: f64,
    arg2: f64,
) -> f64;

/// A callback with one trailing argument, such as `fetlim` (§5.12.2).
pub type LimFn1 = unsafe extern "C" fn(bool, *mut bool, f64, f64, f64) -> f64;

/// A limiting callback paired with its number of trailing arguments.
#[derive(Clone, Copy, Debug)]
pub enum LimitCallback {
    /// One trailing argument.
    One(LimFn1),
    /// Two trailing arguments.
    Two(LimFn),
}

/// One built-in `$limit` function the library uses (§5.12).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct OsdiLimFunction {
    /// The name used in `$limit` (§5.12.1).
    pub name: *const c_char,
    /// The number of trailing `f64` arguments the callback takes (§5.12.2).
    pub num_args: u32,
    /// The callback: written by the simulator at load time, null when it has
    /// no implementation (§5.12.3). The signature depends on `num_args`.
    pub func_ptr: *mut c_void,
}

/// Everything the simulator needs to use one compiled Verilog-A module (§5.1).
/// [`super::loader::Library`] hands out validated instances of it.
///
/// Instance and model data are unstructured byte blocks of
/// [`Self::instance_size`] and [`Self::model_size`] bytes that the simulator
/// allocates zeroed; the `*_offset` fields address the parts the simulator
/// writes or reads (§2.3, §3).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct OsdiDescriptor {
    /// The name of the Verilog-A module (§5.1.1).
    pub name: *const c_char,
    /// The number of nodes the device uses before any are collapsed (§5.1.2).
    pub num_nodes: u32,
    /// How many of them are device terminals (§5.1.3).
    pub num_terminals: u32,
    /// `num_nodes` nodes; the first `num_terminals` are the terminals, in the
    /// order of the Verilog-A source (§5.1.4).
    pub nodes: *const OsdiNode,
    /// The number of non-zero Jacobian entries (§5.1.5).
    pub num_jacobian_entries: u32,
    /// The non-zero Jacobian entries, addressed by index everywhere else
    /// (§5.1.6).
    pub jacobian_entries: *const OsdiJacobianEntry,
    /// The number of node pairs that may be collapsed (§5.1.7).
    pub num_collapsible: u32,
    /// The pairs that may be collapsed (§5.1.8).
    pub collapsible: *const OsdiNodePair,
    /// Byte offset, in the instance data, of `num_collapsible` `bool` values
    /// that `setup_instance` sets: whether each pair is collapsed for this
    /// instance (§5.1.9).
    pub collapsed_offset: u32,
    /// The `num_noise_src` noise sources (§5.1.11).
    pub noise_sources: *const OsdiNoiseSource,
    /// The number of uncorrelated noise sources (§5.1.10).
    pub num_noise_src: u32,
    /// The number of parameters of the table that are not operating point
    /// variables: §5.1.12 calls it the number of model parameters, and the
    /// table length of §5.1.15 and ngspice 47 count the instance parameters in
    /// it (see [`Self::param_opvar`]).
    pub num_params: u32,
    /// The number of instance parameters (§5.1.13).
    pub num_instance_params: u32,
    /// The number of operating point variables (§5.1.14).
    pub num_opvars: u32,
    /// `num_params + num_opvars` entries (§5.1.15). The [`KIND_*` flags](param)
    /// of each entry identify its scope. §5.1.15 lists the operating point
    /// variables first, while ngspice 42 and 47 read the instance parameters
    /// first, then the model parameters, then the operating point variables,
    /// with `num_params` counting both kinds of parameter (measured,
    /// 2026-12-24; `tests/ngspice_layout.rs` keeps the check).
    pub param_opvar: *const OsdiParamOpvar,
    /// Byte offset, in the instance data, of `num_nodes` `uint32_t`: the index
    /// of each node in the solution and right-hand-side vectors. The simulator
    /// writes them before any `eval` or load (§5.1.16).
    pub node_mapping_offset: u32,
    /// Byte offset, in the instance data, of `num_jacobian_entries` `double *`
    /// that address the simulator's resistive matrix entries, in the order of
    /// `jacobian_entries` (§5.1.17).
    pub jacobian_ptr_resist_offset: u32,
    /// The number of `double` state slots each instance needs (§5.1.18).
    pub num_states: u32,
    /// Byte offset, in the instance data, of `num_states` `uint32_t`: where
    /// each state slot lives in `prev_state` and `next_state` (§5.1.19).
    pub state_idx_off: u32,
    /// Byte offset, in the instance data, of the `double` `eval` stores the
    /// largest allowed step to (§5.1.20).
    pub bound_step_offset: u32,
    /// The size of the instance data in bytes (§5.1.21).
    pub instance_size: u32,
    /// The size of the model data in bytes (§5.1.22).
    pub model_size: u32,
    /// The `access` function (§5.1.23).
    pub access: Option<AccessFn>,
    /// The `setup_model` function (§5.1.24).
    pub setup_model: Option<SetupModelFn>,
    /// The `setup_instance` function (§5.1.25).
    pub setup_instance: Option<SetupInstanceFn>,
    /// The `eval` function (§5.1.26).
    pub eval: Option<EvalFn>,
    /// The `load_noise` function (§5.1.27).
    pub load_noise: Option<LoadNoiseFn>,
    /// The `load_residual_resist` function (§5.1.28).
    pub load_residual_resist: Option<LoadResidualFn>,
    /// The `load_residual_react` function (§5.1.29).
    pub load_residual_react: Option<LoadResidualFn>,
    /// The `load_limit_rhs_resist` function (§5.1.31).
    pub load_limit_rhs_resist: Option<LoadResidualFn>,
    /// The `load_limit_rhs_react` function (§5.1.32).
    pub load_limit_rhs_react: Option<LoadResidualFn>,
    /// The `load_spice_rhs_dc` function (§5.1.30).
    pub load_spice_rhs_dc: Option<LoadSpiceRhsDcFn>,
    /// The `load_spice_rhs_tran` function (§5.1.33).
    pub load_spice_rhs_tran: Option<LoadSpiceRhsTranFn>,
    /// The `load_jacobian_resist` function (§5.1.34).
    pub load_jacobian_resist: Option<LoadJacobianResistFn>,
    /// The `load_jacobian_react` function (§5.1.35).
    pub load_jacobian_react: Option<LoadJacobianAlphaFn>,
    /// The `load_jacobian_tran` function (§5.1.36).
    pub load_jacobian_tran: Option<LoadJacobianAlphaFn>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{align_of, offset_of, size_of};

    #[test]
    fn the_version_rule_matches_the_specification() {
        let simulator = Version::V0_3;
        assert!(Version { major: 0, minor: 3 }.is_supported_by(simulator));
        for minor in [0, 2, 4, 5] {
            assert!(!Version { major: 0, minor }.is_supported_by(simulator));
        }
        for major in [1, 2] {
            assert!(!Version { major, minor: 3 }.is_supported_by(simulator));
        }
        let later = Version { major: 1, minor: 4 };
        for minor in 0..=4 {
            assert!(Version { major: 1, minor }.is_supported_by(later));
        }
        assert!(!Version { major: 1, minor: 5 }.is_supported_by(later));
        assert!(!Version { major: 2, minor: 0 }.is_supported_by(later));
        assert_eq!(Version::V0_3.to_string(), "0.3");
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn the_layouts_are_the_c_layouts_of_a_64_bit_target() {
        assert_eq!(size_of::<OsdiNodePair>(), 8);
        assert_eq!(size_of::<OsdiNode>(), 48);
        assert_eq!(offset_of!(OsdiNode, is_flow), 40);
        assert_eq!(size_of::<OsdiJacobianEntry>(), 16);
        assert_eq!(size_of::<OsdiNoiseSource>(), 16);
        assert_eq!(size_of::<OsdiParamOpvar>(), 40);
        assert_eq!(size_of::<OsdiInitInfo>(), 16);
        assert_eq!(size_of::<OsdiInitError>(), 8);
        assert_eq!(size_of::<OsdiInitErrorPayload>(), 4);
        assert_eq!(size_of::<OsdiSimParas>(), 32);
        assert_eq!(size_of::<OsdiSimInfo>(), 72);
        assert_eq!(offset_of!(OsdiSimInfo, flags), 64);
        assert_eq!(size_of::<OsdiLimFunction>(), 24);
        assert_eq!(align_of::<OsdiDescriptor>(), 8);
        assert_eq!(size_of::<OsdiDescriptor>(), 240);
        let mut expected: Vec<usize> = vec![
            0, 8, 12, 16, 24, 32, 40, 48, 56, 64, 72, 76, 80, 84, 88, 96, 100, 104, 108, 112, 116,
            120, 128, 136, 144, 152, 160, 168, 176, 184, 192, 200, 208, 216, 224, 232,
        ];
        assert_eq!(offset_of!(OsdiDescriptor, name), expected.remove(0), "name");
        assert_eq!(
            offset_of!(OsdiDescriptor, num_nodes),
            expected.remove(0),
            "num_nodes"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, num_terminals),
            expected.remove(0),
            "num_terminals"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, nodes),
            expected.remove(0),
            "nodes"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, num_jacobian_entries),
            expected.remove(0),
            "num_jacobian_entries"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, jacobian_entries),
            expected.remove(0),
            "jacobian_entries"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, num_collapsible),
            expected.remove(0),
            "num_collapsible"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, collapsible),
            expected.remove(0),
            "collapsible"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, collapsed_offset),
            expected.remove(0),
            "collapsed_offset"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, noise_sources),
            expected.remove(0),
            "noise_sources"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, num_noise_src),
            expected.remove(0),
            "num_noise_src"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, num_params),
            expected.remove(0),
            "num_params"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, num_instance_params),
            expected.remove(0),
            "num_instance_params"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, num_opvars),
            expected.remove(0),
            "num_opvars"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, param_opvar),
            expected.remove(0),
            "param_opvar"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, node_mapping_offset),
            expected.remove(0),
            "node_mapping_offset"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, jacobian_ptr_resist_offset),
            expected.remove(0),
            "jacobian_ptr_resist_offset"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, num_states),
            expected.remove(0),
            "num_states"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, state_idx_off),
            expected.remove(0),
            "state_idx_off"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, bound_step_offset),
            expected.remove(0),
            "bound_step_offset"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, instance_size),
            expected.remove(0),
            "instance_size"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, model_size),
            expected.remove(0),
            "model_size"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, access),
            expected.remove(0),
            "access"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, setup_model),
            expected.remove(0),
            "setup_model"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, setup_instance),
            expected.remove(0),
            "setup_instance"
        );
        assert_eq!(offset_of!(OsdiDescriptor, eval), expected.remove(0), "eval");
        assert_eq!(
            offset_of!(OsdiDescriptor, load_noise),
            expected.remove(0),
            "load_noise"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, load_residual_resist),
            expected.remove(0),
            "load_residual_resist"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, load_residual_react),
            expected.remove(0),
            "load_residual_react"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, load_limit_rhs_resist),
            expected.remove(0),
            "load_limit_rhs_resist"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, load_limit_rhs_react),
            expected.remove(0),
            "load_limit_rhs_react"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, load_spice_rhs_dc),
            expected.remove(0),
            "load_spice_rhs_dc"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, load_spice_rhs_tran),
            expected.remove(0),
            "load_spice_rhs_tran"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, load_jacobian_resist),
            expected.remove(0),
            "load_jacobian_resist"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, load_jacobian_react),
            expected.remove(0),
            "load_jacobian_react"
        );
        assert_eq!(
            offset_of!(OsdiDescriptor, load_jacobian_tran),
            expected.remove(0),
            "load_jacobian_tran"
        );
        assert!(expected.is_empty());
    }
}
