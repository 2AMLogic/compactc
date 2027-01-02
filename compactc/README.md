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
Pass one voltage or branch current per `Device::unknowns()` entry to
`evaluate`. A collapsed group shares one voltage and the global reference is fixed at zero.
`Evaluation::residuals` and `Evaluation::jacobian` use that same order.
`Evaluation::bound_step` reads the step bound, when present, which a
transient evaluation (`Device::evaluate_transient`) sets.
`Device::setup_with` gives the setup routines and every `eval` a table of
simulation parameters by name and value, as a simulator supplies them to
`$simparam` (§5.11). `Device::messages` records up to 64 messages with the
level `osdi_log` was given (§6.7), and `Evaluation::flags` tells of a
`$finish` or `$stop` the library let report.
`Device::evaluate` runs with limiting off (§6.5.9): a `$limit` call gives
the value of its access function. Every evaluation supplies the model's
state buffers and carries unwritten slots forward on success.
`Library::set_limit_function` matches the name and argument count of a
built-in `$limit` function (§5.12.2). Install `LimitCallback::One` for
`fetlim` and `LimitCallback::Two` for `pnjlim`. `Library::lim_functions`
returns a snapshot of the table. `Device::evaluate_limited` applies the
installed functions. Each call supplies the access value, the previous
state and the function arguments. The model evaluates at the returned
value. The slot keeps the value of this iteration for the
next one (`Device::state`, `Device::set_state`, `Evaluation::state`),
`Evaluation::limited` tells that a callback reduced a change (§6.6.1), and
`Evaluation::stored_limit_rhs`, `Evaluation::load_limit_rhs` and
`Evaluation::load_spice_rhs` read the terms of the limiting right-hand side
of §2.4. The callback is given the value of the current iteration before
the stored one, the order the code generation section measures.
`Descriptor::noise_sources` lists the noise sources of a device (§5.2), by
name and pair of nodes, and `Evaluation::noise_densities` gives the power
spectral density of each at a frequency, through `load_noise` (§3.5), in
that order; every evaluation asks `eval` for what the noise needs (§6.5.5).
`Device::check_jacobian` compares every pair, including absent entries,
against finite differences at two step sizes. It retries at a larger scale
when residual rounding obscures the tolerance. An inconclusive result,
including unresolved rounding or disagreement between one-sided slopes,
fails the check. Every evaluation of the check reads the internal state the
device holds on entry, which the device holds again on return.

The tests compile a synthetic device, `tests/fixtures/synthetic.rs`, from these
same declarations with `rustc` and a C linker, evaluate it in-process
(`tests/osdi_loader.rs`), and, when an `ngspice` binary is on
`PATH` or named by `NGSPICE_BIN`, load it into that simulator with `pre_osdi`
and compare operating point, AC and transient results with closed forms
(`tests/ngspice_layout.rs`). `tests/ngspice_noise.rs` compiles a resistor
with its thermal noise and compares the `onoise_spectrum` ngspice gives it
with the one it gives its built-in resistor, and compiles a resistor whose
noise is written in a `noise_table` and a `noise_table_log` and compares the
spectrum with the one the test interpolates by hand. `tests/ngspice_mosfet.rs`
compiles the four-terminal MOSFET `tests/fixtures/osdi/mosfet.va` and
compares its drain current in DC, its terminal currents in AC and the output
of a CMOS inverter in transient with those of the built-in level 1 MOSFET on
the same decks. `tests/ngspice_primitives.rs`
compiles the resistor, capacitor and diode fixtures and holds their node
voltages and source current to 1e-9 V and 1e-9 A of the built-in primitives in
a DC sweep, AC and a transient; its module documentation records the circuit,
the solver settings, the sweeps and how the two diodes are matched. The SPICE
right-hand side alone cannot establish the sign of a stored current. Set `OPENVAF_BIN` to a v0.3 compiler and run
`cargo test -p compactc --test osdi_loader an_external_v03 -- --nocapture`
to check the stored current and charge, their positive voltage derivatives
(OSDI §2.4), and the finite differences on an independent nonlinear RC.
The test skips with a message when the variable is unset or the compiler
emits a different OSDI version.

## Command line

```console
cargo run -p compactc -- model.va -o model.osdi
compactc model.va -I include -D NAME=VALUE --cc clang -o model.osdi
compactc model.va --emit-c -o model.c     # C text only; no C compiler is run
compactc info model.osdi                  # what a library holds, as JSON
```

`compactc --help` lists every option. Without `-o` a library is written beside
the model as `model.osdi`, and `--emit-c` writes to standard output.
`__VAMS_ENABLE__` and `__VAMS_COMPACT_MODELING__` are always predefined:
there is no option to turn them off, `` `undef `` has no effect on them, and
`-D` refuses them as reserved names. Compact models such as the CMC ones use
the second to select type="instance" attributes, `aliasparam`, `$param_given`
and `$simparam`. VAMS-2023 10.5 defines it only for a simulator that supports
all the compact modeling extensions; compactc supports a subset (see
[Verilog-A front end](#verilog-a-front-end)) and defines it regardless, so a
branch that needs a missing extension is reported as an error rather than
replaced by the generic one.

`-D NAME` without `=VALUE` defines `NAME` with an empty text, and errors in the
text of such a macro are located in `<command-line>`, one line per `-D`.
Diagnostics go to standard error. A failed run leaves an existing output file
as it was.

| Exit code | Meaning |
|---|---|
| 0 | success |
| 1 | error in the source, including a missing or unreadable `` `include `` |
| 2 | usage error |
| 3 | the C compiler is missing, fails or writes no library |
| 4 | unreadable input (model or library) or unwritable output |
| 5 | `info` cannot load the file as an OSDI v0.3 library |

`compactc info` lists each module's terminals, parameters (with kind, type,
units, description and default) and noise sources (name and node pair; a
`null` node is ground). The interface carries no defaults, so they are read by
setting up a device with no overrides at **300.15 K**, or at
`--temperature <KELVIN>`. A default that cannot be read is `null` with the
reason in `default_error`; when the setup itself fails, `setup_error` says
why. A non-finite default is a string such as `"inf"`. The setup gives no
simulation parameters, so a default that reads `$simparam` is shown with its
fallback, which a simulator may replace; where such a read has no fallback,
the setup fails, `setup_error` names the simulation parameter and every
default is `null`. Every module of a
`compactc` library also lists the instance parameter `m`. The interface does
not say whether a noise source is white, flicker or tabulated, so the listing
does not either.

**`info` loads the library, which runs its code.** Give it only a file you
trust.

### Experimental batched DC evaluation

`--experimental-batch` (Rust `codegen::Options::experimental_batch`) adds
three C symbols per compiled module. This experiment measures one call over
many instances of the same descriptor. The generated loop gathers each lane
and runs the existing guarded C evaluator. It accepts different model
parameters, instance overrides, temperatures and biases in the same call.
`limexp` and bias-dependent conditionals use the scalar implementation.
A module with a `$limit` callback, noise source or simulator message task
produces a located diagnostic when this option is enabled.

Run the experiment from the workspace root.

```sh
cargo run -p compactc -- --experimental-batch compactc/tests/fixtures/osdi/diode.va -o diode.osdi
CC=cc COMPACTC_BATCH_BENCH=1 cargo test -p compactc --lib batch_matches_scalar -- --nocapture
```

For descriptor 0 the experimental signatures are below. Substitute the
zero-based `OSDI_DESCRIPTORS` index for `0` in all three names.

```c
size_t compactc_batch_0_fields(void);
void compactc_batch_0_pack(size_t n, size_t lane, double *setup,
                          const void *instance, const void *model);
uint32_t compactc_batch_0_eval(size_t n, const double *setup, const double *bias,
                              const OsdiSimParas *paras, double *dst);
```

1. Run OSDI model and instance setup as usual, including parameter defaults,
   range checks and `analog initial`. Allocate `fields() * n` doubles for
   `setup`. Call `pack` once per lane `0 <= lane < n` with storage from
   that descriptor. Each resolved field has a column of `n` values. Packing
   copies the parameters, multiplier, temperature and other setup inputs
   used by evaluation. Reuse the packed array across bias points. Repack a
   lane after changing its setup. The column layout is private to the build.
2. Let `U = num_nodes` and `J = num_jacobian_entries`. Fill `U * n`
   doubles of finite bias in descriptor node order and allocate
   `(2*U + 2*J) * n` doubles for `dst`. Each array uses
   `column * n + lane` indexing. Use separate buffers and sizes that fit
   in `size_t`. Supply the common OSDI simulation parameter table for
   evaluation, or `NULL` for an empty table.
3. Call `eval` once. It overwrites the output at the DC operating point
   with limiting disabled and returns the bitwise OR of lane evaluation
   flags. Use the output when the status is zero. An empty batch accepts
   null pointers and returns zero.

| Output column | Contents | Scalar comparison |
| --- | --- | --- |
| `u` | Resistive residual of descriptor node `u` | `residuals()[u].resistive` for independent nodes |
| `U + u` | Reactive residual (charge) | `residuals()[u].reactive` for independent nodes |
| `2*U + j` | Resistive part of sparse entry `j` | `jacobian_entries(1.0)[j].resistive` |
| `2*U + J + j` | Unscaled reactive part of entry `j` | `jacobian_entries(1.0)[j].reactive` |

The descriptor gives the row and column of each sparse entry. For a lane
with collapsed nodes, expand the independent bias with `Device::index(u)`,
using zero for ground. Sum the returned local residual rows by that same
index and omit the ground row to match `Evaluation::residuals()`. Jacobian
entries retain descriptor order across lanes.

