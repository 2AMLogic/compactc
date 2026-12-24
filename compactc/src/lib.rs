//! `compactc` — from-scratch mit rust verilog-a to osdi and batched simd compact-model compiler.
//!
//! The crate holds the stages of the compiler as they are built, in the order
//! a model passes through them. So far that is [`preproc`], which reads source
//! files, expands `include` directives and maps every byte of the result back
//! to the file, line and column it came from.

pub mod preproc;
