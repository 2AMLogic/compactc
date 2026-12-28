//! In-process loader for OSDI v0.3 shared libraries.
//!
//! [`Library::open`] loads a compiled device library, applies the version rule
//! of OSDI v0.3 §2.1 before anything else in the library is read, and
//! validates every descriptor it exports (§5.1). The descriptors are then
//! available as [`Descriptor`]s whose text and tables are borrowed from the
//! loaded library for as long as the [`Library`] lives.

use std::ffi::{c_char, c_void, CStr};
use std::fmt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use libloading::Library as DynamicLibrary;

use super::abi::{
    self, symbol, LimFn, OsdiDescriptor, OsdiJacobianEntry, OsdiLimFunction, OsdiLogFn, OsdiNode,
    OsdiNodePair, OsdiNoiseSource, OsdiParamOpvar, Version,
};

// Multiple opens of the same file can share a single §4.1.1 callback slot.
// Exclude writes to that slot while a device can call through it.
pub(super) static LOG_SLOT: std::sync::RwLock<()> = std::sync::RwLock::new(());
// The same holds for the §4.2.2 table of `$limit` functions: an
// installation excludes an evaluation that reads the table, and the other
// way round.
pub(super) static LIM_SLOT: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// A loaded OSDI device library.
///
/// The library stays mapped until this value is dropped, so nothing borrowed
/// from it may outlive it.
#[derive(Debug)]
pub struct Library {
    path: PathBuf,
    handle: DynamicLibrary,
    version: Version,
    descriptors: Vec<NonNull<OsdiDescriptor>>,
    lim_functions: Option<NonNull<[OsdiLimFunction]>>,
}

/// Why a shared library is not a usable OSDI v0.3 device library.
#[derive(Debug)]
pub enum LoadError {
    /// The file could not be loaded as a shared library.
    Open {
        /// The file.
        path: PathBuf,
        /// The loader's failure.
        source: libloading::Error,
    },
    /// A symbol every OSDI library exports (§2.1) is missing.
    MissingSymbol {
        /// The file.
        path: PathBuf,
        /// The name of the symbol.
        symbol: &'static str,
    },
    /// The library's OSDI version is not one this loader supports (§2.1).
    UnsupportedVersion {
        /// The file.
        path: PathBuf,
        /// The version the library declares.
        found: Version,
        /// The version this loader implements.
        supported: Version,
    },
    /// A descriptor does not describe a usable device (§5.1).
    InvalidDescriptor {
        /// The file.
        path: PathBuf,
        /// The descriptor's index in `OSDI_DESCRIPTORS`.
        index: usize,
        /// What is wrong with it.
        problem: DescriptorProblem,
    },
}

