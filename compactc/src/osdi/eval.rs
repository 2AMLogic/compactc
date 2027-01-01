//! Device evaluation following OSDI v0.3 §§2.2–2.4.
//!
//! Like the loader, this requires a trusted library. We check the declared
//! layout before use, but only the library can guarantee that its callbacks
//! obey it, including the type and lifetime of the pointers returned by access.
//!
//! [`Device::evaluate`] runs `eval` as a DC operating point with limiting
//! off (OSDI v0.3 §6.5.9): a `$limit` call gives the value of its access
//! function. Every evaluation supplies the model's state buffers.
//! [`Device::evaluate_limited`] applies the `$limit` functions: the
//! callbacks a simulator installed with
//! [`super::loader::Library::set_limit_function`] (§4.2.2) are called with
//! the value of the previous iteration, which the device keeps for each
//! state slot of the descriptor (§5.1.18-§5.1.19), and the value of this
//! iteration becomes the one the next reads. [`Device::state`] and
//! [`Device::set_state`] show and replace that value. What the loads add
//! for the limiting right-hand side of §2.4 is read by
//! [`Evaluation::stored_limit_rhs`], [`Evaluation::load_limit_rhs`] and
//! [`Evaluation::load_spice_rhs`].

use std::alloc::Layout;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::fmt;
use std::mem::{size_of, MaybeUninit};
use std::ptr::null_mut;

use super::{
    access_flag, calc, eval_ret, init_error, jacobian_entry, log, param, Descriptor,
    LoadResidualFn, OsdiInitInfo, OsdiSimInfo, OsdiSimParas, NO_OFFSET,
};

extern "C" {
    fn free(ptr: *mut c_void);
}

/// A model or instance setup error (§§5.8–5.9).
#[derive(Debug, PartialEq, Eq)]
pub struct SetupError {
    pub code: u32,
    /// Index in the descriptor's parameter table for an out-of-bounds error.
    pub parameter_id: Option<u32>,
}

/// Failure to set up or evaluate a device.
#[derive(Debug, PartialEq, Eq)]
pub enum EvalError {
    InvalidOffset(&'static str, u32),
    InvalidNode(u32),
    MissingCallback(&'static str),
    UnknownParameter(String),
    InvalidParameter(String),
    Access(String),
    Setup {
        stage: &'static str,
        flags: u32,
        errors: Vec<SetupError>,
        /// The messages the library logged while the setup ran, in order:
        /// the text and the level (§6.7), as [`Device::messages`] gives them.
        messages: Vec<(String, u32)>,
    },
    VoltageCount {
        expected: usize,
        actual: usize,
    },
    StateCount {
        expected: usize,
        actual: usize,
    },
    ShortDestination,
    InvalidBias,
    InvalidTime,
    InvalidFrequency,
    InvalidTolerance,
    Evaluation(u32),
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOffset(name, offset) => write!(f, "invalid {name} at byte {offset}"),
            Self::InvalidNode(index) => write!(f, "node index {index} is out of range"),
            Self::MissingCallback(name) => write!(f, "missing OSDI callback {name}"),
            Self::UnknownParameter(name) => {
                write!(f, "unknown parameter or operating point variable {name}")
            }
            Self::InvalidParameter(name) => write!(f, "wrong scope, type or value for {name}"),
            Self::Access(name) => write!(f, "access returned null for {name}"),
            Self::Setup {
                stage,
                flags,
                errors,
                messages,
            } => {
                write!(
                    f,
                    "{stage} returned flags {flags:#x} and {} errors",
                    errors.len()
                )?;
                for (message, _) in messages {
                    write!(f, "; {}", message.trim_end_matches('\n'))?;
                }
                Ok(())
            }
            Self::VoltageCount { expected, actual } => {
                write!(f, "expected {expected} voltages, got {actual}")
            }
            Self::StateCount { expected, actual } => {
                write!(f, "expected {expected} state values, got {actual}")
            }
            Self::ShortDestination => write!(f, "load destination omits a mapped slot"),
            Self::InvalidBias => write!(f, "voltages must be finite"),
            Self::InvalidTime => write!(f, "simulation time must be finite and nonnegative"),
            Self::InvalidFrequency => write!(f, "frequency must be finite"),
            Self::InvalidTolerance => write!(f, "tolerances must be finite and nonnegative"),
            Self::Evaluation(flags) => write!(f, "eval returned flags {flags:#x}"),
        }
    }
}

impl std::error::Error for EvalError {}

/// Both components of a residual or Jacobian entry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Values {
    pub resistive: f64,
    pub reactive: f64,
}

/// Ordered names and values of the real simulation parameters supplied to
/// [`Device::setup_with`] (OSDI v0.3 §5.11).
#[derive(Clone, Debug, PartialEq)]
pub struct SimParams {
    names: Vec<CString>,
    values: Vec<f64>,
}

impl SimParams {
    /// A name containing a NUL byte is omitted along with its value because
    /// the interface represents names as C strings.
    pub fn new(params: &[(&str, f64)]) -> Self {
        let (names, values) = params
            .iter()
            .filter_map(|&(name, value)| Some((CString::new(name).ok()?, value)))
            .unzip();
        Self { names, values }
    }

    /// Whether no parameter is in the table.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    fn into_table(self) -> SimParamTable {
        let pointers = self
            .names
            .iter()
            .map(|name| name.as_ptr().cast_mut())
            .chain(std::iter::once(null_mut()))
            .collect();
        SimParamTable {
            params: self,
            pointers,
            strings: [null_mut()],
        }
    }
}

