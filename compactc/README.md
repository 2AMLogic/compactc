# compactc

A from-scratch, MIT-licensed Rust compiler for Verilog-A semiconductor compact device models, targeting both the Open Simulator Device Interface (OSDI) ABI and in-process batched SIMD evaluation kernels.

See the [workspace README](../README.md) for the architecture and plan.

## OSDI v0.3

`compactc::osdi` holds the OSDI v0.3 binary interface, written from the
published specification: the exported symbols and version rule (§2.1), the
callback signatures (§3, §4) and the data structures and constants (§5, §6),
each citing its section. `compactc::osdi::Library::open` loads a device
library compiled to that interface in-process; it applies the version rule
before reading anything else and validates every descriptor before handing it
out.

The tests compile a synthetic device, `tests/fixtures/synthetic.rs`, from these
same declarations with `rustc` and a C linker, drive it through every routine
in-process (`tests/osdi_loader.rs`), and, when an `ngspice` binary is on
`PATH` or named by `NGSPICE_BIN`, load it into that simulator with `pre_osdi`
and compare operating point, AC and transient results with closed forms
(`tests/ngspice_layout.rs`). ngspice is run as an external black box: the
simulator is the oracle for the layouts and sign conventions the specification
leaves open, and the test records which ones it accepted.