/// What makes a descriptor unusable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DescriptorProblem {
    /// `name` is null (§5.1.1).
    Name,
    /// `nodes` is null although `num_nodes` is not zero (§5.1.4).
    Nodes,
    /// `num_terminals` exceeds `num_nodes` (§5.1.3).
    Terminals,
    /// `jacobian_entries` is null although `num_jacobian_entries` is not zero
    /// (§5.1.6).
    JacobianEntries,
    /// `collapsible` is null although `num_collapsible` is not zero (§5.1.8).
    Collapsible,
    /// `noise_sources` is null although `num_noise_src` is not zero (§5.1.11).
    NoiseSources,
    /// `param_opvar` is null although there are operating point variables or
    /// parameters (§5.1.15).
    ParamOpvar,
    /// `num_params + num_opvars` does not fit a `u32` (§5.1.15).
    Count,
    /// An entry of `param_opvar` has a null `name` table (§5.3.1).
    ParamNames,
    /// An offset the descriptor's counts require is
    /// [`NO_OFFSET`](abi::NO_OFFSET); names which.
    MissingOffset(&'static str),
    /// The instance data is too small for an array the simulator writes into
    /// it, or for the bounded step `eval` writes (§5.1.9, §5.1.16-5.1.20).
    InstanceSize,
    /// A callback every descriptor provides is null; names which.
    Callback(&'static str),
}

impl fmt::Display for DescriptorProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name => write!(f, "its name is a null pointer"),
            Self::Nodes => write!(f, "its node list is a null pointer although it has nodes"),
            Self::Terminals => write!(f, "it has more terminals than nodes"),
            Self::JacobianEntries => {
                write!(f, "its Jacobian entry list is a null pointer although it has entries")
            }
            Self::Collapsible => write!(
                f,
                "its list of collapsible node pairs is a null pointer although it has pairs"
            ),
            Self::NoiseSources => {
                write!(f, "its noise source list is a null pointer although it has sources")
            }
            Self::ParamOpvar => write!(
                f,
                "its parameter list is a null pointer although it has parameters or operating point variables"
            ),
            Self::ParamNames => write!(
                f,
                "a parameter or operating point variable has a null pointer for its names"
            ),
            Self::MissingOffset(name) => {
                write!(f, "its {name} is unused (UINT32_MAX) although the device needs it")
            }
            Self::Count => write!(f, "its parameter and operating point counts overflow"),
            Self::InstanceSize => write!(
                f,
                "its instance data is too small for what the simulator and eval write into it"
            ),
            Self::Callback(name) => write!(f, "its {name} callback is null"),
        }
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => {
                write!(f, "cannot load {} as a shared library: {source}", path.display())
            }
            Self::MissingSymbol { path, symbol } => write!(
                f,
                "{} does not export {symbol}, which every OSDI library exports (OSDI v0.3 §2.1)",
                path.display()
            ),
            Self::UnsupportedVersion {
                path,
                found,
                supported,
            } => write!(
                f,
                "{} declares OSDI version {found} but this loader supports only version {supported}: \
                 below major version 1 the minor version must match exactly (OSDI v0.3 §2.1)",
                path.display()
            ),
            Self::InvalidDescriptor {
                path,
                index,
                problem,
            } => write!(
                f,
                "{}: descriptor {index} is invalid: {problem}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Open { source, .. } => Some(source),
            Self::MissingSymbol { .. }
            | Self::UnsupportedVersion { .. }
            | Self::InvalidDescriptor { .. } => None,
        }
    }
}

/// A device descriptor of a loaded [`Library`] (OSDI v0.3 §5.1), validated.
///
/// Its text and tables are borrowed from the library.
#[derive(Clone, Copy, Debug)]
pub struct Descriptor<'lib> {
    raw: &'lib OsdiDescriptor,
}

/// One unknown of a device (OSDI v0.3 §5.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node<'lib> {
    raw: &'lib OsdiNode,
}

/// The metadata of an operating point variable, an instance parameter or a
/// model parameter (OSDI v0.3 §5.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParamOpvar<'lib> {
    raw: &'lib OsdiParamOpvar,
}

/// One uncorrelated noise source of a device (OSDI v0.3 §5.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoiseSource<'lib> {
    raw: &'lib OsdiNoiseSource,
}

/// # Safety
///
/// `ptr` must be null, or address a NUL-terminated string that stays mapped
/// for `'lib`.
unsafe fn text<'lib>(ptr: *const c_char) -> Option<&'lib str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: the caller guarantees that the string is terminated and mapped.
    let bytes = unsafe { CStr::from_ptr(ptr) }.to_bytes();
    core::str::from_utf8(bytes).ok()
}

/// # Safety
///
/// `ptr` must be null (only allowed when `count` is zero) or address `count`
/// initialized elements that stay mapped for `'lib`.
unsafe fn table<'lib, T>(ptr: *const T, count: u32) -> &'lib [T] {
    if count == 0 {
        return &[];
    }
    // SAFETY: the caller guarantees `count` initialized elements behind `ptr`.
    unsafe { std::slice::from_raw_parts(ptr, count as usize) }
}

