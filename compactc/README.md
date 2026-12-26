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

For a trusted, stateless v0.3 device, `Device::setup` takes a descriptor,
temperature in kelvin, and scalar numeric model and instance parameters
by name or alias.
Pass one voltage per `Device::unknowns()` entry to `evaluate`. A collapsed
group shares one voltage and the global reference is fixed at zero.
`Evaluation::residuals` and `Evaluation::jacobian` use that same order.
`Evaluation::bound_step` reads the step bound for that bias, when present.
`Device::check_jacobian` compares every pair, including absent entries,
against finite differences at two step sizes. It retries at a larger scale
when residual rounding obscures the tolerance. An inconclusive result,
including unresolved rounding or disagreement between one-sided slopes,
fails the check.

The tests compile a synthetic device, `tests/fixtures/synthetic.rs`, from these
same declarations with `rustc` and a C linker, evaluate it in-process
(`tests/osdi_loader.rs`), and, when an `ngspice` binary is on
`PATH` or named by `NGSPICE_BIN`, load it into that simulator with `pre_osdi`
and compare operating point, AC and transient results with closed forms
(`tests/ngspice_layout.rs`). The SPICE right-hand side alone cannot establish
the sign of a stored current. Set `OPENVAF_BIN` to a v0.3 compiler and run
`cargo test -p compactc --test osdi_loader an_external_v03 -- --nocapture`
to check the stored current and charge, their positive voltage derivatives
(OSDI §2.4), and the finite differences on an independent nonlinear RC.
The test skips with a message when the variable is unset or the compiler
emits a different OSDI version.

## Verilog-A front end

`compactc::preproc` reads the source files, expands `include` directives,
macros and the conditional directives that select what reaches the output,
and maps every byte of the result back to the file, line and column it came
from. `compactc::syntax` takes that text from there: it cuts it into tokens
and parses the declarations of natures, disciplines and modules, each keeping
the source it was written in. What is parsed are attributes, ports, internal
nodes, parameters with their ranges and exclusions, `integer` and `real`
variables, and named branches; the analog behavior of a module is not parsed
yet. Both stages are written from the published Accellera Verilog-AMS
Language Reference Manual and cite its clauses.

`compactc::syntax::parse` returns the declarations and the diagnostics of one
parse together: a malformed declaration is reported where it stands, and the
parser goes on to read what follows it. A directive the preprocessor does not
interpret, such as `timescale`, stays in the text and is reported there. The
tests of the syntax stage feed it the include stage alone, and parse the
nature and discipline header bundled with compactc from a form of it the test
frees of directives itself.