// Setup and eval reuse the same null-terminated name list. Its pointers
// refer to CString allocations owned by this device for the table's lifetime.
struct SimParamTable {
    params: SimParams,
    pointers: Vec<*mut c_char>,
    strings: [*mut c_char; 1],
}

impl SimParamTable {
    fn as_raw(&mut self) -> OsdiSimParas {
        OsdiSimParas {
            names: self.pointers.as_mut_ptr(),
            vals: self.params.values.as_mut_ptr(),
            names_str: self.strings.as_mut_ptr(),
            vals_str: null_mut(),
        }
    }
}

/// A model and one initialized instance. The descriptor borrows its library,
/// keeping the callbacks mapped for the life of the device.
pub struct Device<'lib> {
    pub(super) descriptor: Descriptor<'lib>,
    model: Vec<MaybeUninit<u128>>,
    instance: Vec<MaybeUninit<u128>>,
    sim_params: SimParamTable,
    collapsed: Vec<bool>,
    // One slot per independent unknown, then one for the fixed reference.
    mapping: Vec<usize>,
    unknowns: Vec<usize>,
    resist: Vec<f64>,
    react: Vec<f64>,
    // One double per state slot: what `eval` reads, and what it wrote.
    state: Vec<f64>,
    next_state: Vec<f64>,
    messages: Messages,
}

/// A successful evaluation. Another evaluation needs exclusive access to the
/// same device, so loads always refer to this solution.
pub struct Evaluation<'a, 'lib> {
    device: &'a mut Device<'lib>,
    solution: Vec<f64>,
    /// The flags `eval` returned (OSDI v0.3 §6.6): zero, `FINISH` or `STOP`
    /// after a `$finish` or `$stop` task the library let report, and `LIM`
    /// after a `$limit` callback reduced a change.
    flags: u32,
}

// §3 requires zero-filled, aligned storage. The callbacks may leave padding
// uninitialized. Keep a non-null, distinct address even for a zero-size model.
fn storage(bytes: u32) -> Vec<MaybeUninit<u128>> {
    vec![MaybeUninit::zeroed(); (bytes as usize).div_ceil(size_of::<u128>()).max(1)]
}

// The §4.1.1 callback slot is shared by all opens of the library, including
// raw callers with unrelated opaque handles. Only collect messages during
// this thread's setup or eval. Never interpret a foreign handle as Rust data.
type Messages = Vec<(String, u32)>;
thread_local! {
    static LOG: RefCell<Option<Messages>> = const { RefCell::new(None) };
}

fn with_log<T>(messages: &mut Messages, run: impl FnOnce() -> T) -> T {
    let previous = LOG.replace(Some(std::mem::take(messages)));
    let result = run();
    *messages = LOG.replace(previous).unwrap();
    result
}

pub(super) unsafe extern "C" fn record(_handle: *mut c_void, msg: *mut c_char, level: u32) {
    // SAFETY: §4.1 supplies a terminated string, allocated for the simulator
    // unless formatting failed. Copy it before releasing the allocation.
    unsafe {
        LOG.with_borrow_mut(|log| {
            if let Some(messages) = log {
                if messages.len() < 64 {
                    messages.push((CStr::from_ptr(msg).to_string_lossy().into_owned(), level));
                }
            }
        });
        if level & log::FMT_ERR == 0 {
            free(msg.cast());
        }
    }
}

fn setup_result(
    stage: &'static str,
    result: OsdiInitInfo,
    messages: &[(String, u32)],
) -> Result<(), EvalError> {
    let mut errors = Vec::new();
    if !result.errors.is_null() {
        // SAFETY: §5.7.3 transfers a calloc array of num_errors entries. Only
        // OUT_OF_BOUNDS identifies the parameter_id union field (§§5.9, 6.8).
        unsafe {
            for error in std::slice::from_raw_parts(result.errors, result.num_errors as usize) {
                errors.push(SetupError {
                    code: error.code,
                    parameter_id: match error.code {
                        init_error::OUT_OF_BOUNDS => Some(error.payload.parameter_id),
                        _ => None,
                    },
                });
            }
            free(result.errors.cast());
        }
    }
    if result.flags != 0 || result.num_errors != 0 {
        return Err(EvalError::Setup {
            stage,
            flags: result.flags,
            errors,
            messages: messages.to_vec(),
        });
    }
    Ok(())
}