impl<'lib> Descriptor<'lib> {
    /// The descriptor as the ABI declares it: counts, offsets, sizes and
    /// callbacks.
    pub fn raw(&self) -> &'lib OsdiDescriptor {
        self.raw
    }

    /// The name of the Verilog-A module (§5.1.1); `None` when it is not UTF-8.
    pub fn name(&self) -> Option<&'lib str> {
        // SAFETY: the descriptor, and with it its name, belongs to the loaded library.
        unsafe { text(self.raw.name) }
    }

    /// The device's unknowns, the terminals first (§5.1.4).
    pub fn nodes(&self) -> impl ExactSizeIterator<Item = Node<'lib>> + use<'lib> {
        // SAFETY: `nodes` addresses `num_nodes` nodes of the loaded library.
        let nodes = unsafe { table(self.raw.nodes, self.raw.num_nodes) };
        nodes.iter().map(|raw| Node { raw })
    }

    /// The non-zero Jacobian entries, in the order the interface indexes them
    /// (§5.1.6).
    pub fn jacobian_entries(&self) -> &'lib [OsdiJacobianEntry] {
        // SAFETY: `jacobian_entries` addresses `num_jacobian_entries` entries of the loaded library.
        unsafe { table(self.raw.jacobian_entries, self.raw.num_jacobian_entries) }
    }

    /// The pairs of nodes that may be collapsed (§5.1.8).
    pub fn collapsible(&self) -> &'lib [OsdiNodePair] {
        // SAFETY: `collapsible` addresses `num_collapsible` pairs of the loaded library.
        unsafe { table(self.raw.collapsible, self.raw.num_collapsible) }
    }

    /// Parameters and operating point variables in the library's table
    /// order (§5.1.15). Use [`ParamOpvar::kind`] to determine each scope.
    pub fn param_opvar(&self) -> impl ExactSizeIterator<Item = ParamOpvar<'lib>> + use<'lib> {
        // SAFETY: `param_opvar` addresses the `num_params + num_opvars`
        // entries of the loaded library, which `validate` checked (§5.1.15).
        let params = unsafe { table(self.raw.param_opvar, param_count(self.raw)) };
        params.iter().map(|raw| ParamOpvar { raw })
    }

    /// The noise sources of the device, in the order `load_noise` writes
    /// their densities (§5.1.10-5.1.11).
    pub fn noise_sources(&self) -> impl ExactSizeIterator<Item = NoiseSource<'lib>> + use<'lib> {
        // SAFETY: `noise_sources` addresses the `num_noise_src` sources of
        // the loaded library, which `validate` checked (§5.1.11).
        let sources = unsafe { table(self.raw.noise_sources, self.raw.num_noise_src) };
        sources.iter().map(|raw| NoiseSource { raw })
    }
}

impl<'lib> NoiseSource<'lib> {
    /// The source as the ABI declares it.
    pub fn raw(&self) -> &'lib OsdiNoiseSource {
        self.raw
    }

    /// The name given in Verilog-A (§5.2.1): `None` when none was, or when
    /// it is not UTF-8.
    pub fn name(&self) -> Option<&str> {
        // SAFETY: the source, and with it its name, belongs to the loaded library.
        unsafe { text(self.raw.name) }
    }

    /// The nodes the source is connected to, by index in `nodes` (§5.2.2):
    /// the one with a positive contribution first.
    pub fn nodes(&self) -> OsdiNodePair {
        self.raw.nodes
    }
}

impl<'lib> Node<'lib> {
    /// The node as the ABI declares it.
    pub fn raw(&self) -> &'lib OsdiNode {
        self.raw
    }

    /// The node name, a net name for a potential (§5.4.1); `None` when it is
    /// not UTF-8.
    pub fn name(&self) -> Option<&str> {
        // SAFETY: the node, and with it its name, belongs to the loaded library.
        unsafe { text(self.raw.name) }
    }

    /// The units of the unknown (§5.4.2); `None` when absent or not UTF-8.
    pub fn units(&self) -> Option<&str> {
        // SAFETY: the node, and with it its units, belongs to the loaded library.
        unsafe { text(self.raw.units) }
    }

    /// The units of the node's residual (§5.4.3); `None` when absent or not
    /// UTF-8.
    pub fn residual_units(&self) -> Option<&str> {
        // SAFETY: the node, and with it its residual units, belongs to the loaded library.
        unsafe { text(self.raw.residual_units) }
    }
}

