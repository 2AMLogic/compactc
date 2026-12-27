//! `compactc` — from-scratch mit rust verilog-a to osdi and batched simd compact-model compiler.
//!
//! The crate holds the stages of the compiler as they are built, in the order
//! a model passes through them. So far that is [`preproc`], which reads source
//! files, expands `include` directives, macros and conditional directives,
//! and maps every byte of the result back to the file, line and column it
//! came from; [`syntax`], which cuts that text into tokens and reads the
//! declarations of natures, disciplines and modules from it, with the analog
//! block of each module: its statements, its contributions to branches and
//! the expressions they hold, all with the source they were written in; and
//! [`sema`], which resolves every name of those declarations, types every
//! expression as real or integer, checks the parameters, the assignments,
//! the contributions and the intrinsic functions, and lowers each module to
//! a typed HIR; and [`ad`], which writes every contribution of a module as a
//! static expression and a charge over its branch signals, parameters and
//! temperature, in one expression DAG, and differentiates them into the node
//! Jacobian of the module.
//!
//! Beside the stages, [`osdi`] holds the OSDI v0.3 binary interface and an
//! in-process loader for device libraries compiled to it.

pub mod ad;
pub mod osdi;
pub mod preproc;
pub mod sema;
pub mod syntax;

#[cfg(test)]
#[path = "../tests/common/scratch.rs"]
mod scratch;
