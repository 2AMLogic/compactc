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
and parses the declarations of natures, disciplines and modules, with the
analog block of each module, all keeping the source they were written in.
What is parsed of the declarations are attributes, ports, internal nodes,
parameters with their ranges and exclusions, `integer` and `real` variables,
and named branches. What is parsed of the analog block are `analog` and
`analog initial`, each with one statement or a `begin ... end` block; named
and nested blocks, with the variables a named block declares; `if`, `else if`
and `else`; `case` with `default`; assignments to variables; and
contributions `I(a, b) <+ expr;` and `V(a, b) <+ expr;` to a named branch, to
a net and the ground, or from one net to another. The expressions they hold
take the operators, the mathematical functions, the analog operators such as
`ddt` and `limexp`, and the system functions such as `$vt` and
`$param_given`. Which name stands for a parameter, a variable, a branch or an
access function is not decided at this stage. Loops, event controls, indirect
contributions, system tasks, arrays and `analog function` declarations are
reported as unsupported and kept in the tree. Both stages are written from
the published Accellera Verilog-AMS Language Reference Manual and cite its
clauses.

`compactc::syntax::parse` returns the declarations and the diagnostics of one
parse together: a malformed declaration or statement is reported where it
stands, and the parser goes on to read what follows it. An expression that
nests deeper than 128 levels, or holds more than 512 binary operators, and a
statement that nests deeper than 128 levels, are reported and left unread,
and nothing in the text makes a parse panic or loop. A directive the
preprocessor does not interpret, such as `timescale`, stays in the text and
is reported there. The tests of the syntax stage feed it the include stage
alone, and parse the nature and discipline header bundled with compactc from
a form of it the test frees of directives itself. The models under
`tests/fixtures/analog`, written for these tests, pass through both stages
with no diagnostic.

`compactc::sema` takes the declarations of a parse and resolves every name in
them: the access functions, `ddt_nature` and `idt_nature` of the natures,
including those a derived nature takes from the nature it is derived from;
the natures a discipline binds to its potential and to its flow; the ports,
nets and grounds of a module, with their discipline and direction; its named
and port branches; its parameters, with their defaults evaluated and checked
against their ranges and exclusions; and the variables of the module and of
its named blocks. It types every expression as real or integer, with an
explicit node for each conversion it inserts, and checks the assignments, the
contributions, the case statements and the calls of the mathematical
functions, the analog operators `ddt`, `idt`, `limexp`, `absdelay`,
`transition`, `slew`, `ddx` and `last_crossing`, and the system functions
`$vt` and `$param_given`. It then lowers each module to a typed HIR. An access
function applied to a net names the branch from that net to the ground, and
applied to two nets the branch between them; whichever way round the branch
is written, the HIR holds the one branch, and the accesses differ in
orientation alone, so that `V(p, n)` and `I(n, p) <+` meet on one branch with
opposite orientations. A named branch stays a branch of its own, so that two
named branches over the same terminals, such as the junction and the
capacitance of the diode, remain distinguishable. What cannot be resolved or
typed is reported where it stands, with the file, line and column, and left
out of the HIR; the other analog operators, the initial values of
declarations and a statement the parser could not read are reported the same
way. The models under `tests/fixtures/analog` pass through all three stages
with no diagnostic.

`compactc::ad` takes a module of that HIR and writes every contribution of its
analog block as a static expression plus the time derivative of a charge, over
the branch signals the model reads, its parameters, the circuit temperature
and `$vt`, in one expression DAG where equivalent subexpressions are one node
and nothing gives way to an algebraic identity. `c * ddt(v)` becomes the
charge `c * v`, as a parameter passes through `ddt`; a `ddt` multiplied or
divided by anything that depends on the bias, a `ddt` of a `ddt`, and a
`ddt` under a condition that depends on the bias are reported where they stand
and never moved into a charge. Variables follow their assignments through
`if`, `else if`, `else` and `case`, each merged into a selection over the
values of the two paths, and a selection evaluates the one alternative it
chooses and nothing of the other, so the `sqrt` the diode evaluates below its
built-in potential is not evaluated above it. `analog initial`, `casex` and
`casez`, the analog operators other than `ddt` and `limexp`, the integer
operators, a branch contributed to on both of its sides and a contributed
signal read back are reported the same way. The tests under `tests/ad.rs`
lower the models of `tests/fixtures/analog` and evaluate their DAGs at biases
on both sides of the diode's barrier against values the test computes on its
own.

`Lowered::differentiate` takes that DAG and adds the derivative of every
contribution with respect to every branch potential it reads, by the chain
rule over each node and in the same DAG, so a derivative shares its
subexpressions with the expressions it came from: `d(exp(x))/dx` is the node
of `exp(x)` itself. The derivative of a selection is the selection of the two
alternatives' derivatives over the same condition, so it gives the derivative
of the arm that runs and never evaluates the other, whatever its domain, and
the stamp is the same structure at every bias. It then gathers the node
Jacobian: a flow contributed to a branch leaves the node the branch starts
from and enters the one it ends at, and a branch potential is the difference
of two node voltages, so for `I(p, n) = g * V(p, n)` the stamp is
`[[g, -g], [-g, g]]` in `(p, n)` order, with the ground neither a row nor a
column. The entries hold the derivative of the static part and of the charge,
the resistive and the reactive Jacobian, and what every branch meeting two
nodes contributes to a pair adds. A contribution to the potential of a branch,
which is a branch equation over its flow, and a contribution reading the flow
of a branch, whose unknown is a branch current, are reported where they stand
rather than stamped. The tests under `tests/ad.rs` check every entry of the
stamp against closed forms, against a dual-number oracle written from the
formulas of the models at seeded random biases to within 1e-11, and against a
fourth-order central difference of the residuals.