impl<'lib> ParamOpvar<'lib> {
    /// The entry as the ABI declares it.
    pub fn raw(&self) -> &'lib OsdiParamOpvar {
        self.raw
    }

    /// The canonical name followed by its aliases (§5.3.1); an entry is `None`
    /// when it is absent or not UTF-8.
    pub fn names(&self) -> impl ExactSizeIterator<Item = Option<&str>> + '_ {
        let count = if self.raw.name.is_null() {
            0
        } else {
            self.raw.num_alias.saturating_add(1)
        };
        // SAFETY: a non-null `name` addresses `1 + num_alias` names of the
        // loaded library.
        let names = unsafe { table(self.raw.name, count) };
        names.iter().map(|ptr| {
            // SAFETY: each name belongs to the loaded library.
            unsafe { text(*ptr) }
        })
    }

    /// The canonical name (§5.3.1); `None` when it is absent or not UTF-8.
    pub fn name(&self) -> Option<&str> {
        self.names().next().flatten()
    }

    /// The description attribute (§5.3.3); `None` when absent or not UTF-8.
    pub fn description(&self) -> Option<&str> {
        // SAFETY: the entry, and with it its description, belongs to the loaded library.
        unsafe { text(self.raw.description) }
    }

    /// The units attribute (§5.3.4); `None` when absent or not UTF-8.
    pub fn units(&self) -> Option<&str> {
        // SAFETY: the entry, and with it its units, belongs to the loaded library.
        unsafe { text(self.raw.units) }
    }

    /// Type and kind; see [`abi::param`] (§5.3.5).
    pub fn flags(&self) -> u32 {
        self.raw.flags
    }

    /// The basic type: one of the `TY_*` constants of [`abi::param`] (§6.2.1).
    pub fn ty(&self) -> u32 {
        self.raw.flags & abi::param::TY_MASK
    }

    /// The kind of object: one of the `KIND_*` constants of [`abi::param`]
    /// (§6.2.5).
    pub fn kind(&self) -> u32 {
        self.raw.flags & abi::param::KIND_MASK
    }

    /// The total length of the array, or 0 for a scalar (§5.3.6).
    pub fn array_len(&self) -> u32 {
        self.raw.len
    }
}

/// The number of entries of `param_opvar` (§5.1.15).
fn param_count(raw: &OsdiDescriptor) -> u32 {
    raw.num_params.saturating_add(raw.num_opvars)
}

/// Whether an entry of `param_opvar` lacks its table of names. Call only once
/// `param_opvar` is known to be non-null when it has entries.
fn null_names(raw: &OsdiDescriptor) -> bool {
    // SAFETY: `param_opvar` addresses `num_params + num_opvars` entries of the
    // loaded library (§5.1.15).
    let entries = unsafe { table(raw.param_opvar, param_count(raw)) };
    entries.iter().any(|entry| entry.name.is_null())
}

