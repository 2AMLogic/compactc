//! The OSDI v0.3 binary interface and an in-process loader for it.
//!
//! Specification: *OSDI: Open Source Device Interface, Specification, Working
//! Draft, Version 0.3*, SemiMod GmbH, July 27, 2022. Sections 2.1 (exported
//! symbols), 3 (routines), 4 (callbacks), 5 (data structures) and 6 (constants)
//! describe the interface; the declarations in [`abi`] cite the section each
//! item comes from and were written from that description.
//!
//! [`loader`] opens a compiled shared library in-process, applies the version
//! rule of §2.1 and hands out its device descriptors.

pub mod abi;
pub mod loader;

pub use abi::{access_flag, calc, eval_ret, init_error, jacobian_entry, log, param, symbol};
pub use abi::{
    AccessFn, EvalFn, LimFn, LoadJacobianAlphaFn, LoadJacobianResistFn, LoadNoiseFn,
    LoadResidualFn, LoadSpiceRhsDcFn, LoadSpiceRhsTranFn, OsdiDescriptor, OsdiInitError,
    OsdiInitErrorPayload, OsdiInitInfo, OsdiJacobianEntry, OsdiLimFunction, OsdiLogFn, OsdiNode,
    OsdiNodePair, OsdiNoiseSource, OsdiParamOpvar, OsdiSimInfo, OsdiSimParas, SetupInstanceFn,
    SetupModelFn, Version, NO_OFFSET, VERSION_MAJOR_CURR, VERSION_MINOR_CURR,
};
pub use loader::{Descriptor, DescriptorProblem, Library, LoadError, Node, ParamOpvar};