The parity test checks every output for batches of 1, 7, 8 and 1,000 on the
resistor, diode, four-terminal MOSFET and EKV 2.6 fixtures. A fifth fixture
uses a conductance set by `analog initial`. The resistor must match scalar
bits including signed zero. Other outputs must be finite and satisfy
`abs(batch - scalar) <= 1e-24 + 1e-12 * abs(scalar)`. Identical lane inputs
must give identical output bits. The diode batch straddles `phi` with nonzero
`cjo` and `tt`. The test samples floating-point exceptions around each
scalar and batch sweep. Both paths must leave `FE_INVALID` and
`FE_DIVBYZERO` clear.

The benchmark times the generated libraries through C function pointers.
Both paths read the same SoA bias and write the same four groups of output
columns. The scalar measurement includes one OSDI evaluation and four load
calls per lane, gathering bias, clearing additive destinations and scattering
residuals. The batch measurement includes one call per sweep, lane gathers
of packed setup and bias, evaluation, and output stores. Compilation, setup,
packing, allocation, matrix pointer wiring and warm-up are outside the
timer. Each rate uses the median of five samples in alternating order,
each covering `ceil(1000000 / n)` complete sweeps.

Native measurements on 2026-12-29 used an AMD EPYC 9V74 (x86_64) and an
Arm Neoverse-V3 (arm64), each on an Ubuntu 24.04 GitHub runner. Both built
the scalar reference and the batch library from revision
`a47b41c5733e9cf7e6620ae05457823ccfbd5cd0` with GCC 13.3.0 and
`-std=c99 -O2 -fPIC -shared -ffp-contract=off -fmath-errno -lm`.
The command above reproduces the workload. The table reports **millions of
instances per second**. The runner logs record the full rates and compiler
builds. [x86_64 measurement](https://github.com/2AMLogic/compactc/actions/runs/52598747645/job/162758836810)
and [arm64 measurement](https://github.com/2AMLogic/compactc/actions/runs/52598747645/job/162758836422).

| Fixture | Lanes | x86_64 scalar | x86_64 batch | arm64 scalar | arm64 batch |
| --- | ---: | ---: | ---: | ---: | ---: |
| resistor | 1 | 55.17 | 51.41 | 94.22 | 68.33 |
| resistor | 7 | 60.76 | 58.51 | 95.22 | 79.59 |
| resistor | 8 | 61.50 | 58.62 | 96.24 | 79.84 |
| resistor | 1,000 | 59.01 | 59.95 | 84.74 | 81.89 |
| diode | 1 | 23.60 | 21.11 | 26.73 | 21.41 |
| diode | 7 | 22.88 | 23.41 | 28.10 | 23.32 |
| diode | 8 | 24.53 | 23.39 | 28.19 | 23.11 |
| diode | 1,000 | 22.65 | 23.31 | 27.24 | 23.49 |
| mosfet | 1 | 18.41 | 18.52 | 29.17 | 23.30 |
| mosfet | 7 | 18.67 | 18.51 | 27.29 | 23.15 |
| mosfet | 8 | 18.99 | 17.21 | 26.77 | 22.75 |
| mosfet | 1,000 | 16.55 | 17.34 | 23.51 | 20.60 |
| ekv26 | 1 | 2.48 | 2.40 | 2.61 | 2.53 |
| ekv26 | 7 | 2.55 | 2.45 | 2.73 | 2.54 |
| ekv26 | 8 | 2.55 | 2.44 | 2.72 | 2.53 |
| ekv26 | 1,000 | 2.44 | 2.38 | 2.65 | 2.46 |

At 1,000 lanes the x86_64 batch rate was higher for the resistor, diode
and MOSFET. The scalar rate was higher for EKV on x86_64 and for every
measured model and size on arm64.

Before capsaicin or chronos adopts a batch interface, the projects need to
agree on ownership and refresh of setup data, strides and alignment, handling
of partial batches and collapsed nodes, per-lane state and failure reporting,
and which analysis modes, callbacks and outputs a Rust backend must support.

## Verilog-A front end

`compactc::preproc` reads the source files, expands `include` directives,
macros and the conditional directives that select what reaches the output,
and maps every byte of the result back to the file, line and column it came
from. `compactc::syntax` takes that text from there: it cuts it into tokens
and parses the declarations of natures, disciplines and modules, with the
analog block of each module, all keeping the source they were written in.
What is parsed of the declarations are attributes, ports, internal nodes,
parameters and local parameters with their ranges and exclusions,
`aliasparam` declarations, `integer` and `real` variables, and named branches.
What is parsed of the analog block are `analog` and
`analog initial`, each with one statement or a `begin ... end` block; named
and nested blocks, with the variables a named block declares; `if`, `else if`
and `else`; `case` with `default`; the loops `repeat (n)`, `while (c)` and
`for (i = a; c; i = b)`; assignments to variables; and contributions
`I(a, b) <+ expr;` and `V(a, b) <+ expr;` to a named branch, to a net and the
ground, or from one net to another. An `analog function` declaration is read
with the `input`, `output` and `inout` declarations of its arguments, the
`parameter`, `integer` and `real` declarations of its body, and its
statement, as the statement of an analog block is. The expressions they hold
take the operators, the mathematical functions, the analog operators such as
`ddt` and `limexp`, the system functions such as `$vt` and `$param_given`,
and the calls of the analog functions of the module. Statements can also
invoke system tasks such as `$strobe("x is %g", x);` and `$finish;`. An
assignment pattern `'{a, b, ...}` is read as an expression that holds its
entries as a list. The noise tables (4.6.4.3) and
[`$table_model`](#inline-table-lookup) read these lists.
Name resolution follows parsing, as does the check of where a
pattern may stand. Of the event controls, `@(initial_step)` is read, with or
without a list of analyses. `forever` loops, `return` statements, the other
event controls (`cross`, `timer`, `above`, `final_step` and events combined
with `or`),
indirect contributions and elements of arrays are reported as unsupported and
kept in the tree. Both stages are written from
the published Accellera Verilog-AMS Language Reference Manual and cite its
clauses.

`disciplines.vams` and `constants.vams` are bundled, and resolve with no `-I`
option, also under their older names `discipline.h` and `constants.h`. A file
of the name an `include` asks for, beside the including file or in a search
path, wins over the bundled header. A source that includes both names of a
bundled header gets its definitions once.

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
`$vt`, `$param_given`, `$port_connected`, `$simparam`, `$mfactor` and
`$table_model`, and the noise functions `white_noise`,
`flicker_noise`, `noise_table` and `noise_table_log` where they may stand:
as a term of the value of a contribution to a flow, alone or multiplied by
factors (4.6.4). Each such term is one `sema::NoiseSource` of the
contribution, with its power, its exponent, its table and its factor; the
value of the contribution is what the other terms add. The input of a noise table
function is an assignment pattern `'{f1, p1, f2, p2, ...}` of frequencies
in hertz and the powers at them, written inline; the HIR holds the points
sorted by frequency, as `sema::NoisePoint`s, whatever the order they are
written in (4.6.4.3). Each entry is evaluated when the model is compiled and
shall read no parameter, so that no value an instance gives can leave the
table stale; an entry the compiler cannot evaluate, an empty pattern, an odd
number of entries, a frequency given twice, a negative entry and a zero one
where `noise_table_log` takes its logarithm are reported where they stand,
and a file name or an array as the input is reported as not supported.
A noise function anywhere else, in an assignment, in another function,
multiplied by another noise function, subtracted, negated, divided
by or contributed to a potential, is reported where the call stands. It then
lowers each module to a typed HIR. An access
function applied to a net names the branch from that net to the ground, and
applied to two nets the branch between them; whichever way round the branch
is written, the HIR holds the one branch, and the accesses differ in
orientation alone, so that `V(p, n)` and `I(n, p) <+` meet on one branch with
opposite orientations. A named branch stays a branch of its own, so that two
named branches over the same terminals, such as the junction and the
capacitance of the diode, remain distinguishable. A variable declared with
a value, `real x = 0.0;` (3.2), keeps it typed and converted to its type as
an assignment converts it (5.7): the value may name parameters and read what
an assignment of an `analog initial` block may read, but no variable, no
access function and no analog operator, each reported where it stands. An
initial value in the declaration of a net is reported too, as the interface
gives an unknown no starting value. What cannot be resolved or typed is
reported where it stands, with the file, line and column, and left out of
the HIR; the other analog operators and a statement the parser could not
read are reported the same way. The models under `tests/fixtures/analog`
pass through all three stages with no diagnostic.

An analog function (4.7) is typed as an analog block of its own: its
arguments take their types from the declarations of its body (4.7.1), the
variable it returns through is named after it (4.7.2.1), it reads no
variable, net or branch of the module, and what it shall not use is reported
where it stands: an access function (4.7.1), an analog operator (4.5.15), a
contribution or a named block (4.7.1). A call takes one argument per
argument of the function, in the order they are declared, and a variable
alone where the argument is an `output` or an `inout` one (4.7.2.2,
4.7.2.3). A function that calls itself, directly or through other analog
functions, is reported at the call (4.7.3). Each inlined call gets its own
variables. Arguments bind in declaration order. An `output` starts at zero
and an `inout` starts with the value of its actual argument. At return, each
output and each inout assigned on the executed path is written back
(4.7.2.2–4.7.2.3). AD differentiates the inlined body. Calls in an `else if`
condition or a short-circuited operand run when evaluation reaches them.
Logical and conditional expressions containing an analog operator evaluate
all their operands (4.2.3). A module may have 1024 bodies inlined in all
and calls nested 32 deep. The inliner also budgets 128 levels along a path
through the caller's and callee's statements and expressions, reserving room
for the branches and blocks it generates. A call that exceeds any of these
limits gets a diagnostic at the call site.
The fixtures `smooth_abs.va`, `horner.va` and `soft_step.va` cover a function with an
`output` argument, one with an `inout` argument and local variables, nested
calls and one function called at two places; `tests/ad.rs` finds the stamp
of `soft_step.va` the same as that of the model with its functions written
out, within 1e-12 relative.

**System names.** `$abstime` and `$abstime()` return the current simulation
time as a real number in seconds (OSDI v0.3 §5.10.2). Transient evaluations
read the simulator's time. DC (including the operating point and experimental
batch evaluator), AC and noise evaluations return zero. Analog functions,
branch contributions, `$bound_step` and message tasks can read time during
evaluation. For in-process evaluation, pass a finite, nonnegative time to
`Device::evaluate_transient_at(bias, seconds)`. The existing
`Device::evaluate_transient(bias)` uses zero.

Time is unavailable in parameter and localparam defaults and ranges, variable
declaration initializers, `analog initial`, and `@(initial_step)`. A loop
that runs at setup must also have time-independent control, body and enclosing
guards. The compiler diagnoses `ddt` of an expression that reads `$abstime` and a
charge derivative scaled by a time-dependent factor, such as
`$abstime * ddt(V(p,n))`. Explicit time has zero partial derivative with
respect to the circuit unknowns.

The stages also accept the system functions `$vt`,
`$temperature`, `$param_given`, `$port_connected(p)` and
`$simparam("name" [, default])` (9.15), and `$mfactor` (6.3.6, 9.18).
`$port_connected` (clause 9) takes the name of a port of the module header
and gives an integer, 1 where the simulator connected that port of the
instance and 0 where it left it open; it is fixed per instance, as `$mfactor`
is, so an analog operator may stand under a condition that reads it. The
mathematical functions are also called with `$` before their keyword, as
`$sqrt(x)` and `$min(x, y)`, and `log` as `$log10` (4.3): each lowers to the
same nodes as its keyword, in a parameter default as well as the analog
block. The compiler accepts the display tasks `$strobe`, `$display` and
`$write` (9.4.1), the severity tasks `$info`, `$warning`, `$error` and
`$fatal` (9.7.3), and `$finish` and `$stop` (9.7.1–9.7.2). Each task
evaluates its arguments in order when it runs, including the optional
finish number. The compiler also accepts `$discontinuity` and
`$bound_step(expr)` (clause 9). `$discontinuity` stands alone or with a
constant integer, non-negative or -1, which is checked with each parameter
at its default and not kept: OSDI v0.3 has no field or
flag that carries a discontinuity, so the compiled library tells the
simulator nothing of it, whatever the hint says, `-1` included, which is
the hint the language ties to `$limit`.
`$limit(access, "name", args)` (9.17.3) takes an access function applied to
a branch, the name of a built-in limiting function of the simulator as a
string, and the arguments that function takes: two for `"pnjlim"`, the step
size `vte` and the critical voltage `vcrit`, and one for `"fetlim"`, the
threshold voltage, each converted to a real; it gives a real, and what the
library does with it is below. A first argument that is not an access
function, a user-defined analog function as the limiting function, a name
other than those two, another count of arguments, and the form with no name
are reported where they stand: the language leaves the choice to the
simulator where no name is given or the simulator does not know it, and
OSDI v0.3 identifies a built-in function by name and argument count (§5.12).
`$bound_step` takes one real expression, the largest step in
seconds the simulator may take from where the statement stands; what the
library does with it is below. A string argument gives
its text with the escape sequences of 9.4.2, and the format specifications
`%d`, `%h` and `%o` for an integer and `%e`, `%f` and `%g` for a real, in
either case, with C flags, width and precision. Width and precision may each
be at most 4096. Both `%h` and `%H` print lowercase hexadecimal digits, and
`%%` prints a percent sign. `%m` and `%M`, which name the hierarchy
(Table 9-22), take no argument, in every task that takes a format. OSDI v0.3
gives a library no portable way to ask for the name of an instance, so both
spellings print the Verilog-A module name, whichever instance, block or
function reports; a simulator may add the instance's name outside the
message, as ngspice does. They are accepted bare, without flags, width or
precision. An argument without a specification prints as a
decimal integer or as `%g` for a real. A real under `%d`, `%h` or `%o` is
rounded to the nearest integer, as an assignment to an integer rounds (5.7).
`$port_connected` with a name that is not a port of the header,
`$discontinuity` with an argument that is not a constant integer of at
least -1, `$bound_step` with other than one expression or with a negative
constant, `$log` (`log` is written `$log10`), and a `$`-spelled function
without its argument list are reported where they stand. **Still refused**,
each reported
where it stands: `$simparam$str`; the hierarchical parameters `$xposition`,
`$yposition`, `$angle`, `$hflip` and `$vflip`; `$debug` and
`$monitor`; the file tasks `$fopen`, `$fclose`, `$fgets`, `$fdisplay`,
`$fwrite`, `$fstrobe`, `$fmonitor`, `$fscanf`, `$sscanf`, `$swrite`,
`$sformat`, `$feof`, `$ferror`, `$fflush`, `$rewind`, `$fseek` and `$ftell`;
`$random`, `$arandom` and the `$dist_*` and `$rdist_*` functions;
`$realtobits` and `$bitstoreal`; `$simprobe` and
the node aliases; `$clog2`; the format specifications `%b`, `%c`,
`%s`, `%l`, `%m` with flags, a width or a precision, `%r`, `%t`, `%u`, `%v` and `%z`; and every other system
name, which the Accellera Verilog-AMS LRM lists in its Tables 9-1 to 9-20
for the analog context.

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
built-in potential is not evaluated above it. The `analog initial` blocks
are lowered first, in the order they are written, and act as one: what they
leave a variable with is a setup value, which the analog block reads before
it assigns the variable as an input an instance computes once when it is set
up, from its parameters and its temperature (`Lowered::setup_values`), and
which passes through `ddt` as a parameter does. `casex` and `casez`, the
analog operators other than `ddt`, `ddx`, `idt` and `limexp`, the reset and
the tolerance of `idt` (its third and fourth arguments), a bias-dependent
switch of source type and a port flow probe (`I(<p>)`)
are reported the same way, as is a contribution, an access function or an
analog operator in an `analog initial` block, which needs the solution the
block runs before. For a given parameter setting, the final source type
must be independent of bias. For example, a bias-controlled voltage write
can add to an unconditional voltage write in either order. The tests under
`tests/ad.rs` lower the models of `tests/fixtures/analog` and evaluate their
DAGs at biases on both sides of the diode's barrier against values the test
computes on its own.

An integer expression is lowered to the operators over integers of 32 bits,
`ad::NodeKind::IntUnary` and `IntBinary`, which [the integer
operators](#integer-operators) below describe: each node keeps a real value
that stands for the integer, and the derivative of every one of them is
zero, as they are constant between their jumps.

`ddx(e, V(p))` is the derivative of `e` with respect to the voltage of `p`
(4.5.6), written by the lowering as a node of the same DAG with the rules the
Jacobian uses below, so that it shares its subexpressions with `e` and with
the stamp: where `e` reads `V(p, n)` alone, `ddx(e, V(p))` is the node of the
`(p, p)` entry a contribution of `e` would have. The second argument names
one unknown, the voltage of a net: `V(p)`, and `V(p, g)` or `V(g, p)` with
`g` declared as ground, name it whichever way round the branch is written,
the last as its negative, and a potential across two nets that are not the
ground is reported by the semantic stage at the access. The first argument
may read the voltage of `p` through every branch that meets it, and each
contributes its derivative with the sign of its incidence, so the derivative
of `k V(p, n) V(p, q)` with respect to `V(p)` is `k (V(p, q) + V(p, n))` and
with respect to `V(n)` is `-k V(p, q)`; an expression that reads no branch
meeting `p` gives the number zero, which arithmetic reads as any other (the
stamp has no entry for it). The second argument reads no value and adds no
input. The slope of `pow(x, y)` over `x` is zero where an exponent known only
when the model runs is zero, so that a parameter exponent of zero or one has
a finite second derivative at a base of zero. A `ddx` with respect to the flow of a branch, and one whose first
argument holds `ddt`, are reported where they stand.

`compactc::ad` lowers each loop (5.9) in one of two ways. A `repeat` count
is evaluated once and rounded like an integer assignment (4.2.1.1, 5.9.1); a
`while` or `for` condition is evaluated at every test, including the final
false test. A loop whose count or condition uses only constants, variables
assigned from constants and `$vt` at an explicit constant temperature is
unrolled when the module is compiled, its body lowered once per iteration.
The unrolled iterations are counted across all loops, including nested loops,
and the loop that would exceed the module limit of 1024 is reported.

Any other loop runs when an instance is set up, as a C loop of the generated
`setup_instance`, and `eval` reads the values it left. Its condition or count,
every value it assigns, and the value each assigned variable holds before it
may depend on constants, parameters, `$param_given`, `$temperature` and `$vt`.
A loop that depends on a branch signal, `$mfactor`, a simulation parameter or
`$port_connected`, and a system task in a loop that runs at setup, produce a
diagnostic at the loop. The loop runs where the conditions that lead to it
hold, so they must be decidable at setup too: a loop under a condition on the
bias is reported, as running it could fail an instance, or spend its
iterations, on a path no evaluation takes. The phase in which a system task
runs is such a condition: a loop in a function called for a task's argument
alone is reported, and assigning the result to a variable first avoids this.
A `$limit` call in a loop, and a value assigned in it that a later assignment
replaces, count as what the loop reads. The loops of an
instance may take 1,000,000 iterations in all (`ad::MAX_RUNTIME_ITERATIONS`);
past that the setup reports a fatal error to the simulator.

The semantic stage reports analog operators (4.5.15) and contributions (5.9)
in loops. The fixtures `for_series.va`, `repeat_series.va` and
`while_series.va` sum a series with each kind of loop, and `tests/ad.rs`
checks their current and stamp against closed forms, including nested loops
over a call. `tests/loops.rs` compares a loop over a parameter's count with
the same model written out by hand, at counts of 1, 2 and 7, at the OSDI
boundary and in ngspice.

The noise sources of a module are nodes of the same DAG, apart from its
contributions: `Lowered::noise_sources` gives each with the branch it is
contributed to, its argument (the power times the square of its factor) and
the exponent of a flicker source, and `Evaluated::noise_density` evaluates
the density at a frequency. A source whose power a table gives keeps its
table as the semantic stage sorted it and has the square of its factor alone
for argument; its density is the table at the frequency times that argument,
which `ad::noise_table_density` interpolates: linearly in the frequency for
`noise_table`, and in the base-10 logarithms of both for `noise_table_log`
(4.6.4.3, 4.6.4.4), holding the power of an end outside the table.
A contribution under a condition that depends on the bias adds its noise
where the arm runs and nothing elsewhere. Nothing of
the noise reaches the residuals or the Jacobian.

The tasks that report a message or end the simulation are `Lowered::messages`:
each with the node of every argument it displays, over the same DAG, and the
conditions that lead to it. `$simparam` is an input of the simulator's table
of §5.11. A call with a default tests whether the name is in the table.
A supplied NaN passes through as the value. `$mfactor` is another input.
The DAG describes one device. The generated library's `eval` applies the
multiplier to currents, charges and noise as specified in 6.3.6.

`Lowered::differentiate` takes that DAG and adds the derivative of every
contribution with respect to every branch signal it reads, by the chain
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
nodes contributes to a pair adds.

A potential contribution or a read of a branch current introduces one
current unknown `i`, oriented from the first terminal to the second. Those
terminals receive `+i` and `-i`. With retained source value `s + ddt(q)`,
the extra equation is `V - s - ddt(q) = 0` in potential form and
`i - s - ddt(q) = 0` in flow form. The flow mismatch is scaled by one ohm.
An unsourced current probe has the equation `V = 0` (LRM 5.4.2.1).
Contributions on the same side add, and an executed write to the opposite
side clears the old value, including its charge or flux (5.6.1.3).
A parameter can select the source type (5.6.5). If no contribution runs,
a source has zero flow for that iteration.

`idt(x)` and `idt(x, ic)` (4.5.4) each add one unknown `y`, the value of the
call, after the branch currents, with the equation `ddt(y) - x = 0`. For
`x = s + ddt(q)` the row has static term `-s` and charge `y - q`. With an
initial value the equation is `y - ic = 0` at an operating point, the
derivatives through a bias-dependent `ic` included. The generated library
takes an evaluation for one when it has neither `ANALYSIS_AC` nor
`ANALYSIS_NOISE` and either lacks `ANALYSIS_TRAN` or stands at time zero, as
ngspice 47 flags the operating point of its transient analysis
`ANALYSIS_TRAN` alone. Without an initial value an operating point has
`x = 0`, which needs a feedback path to give `y`; with none the matrix is
singular and the simulator reports it (ngspice 47 then falls back to its
pseudo-transient operating point, which gives a value). In an arm of an `if`
or a `case` that a parameter does not select, the equation is `y = 0`. The
same equation holds for an integral in a `$simparam` default when the
simulator supplies the parameter, or in a `$bound_step` argument outside
transient analysis. Logical and conditional expressions containing an analog
operator evaluate every operand (4.2.3), including the integrand and any
`$limit` call in it. An integral in a message argument runs between reports.

With `tran ... uic`, ngspice skips the operating-point solve. The first
transient step establishes the initial charge from `ic` and the starting
bias. Later steps integrate from that history, even when a voltage used by
`ic` changes. `tests/idt.rs` checks the Jacobian against finite differences.
`tests/ngspice_idt.rs` checks DC, AC and transient against closed forms and
covers startup with and without the operating point.

The tests under `tests/ad.rs` check every entry of the stamp against closed
forms, against a dual-number oracle written from the
formulas of the models at seeded random biases to within 1e-11, and against a
fourth-order central difference of the residuals.

### Inline table lookup

`$table_model` accepts one or two real-valued input expressions, one inline
column per input, one output column and an optional literal control string.
Assignment patterns are permitted by [Accellera VAMS-2023 §4.2.14](https://www.accellera.org/images/downloads/standards/v-ams/VAMS-LRM-2023.pdf#page=74).
[Section 9.21](https://www.accellera.org/images/downloads/standards/v-ams/VAMS-LRM-2023.pdf#page=267)
defines the column layout and interpolation rules.

```verilog
// Current in amperes at three voltages. Linear on both ends by default.
I(a, b) <+ $table_model(V(a, b), '{-1, 0, 1}, '{-1m, 0, 3m});

// The first input selects the outer coordinate. Each group of equal
// outer coordinates is an isoline with its own inner sample positions.
I(a) <+ $table_model(V(a), V(b),
                     '{0, 0, 0, 2, 2},
                     '{0, 1, 3, 0, 3},
                     '{0, 2, 10, 6, 12}, "1CL,1E");
```

Each column has one entry per sample. In two dimensions, the evaluator
interpolates the second input on the two bracketing isolines, then interpolates
those results along the first input. Isolines may differ in length, range and
spacing. The Jacobian uses the slope of the selected segment on each axis.
At a knot it uses the segment to the right, except at the last knot where it
uses the segment to the left.

The compiler checks equal column lengths and requires at least two distinct
points on every isoline and at least two isolines for a 2-D table. **Supply
sorted rows** in increasing outer order, then increasing inner order within
each isoline. This is stricter than §9.21.1, which allows unordered rows.
Identical rows count once. Conflicting values at the same coordinates are
errors. Entries must be finite numeric constants or expressions of constants. A based
literal keeps its size and sign, so `32'h8000_0000` is `2147483648.0`.
The C generator stores the data once per source call as file-scope constants
shared by all instances of the descriptor. Parameters can supply lookup
coordinates but cannot appear in the data columns.

An omitted or empty control string selects linear interpolation and linear
extrapolation. Otherwise give one comma-separated field per input, outer
first. An empty field uses the defaults. Each field accepts an optional
`1` (linear) followed by up to two extrapolation characters.

| Character | Behaviour outside the sampled range |
| --- | --- |
| `L` | Continue the end segment with its slope (default). |
| `C` | Hold the endpoint value with zero slope along that axis. |
| `E` | Log a fatal message and return `OSDI_EVAL_FATAL` when the call executes. |

One character applies to both ends. Two apply to the low and high ends in
that order. In the example, `1CL` clamps below 0 and continues linearly above
2. The inner `1E` requires the second input to be in range on each isoline
used. A clamped outer input uses only the endpoint isoline. An outer input
exactly at an isoline also uses that isoline alone for the value and the inner
slope. If the Jacobian or a `ddx` needs the outer slope there, it takes the
segment to the left when `E` forbids the one to the right. The evaluation is
fatal when `E` forbids both. This check runs only when the `ddx` runs or the
simulator requests the Jacobian (or the limiting right-hand side), even if the
lookup was stored in a variable earlier.

A NaN lookup input gives NaN. This is not a range error, but an outer input
beyond an `E` end is still fatal when the inner input is NaN.

The optional selector `;1` selects the sole output. Discrete lookup (`D`),
quadratic and cubic splines (`2`, `3`), ignored columns (`I`), other selectors,
additional dimensions, array variables and file-based tables are unsupported.
Run `COMPACTC_REQUIRE_NGSPICE=1 cargo test -p compactc --test table_model` for
the analytic cases, finite-difference Jacobian check and resistor DC sweep.

## Code generation

`compactc::codegen` compiles Verilog-A source to an OSDI v0.3 shared
library. `codegen::compile` reads a file and `codegen::compile_source` text
the caller holds; both run the front end, the differentiation and the stamp
of `compactc::ad`, write C, and compile that C with the host C compiler into
the `.osdi` file asked for, which `compactc::osdi::Library::open` loads.
`codegen::c_source` gives the C without compiling it. Every module of the
source becomes one descriptor of the library, in the order of the source.

The C is standalone C99 written from the published specification, and needs
nothing but the platform C runtime and libm. Each node of the expression DAG
becomes one `double` computed in the order of the DAG; the nodes under an
arm of a selection stand under an `if` that states the arm was chosen, so
the `sqrt` of the diode is not evaluated above the barrier where its argument
is negative. The mathematical functions are those of libm, and `limexp` has
one helper of its own. The unknowns of the descriptor are the terminals, in
the order of the module header, then the internal nodes the analog block
branches to, then the branch currents in declaration or first-access order,
then the values of the `idt` calls, named `idt(0)` and so on, with a suffix
(`idt(0)_1`) where a net of the module already has that name.
A net declared as ground has no unknown. A current node has `is_flow` set
(OSDI v0.3 §5.4) and takes the units of the flow of its branch's discipline,
A for an electrical branch and W for a thermal one. Its residual units are
those of the potential (V, K) for a potential source, a switched source or an
unsourced probe, and those of the flow for a flow source. Each Jacobian entry
is the derivative of one residual with respect to an independent voltage or
current, as `ad::Jacobian` stamps it (§2.4). `setup_model` and
`setup_instance` fill in defaults for public parameters and report an
out-of-range value by its index in the table (§5.8, §6.8.1). A default and a bound
are constant expressions evaluated as the model is set up, so a default may
name the parameters declared before it and takes the values they were given.

A parameter default may also call `$simparam`, alone or in an expression with
constants and earlier parameters. It is resolved as the model is set up: a
value set on the instance or the model wins, then the simulator's value, then
the fallback of the call. `$param_given` is false for a default from either
source. Ranges are checked on the resolved value, so a fallback outside the
range is no compile error, and the stage does not check at compile time the
value of such a default or a bound that names it. A call without a fallback
fails the setup, with a message that names the simulation parameter, only
where a default that is taken needs it: not where the model or the instance
gives the parameter and nothing else reads that default. An instance parameter
the instance gives is not needed from the model, unless another default reads
the model's value. A default that reads a voltage, a current or
`$temperature` is refused, as is `$simparam` in a `from` or `exclude` bound,
and in a `localparam` or a parameter of a named block. A `localparam` may name
a parameter whose default reads `$simparam`.

The values variables are declared with (3.2) come first, then the
`analog initial` blocks in source order, on fresh instance storage: a block
reads what a declaration gave a variable, and its assignment replaces it
(5.2.1). After applying the parameter overrides and setting the temperature,
`setup_instance` stores the values needed by `eval`, including values read
only by a system task's condition or message. A declared value and an
initial assignment can read `$mfactor` and the setup-time `$simparam` table.
A value of a variable declared in a named block is set up the same way,
once, and not on each entry to the block. An integer remainder by zero or a
power by a negative exponent in a declared value fails the setup with the
fatal flag, as one in an initial block does. System tasks in an
`analog initial` block currently produce a compilation diagnostic.
Each instance of a shared model keeps its own values across evaluations.
To use a changed
parameter or temperature, set up a fresh instance (§3.3). The semantic stage
reports contributions, access functions and analog operators in initial
blocks at their source locations (5.2.1).

A statement under `@(initial_step)` (5.10.2) is computed the same way, after
the `analog initial` blocks, and the values it assigns hold for every analysis
of that setup. A simulator that sweeps the temperature sets the instance up
again, and the block is computed again. `$simparam` in the block reads the
table given to setup, not one the simulator changes later as it iterates.

- **Analysis lists.** Setup does not know which analysis will run. A list is
  accepted only when it names all of `"dc"`, `"ac"`, `"noise"` and `"tran"`,
  and then means the same as no list. A list that omits one is an error at the
  event control.
- **Reading the circuit.** An access function, a contribution or an analog
  operator in the block is an error where it stands.
- **System tasks.** `$strobe` and the other system tasks, and `$bound_step`,
  are errors, including ones reached through an analog function.
- **Order and placement.** These are errors: the block reads a variable the
  analog block assigns outside such blocks; a variable is assigned both inside
  and outside them; a variable is read before a block that assigns it; the
  event control stands under `if` or `case`, in a loop, in another event
  block, in `analog initial` or in an analog function.

Only module-scope parameters declared with `parameter` appear in the OSDI
parameter table. A `localparam` of the module (LRM 3.4.5), which shall be typed
`real` or `integer`, and a function or
block parameter take their value from their initializer, including any overrides
of module parameters it reads (LRM 4.7.1, 5.3.2). A local range violation
sets the fatal flag during instance setup because the local has no table index.

`aliasparam a = p;` (LRM 3.4.7) lists `a` as another name of `p` in the table,
after `p`, so a simulator sets the parameter by either and `$param_given(p)`
holds whichever it used. The module reads `p` by its own name alone. An alias
names a public parameter of the module: not another alias, a local parameter or
a system parameter such as `$mfactor`. An alias written `m` is exported as
`va_m`, as a parameter of that name is. Setting a parameter by two of its names
is not reported.

A module parameter is a model parameter unless the attribute `type` marks it an
instance parameter, `(* type = "instance" *) parameter real rs = 1;`
(§6.2.7), and `$param_given` says whether the model line or the instance
line gave it. The `desc` and `units` attributes give the description and the
units of the table (§5.3.3-5.3.4); of the other attributes of a parameter,
none is written.

### Operating-point variables

A `real` or `integer` variable declared at module scope with a `desc` or a
`units` attribute, or both, is an output variable (Accellera Verilog-AMS LRM
2.4, 3.2.1). The library lists each as a `KIND_OPVAR` entry with its name,
type, units and description, in declaration order, and counts it in
`num_opvars` (OSDI v0.3 §5.1.14-5.1.15, §5.3). The entries come after all the
parameters, which is the order ngspice reads: a compatibility rule, as
§5.1.15 of the v0.3 draft lists operating-point variables first.
Parameter ids do not change. A variable with neither attribute, or declared in
a named block, is not listed. A `desc` or `units` that is not a string is an
error.

```verilog
(* desc="transconductance", units="S" *) real gm;
```

- The value is the one the variable holds at the end of the analog block. A
  variable the block does not assign at that bias holds what its declaration
  and the `analog initial` blocks left it, or zero.
- `eval` computes and stores the values only under `CALC_OP` (§6.5.6). A
  host reads them after such an evaluation: `Evaluation::opvar` in process.
  They are read-only, and `access` refuses to set one.
- The multiplier `m` does not scale a value by default, so a conductance
  stays that of one device while the terminal currents are `m` times one
  device's. The standard attribute `multiplicity` changes this (LRM 2.4,
  clause 2): `"multiply"` reports the value times `$mfactor`, `"divide"` the
  value over it, `"none"` as is. Any other attribute value is an error.
  Integer outputs round the scaled result to the nearest integer, with ties
  away from zero. For example, an integer value of 3 divided by `m=2`
  reports 2. The attribute applies only to output variables.
- A value that holds `ddt` is an error at the variable's name, as one
  evaluation has no time derivative. Export the charge instead.
- Names are compared without regard to case. A variable whose name is then
  `m`, that of a parameter or that of an output variable before it is exported
  as `va_<name>`, with trailing underscores added until the name is free.

ngspice 47 saves a real value as `@<instance>[<name>]`, following DC and
transient sweeps, and wraps the vector name by the units, as in
`i(@n1[id])` for `units="A"`. It reads an integer value with `print` or `show`
at an operating point but does not record it in a saved vector
(`OUTpData: unsupported data type`) (measured with `ngspice-47`, 2026-12-28;
the real values are compared by `tests/ngspice_opvars.rs`).

Every descriptor declares the instance parameter `m`, the multiplier of the
instance (Accellera Verilog-AMS LRM, 6.3.6), after the instance parameters of
the module: the simulator sets it through `access` from the `m=` of the
instance line before any setup, an instance the line gave none has the
multiplier one, and `$mfactor` reads it. `eval` multiplies by it the
currents, the charges, the entries of the Jacobian and the noise powers it
stores, so that the instance behaves as `m` devices in parallel, which 6.3.6
asks and the simulator does not do itself (measured, 2026-12-28, below).

A Verilog-A parameter named `m` is independent of `$mfactor`. In source
expressions it keeps its declared name and default. The descriptor exposes
it as `va_m` so a netlist can set it independently of the multiplier. Names
are compared case-insensitively for this mapping, and trailing underscores
are added to `va_m` until the exported name is free.

`$simparam` reads the simulator's table of real parameters (§5.11) from the
pointers the setup routines and `eval` are given, each time it is evaluated.
A call evaluates its default, including any function calls and writes to
their output arguments, only when the name is absent. A call without a
default requires the simulator to supply that parameter. A missing required
parameter causes setup to set the fatal flag of §6.6.2 in `res->flags`.
No init error of §6.8 carries a name, so a message
naming the parameter and the call goes through `osdi_log` at the fatal
level. During `eval`, only a read on a selected path requires the
parameter. If that read has no default and the parameter is missing, `eval`
logs the message once and latches the fatal flag for that instance.

`$port_connected(p)` reads what the simulator told `setup_instance` (§3.3):
the terminals are the first nodes of the descriptor, in the order of the
source (§5.1.3-§5.1.4), and the port at position `k` is connected when `k`
is below the number of terminals the instance has. The instance keeps a
flag for each port the model asks about, which `setup_instance` sets from
that count and every evaluation reads; a model that asks about nothing
stores none.

`$bound_step(expr)` is the step bound of §5.1.20. The descriptor of a
module whose analog block holds one names the `double` of its instance data
that `eval` stores the largest allowed step to, and
`Evaluation::bound_step` reads it; a module without one leaves the offset
unused. Every evaluation starts with no bound, written as an infinite step.
The statement is ignored outside a time-domain analysis (9.17.2): `eval`
computes the argument and its checks under `ANALYSIS_TRAN` alone, so
`Device::evaluate`, a DC operating point, reads an infinite step and
`Device::evaluate_transient` reads the bound. Stand-alone DAG evaluation
enables all task phases by default. Setting `Input::TaskPhase(TaskPhase::Transient)`
to zero skips the step bounds. During transient evaluation, each call whose
conditions hold lowers the step to the smallest asked for. Zero is a
request like any other, and a negative step or one that is not a number
binds nothing. An evaluation that executes
no call therefore leaves no bound from an earlier one. `$discontinuity` is
written to nothing, as the interface carries none of it.

`$limit(access, "name", args)` (9.17.3) is one entry of the library's
`OSDI_LIM_TABLE` (§4.2, §5.12), with the name and the number of its
arguments, and one state slot of the instance (§5.1.18-§5.1.19): the
simulator writes the callback into the entry when it loads the library and
keeps the value of the access function from the iteration before in the
slot. Every call of the source is one entry and one slot, however alike two
are written. A library without a `$limit` exports no table and names no
slot, and its C is what it was before `$limit` was compiled. `eval` computes
each call once, in a block of its own ahead of the expressions that read it
and where the conditions that lead to it hold. With `ENABLE_LIM` (§6.5.9)
and a callback, the call gives the callback the value of the access
function, the value of the slot and the number of trailing arguments the
entry specifies (§5.12.2), with `INIT_LIM` (§6.5.10) as its `init`. The
callback's result is written to the slot of `next_state` and is what the model is
evaluated at, and `OSDI_EVAL_LIM` is added to the flags when the callback
says it limited (§6.6.1). Without the flag or without a callback the call
gives the value of the access function and touches no state: the simulator
leaves the pointer null for a function it does not know (§4.2.2). Under
limiting, a call whose conditions do not hold carries its slot of
`prev_state` over to `next_state`, so the state is defined when the two
buffers differ (§5.10.5). The table is the library's, with the entries of
each module in one block in module order; the slots are each module's own.
Each call in a macro expansion gets its own slot. A call in a task
argument runs in the task's execution phase, including the transient
phase for `$bound_step` and the first repeated bias for `$strobe`. A call
that the noise arguments alone read runs under `CALC_NOISE` alone, its
arguments included; one that anything else reads too runs as that reader
needs it, and noise reuses its value.
A `$limit` in a loop is one call and state slot for the iterations that
reach it with the same arguments under the same conditions; iterations that
differ in either have their own.

The two values come in the order of the worked example of §8, the value of
the current iteration before the stored one, and not in the order the prose
of §4.2 names them. ngspice 47 reads them that way (measured, 2026-12-28):
in the order of the prose, the junction of `tests/fixtures/osdi/limited_diode.va`
in series with 1 kOhm across 5 V settles at 0.7105 V, where its equations
are not satisfied, against 0.6929 V without `$limit`; in the order of the
example it comes to 0.6929 V in 5 iterations where the same model without
`$limit` needs 198. `tests/ngspice_limit.rs` runs both circuits with
`.option acct` and reads `Total iterations`.

The model is evaluated at the limited value, and the SPICE right-hand side
of §2.4 is taken from there. Besides `J x` minus the residual,
`load_spice_rhs_dc` and `load_spice_rhs_tran` add, for every call, the
derivative of the residual of the row with respect to the call times the
change the limiting function made, the reactive part times `alpha`
(§3.10-§3.11); `load_limit_rhs_resist` and `load_limit_rhs_react` add those
terms alone through the node mapping (§3.8-§3.9), from what `eval` stored
under `CALC_RESIST_LIM_RHS` and `CALC_REACT_LIM_RHS` at the offsets of
§5.4.6-§5.4.7. The Jacobian entries are the ones the model has at the
limited value. A call that did not run has a change of zero and adds
nothing. At a converged point the callback returns the value it is given,
the terms are zero, and the currents, the charges and the Jacobian are those
of the model without `$limit`. `Lowered::evaluate` calls no limiting
function: there a `$limit` call gives the value of its access function, and
its derivative with respect to it is one, so the Jacobian is the one of the
model without `$limit` and `ad::Jacobian::limit_gradient` gives the
derivative of each residual with respect to each call, by state slot, for
the loads.

The tasks that report a message, `$strobe`, `$display`, `$write`, `$info`,
`$warning`, `$error` and `$fatal`, format their text in C (9.4.2-9.4.3) and
send it through `osdi_log` with the level of §6.7: display, info, warn, err
or fatal, each message ending in a newline but `$write`.

**When tasks report.** OSDI v0.3 exposes the current time and local solution
(node voltages and branch currents). On the first consecutive repeat of
that time and every local unknown, `eval` runs the ordinary tasks whose
conditions hold. Further identical evaluations are silent until time or a
local unknown changes. The interface provides no convergence notification. An intermediate
iteration can repeat the local values, and distinct accepted points can
share them. For example, an ngspice 47 DC sweep of a separate source from
0 to 3 V in 1 V steps gives four rows while a device held at 1 V displays
its value once.

`$fatal` reports immediately on the first evaluation that reaches it and
the instance returns the fatal flag on that and every subsequent evaluation.
`$finish` and `$stop` follow the repeat rule and contribute their flags
(§6.6.3, §6.6.4) to the same evaluation.

Both forms of the resistor compile. The potential form uses the same
branch equation as an inductor, whose reactive residual is the negative
flux.

A series resistance that switches to a zero-voltage source at zero ohms,
`if (r > 0) I(a, b) <+ V(a, b) / r; else V(a, b) <+ 0.0;`, is declared as a
collapsible node pair (§5.1.7-5.1.9): the descriptor holds no branch current
for it, and at zero ohms the simulator merges the two nodes. So is a branch
that is always `V(a, b) <+ 0.0`. A branch qualifies when

- at least one end is an internal node (the other may be a node, a port or
  ground);
- every potential contribution to it is the literal zero, or a variable
  the compiler can see is that zero;
- its current is never read; and
- what switches it is fixed once the instance is set up, which excludes a
  condition that calls `$simparam` outside `analog initial`.

The pairs are further limited to what ngspice 47 merges correctly (measured,
2026-12-29, by black-box runs; `cargo test -p compactc --test collapse`):

- the collapsible branches form no loop and never join two ports through
  internal nodes;
- a branch to ground collapses only when its internal node is in no other
  pair, as ngspice loses nodes merged into one that merges into ground.

A branch left out by these, taken in the order of the branches with those to
ground last, keeps its current. So does every other zero-volt source,
including every branch between two ports.

A port declared as ground is reported at its source location, as the
interface has no terminal for the reference node. `$discontinuity` is
written to nothing, as the interface carries none of it.

A noise source is one entry of the descriptor's table (§5.1.10-5.1.11,
§5.2): the name given in Verilog-A, or a null pointer, and the two nodes of
its branch, the first with a positive contribution. A flow with its own
unknown receives the noise in its branch equation. `eval` stores the
argument of each source when its flags include `CALC_NOISE` (§6.5.5): the
power times the square of the factor, zero where a conditional statement
leaves the contribution out; and `load_noise` writes the density of each
source at the frequency it is given into `noise_dens` (§3.5): the argument
for a white source, the argument over `freq^exp` for a flicker one, and the
argument times the table at the frequency for a source whose power a table
gives (4.6.4.3, 4.6.4.4). Each such table is a constant array of the
library, its pairs sorted by frequency, which `compactc_noise_table`, a
helper of the prelude, interpolates. The natural logarithm that §3.5 asks
for in `ln_noise_dens` is written only
when `Options::log_noise_density` is set: ngspice 42 and 47 pass no array
of doubles for it (measured, 2026-12-27, below), and a library that writes
through that pointer crashes ngspice 47 and hangs 42.

A diagnostic of any stage is `Error::Source`. The host toolchain is the C compiler `Options::compiler`
names, else the one `CC` names, else the first of `cc`, `gcc` and `clang`
that runs, given `-std=c99 -O2 -fPIC -shared -ffp-contract=off -fmath-errno -lm`; a
compiler that is missing or fails is `Error::Toolchain`. A failed
compilation leaves nothing at the output path: the library is made beside it
and moved into place once it exists.

For upstream Clang 12 and later, and Apple Clang 13 and later, the emitted C sets `#pragma clang fp exceptions(maytrap)`
to keep guarded operations from raising floating-point exceptions on skipped
paths. The source checks the compiler version, so the same rule applies when
another command builds the `--emit-c` output.

The tests under `tests/codegen.rs` compile `tests/fixtures/osdi/resistor.va`,
`tests/fixtures/osdi/initialized_resistor.va`, the capacitor under
`tests/fixtures/analog`, `tests/fixtures/osdi/diode.va`, the four-terminal MOSFET
`tests/fixtures/osdi/mosfet.va`, the six fixtures with analog functions and
loops under `tests/fixtures/analog`, and the three fixtures with noise,
`noisy_resistor.va`, `noisy_diode.va` and `table_resistor.va`, with the host
compiler.
That diode has the junction of `diode.va` behind a series resistance that is
an instance parameter, at an internal node which is a row and a column of the
Jacobian. The tests open each library with `Library` and check the names,
the unknowns, the entries and the parameters of the descriptor; through
`Device`, the defaults, the overrides on the model line and on the instance
line, and a value outside the range of its parameter; the residuals and the
Jacobians against closed forms the test computes on its own at biases on both
sides of the barrier and at 273.15, 300.15, 350 and 400 kelvin;
`check_jacobian` at those biases; that the libraries need only the C runtime
and libm; that `check_jacobian` finds no failed entry at biases on both sides
of every condition the fixtures with functions and loops hold, away from their
kinks; and that a source error and a missing or failing compiler leave no
file. They need no ngspice. The same
file compiles a model with an internal node per integer operator, with the C
held to `-Wall -Wextra -Werror -Wshadow`, and checks every operator at the
defaults, under overridden operands, at the counts of a shift, and at the
divisor that makes a remainder fail. The same C options compile models
with `$port_connected`, `$bound_step` and `$discontinuity`: a model whose
second terminal is optional gives the current of each of its two branches as
`setup_instance` is given two terminals or one, which the test calls as a
simulator does; a model with three `$bound_step` under conditions stores the
smallest step of the calls that run, an infinite one where none does, and a
model without one names no offset and gives no bound; and `$discontinuity`
reaches no message slot, no flag and no rule of repeat. A `$`-spelled
mathematical function gives the default and the current of its keyword.

The resistor of `initialized_resistor.va` takes its conductance from two
`analog initial` blocks: the first gives `x = p * $temperature` from an
instance parameter and the second `g = x + 1`, and the analog block
contributes `g * V(a, b)`. Its tests check the resistive residuals `(+gV,
-gV)` and the Jacobian rows `(g, -g)` and `(-g, g)` at two biases and again
at the first; that two instances of the one model, with different overrides
of `p` and different temperatures, each keep the conductance they set up
while their evaluations interleave; that a fresh instance with changed inputs
takes the newly expected value; that the C computes the value in
`setup_instance` and that `eval` reads it without naming the parameter or the
temperature again; that a model with no instance parameter initializes from
its model parameters, with the effective default and with the model line;
and that an empty initial block lowers and compiles to no value.

The resistor of `declared_resistor.va` is the same device written with a
declared value: `x` is declared `p * $temperature`, `g` is declared `1.0`, and
one `analog initial` block reads `x` to replace the `1.0` with `x + 1`. Its
tests check that the in-process evaluation of both fixtures gives the closed
form `g = p * T + 1` in its residuals and its Jacobian at three biases, three
temperatures and three instance parameters; that the loaded libraries agree
on every residual and every Jacobian entry, with the parameter at its
default, on the model line and on the instance line; that two instances of
its model, with different overrides of `p` and different temperatures, keep
their own conductances while their evaluations interleave; and that the
conductance is computed once in `setup_instance`. A real declared as an
integer rounds to the nearest integer, ties away from zero, through the same
node of the DAG an assignment rounds through, and an integer declared as a
real is a real. `tests/ngspice_setup.rs` loads both resistors into ngspice
behind 12 ohm: they give the same operating point to within `1e-12 + 1e-9`
relative, and both the closed form at 300.15 K; and two instances of one
model with `p = 2m` and `p = 4m` solved in one circuit, with a third under a
model line giving `p = 1m`, each give their own closed form.

The `branch_equations` integration tests check the added current rows and
columns against closed forms and finite differences. With an external ngspice
they also compare the potential-form resistor at an operating point and the
inductor in AC and an RL step against the built-in devices, and exercise the
zero and finite settings of the switched series resistance.

Two fixtures with `ddx` are compiled the same way. `ddx_diode.va`
contributes the derivative of Shockley's equation with respect to the anode
voltage: its current is the conductance `is exp(vd / n vt) / n vt`, which
the loaded library gives at five biases on the exponential branch to within
1e-12 relative, and its Jacobian entries are the slope of that conductance
with the signs of the terminals, within the same tolerance; the finite
differences of the loaded residuals agree with the stamp within
`check_jacobian`'s `1e-15 + 1e-6` tolerance. `ddx_probes.va` carries nine
derivatives on nine branches to the ground: of `V(p, n)^2` with respect to
`V(p)` and to `V(n)`, the one the negative of the other; of
`V(p, n) V(p, q)`, which reads the voltage of `p` through two branches, with
respect to each of the three nets and to a net nothing reads, which gives
zero; and of `V(p)^2` with respect to `V(p)`, `V(p, g)` and `V(g, p)` for a
ground `g` declared explicitly, the first two equal and the third their
negative.

The noise of the two fixtures is checked through `Evaluation::noise_densities`
against closed forms: the thermal noise 4 k T / r at three temperatures and
three resistances, a flicker noise k² kf / f^ef at three frequencies with
ef = 1.3, a factor that scales the density by its square, a negative one and
one that depends on the bias, a source under an `if` that contributes nothing
where the arm does not run, and the shot noise 2 q id of the diode on the
nodes of its junction; and the residuals and the Jacobian are those of the
fixtures without the noise. The two tables of `table_resistor.va` are
checked at their points, between them and outside them against a line in the
frequency and one in the base-10 logarithm of both, as each factor and the
multiplier `m` scale them; the module that writes the same pairs out of
order gives the same densities; the densities are those of
`Evaluated::noise_density` over the lowering of the same fixture; and the C
holds each table as one constant array, read through the one helper.
A noise function where no noise source stands fails the compilation with
the file, line and column of the call.

Measured on 2026-12-27 with `ngspice-47` run strictly as a black box, on an
Intel Xeon Platinum 8488C under Ubuntu 24.04 with `cc` 13.3.0 building the
library:

- ngspice instantiates a device of a library only when the library exports
  the message slot of §4.1.1, `osdi_log`, although the interface leaves it
  optional; the generated library exports it and sends the messages of its
  tasks through it, each reaching the console as `OSDI(debug) <instance>:
  <text>` whatever its level.
- The multiplier of an instance line reaches the library only through
  `access`, as the instance parameter named `m` with the instance flag,
  before any setup: ngspice 47 scales nothing itself, and an instance line
  with `m=3` on a library whose table declares no `m` makes it crash with a
  segmentation fault, so every descriptor declares it (measured 2026-12-28).
  `tests/ngspice_messages.rs` gives an instance with `m=3` the operating
  point, the AC response and the noise of three of it in parallel, to within
  1e-9 relative.
- `setup_model`, `setup_instance` and `eval` all receive the table of §5.11:
  in a default deck it holds `iniLim`, `gmin`, `gdev`, `tnom`,
  `simulatorVersion`, `sourceScaleFactor`, `epsmin`, `reltol`, `vntol` and
  `abstol`, and the table `eval` is given holds the values the simulator uses
  at that iteration, which its homotopy methods change (`iniLim`).
- In the tested operating-point, DC and transient runs, ngspice 47
  evaluated the device twice in a row at the accepted solution (a third
  time with `CALC_OP` in the operating point). An AC analysis and a noise
  analysis evaluated the operating point alone. A DC sweep that leaves the
  device at a fixed voltage illustrates the local reporting rule above.
- A DC sweep of a compiled device accepts a point while its terminal
  currents are still the linear extrapolation from the previous point: the
  MOSFET of `tests/fixtures/osdi/mosfet.va` at `vgs` = 3 V, swept in the
  drain from 0.5 V in steps of 50 mV, gives 1.2762925e-3 A at 0.6 V, where
  the converged current is 1.27512e-3 A; the difference, 1.17e-6 A, is
  below `reltol` times the current at the default `reltol` of 1e-3, and the
  built-in level 1 MOSFET of the same deck iterates once more and gives the
  converged value. With `reltol=1e-12` both give the converged value at
  every point (ngspice 42 and 47, measured 2026-12-28), so the DC decks of
  `tests/ngspice_mosfet.rs` set it. Reproduced with the library of that
  test by:

  ```sh
  printf 'osdi mosfet\n.control\npre_osdi %s/mosfet.osdi\nset filetype=ascii\n.endc\n.option gmin=1e-15\nVd d 0 0\nVg g 0 3\nVs s 0 0\nVb b 0 0\nN1 d g s b m w=10u l=1u\n.model m mosfet type=1 kp=100u vto=0.6 gamma=0.4 phi=0.6 lambda=0.02\n.dc Vd 0.5 0.6 0.05\n.save i(vd)\n.end\n' "$PWD" > mosfet.cir
  ngspice -n -b -r mosfet.raw mosfet.cir    # ngspice-47: i(vd) at 0.6 V = -1.2762925e-3 A; with .option gmin=1e-15 reltol=1e-12, -1.27512e-3 A
  ```

- `eval` returning the fatal flag does not stop ngspice 47 at once: it goes
  on iterating, and abandons the run with exit code 1 and `run
  simulation(s) aborted`; the fatal message is printed as many times as the
  library logs it, once per instance (`a_fatal_on_a_bad_parameter_stops_the_ngspice_run_with_its_message`).
  The finish and stop flags change nothing in ngspice 47.
- A value of an instance parameter given on a model line is set through
  `access` with the instance flag and no model pointer, so the generated
  `access` asks for the model only where it reads it.
- The diode of `tests/fixtures/osdi/diode.va`, its module renamed `cdiode`
  as `diode` names a model type ngspice builds in, gave the current of a
  0.6 V source in series with it to within 6e-13 relative of the closed
  form with `rs` on the instance line, on the model line, and on both, the
  instance line winning. The library was compiled with
  `codegen::compile_source` from a copy of the fixture with its module
  renamed, and the deck that loads it into ngspice is:

  ```sh
  printf 'osdi probe\n.control\npre_osdi %s/diode.osdi\n.endc\nV1 a 0 0.6\nN1 a 0 d rs=2\n.model d cdiode is=1e-14 n=1\n.op\n.save i(v1)\n.end\n' "$PWD" > deck.cir
  ngspice -n -b -r plot.raw deck.cir      # ngspice-47: i(v1) = -1.176436348e-4 A
  ```

- A capacitor of 1 µF between a 1 V step and 1 kΩ to ground, its module
  renamed `ccapacitor` for the same reason, brought the resistor's node to
  within 1.2e-5 of `e^(-t/1 ms)` at every point from 0.25 ms to 1 ms, which
  is the solution of the circuit:

  ```sh
  printf 'osdi probe\n.control\npre_osdi %s/capacitor.osdi\n.endc\nV1 p 0 PULSE(0 1 0 1n 1n 10m 20m)\nN1 p n c\nR1 n 0 1k\n.model c ccapacitor c=1u\n.tran 0.00025 0.001\n.save v(n)\n.end\n' "$PWD" > rc.cir
  ngspice -n -b -r rc.raw rc.cir          # ngspice-47: v(n) at 1 ms = 0.367868 V, e^-1 = 0.367879
  ```

- In a noise analysis, ngspice calls `eval` with `CALC_NOISE` and then
  `load_noise` once per frequency and instance, and makes the output noise
  of `noise_dens` alone. The pointer it passes for `ln_noise_dens` is not an
  array of `num_noise_src` doubles: with ngspice-47 it is a structure of
  pointers for the first instance and `0x4` for the second, and with
  ngspice-42 it is ngspice's own analysis data (the frequency, the previous
  frequency and their difference were read there), so a library that writes
  `ln_noise_dens[i]` crashes ngspice-47 and makes ngspice-42 loop, writing a
  plot without end. The generated library leaves it alone unless
  `Options::log_noise_density` is set. A deck that reproduces the spectrum
  with the library of `tests/ngspice_noise.rs`:

  ```sh
  printf 'osdi noise\n.control\npre_osdi %s/noisy_resistor.osdi\nset filetype=ascii\n.endc\nV1 in 0 DC 0 AC 1\nN1 in out r\n.model r noisy_resistor r=1k\n.noise v(out) V1 dec 2 1 100\n.save onoise_spectrum\n.end\n' "$PWD" > noise.cir
  ngspice -n -b -r noise.raw noise.cir    # onoise_spectrum = 4.071372237219290e-09 V/sqrt(Hz)
  ```

- Measured on 2026-12-28 on the same host with the same tools: a resistor
  whose noise is a `noise_table` and a `noise_table_log` (Accellera
  Verilog-AMS LRM, 4.6.4.3, 4.6.4.4), the fixture `table_resistor.va` with
  both sources (`a=2 b=0.5`) and with either alone, gives at every point of
  a sweep from 0.1 Hz to 1 kHz with two points per decade the
  `onoise_spectrum` the test interpolates by hand, to within 1e-13
  relative: at the three points of the tables, at one frequency between
  each two of them, and at two below and two above them. The module that
  writes the same pairs out of order gives the same spectrum. The
  comparison is reproduced by
  `cargo test -p compactc --test ngspice_noise -- --nocapture`, whose
  `table check at ... Hz` lines give, for each frequency, the spectrum
  ngspice gave and the one computed by hand.

- A resistor compiled from `I(p, n) <+ V(p, n) / r + white_noise(4.0 * P_K * $temperature / r, "thermal")`
  with `P_K` of `constants.vams` and r = 1 kΩ, between an input node at
  ground and the output, gives the `onoise_spectrum` 4.071372237219290e-09
  V/√Hz at every frequency from 1 Hz to 1 MHz at 27 °C, and the built-in
  resistor of the same deck gives 4.071371529487329e-09: a relative
  difference of 1.74e-7, which is what the exact `P_K` against the 2014
  CODATA value of the Boltzmann constant gives. The same numbers come from
  the ngspice-42 build of Ubuntu 24.04 (`42+ds-3build1`). A flicker source
  of power 1e-12 A²/Hz at 1 Hz and exponent 1.2 gives, with 100 Ω to ground,
  the spectrum the test computes from the thermal one to within 1e-11
  relative.
- A noise source on a branch from a terminal to the reference node, which
  the interface has no unknown for, is written with `UINT32_MAX` as its
  second node; ngspice-42 and ngspice-47 make it a source between the
  terminal and the ground (`a_noise_source_to_the_reference_node_is_heard_by_ngspice`).
- An instance line that names one node of a two-terminal model, `N1 p load`
  for `module load(p, n)`, gives `setup_instance` one terminal in ngspice 47,
  and `$port_connected(n)` reads 0: a model that conducts 1 mS from `p` to `n`
  while `n` is connected and 0.5 mS from `p` to the ground while it is open drew 1 mA and 0.5 mA at 1 V in the operating point and
  at every point of a transient run. The ngspice-42 build of Ubuntu 24.04
  (`42+ds-3build1`), which CI runs, refuses that line with `could not find a
  valid modelname`, so there the test checks the connected case only and says
  that it skipped the open one (measured 2026-12-28;
  `ngspice_tells_the_library_which_terminals_it_connected`).
- ngspice 42 (the same build) and ngspice 47 honour the step bound of §5.1.20:
  a 1 kΩ resistor with `$bound_step(1e-6)` in its analog block took 1005
  accepted time points over a 1 ms `.tran` run, the largest step 1.0e-6 s,
  where the same model with the call under a condition that never holds, and a
  model without `$bound_step`, each took 59 with a largest step of 2.0e-5 s.
  An infinite bound binds nothing. The decks are written without the
  `.option interp` the harness adds to a transient deck, as that option places
  the output on the print grid instead of the accepted points (measured
  2026-12-28; `ngspice_honours_the_step_bound_the_library_stores`). Both tests
  are in `tests/ngspice_ports_and_steps.rs` and reproduce with
  `cargo test -p compactc --test ngspice_ports_and_steps -- --nocapture`,
  where `NGSPICE_BIN` chooses the simulator.

These are observations of what a generated library needs to load, not the
DC, AC and transient parity checks of #14, which also cover macOS arm64.

### EKV 2.6

`tests/fixtures/osdi/ekv26.va` is the long-channel, n-channel drain current
of EPFL-EKV 2.6, written from the equations of the EPFL report its header
cites: pinch-off voltage, slope factor, forward and reverse currents and the
`E0` mobility reduction. The header lists the equations used, the short-channel,
charge, noise and extrinsic equations left out, and the temperature
conditions. `tests/ekv.rs` compares it with a second implementation of those
equations at stated points in weak, moderate and strong inversion and at
one point in accumulation. It checks that exchanging drain and source
negates the current, runs `check_jacobian` in the three inversion regions
in both orientations, and sweeps the gate in ngspice.

On 2026-12-28, on an Intel Xeon Platinum 8488C under Ubuntu 24.04, the gate
sweeps in ngspice 42 (Ubuntu package `42+ds-3build1`) and ngspice 47 (build
dated 2026-12-07) deviated from the reference by at most 8e-15 relative. In
ngspice 47, the sweep with the same source compiled by OpenVAF-Reloaded
v24.0.2mob differed from the compactc sweep by at most 1.3e-15 relative.
Run these commands from the repository root.

```sh
NGSPICE_BIN=/usr/bin/ngspice cargo test -p compactc --test ekv -- --nocapture
NGSPICE_BIN=/path/to/ngspice-47 OPENVAF_BIN=/path/to/openvaf-r \
  cargo test -p compactc --test ekv -- --nocapture
```

The decks set `reltol=1e-12` and `abstol=1e-18`. On the same host, at
0.35 V in the forward sweep, ngspice 47 gave 1.7e-14 A with the default
`abstol` of 1e-12 A and 2.5e-14 A with `abstol=1e-18`. To reproduce the
first mismatch, omit `abstol=1e-18` from the deck in `sweep` and rerun the
ngspice 47 test.

### IHP SG13G2 models

`tests/pdk_sg13g2.rs` is an opt-in comparison of five models of the open
IHP SG13G2 PDK, each compiled by `compactc` and by OpenVAF-Reloaded from the
same unmodified Verilog-A and run on the PDK's own cards in one ngspice
build: VBIC 1.3 (Gummel and output curves, current gain, `fT`, noise, a
switching and a thermal transient, over temperature, self-heating, excess
phase and zero parasitic resistances), R3_CMC (DC over bias, size and
temperature, and noise) and MOSVAR (capacitance against voltage at three
frequencies and three temperatures) and the MoM capacitors `cap_cmomi` and
`cap_cmomf` (DC, AC and transient). The test fetches the PDK files at a
pinned revision and checks their hashes; nothing of the PDK is committed,
and the normal test run skips it. The inputs, limits, decks, results and
the reproducing command are in
[`docs/pdk-comparisons/ihp-sg13g2.md`](../docs/pdk-comparisons/ihp-sg13g2.md).
In the recorded run every case is within the limits, with VBIC 1.3 compiled
with default settings at every temperature of the matrix.

### Integer operators

The integers of the language are signed and 32 bits wide (Accellera
Verilog-AMS LRM, 3.2). Over them `compactc::sema` folds the constant
expressions of parameter defaults, ranges and exclusions, `compactc::ad`
evaluates the DAG in-process, and the generated library evaluates them with
the `static inline` helpers `compactc_*` of its C, which reach every result
through unsigned arithmetic alone: no signed overflow, no conversion the C
standard leaves to the implementation and no shift of a negative value. The
three give the same results, which `tests/sema.rs`, `tests/ad.rs` and
`tests/codegen.rs` check against each other and against closed values:

- Decimal integer literals must fit in the signed 32-bit range in both
  defaults and analog equations. The spelling `-2147483648` is valid.
- The unary `+`, `-` and `~`, the sum, the difference, the product and the
  power `a ** b` with `b` not negative wrap where the result does not fit:
  `2147483647 + 1` is `-2147483648`, `2147483647 * 2147483647` is `1`, and
  `2 ** 31` is `-2147483648`. The product is taken over the integers, not
  over reals rounded first, so the low bits survive.
- `/` and `%` truncate the quotient toward zero (4.2.4): `-7 / 3` is `-2` and
  `-7 % 3` is `-1`. The one quotient that does not fit, `-2147483648 / -1`,
  wraps to `-2147483648`, and `-2147483648 % -1` is `0`. The language gives
  no result for a quotient by zero: compactc gives `0`, and the same value in
  a constant default and in a loaded library.
- A remainder by zero is an error (4.2.4), as is a power by a negative
  exponent, which has no integer value. In a constant default, bound or
  exclusion either is reported where it stands (`an integer remainder is
  taken by zero`) and fails the compilation. Elsewhere the node holds `nan`,
  and the error is reported where the evaluation reaches it:
  `Evaluated::failed` in-process. A loaded library’s `eval` includes
  `OSDI_EVAL_FATAL` (§6.6.2) alongside any task flags from that evaluation.
  `setup_model` reports a failed default or bound as an out-of-bounds
  error on its parameter. If a declared value or an `analog initial` block
  reaches either error, `setup_instance` sets the fatal flag. An executed assignment reports its error even if a
  later statement overwrites the variable. A skipped statement, ternary
  arm or short-circuited operand produces no error.
- The logical shifts `<<` and `>>` fill with zeros and take their count as
  unsigned: `1 << 31` is `-2147483648`, `-1 >> 1` is `2147483647`, and a
  count at or above the width after that reading gives `0`, so `1 << 32` and
  `1 << -1` are `0`. The count is read where the shift is evaluated, so a
  parameter may give it.
- `&`, `|`, `^` and `~^` act on the bits; `===` and `!==` compare the
  integers exactly, as none of them is unknown; the comparisons, `&&`, `||`
  and `!` give `0` or `1` over the signed values.
- Real promotion preserves the size and sign of a based literal.
  `32'h8000_0000 * 1.0` gives `2147483648.0`, and
  `32'sh8000_0000 * 1.0` gives `-2147483648.0`. Integer operators and
  integer storage use the low 32 bits. For example, `32'h8000_0000 >> 31`
  gives `1`, and `(32'h8000_0000 + 0) * 1.0` gives `-2147483648.0` after
  the integer addition.
- `abs`, `min` and `max` of integers are integers, and `abs` wraps as the
  negation does: `abs(-2147483648)` is `-2147483648`.
- Conversion from real to integer rounds ties away from zero and saturates
  at `2147483647` or `-2147483648`. Comparisons, subsequent arithmetic
  and promotion back to real all read that stored integer. The arithmetic
  shifts `<<<` and `>>>` and the unary reductions stand in no analog block
  (4.2.10, 4.2.11), which the semantic stage reports.

A bias-dependent integer expression, such as `((V(p, n) > 0.5) ? 3 : 7) & 5`,
gives different residuals on the two sides of its jump and a zero slope
inside each interval; the stamp holds the entries of the real terms alone,
and `Device::check_jacobian` passes at biases whose every perturbation stays
within its interval.