fn validate(raw: &OsdiDescriptor) -> Result<(), DescriptorProblem> {
    let listed = |count: u32, ptr: *const c_void| count == 0 || !ptr.is_null();
    let word = std::mem::size_of::<u32>() as u64;
    let instance = u64::from(raw.instance_size);
    // The parts of the instance data the simulator or `eval` write: each
    // offset, its length, and whether the device cannot do without it. A module
    // without `$bound_step` leaves that offset unused (§5.1.20), as does any
    // array with no elements.
    let regions = [
        (
            "node_mapping_offset",
            raw.node_mapping_offset,
            u64::from(raw.num_nodes) * word,
            raw.num_nodes != 0,
        ),
        (
            "jacobian_ptr_resist_offset",
            raw.jacobian_ptr_resist_offset,
            u64::from(raw.num_jacobian_entries) * std::mem::size_of::<*mut f64>() as u64,
            raw.num_jacobian_entries != 0,
        ),
        (
            "state_idx_off",
            raw.state_idx_off,
            u64::from(raw.num_states) * word,
            raw.num_states != 0,
        ),
        (
            "collapsed_offset",
            raw.collapsed_offset,
            u64::from(raw.num_collapsible),
            raw.num_collapsible != 0,
        ),
        (
            "bound_step_offset",
            raw.bound_step_offset,
            std::mem::size_of::<f64>() as u64,
            false,
        ),
    ];
    let missing = regions.iter().find_map(|&(name, offset, _, required)| {
        (required && offset == abi::NO_OFFSET).then_some(name)
    });
    let fits = regions.iter().all(|&(_, offset, len, _)| {
        let offset_in_data = u64::from(offset);
        offset == abi::NO_OFFSET || (offset_in_data <= instance && len <= instance - offset_in_data)
    });
    let problem = if raw.name.is_null() {
        DescriptorProblem::Name
    } else if !listed(raw.num_nodes, raw.nodes.cast()) {
        DescriptorProblem::Nodes
    } else if raw.num_terminals > raw.num_nodes {
        DescriptorProblem::Terminals
    } else if !listed(raw.num_jacobian_entries, raw.jacobian_entries.cast()) {
        DescriptorProblem::JacobianEntries
    } else if !listed(raw.num_collapsible, raw.collapsible.cast()) {
        DescriptorProblem::Collapsible
    } else if !listed(raw.num_noise_src, raw.noise_sources.cast()) {
        DescriptorProblem::NoiseSources
    } else if raw.num_params.checked_add(raw.num_opvars).is_none() {
        DescriptorProblem::Count
    } else if !listed(param_count(raw), raw.param_opvar.cast()) {
        DescriptorProblem::ParamOpvar
    } else if null_names(raw) {
        DescriptorProblem::ParamNames
    } else if let Some(name) = missing {
        DescriptorProblem::MissingOffset(name)
    } else if !fits {
        DescriptorProblem::InstanceSize
    } else {
        return match [
            ("access", raw.access.is_some()),
            ("setup_model", raw.setup_model.is_some()),
            ("setup_instance", raw.setup_instance.is_some()),
            ("eval", raw.eval.is_some()),
        ]
        .into_iter()
        .find_map(|(name, present)| (!present).then_some(name))
        {
            Some(name) => Err(DescriptorProblem::Callback(name)),
            None => Ok(()),
        };
    };
    Err(problem)
}

/// The address of the exported `symbol`, which §2.1 or §4.2 requires.
fn address(
    handle: &DynamicLibrary,
    path: &Path,
    symbol: &'static str,
) -> Result<NonNull<c_void>, LoadError> {
    optional_address(handle, symbol).ok_or_else(|| LoadError::MissingSymbol {
        path: path.to_path_buf(),
        symbol,
    })
}

/// The address of the exported `symbol`, or `None` when the library does not
/// export it.
fn optional_address(handle: &DynamicLibrary, symbol: &str) -> Option<NonNull<c_void>> {
    // SAFETY: only the address of an exported symbol is taken, as a pointer;
    // the library stays mapped in `handle`.
    let address = unsafe { handle.get::<*const c_void>(symbol.as_bytes()) }.ok()?;
    // The dereference yields the symbol's address as a `*const c_void`.
    NonNull::new((*address).cast_mut())
}

/// Reads the exported value `symbol` as a `T`.
///
/// # Safety
///
/// The library must export `symbol` as a `T`.
unsafe fn value<T: Copy>(
    handle: &DynamicLibrary,
    path: &Path,
    symbol: &'static str,
) -> Result<T, LoadError> {
    let address = address(handle, path, symbol)?;
    // SAFETY: the caller guarantees the symbol holds a `T`, which is read while
    // the library stays mapped.
    Ok(unsafe { address.as_ptr().cast::<T>().read() })
}

/// Reads the exported value `symbol` as a `T`, or `None` when the library does
/// not export it.
///
/// # Safety
///
/// The library must export `symbol` as a `T`, or not at all.
unsafe fn optional<T: Copy>(handle: &DynamicLibrary, symbol: &str) -> Option<T> {
    let address = optional_address(handle, symbol)?;
    // SAFETY: as for `value`.
    Some(unsafe { address.as_ptr().cast::<T>().read() })
}

/// What a library exports, as far as the loader is concerned.
struct Exports {
    version: Version,
    descriptors: Vec<NonNull<OsdiDescriptor>>,
    lim_functions: Option<NonNull<[OsdiLimFunction]>>,
}