// Supplement loader validation before any callbacks run. In particular no
// simulator-written pointer may overlap a mapping index or an eval output.
fn validate(descriptor: Descriptor<'_>) -> Result<(), EvalError> {
    #[derive(Clone, Copy)]
    enum Storage {
        Exclusive(Layout),
        OutputDouble,
    }

    let raw = descriptor.raw();
    let mut regions = Vec::new();
    let mut field = |name, offset: u32, count: u32, storage: Storage| {
        if count == 0 {
            return Ok(());
        }
        let (layout, shared) = match storage {
            Storage::Exclusive(layout) => (layout, false),
            Storage::OutputDouble => (Layout::new::<f64>(), true),
        };
        let end = u64::from(offset) + u64::from(count) * layout.size() as u64;
        if !(offset as usize).is_multiple_of(layout.align()) || end > u64::from(raw.instance_size) {
            return Err(EvalError::InvalidOffset(name, offset));
        }
        regions.push((offset, end as u32, name, shared));
        Ok(())
    };
    let pointer = Storage::Exclusive(Layout::new::<*mut f64>());
    field(
        "node_mapping_offset",
        raw.node_mapping_offset,
        raw.num_nodes,
        Storage::Exclusive(Layout::new::<u32>()),
    )?;
    field(
        "collapsed_offset",
        raw.collapsed_offset,
        raw.num_collapsible,
        Storage::Exclusive(Layout::new::<u8>()),
    )?;
    field(
        "jacobian_ptr_resist_offset",
        raw.jacobian_ptr_resist_offset,
        raw.num_jacobian_entries,
        pointer,
    )?;
    // The indices of the state slots (§5.1.19), which this writes as a
    // simulator does before any evaluation reads them.
    field(
        "state_idx_off",
        raw.state_idx_off,
        raw.num_states,
        Storage::Exclusive(Layout::new::<u32>()),
    )?;
    if raw.bound_step_offset != NO_OFFSET {
        field(
            "bound_step_offset",
            raw.bound_step_offset,
            1,
            Storage::OutputDouble,
        )?;
    }
    for node in descriptor.nodes() {
        let node = node.raw();
        for (name, offset) in [
            ("resist_residual_off", node.resist_residual_off),
            ("react_residual_off", node.react_residual_off),
            ("resist_limit_rhs_off", node.resist_limit_rhs_off),
            ("react_limit_rhs_off", node.react_limit_rhs_off),
        ] {
            if offset != NO_OFFSET {
                field(name, offset, 1, Storage::OutputDouble)?;
            }
        }
    }
    let index = |i| {
        if i < raw.num_nodes {
            Ok(())
        } else {
            Err(EvalError::InvalidNode(i))
        }
    };
    for pair in descriptor.collapsible() {
        index(pair.node_1)?;
        if pair.node_2 != u32::MAX {
            index(pair.node_2)?;
        }
    }
    for entry in descriptor.jacobian_entries() {
        index(entry.nodes.node_1)?;
        index(entry.nodes.node_2)?;
        if entry.react_ptr_off != NO_OFFSET || entry.flags & jacobian_entry::REACT != 0 {
            field("react_ptr_off", entry.react_ptr_off, 1, pointer)?;
        }
    }
    regions.sort_unstable();
    // A library may store identical eval outputs in the same double slot.
    // Coalesce exact output aliases before checking all remaining overlaps.
    regions.dedup_by(
        |(a_start, a_end, _, a_shared), (b_start, b_end, _, b_shared)| {
            *a_shared && *b_shared && a_start == b_start && a_end == b_end
        },
    );
    for pair in regions.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err(EvalError::InvalidOffset(pair[1].2, pair[1].0));
        }
    }
    Ok(())
}

impl<'lib> Device<'lib> {
    /// Initialize all terminals at `temperature` in kelvin. Supply model
    /// defaults and instance overrides by name or alias (§§3.1–3.3). This
    /// numeric interface accepts scalar reals and exact i32 values.
    ///
    /// The setup routines of the library run here, in the order of the
    /// interface: `setup_model`, then `setup_instance` with these values. A
    /// library compiled by `compactc::codegen` computes in `setup_instance`
    /// the values its `analog initial` blocks give, from the parameters as
    /// they stand after the overrides and from `temperature`, and every
    /// evaluation reads them. They are not computed again: a change of a
    /// parameter or of the temperature is a new `Device`.
    pub fn setup(
        descriptor: Descriptor<'lib>,
        temperature: f64,
        model: &[(&str, f64)],
        instance: &[(&str, f64)],
    ) -> Result<Self, EvalError> {
        Self::setup_with(descriptor, temperature, model, instance, &[])
    }

    /// [`Self::setup`] with the simulation parameters `sim_params` names, by
    /// name and value, as a simulator supplies them to `$simparam` (OSDI
    /// v0.3 §5.11): the setup routines and every `eval` are given the table.
    /// A `$simparam` without a default whose parameter is not in it fails the
    /// setup with the flag [`eval_ret::FATAL`] and a message that names it.
    pub fn setup_with(
        descriptor: Descriptor<'lib>,
        temperature: f64,
        model: &[(&str, f64)],
        instance: &[(&str, f64)],
        sim_params: &[(&str, f64)],
    ) -> Result<Self, EvalError> {
        validate(descriptor)?;
        let raw = descriptor.raw();
        let mut device = Device {
            descriptor,
            model: storage(raw.model_size),
            instance: storage(raw.instance_size),
            collapsed: Vec::new(),
            mapping: Vec::new(),
            unknowns: Vec::new(),
            resist: vec![0.0; raw.num_jacobian_entries as usize],
            react: vec![0.0; raw.num_jacobian_entries as usize],
            state: vec![0.0; raw.num_states as usize],
            next_state: vec![0.0; raw.num_states as usize],
            sim_params: SimParams::new(sim_params).into_table(),
            messages: Vec::new(),
        };
        for (scope, values) in [(param::KIND_MODEL, model), (param::KIND_INST, instance)] {
            for &(name, value) in values {
                device.access(name, scope, Some(value))?;
            }
        }
        let empty = OsdiInitInfo {
            flags: 0,
            num_errors: 0,
            errors: null_mut(),
        };
        let mut result = empty;
        let inst = device.instance_ptr();
        let model = device.model_ptr();
        let mut params = device.sim_params.as_raw();
        // SAFETY: §§3.2–3.3 receive the descriptor's zeroed, populated
        // buffers, valid simulator parameters and fresh outputs.
        // Only run instance setup after model setup has succeeded.
        // Only run instance setup after model setup has succeeded; the
        // messages each logged stay with the device, or with its error.
        let outcome = with_log(&mut device.messages, || unsafe {
            raw.setup_model.unwrap()(null_mut(), model, &mut params, &mut result);
            std::mem::replace(&mut result, empty)
        });
        setup_result("setup_model", outcome, &device.messages)?;
        let outcome = with_log(&mut device.messages, || unsafe {
            raw.setup_instance.unwrap()(
                null_mut(),
                inst,
                model,
                temperature,
                raw.num_terminals,
                &mut params,
                &mut result,
            );
            result
        });
        setup_result("setup_instance", outcome, &device.messages)?;
        device.connect();
        Ok(device)
    }

