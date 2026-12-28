//! The OSDI v0.3 binary interface and in-process device evaluation.
//!
//! Specification: *OSDI: Open Source Device Interface, Specification, Working
//! Draft, Version 0.3*, SemiMod GmbH, July 27, 2022. Sections 2.1 (exported
//! symbols), 3 (routines), 4 (callbacks), 5 (data structures) and 6 (constants)
//! describe the interface; the declarations in [`abi`] cite the section each
//! item comes from and were written from that description.
//!
//! [`loader`] opens a compiled shared library in-process, applies the version
//! rule of §2.1 and hands out its device descriptors. [`Device::setup`] turns
//! a descriptor and parameter values into a device ready for [`Device::evaluate`]
//! or [`Device::check_jacobian`]. [`Descriptor::noise_sources`] lists the
//! noise sources of a device (§5.2), and at a bias [`Evaluation::noise_densities`]
//! reads the density of each at a frequency through `load_noise` (§3.5).
//! [`Library::lim_functions`] lists the built-in `$limit` functions a library
//! uses (§4.2.2), [`Library::set_limit_function`] installs the callback of
//! one as a simulator does at load time, and [`Device::evaluate_limited`]
//! evaluates with them applied, keeping the state of §5.1.18 from one
//! evaluation to the next.
//!
//! This example uses a trusted two-terminal device with two independent voltages.
//!
//! ```no_run
//! use compactc::osdi::{Device, Library, Tolerance};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let library = Library::open("rc.osdi")?;
//! let descriptor = library.descriptor(0).expect("one RC model");
//! let mut device = Device::setup(descriptor, 300.15, &[("c", 3e-6)], &[])?;
//! let bias = [1.0, 0.0];
//! let mut point = device.evaluate(&bias)?;
//! let current = point.residuals()?[0].resistive;
//! let capacitance = point.jacobian()?[&(0, 0)].reactive;
//! let check = device.check_jacobian(&bias, Tolerance::default())?;
//! assert!(check.passed(), "{check:?}");
//! # Ok(())
//! # }
//! ```

pub mod abi;
mod check;
mod eval;
pub mod loader;

pub use check::{Check, Discrepancy, Finding, Part, Tolerance};
pub use eval::{Device, EvalError, Evaluation, SetupError, SimParams, Values};

pub use abi::{access_flag, calc, eval_ret, init_error, jacobian_entry, log, param, symbol};
pub use abi::{
    AccessFn, EvalFn, LimFn, LimFn1, LimitCallback, LoadJacobianAlphaFn, LoadJacobianResistFn,
    LoadNoiseFn, LoadResidualFn, LoadSpiceRhsDcFn, LoadSpiceRhsTranFn, OsdiDescriptor,
    OsdiInitError, OsdiInitErrorPayload, OsdiInitInfo, OsdiJacobianEntry, OsdiLimFunction,
    OsdiLogFn, OsdiNode, OsdiNodePair, OsdiNoiseSource, OsdiParamOpvar, OsdiSimInfo, OsdiSimParas,
    SetupInstanceFn, SetupModelFn, Version, NO_OFFSET, VERSION_MAJOR_CURR, VERSION_MINOR_CURR,
};
pub use loader::{
    Descriptor, DescriptorProblem, Library, LoadError, Node, NoiseSource, ParamOpvar,
};