/// Reads what a loaded library exports: its version first, and only if that is
/// supported its descriptors and its `$limit` table.
///
/// # Safety
///
/// `handle` must stay mapped for as long as the returned pointers are used.
unsafe fn read(handle: &DynamicLibrary, path: &Path) -> Result<Exports, LoadError> {
    // SAFETY: every symbol is read with the type its section of the
    // specification gives it, and only while `handle` keeps the library mapped.
    unsafe {
        let found = Version {
            major: value::<u32>(handle, path, symbol::VERSION_MAJOR)?,
            minor: value::<u32>(handle, path, symbol::VERSION_MINOR)?,
        };
        // The version decides whether the rest may be read at all (§2.1).
        let supported = Version::V0_3;
        if !found.is_supported_by(supported) {
            return Err(LoadError::UnsupportedVersion {
                path: path.to_path_buf(),
                found,
                supported,
            });
        }
        let count = value::<u32>(handle, path, symbol::NUM_DESCRIPTORS)?;
        // SAFETY: `OSDI_DESCRIPTORS` is the array of descriptors itself (§2.1).
        let table = address(handle, path, symbol::DESCRIPTORS)?
            .cast::<OsdiDescriptor>()
            .as_ptr();
        let descriptors = (0..count as usize)
            .map(|index| {
                let descriptor = &*table.add(index);
                validate(descriptor).map_err(|problem| LoadError::InvalidDescriptor {
                    path: path.to_path_buf(),
                    index,
                    problem,
                })?;
                Ok(NonNull::from(descriptor))
            })
            .collect::<Result<Vec<_>, LoadError>>()?;
        // §4.2.1: a library that does not export the length has no entries.
        let count = optional::<u32>(handle, symbol::LIM_TABLE_LEN).unwrap_or(0);
        let lim_functions = if count == 0 {
            None
        } else {
            // SAFETY: `OSDI_LIM_TABLE` is the array of entries itself (§4.2.2).
            let table = address(handle, path, symbol::LIM_TABLE)?
                .cast::<OsdiLimFunction>()
                .as_ptr();
            Some(NonNull::from(std::slice::from_raw_parts(
                table,
                count as usize,
            )))
        };
        Ok(Exports {
            version: found,
            descriptors,
            lim_functions,
        })
    }
}