    fn model_ptr(&mut self) -> *mut c_void {
        self.model.as_mut_ptr().cast()
    }
    fn instance_ptr(&mut self) -> *mut c_void {
        self.instance.as_mut_ptr().cast()
    }

    fn access(&mut self, name: &str, scope: u32, value: Option<f64>) -> Result<f64, EvalError> {
        let (id, entry) = self
            .descriptor
            .param_opvar()
            .enumerate()
            .find(|(_, entry)| entry.names().any(|alias| alias == Some(name)))
            .ok_or_else(|| EvalError::UnknownParameter(name.into()))?;
        let integer = entry.ty() == param::TY_INT;
        let default = scope == param::KIND_MODEL && entry.kind() == param::KIND_INST;
        if !(entry.kind() == scope || default)
            || entry.array_len() != 0
            || !(integer || entry.ty() == param::TY_REAL)
            || value.is_some_and(|v| integer && f64::from(v as i32) != v)
        {
            return Err(EvalError::InvalidParameter(name.into()));
        }
        let mut flags = if value.is_some() {
            access_flag::SET
        } else {
            access_flag::READ
        };
        if scope == param::KIND_INST {
            flags |= access_flag::INSTANCE;
        }
        let inst = if scope == param::KIND_MODEL {
            null_mut()
        } else {
            self.instance_ptr()
        };
        // SAFETY: §§3.1, 5.3, 6.2–6.3. The table index, scope, scalar type
        // and intent match the requested storage. Opvars are read only after
        // eval. A non-null result points at the selected scalar.
        unsafe {
            let ptr =
                self.descriptor.raw().access.unwrap()(inst, self.model_ptr(), id as u32, flags);
            if ptr.is_null() {
                return Err(EvalError::Access(name.into()));
            }
            if let Some(value) = value {
                if integer {
                    ptr.cast::<i32>().write(value as i32);
                } else {
                    ptr.cast::<f64>().write(value);
                }
                Ok(value)
            } else if integer {
                Ok(f64::from(ptr.cast::<i32>().read()))
            } else {
                Ok(ptr.cast::<f64>().read())
            }
        }
    }

    /// Read a model parameter, including an instance parameter's default.
    pub fn model_parameter(&mut self, name: &str) -> Result<f64, EvalError> {
        self.access(name, param::KIND_MODEL, None)
    }

    /// Read an instance parameter, including a value inherited from the model.
    pub fn instance_parameter(&mut self, name: &str) -> Result<f64, EvalError> {
        self.access(name, param::KIND_INST, None)
    }

    /// The first 64 messages the recorder installed by [`super::Library::open`]
    /// receives for this device, each with its text and [`log`] level (§6.7).
    /// In libraries generated by [`crate::codegen`], a message task reports
    /// after two evaluations in a row at the same bias. `$fatal` reports at once.
    pub fn messages(&self) -> &[(String, u32)] {
        &self.messages
    }

    /// One flag per descriptor pair (§5.1.9).
    pub fn collapsed(&self) -> &[bool] {
        &self.collapsed
    }

    /// Descriptor indices of the independent unknowns, in bias vector
    /// order. Each collapsed group uses its first node. Ground is omitted.
    pub fn unknowns(&self) -> &[usize] {
        &self.unknowns
    }

    /// The effective voltage index, or `None` for a grounded or absent node.
    pub fn index(&self, node: usize) -> Option<usize> {
        self.mapping
            .get(node)
            .copied()
            .filter(|&i| i < self.unknowns.len())
    }

    fn read_double(&self, offset: u32) -> f64 {
        // SAFETY: validate checked these aligned double fields (§5.1.20,
        // §§5.4.4–5.4.5) within the zero-initialized instance.
        unsafe {
            self.instance
                .as_ptr()
                .byte_add(offset as usize)
                .cast::<f64>()
                .read()
        }
    }

    fn connect(&mut self) {
        let raw = self.descriptor.raw();
        let n = raw.num_nodes as usize;
        let mut groups: Vec<_> = (0..=n).collect();
        for (i, pair) in self.descriptor.collapsible().iter().enumerate() {
            // SAFETY: §5.1.9, one validated byte per pair after setup.
            let collapse = unsafe {
                self.instance
                    .as_ptr()
                    .cast::<u8>()
                    .add(raw.collapsed_offset as usize + i)
                    .read()
                    != 0
            };
            self.collapsed.push(collapse);
            if collapse {
                let first = groups[pair.node_1 as usize];
                let second = groups[if pair.node_2 == u32::MAX {
                    n
                } else {
                    pair.node_2 as usize
                }];
                for group in &mut groups {
                    if *group == first {
                        *group = second;
                    }
                }
            }
        }
        let mut slots = vec![None; n + 1];
        for (node, &group) in groups[..n].iter().enumerate() {
            if group != groups[n] && slots[group].is_none() {
                slots[group] = Some(self.unknowns.len());
                self.unknowns.push(node);
            }
        }
        self.mapping = groups[..n]
            .iter()
            .map(|&group| slots[group].unwrap_or(self.unknowns.len()))
            .collect();
        for (i, &slot) in self.mapping.iter().enumerate() {
            // SAFETY: §5.1.16, one validated u32 per node. Slots fit u32
            // since the number of unknowns cannot exceed num_nodes.
            unsafe {
                self.instance
                    .as_mut_ptr()
                    .byte_add(raw.node_mapping_offset as usize)
                    .cast::<u32>()
                    .add(i)
                    .write(slot as u32);
            }
        }
        // The state slots live at the index of each in the state vectors
        // (§5.1.19), which hold one double per slot.
        for (i, _) in self.state.iter().enumerate() {
            // SAFETY: §5.1.19, one validated u32 per state slot.
            unsafe {
                self.instance
                    .as_mut_ptr()
                    .byte_add(raw.state_idx_off as usize)
                    .cast::<u32>()
                    .add(i)
                    .write(i as u32);
            }
        }
    }

