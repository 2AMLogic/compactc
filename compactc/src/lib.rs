//! `compactc` — from-scratch mit rust verilog-a to osdi and batched simd compact-model compiler.
//!
//! What exists so far is [`osdi`]: the OSDI v0.3 binary interface and an
//! in-process loader for device libraries compiled to it. The rest follows the
//! workspace plan.

pub mod osdi;

#[cfg(test)]
mod tests {
    #[test]
    fn skeleton_builds() {
        assert_eq!(2 + 2, 4);
    }
}