impl Library {
    /// Loads the OSDI device library at `path`.
    ///
    /// The library must declare a version supported by [`Version::V0_3`]
    /// (§2.1) and every descriptor it exports must be valid (§5.1); otherwise
    /// nothing of it is handed out. Validation checks null pointers and the
    /// instance data offsets; it cannot check that the counts a library
    /// declares match the length of its tables.
    ///
    /// When the §4.1 log slot is present and empty, the loader installs the
    /// recorder used by [`super::Device::messages`].
    ///
    /// This is a safe wrapper over `dlopen`, which runs the file's
    /// initialisers before anything is checked: `path` must name a file the
    /// caller trusts to run as code.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, LoadError> {
        let path = path.as_ref();
        // SAFETY: loading a library runs whatever initialisation code it
        // carries; the caller chose the file and accepts that.
        let handle = unsafe { DynamicLibrary::new(path) }.map_err(|source| LoadError::Open {
            path: path.to_path_buf(),
            source,
        })?;
        // SAFETY: the pointers stay valid because `handle` is moved into the
        // `Library` and keeps the library mapped for exactly as long.
        let exports = unsafe { read(&handle, path)? };
        let library = Self {
            path: path.to_path_buf(),
            handle,
            version: exports.version,
            descriptors: exports.descriptors,
            lim_functions: exports.lim_functions,
        };
        library.install_log(super::eval::record, false);
        Ok(library)
    }

    /// The file the library was loaded from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The OSDI version the library declares (§2.1).
    pub fn version(&self) -> Version {
        self.version
    }

    /// How many device descriptors the library exports.
    pub fn len(&self) -> usize {
        self.descriptors.len()
    }

    /// Whether the library exports no device descriptor.
    pub fn is_empty(&self) -> bool {
        self.descriptors.is_empty()
    }

    /// The descriptor at `index`, in the order of `OSDI_DESCRIPTORS` (§2.1).
    pub fn descriptor(&self, index: usize) -> Option<Descriptor<'_>> {
        let pointer = *self.descriptors.get(index)?;
        // SAFETY: the pointer was validated at load and stays mapped while
        // `self` lives.
        Some(Descriptor {
            raw: unsafe { pointer.as_ref() },
        })
    }

    /// Every descriptor, in the order of `OSDI_DESCRIPTORS` (§2.1).
    pub fn descriptors(&self) -> impl ExactSizeIterator<Item = Descriptor<'_>> + '_ {
        (0..self.len()).map(|index| self.descriptor(index).expect("index below len"))
    }

    /// The library's built-in `$limit` functions, in the order of
    /// `OSDI_LIM_TABLE` (§4.2.2); empty when it uses none.
    ///
    /// Their `func_ptr` fields are what the simulator writes, with
    /// [`Self::set_limit_function`]: null until then.
    pub fn lim_functions(&self) -> &[OsdiLimFunction] {
        // SAFETY: the table stays mapped while `self` lives.
        self.lim_functions.map_or(&[], |pointer| unsafe {
            // SAFETY: the table stays mapped while `self` lives.
            pointer.as_ref()
        })
    }

    /// Installs `function` as the implementation of the built-in `$limit`
    /// function the library names `name` (§4.2.2, §5.12.3): what a
    /// simulator does when it loads a library, before any evaluation that
    /// applies `$limit` (OSDI v0.3 §6.5.9). Every entry of the table whose
    /// name is `name` gets it, whatever the number of its arguments: the
    /// caller checks that, as §5.12.2 asks it to.
    ///
    /// A library loaded and never given a function keeps a null pointer
    /// there, and its `$limit` calls give the value of their access
    /// function unchanged (§4.2.2).
    ///
    /// Returns `false` when the library uses no such function, and writes
    /// nothing.
    pub fn set_limit_function(&self, name: &str, function: LimFn) -> bool {
        let _guard = LIM_SLOT.write().unwrap();
        let Some(table) = self.lim_functions else {
            return false;
        };
        let entries: Vec<usize> = self
            .lim_functions()
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                // SAFETY: `name` is a string of the library, terminated as
                // §5.12.1 gives it; it stays mapped while `self` lives.
                !entry.name.is_null()
                    && unsafe { CStr::from_ptr(entry.name) }.to_bytes() == name.as_bytes()
            })
            .map(|(index, _)| index)
            .collect();
        let table = table.cast::<OsdiLimFunction>().as_ptr();
        for entry in &entries {
            // SAFETY: the table holds as many entries as this iteration read
            // (§4.2.2) and stays mapped while `self` lives; its `func_ptr` is
            // what the simulator writes (§5.12.3), here under the lock that
            // excludes every evaluation reading it.
            unsafe {
                std::ptr::addr_of_mut!((*table.add(*entry)).func_ptr).write(Some(function));
            }
        }
        !entries.is_empty()
    }

    /// Installs `log` as the library's `osdi_log` callback (§4.1), through
    /// which the library reports the messages its Verilog-A code emits.
    ///
    /// This replaces the default recorder for all opens of the same library.
    /// The callback must treat evaluator handles as opaque and must not
    /// reenter the loader while the slot is in use.
    ///
    /// Returns `false` when the library does not export the callback, which it
    /// may when its code emits no messages (§4).
    pub fn set_log_callback(&self, log: OsdiLogFn) -> bool {
        self.install_log(log, true)
    }

    fn install_log(&self, log: OsdiLogFn, replace: bool) -> bool {
        let _guard = LOG_SLOT.write().unwrap();
        // SAFETY: `osdi_log` is a function pointer slot of the library's own
        // making (§4.1.1); writing a function into it is its purpose.
        let Ok(slot) = (unsafe {
            self.handle
                .get::<*mut Option<OsdiLogFn>>(symbol::LOG.as_bytes())
        }) else {
            return false;
        };
        // SAFETY: as above; the slot is written only while `self` keeps the
        // library mapped.
        unsafe {
            if replace || (**slot).is_none() {
                **slot = Some(log);
            }
        }
        true
    }
}