    /// Evaluate at the given bias, one voltage or branch current per [`Self::unknowns`] entry.
    /// Every evaluation also asks for the arguments of the noise sources
    /// (§6.5.5), so that [`Evaluation::noise_densities`] may follow it.
    ///
    /// Limiting is off (OSDI v0.3 §6.5.9): a `$limit` call gives the value
    /// of its access function. The model can still update internal state.
    pub fn evaluate(&mut self, bias: &[f64]) -> Result<Evaluation<'_, 'lib>, EvalError> {
        self.evaluate_as(bias, calc::ANALYSIS_DC | calc::ANALYSIS_STATIC, 0.0, None)
    }

    /// [`Self::evaluate`] as a transient analysis at time zero asks for it,
    /// where [`Self::evaluate`] asks as a DC operating point does: a model
    /// bounds the time step in a time-domain analysis alone.
    pub fn evaluate_transient(&mut self, bias: &[f64]) -> Result<Evaluation<'_, 'lib>, EvalError> {
        self.evaluate_transient_at(bias, 0.0)
    }

    /// Evaluate at the supplied finite, nonnegative transient time in seconds (OSDI v0.3 §5.10.2).
    pub fn evaluate_transient_at(
        &mut self,
        bias: &[f64],
        abstime: f64,
    ) -> Result<Evaluation<'_, 'lib>, EvalError> {
        if !abstime.is_finite() || abstime < 0.0 {
            return Err(EvalError::InvalidTime);
        }
        self.evaluate_as(bias, calc::ANALYSIS_TRAN, abstime, None)
    }

    /// [`Self::evaluate`] as the small-signal analysis that follows an
    /// operating point asks for it: an `idt` with an initial value has the
    /// equation of the integrator here, not that of its initial value.
    pub fn evaluate_small_signal(
        &mut self,
        bias: &[f64],
    ) -> Result<Evaluation<'_, 'lib>, EvalError> {
        let analysis = calc::ANALYSIS_DC | calc::ANALYSIS_AC | calc::ANALYSIS_STATIC;
        self.evaluate_as(bias, analysis, 0.0, None)
    }

    /// [`Self::evaluate`] with the `$limit` functions applied (OSDI v0.3
    /// §6.5.9): each call of the model gives its limiting function the value
    /// of its access function, the value its state slot holds and its
    /// arguments, and what the function returns is what the model is
    /// evaluated at. The value of this iteration goes into the state slot
    /// for the next one, as [`Self::state`] shows. With `init`, the
    /// functions are asked for an initial value instead (§6.5.10), as a
    /// simulator does for its first evaluation. A function the simulator
    /// did not install limits nothing (§4.2.2).
    ///
    /// A `$finish` or `$stop` the library let report is in the flags of the
    /// evaluation; so is a callback having reduced a change (§6.6.1), which
    /// [`Evaluation::limited`] tells, and which a simulator answers by
    /// iterating on.
    pub fn evaluate_limited(
        &mut self,
        bias: &[f64],
        init: bool,
    ) -> Result<Evaluation<'_, 'lib>, EvalError> {
        self.evaluate_as(
            bias,
            calc::ANALYSIS_DC | calc::ANALYSIS_STATIC,
            0.0,
            Some(init),
        )
    }

    fn evaluate_as(
        &mut self,
        bias: &[f64],
        analysis: u32,
        abstime: f64,
        limiting: Option<bool>,
    ) -> Result<Evaluation<'_, 'lib>, EvalError> {
        if bias.len() != self.unknowns.len() {
            return Err(EvalError::VoltageCount {
                expected: self.unknowns.len(),
                actual: bias.len(),
            });
        }
        if !bias.iter().all(|v| v.is_finite()) {
            return Err(EvalError::InvalidBias);
        }
        let mut solution = bias.to_vec();
        solution.push(0.0); // global reference
        let inst = self.instance_ptr();
        let model = self.model_ptr();
        // §5.10.4–5.10.5: internal state is independent of ENABLE_LIM.
        // Carry forward slots the model leaves unwritten this iteration.
        self.next_state.copy_from_slice(&self.state);
        let mut info = OsdiSimInfo {
            paras: self.sim_params.as_raw(),
            abstime,
            prev_solve: solution.as_mut_ptr(),
            prev_state: self.state.as_mut_ptr(),
            next_state: self.next_state.as_mut_ptr(),
            flags: calc::RESIST_RESIDUAL
                | calc::REACT_RESIDUAL
                | calc::RESIST_JACOBIAN
                | calc::REACT_JACOBIAN
                // The SPICE RHS loads need these even when limiting is disabled.
                | calc::RESIST_LIM_RHS
                | calc::REACT_LIM_RHS
                | calc::OP
                | calc::NOISE
                | analysis,
        };
        if let Some(init) = limiting {
            info.flags |= calc::ENABLE_LIM | if init { calc::INIT_LIM } else { 0 };
        }
        let flags = {
            let _guard = super::loader::LIM_SLOT.read().unwrap();
            // SAFETY: §§3.4, 5.10. The solution and state vectors cover all
            // mapped indices. The read lock prevents other opens of this
            // library from replacing a `$limit` callback during the call.
            with_log(&mut self.messages, || unsafe {
                self.descriptor.raw().eval.unwrap()(null_mut(), inst, model, &mut info)
            })
        };
        // A `$finish` or `$stop` the library let report (§6.6.3-§6.6.4) ends
        // the simulation, not this evaluation: its values stand, and the
        // flags say what the caller should do. With limiting on, `LIM` says
        // a callback reduced a change (§6.6.1), which the next iteration
        // sees through the state. Any other flag is a failure.
        let accepted =
            eval_ret::FINISH | eval_ret::STOP | if limiting.is_some() { eval_ret::LIM } else { 0 };
        if flags & !accepted != 0 {
            return Err(EvalError::Evaluation(flags));
        }
        // Commit only after a successful evaluation.
        std::mem::swap(&mut self.state, &mut self.next_state);
        Ok(Evaluation {
            device: self,
            solution,
            flags,
        })
    }

    /// Internal model state for the next evaluation (§5.10.4), initially
    /// zero. A limiting function reads its slot as the preceding iteration's
    /// value (§4.2). A stateless descriptor gives an empty slice.
    pub fn state(&self) -> &[f64] {
        &self.state
    }

    /// Replaces the value each state slot holds for the next evaluation: a
    /// simulator restoring the state of a time step it discarded (OSDI v0.3
    /// §5.10.4). The slice shall hold one value per slot.
    pub fn set_state(&mut self, state: &[f64]) -> Result<(), EvalError> {
        if state.len() != self.state.len() {
            return Err(EvalError::StateCount {
                expected: self.state.len(),
                actual: state.len(),
            });
        }
        self.state.copy_from_slice(state);
        Ok(())
    }
}

impl Evaluation<'_, '_> {
    /// The flags `eval` returned (OSDI v0.3 §6.6): the finish and stop bits,
    /// which generated libraries set when the corresponding tasks run on
    /// the first repeat of time and all local voltages and branch currents,
    /// and the limit bit, which [`Self::limited`] tells apart.
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// Whether a `$limit` callback reduced the change of an access function
    /// in this evaluation (OSDI v0.3 §6.6.1): the simulator must not let
    /// the solution converge here, and iterates on. Always false without
    /// [`Device::evaluate_limited`].
    pub fn limited(&self) -> bool {
        self.flags & eval_ret::LIM != 0
    }

    /// Internal state after this evaluation (§5.10.5), as [`Device::state`] gives it.
    pub fn state(&self) -> &[f64] {
        self.device.state()
    }
}

impl Evaluation<'_, '_> {
    /// Step bound in seconds at this bias (§5.1.20), absent for devices
    /// without `$bound_step`. The libraries [`crate::codegen`] writes store
    /// the smallest step of the calls that ran, and an infinite one where
    /// none did, which binds nothing.
    pub fn bound_step(&self) -> Option<f64> {
        let offset = self.device.descriptor.raw().bound_step_offset;
        (offset != NO_OFFSET).then(|| self.device.read_double(offset))
    }

    /// Read a scalar operating point variable calculated by this eval.
    pub fn opvar(&mut self, name: &str) -> Result<f64, EvalError> {
        self.device.access(name, param::KIND_OPVAR, None)
    }

    /// Values at the node offsets before collapsing rows (§§5.4.4–5.4.5).
    /// An absent component contributes zero.
    pub fn stored_residuals(&self) -> Vec<Values> {
        let read = |offset| {
            if offset == NO_OFFSET {
                0.0
            } else {
                self.device.read_double(offset)
            }
        };
        self.device
            .descriptor
            .nodes()
            .map(|node| Values {
                resistive: read(node.raw().resist_residual_off),
                reactive: read(node.raw().react_residual_off),
            })
            .collect()
    }

    /// The terms of the limiting right-hand side at the node offsets
    /// (OSDI v0.3 §5.4.6-§5.4.7), before collapsing rows: what `eval`
    /// stored under the limit flags of §6.5.7-§6.5.8, zero where a node has
    /// none, and zero everywhere where no callback limited, as without
    /// [`Device::evaluate_limited`].
    pub fn stored_limit_rhs(&self) -> Vec<Values> {
        let read = |offset| {
            if offset == NO_OFFSET {
                0.0
            } else {
                self.device.read_double(offset)
            }
        };
        self.device
            .descriptor
            .nodes()
            .map(|node| Values {
                resistive: read(node.raw().resist_limit_rhs_off),
                reactive: read(node.raw().react_limit_rhs_off),
            })
            .collect()
    }

    /// Add the terms of the limiting right-hand side alone (OSDI v0.3
    /// §3.8-§3.9), the resistive ones into `r` and the reactive ones into
    /// `q`, in independent unknown order with one slot for ground at the
    /// end, as [`Self::load_residuals`] adds the residuals. `load_spice_rhs`
    /// adds the same terms among its own.
    pub fn load_limit_rhs(&mut self, r: &mut [f64], q: &mut [f64]) -> Result<(), EvalError> {
        let raw = self.device.descriptor.raw();
        self.load_pair(
            r,
            q,
            (raw.load_limit_rhs_resist, "load_limit_rhs_resist"),
            (raw.load_limit_rhs_react, "load_limit_rhs_react"),
        )
    }

    /// Residuals assembled by the library, in independent unknown order.
    pub fn residuals(&mut self) -> Result<Vec<Values>, EvalError> {
        let mut r = vec![0.0; self.solution.len()];
        let mut q = vec![0.0; self.solution.len()];
        self.load_residuals(&mut r, &mut q)?;
        r.pop(); // drop the fixed reference row in both parts
        q.pop();
        Ok(r.into_iter()
            .zip(q)
            .map(|(resistive, reactive)| Values {
                resistive,
                reactive,
            })
            .collect())
    }

    /// Add both residuals into existing vectors in independent unknown order,
    /// with one additional slot at the end for ground.
    pub fn load_residuals(&mut self, r: &mut [f64], q: &mut [f64]) -> Result<(), EvalError> {
        let raw = self.device.descriptor.raw();
        self.load_pair(
            r,
            q,
            (raw.load_residual_resist, "load_residual_resist"),
            (raw.load_residual_react, "load_residual_react"),
        )
    }

    /// Runs a resistive and a reactive load of OSDI v0.3 §§3.6–3.9, each
    /// given with the name an error reports it by. Nothing is written unless
    /// both destinations are long enough and both callbacks are present.
    /// The callbacks shall be one such pair of this device's descriptor.
    fn load_pair(
        &mut self,
        r: &mut [f64],
        q: &mut [f64],
        (resist, resist_name): (Option<LoadResidualFn>, &'static str),
        (react, react_name): (Option<LoadResidualFn>, &'static str),
    ) -> Result<(), EvalError> {
        if r.len() < self.solution.len() || q.len() < self.solution.len() {
            return Err(EvalError::ShortDestination);
        }
        let resist = resist.ok_or(EvalError::MissingCallback(resist_name))?;
        let react = react.ok_or(EvalError::MissingCallback(react_name))?;
        // SAFETY: §§3.6–3.9 add to initialized arrays covering all mapped
        // slots including ground, after eval requested both residuals and
        // both limit terms.
        unsafe {
            resist(
                self.device.instance_ptr(),
                self.device.model_ptr(),
                r.as_mut_ptr(),
            );
            react(
                self.device.instance_ptr(),
                self.device.model_ptr(),
                q.as_mut_ptr(),
            );
        }
        Ok(())
    }

    /// Add the SPICE right-hand side in independent unknown order followed
    /// by ground. Supply `None` for DC or the transient integration factor.
    pub fn load_spice_rhs(&mut self, rhs: &mut [f64], alpha: Option<f64>) -> Result<(), EvalError> {
        if rhs.len() < self.solution.len() {
            return Err(EvalError::ShortDestination);
        }
        let raw = self.device.descriptor.raw();
        let inst = self.device.instance_ptr();
        let model = self.device.model_ptr();
        // SAFETY: §§3.10–3.11 receive the evaluated buffers (including
        // both limit RHS terms), the matching solution and an initialized
        // destination with all mapped slots.
        unsafe {
            match alpha {
                None => raw
                    .load_spice_rhs_dc
                    .ok_or(EvalError::MissingCallback("load_spice_rhs_dc"))?(
                    inst,
                    model,
                    rhs.as_mut_ptr(),
                    self.solution.as_ptr(),
                ),
                Some(alpha) => raw
                    .load_spice_rhs_tran
                    .ok_or(EvalError::MissingCallback("load_spice_rhs_tran"))?(
                    inst,
                    model,
                    rhs.as_mut_ptr(),
                    self.solution.as_ptr(),
                    alpha,
                ),
            }
        }
        Ok(())
    }

    /// The power spectral density each noise source of the device
    /// contributes at `freq` hertz, in the order of the descriptor's table,
    /// from the arguments this evaluation asked `eval` for (OSDI v0.3
    /// §3.5); `ln_noise_dens` of §3.5 is the natural logarithm of each. A
    /// device without a noise source gives an empty vector without calling
    /// the library.
    pub fn noise_densities(&mut self, freq: f64) -> Result<Vec<f64>, EvalError> {
        let raw = self.device.descriptor.raw();
        let count = raw.num_noise_src as usize;
        if count == 0 {
            return Ok(Vec::new());
        }
        if !freq.is_finite() {
            return Err(EvalError::InvalidFrequency);
        }
        let load = raw
            .load_noise
            .ok_or(EvalError::MissingCallback("load_noise"))?;
        let mut densities = vec![0.0; count];
        let mut logarithms = vec![0.0; count];
        // SAFETY: §3.5 sets every entry of two arrays of num_noise_src
        // doubles, given the frequency, after eval calculated the arguments.
        unsafe {
            load(
                self.device.instance_ptr(),
                self.device.model_ptr(),
                freq,
                densities.as_mut_ptr(),
                logarithms.as_mut_ptr(),
            );
        }
        Ok(densities)
    }

    // Each callback adds through pointers in the instance. Reconnect the
    // zeroed slots for each load, even when reloading at the same bias.
    fn prepare_matrix(&mut self) {
        let device = &mut self.device;
        device.resist.fill(0.0);
        device.react.fill(0.0);
        let raw = device.descriptor.raw();
        let base = device.instance.as_mut_ptr().cast::<u8>();
        for (i, entry) in device.descriptor.jacobian_entries().iter().enumerate() {
            // SAFETY: §§5.1.17, 5.5.2. validate checked pointer fields and
            // alignment. Both matrices have one slot per entry and remain
            // allocated and exclusively available through the load.
            unsafe {
                base.add(raw.jacobian_ptr_resist_offset as usize)
                    .cast::<*mut f64>()
                    .add(i)
                    .write(device.resist.as_mut_ptr().add(i));
                if entry.react_ptr_off != NO_OFFSET {
                    base.add(entry.react_ptr_off as usize)
                        .cast::<*mut f64>()
                        .write(device.react.as_mut_ptr().add(i));
                }
            }
        }
    }

    /// Entries in descriptor order, scaling the reactive part by `alpha`.
    pub fn jacobian_entries(&mut self, alpha: f64) -> Result<Vec<Values>, EvalError> {
        let raw = self.device.descriptor.raw();
        let resist = raw
            .load_jacobian_resist
            .ok_or(EvalError::MissingCallback("load_jacobian_resist"))?;
        let react = raw
            .load_jacobian_react
            .ok_or(EvalError::MissingCallback("load_jacobian_react"))?;
        self.prepare_matrix();
        // SAFETY: §§3.12–3.13 add to the two matrices just connected above.
        unsafe {
            resist(self.device.instance_ptr(), self.device.model_ptr());
            react(self.device.instance_ptr(), self.device.model_ptr(), alpha);
        }
        Ok(self
            .device
            .resist
            .iter()
            .zip(&self.device.react)
            .map(|(&resistive, &reactive)| Values {
                resistive,
                reactive,
            })
            .collect())
    }

    /// Combined transient entries in descriptor order (§3.14).
    pub fn transient_jacobian(&mut self, alpha: f64) -> Result<&[f64], EvalError> {
        let load = self
            .device
            .descriptor
            .raw()
            .load_jacobian_tran
            .ok_or(EvalError::MissingCallback("load_jacobian_tran"))?;
        self.prepare_matrix();
        // SAFETY: §3.14 adds to the resistive slots just connected above.
        unsafe {
            load(self.device.instance_ptr(), self.device.model_ptr(), alpha);
        }
        Ok(&self.device.resist)
    }

    /// Sum entries by (row, column) in independent unknown order. Entries
    /// touching ground drop out. Unlisted pairs have zero derivative.
    pub fn jacobian(&mut self) -> Result<BTreeMap<(usize, usize), Values>, EvalError> {
        let mut matrix = BTreeMap::new();
        let values = self.jacobian_entries(1.0)?;
        for (entry, value) in self.device.descriptor.jacobian_entries().iter().zip(values) {
            let nodes = entry.nodes;
            if let (Some(row), Some(col)) = (
                self.device.index(nodes.node_1 as usize),
                self.device.index(nodes.node_2 as usize),
            ) {
                let sum = matrix.entry((row, col)).or_insert(Values::default());
                sum.resistive += value.resistive;
                sum.reactive += value.reactive;
            }
        }
        Ok(matrix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abstime_drives_the_residual_jacobian_and_step_bound() {
        use crate::{codegen, osdi::Library, scratch::Scratch};

        let dir = Scratch::new("abstime-eval");
        let path = dir.path().join("clock.osdi");
        let source = r#"`include "disciplines.vams"
            module clock(p);
              inout p; electrical p;
              analog function real scale;
                input x; real x;
                scale = $abstime() * x;
              endfunction
              analog begin
                I(p) <+ $abstime + scale(V(p));
                $bound_step(1.0 + $abstime);
              end
            endmodule"#;
        codegen::compile_source("clock.va", source, &path, &codegen::Options::default()).unwrap();
        let library = Library::open(&path).unwrap();
        let mut device = Device::setup(library.descriptor(0).unwrap(), 300.0, &[], &[]).unwrap();
        let bias = [2.0];
        let check = |mut point: Evaluation<'_, '_>, t| {
            assert_eq!(point.residuals().unwrap()[0].resistive, 3.0 * t);
            assert_eq!(point.jacobian().unwrap()[&(0, 0)].resistive, t);
        };
        for time in [0.0, 0.125, 0.5] {
            let point = device.evaluate_transient_at(&bias, time).unwrap();
            assert_eq!(point.bound_step(), Some(1.0 + time));
            check(point, time);
        }
        check(device.evaluate_transient(&bias).unwrap(), 0.0);
        for analysis in [calc::ANALYSIS_DC, calc::ANALYSIS_AC, calc::ANALYSIS_NOISE] {
            // Supply a stale nonzero time to the generated OSDI callback.
            check(
                device.evaluate_as(&bias, analysis, 0.75, None).unwrap(),
                0.0,
            );
        }
        for invalid in [-1.0, f64::INFINITY, f64::NAN] {
            assert!(matches!(
                device.evaluate_transient_at(&bias, invalid),
                Err(EvalError::InvalidTime)
            ));
        }
    }

    #[test]
    fn sim_params_compare_and_format_by_content() {
        let entries = [("gmin", 1e-12), ("reltol", 0.001)];
        let left = SimParams::new(&entries);
        let right = SimParams::new(&entries);
        assert_eq!(left, right);
        assert_eq!(format!("{left:?}"), format!("{right:?}"));
    }

    #[test]
    fn a_cloned_sim_param_table_owns_its_names_after_the_original_is_dropped() {
        let cloned = {
            let original =
                SimParams::new(&[("gmin", 1e-12), ("bad\0name", 7.0), ("reltol", 0.001)]);
            original.clone()
        };
        let table = cloned.into_table();
        let names = &table.params.names;
        assert_eq!(names.len(), 2);
        assert_eq!(names[0].as_c_str(), c"gmin");
        assert_eq!(names[1].as_c_str(), c"reltol");
        assert_eq!(table.params.values, [1e-12, 0.001]);
        assert_eq!(
            table.pointers,
            [
                names[0].as_ptr().cast_mut(),
                names[1].as_ptr().cast_mut(),
                null_mut()
            ]
        );
    }
}

#[cfg(test)]
mod batch_tests;
