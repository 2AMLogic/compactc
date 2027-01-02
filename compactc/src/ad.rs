//! Differentiation input: the static and the dynamic expressions of a module.
//!
//! [`lower`] takes one module of the typed HIR that [`sema::analyze`] makes
//! and writes every contribution of its analog block as two expressions over
//! the unknowns of the circuit: a static expression, which stands on its
//! own, and a charge, whose time derivative the simulator adds. Both share
//! one directed acyclic graph of nodes, in which equivalent subexpressions
//! are one node. The noise functions a contribution adds (4.6.4) are nodes
//! of the same DAG, apart from the contributions. A `ddx` in the model is a
//! node of the same DAG: the derivative the chain rule below makes, written
//! where the model reads it. The clauses cited are those of the published
//! Accellera Verilog-AMS LRM, with the clause numbers of Accellera Std
//! VAMS-2023 and of version 2.4, which agree for every clause cited.
//!
//! ```
//! use compactc::ad::{self, Input, NodeKind};
//! use compactc::preproc::{preprocess_source, Options as SourceOptions};
//! use compactc::sema::{self, Side};
//! use compactc::syntax;
//!
//! let out = preprocess_source(
//!     "resistor.va",
//!     concat!(
//!         "`include \"disciplines.vams\"\n",
//!         "module resistor(p, n);\n",
//!         "  inout p, n;\n",
//!         "  electrical p, n;\n",
//!         "  branch (p, n) ab;\n",
//!         "  parameter real r = 1k from (0:inf);\n",
//!         "  analog V(ab) <+ r * I(ab);\n",
//!         "endmodule\n",
//!     ),
//!     &SourceOptions::default(),
//! )
//! .unwrap();
//! let parsed = syntax::parse(&out, &syntax::Options::default());
//! let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
//! let [module] = analyzed.modules() else { panic!("one module") };
//!
//! let lowered = ad::lower(module, &ad::Options::default());
//! assert!(!lowered.has_errors(), "{}", lowered.render(&out));
//!
//! let ab = module.branch("ab").expect("the named branch");
//! let contribution = lowered.contribution(ab).expect("the branch is contributed to");
//! // The potential is contributed and no charge is stored: a resistor.
//! assert_eq!((contribution.side, contribution.charge), (Side::Potential, None));
//! // r * I(ab): a product of the parameter and of the flow the branch is read for.
//! let NodeKind::Binary { lhs, rhs, .. } = lowered[contribution.static_part.unwrap()].kind
//! else {
//!     panic!("a product")
//! };
//! assert!(matches!(lowered[lhs].kind, NodeKind::Input(Input::Param(_))));
//! assert!(matches!(
//!     lowered[rhs].kind,
//!     NodeKind::Input(Input::Probe { branch, side: Side::Flow }) if branch == ab
//! ));
//! assert!(lowered.inputs().contains(&Input::Probe { branch: ab, side: Side::Flow }));
//! ```
//!
//! # What becomes of a contribution
//!
//! `I(a, b) <+ e;` adds `e` to the flow of the branch from `a` to `b`, and
//! `V(a, b) <+ e;` to its potential (5.6.1). The lowering splits `e` into a
//! static part `s` and a charge `q`, so that `e` is `s + ddt(q)`. `ddt` is
//! the time derivative (4.5.3), which is linear: `ddt(x) + ddt(y)` is the
//! derivative of `x + y`, and a factor that stays constant in time passes
//! through it, so `c * ddt(v)` is the derivative of `c * v` when `c` depends
//! on nothing but parameters and the temperature. The contributions to one
//! branch signal add. An executed contribution to the opposite side discards
//! the old side and its accumulated value. With no executed contribution a
//! source defaults to zero flow (5.6.1.3, 5.6.5). A parameter may therefore
//! select the source type for an instance. A contribution written in reverse,
//! `I(b, a) <+ e;`, contributes `-e` to the branch as it is declared, and an
//! access written the other way round, `I(b, a)`, reads the negative of the
//! branch signal (5.4.1).
//!
//! What cannot be written that way is reported where it stands and left out:
//! a `ddt` of an expression that holds `ddt`, a `ddt` multiplied or divided
//! by an expression that depends on the bias, a `ddt` under a condition that
//! depends on the bias, and a function or a comparison of a `ddt`. None of
//! these is moved into a charge: `g * ddt(q)` is not written as the
//! derivative of `g * q`, which differs from it by `q * ddt(g)`.
//!
//! # `idt`
//!
//! `idt(x)` and `idt(x, ic)` (4.5.4) each add one unknown `y`, the value of
//! the call, with the row `ddt(y) - x = 0`. With an initial value the row is
//! `y - ic = 0` where [`Input::HoldsInitialCondition`] is set, at an
//! operating point, and the Jacobian has the derivatives through `ic` there.
//! Without one the operating point has `x = 0`, which needs a feedback path
//! through the circuit to give `y`; with none the matrix is singular and the
//! simulator, not the lowering, fails. In an arm of an `if` or a `case` that
//! a parameter does not select, the row is `y = 0`. In an operand of `&&`,
//! `||` or `? :` the integrator runs whether or not the operand is read
//! (4.2.3). See [`Integral`].
//!
//! For an integrand `s + ddt(q)`, the integrated charge is `y - q`.
//! Without a preceding operating point, the first transient solve supplies
//! the initial charge `ic - q` to the first backward-Euler equation.
//!
//! # Variables and control flow
//!
//! An assignment names the value of its expression (5.7), so a variable is
//! replaced by the expression last assigned to it, and a variable nothing
//! has assigned yet stands at the value its declaration and the `analog
//! initial` blocks left it with, or at zero. An `if` statement (5.8.1) runs
//! one of its arms: after it, a variable an arm assigns holds the value of
//! the arm that ran, and a variable an arm does not assign keeps the value
//! it had. Each is a selection, `condition ? then : otherwise`, over the
//! values of the two paths. A `case` statement (5.8.3) is a chain of the
//! same selections,
//! each over the equality of the selector with one of its labels, with its
//! `default` item last. A contribution inside an arm contributes its value
//! where the arm runs and nothing elsewhere.
//!
//! A selection evaluates its condition and the one alternative it chooses,
//! and nothing of the other (4.2), so an arm that does not run is not
//! evaluated whatever its domain: the `sqrt` the diode evaluates below its
//! built-in potential is not evaluated above it, where its argument is
//! negative. The logical operators (4.2) are lowered the same way, as each
//! stops at the operand that settles it.
//!
//! # Loops
//!
//! A loop (5.9) whose count the lowering can find is unrolled: its statement
//! is lowered once for each time the loop runs it, from the first assignment
//! and the condition of a `for` loop, from the condition of a `while` loop,
//! or from the count of a `repeat` loop, which is read once, before the loop
//! (5.9.1). The count is found where the condition depends on nothing but
//! constants and on the variables the analog block assigns from them, with
//! the operators, the mathematical functions and the selections of the DAG
//! over constants evaluated as the DAG evaluates them. The loops of a module
//! may unroll to [`MAX_ITERATIONS`] iterations in all, a loop nested in
//! another counting each of its own with those of the one around it; past
//! that, a loop is reported and left out.
//!
//! Any other loop runs when an instance is set up, and `eval` reads what it
//! left, as [`Input::LoopValue`], whose derivative is zero. Its condition or
//! count, and every value it assigns, may depend on constants, parameters,
//! `$param_given`, `$temperature` and `$vt` only, and so may a value a
//! variable it assigns holds before it. One that reads a branch signal,
//! `$mfactor`, a simulation parameter or `$port_connected` is reported where
//! the outermost such loop stands. So is a system task in a loop that runs
//! at setup. The loop runs where the conditions that lead to it hold, so
//! those must be decidable at setup too: a loop under a condition on the
//! bias is reported, as running it could fail an instance, or spend its
//! iterations, on a path no evaluation takes. The phase in which a system
//! task runs is such a condition: a loop in a function called for a task's
//! argument alone is reported. A `$limit` call in a loop, and a value
//! assigned in it that a later assignment replaces, count as what the loop
//! reads. The loops of an instance may
//! take [`MAX_RUNTIME_ITERATIONS`] iterations in all. Past that the setup
//! reports a fatal error to the simulator, and [`Lowered::evaluate`] says
//! the evaluation failed.
//!
//! Local parameters take their values from their initializers (4.7.1,
//! 5.3.2). The semantic stage reports a contribution in a loop (5.9) and an
//! analog operator in one (4.5.15) before this stage. Each iteration lowers
//! its assignments, conditionals, inlined function bodies and system tasks
//! in execution order.
//!
//! # Setup values
//!
//! A variable declared with a value holds it before anything else (3.2).
//! The `analog initial` blocks of a module run once, before the simulation,
//! and act as one block in the order they are written (5.2.1): each reads
//! that value, and their assignments leave each variable the value of its
//! last assignment, over the declared value where no block assigns it.
//! These expressions can read the instance multiplier and simulator
//! parameters supplied at setup. [`Lowered::setup_values`] lists
//! the initial values needed by contributions, noise sources and tasks.
//! A simulator computes each once at instance setup. The analog block
//! reads it as [`Input::Setup`],
//! which stays constant in time as a parameter does. A variable assigned in
//! both blocks holds the setup value until the analog block assigns it.
//! What stands under `@(initial_step)` (5.10.2) is computed with these
//! values, after the `analog initial` blocks. A block that this cannot
//! reproduce, as one that reads a variable the analog block assigns, is
//! reported.
//! The lowering reports contributions, access functions, analog operators
//! and any statements or expressions left out by the semantic stage.
//!
//! # The DAG
//!
//! Every node is one operation over the nodes it reads, and the nodes it
//! reads come before it. Two nodes are one node when they are the same
//! operation over the same nodes and the same constants, with the operands
//! of a commutative operation taken in one order; nothing else is rewritten,
//! so no node gives way to an algebraic identity that `inf`, `nan` or a
//! signed zero would tell apart. `exp` and `limexp` (4.5.13) are different
//! nodes, and `**` and `pow` are one function (4.2, 4.3.1). Every node keeps
//! the span of the source it was first written in and says whether it
//! depends on no branch signal, which is what lets a factor pass through
//! `ddt`.
//!
//! A fallible `$table_model` call checks the range its value needs where the
//! call runs. The outer partial of a two-dimensional table can need one more
//! isoline. That is checked where the partial is read: where a `ddx` runs, in
//! its task or noise argument if it stands in one, or with the Jacobian
//! entries or the limiting right-hand side that read it.
//!
//! The inputs are the branch signals the model reads, its parameters, the
//! circuit temperature (`$temperature`, 9.15), whether a parameter was given
//! (`$param_given`, clause 9), whether the simulator connected a port of
//! the instance (`$port_connected`, clause 9) and the values the
//! declarations and the `analog initial` blocks left the variables with;
//! `$vt` is a node over the temperature it is given, or over the circuit
//! temperature (clause 9). A simulation
//! parameter (`$simparam`, 9.15) is an input, `nan` where the simulator
//! supplies none. A call with a default tests the presence of the name
//! independently of its value, which can itself be NaN. The
//! multiplier of the instance (`$mfactor`, 6.3.6) is an input: the DAG
//! describes one device, and the scaling of 6.3.6 is the generated library's
//! `eval`. Every node has a real value.
//! An integer expression of the language is a real here that
//! stands for an integer of 32 bits (3.2): its operators are
//! [`NodeKind::IntUnary`] and [`NodeKind::IntBinary`], taken over the
//! integers and wrapping where the result does not fit, with the quotient
//! and the remainder truncating toward zero (4.2.4); its division by zero is
//! zero, its remainder by zero and its power by a negative exponent have no
//! value, which [`Lowered::evaluate`] reports and a generated library
//! reports during setup or evaluation. A real converted to an integer rounds to the
//! nearest integer (4.2), saturating where no integer of 32 bits holds it
//! after rounding.
//!
//! # The Jacobian
//!
//! [`Lowered::differentiate`] takes the DAG of a lowering pass and adds the
//! derivative of every contribution with respect to every branch signal
//! the DAG reads, by the chain rule over each node: a sum differentiates term
//! by term, a product by Leibniz's rule, a quotient `u / v` as
//! `(u' - (u / v) v') / v`, and each mathematical function by its own
//! derivative over the derivatives of its arguments, `limexp` by the slope of
//! the arm it takes, and `$vt` over a temperature by `P_K / P_Q`. The
//! derivative nodes join the same DAG, so a derivative shares its
//! subexpressions with the expressions it came from and with every other
//! derivative: `d(exp(x))/dx` is the node of `exp(x)` itself, and
//! `d(sqrt(x))/dx` divides by twice the node of `sqrt(x)`. The derivative of
//! a selection is the selection of the two alternatives' derivatives over the
//! same condition, so it gives the derivative of the arm that runs and never
//! evaluates the other, whatever its domain. A remainder `u % v` is
//! `u - n v` between its jumps, with `n` the whole quotient, so its
//! derivative is `u' - n v'`. The comparisons, the logical operators, the
//! integer operators, `floor`, `ceil` and the integer conversions are
//! constant between their jumps, and their derivative is zero.
//!
//! ```
//! use compactc::ad::{self, Inputs};
//! use compactc::preproc::{preprocess_source, Options as SourceOptions};
//! use compactc::sema;
//! use compactc::syntax;
//!
//! let out = preprocess_source(
//!     "rc.va",
//!     concat!(
//!         "`include \"disciplines.vams\"\n",
//!         "module rc(p, n);\n",
//!         "  inout p, n;\n",
//!         "  electrical p, n;\n",
//!         "  parameter real r = 1k;\n",
//!         "  parameter real c = 1p;\n",
//!         "  analog I(p, n) <+ V(p, n) / r + c * ddt(V(p, n));\n",
//!         "endmodule\n",
//!     ),
//!     &SourceOptions::default(),
//! )
//! .unwrap();
//! let parsed = syntax::parse(&out, &syntax::Options::default());
//! let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
//! let [module] = analyzed.modules() else { panic!("one module") };
//!
//! let differentiated = ad::lower(module, &ad::Options::default())
//!     .differentiate(module, &ad::Options::default());
//! assert!(!differentiated.jacobian().has_errors());
//! let (lowered, jacobian) = (differentiated.lowered(), differentiated.jacobian());
//! let (p, n) = (module.node("p").unwrap(), module.node("n").unwrap());
//!
//! let mut inputs = Inputs::new();
//! inputs.set(ad::Input::Param(module.param("r").unwrap()), 1.0e3);
//! inputs.set(ad::Input::Param(module.param("c").unwrap()), 2.0e-12);
//! let evaluated = lowered.evaluate(&inputs);
//! // The current leaves p and enters n: the conductance and the capacitance
//! // are each stamped four times over, with the sign of the incidence.
//! let value = |row, col, charge: bool| {
//!     let entry = jacobian.entry(row, col).expect("the entry");
//!     evaluated.value(if charge { entry.charge } else { entry.static_part }.unwrap())
//! };
//! assert_eq!(value(p, p, false), Some(1.0e-3));
//! assert_eq!(value(p, n, false), Some(-1.0e-3));
//! assert_eq!(value(n, p, false), Some(-1.0e-3));
//! assert_eq!(value(n, n, false), Some(1.0e-3));
//! assert_eq!(value(p, p, true), Some(2.0e-12));
//! assert_eq!(value(n, n, true), Some(2.0e-12));
//! ```
//!
//! A branch potential is the difference of its terminal voltages (5.4.1), and a flow
//! contributed to a branch leaves the terminal the branch starts from and
//! enters the one it ends at (5.6.1), so the residual of a node is the sum of
//! the flows that leave it through the branches of the module less those that
//! enter it, and the ground has no residual (3.6.4). The Jacobian entry
//! `(k, m)` is the derivative of the residual of `k` with respect to the
//! voltage of `m`: each branch potential a contribution reads becomes `+1` at
//! the column of the terminal it starts from and `-1` at that of the one it
//! ends at, and what every branch that meets two nodes contributes to a pair
//! adds. For `I(p, n) = g * V(p, n)` and `Q(p, n) = c * V(p, n)` that gives
//! `[[g, -g], [-g, g]]` and `[[c, -c], [-c, c]]` in `(p, n)` order, and with
//! `n` grounded `[[g]]` and `[[c]]`. The static part gives the resistive
//! Jacobian and the charge the reactive one, which the simulator scales by
//! its time derivative.
//!
//! A branch with a potential contribution or a current probe has a current
//! unknown `i`. It stamps `+i` and `-i` into terminal KCL. Its own row is
//! `V - s - ddt(q) = 0` for a potential source, or `i - s - ddt(q) = 0`
//! for a flow source (5.4.2.2, 5.6.6). The latter row uses a unit resistance
//! to express the mismatch in volts. Reading the current of an unsourced
//! branch makes it an ideal ammeter, with row `V = 0` (5.4.2.1). The same
//! chain rule differentiates these rows and the currents read by other
//! equations. A switched branch selects the left side at the same time as
//! the retained contribution. Both modes use the same current unknown.
//!
//! The exception is a [`Collapsible`] branch: one with an internal node, whose
//! current is not read, whose potential contributions are the constant zero
//! and whose source type is fixed at setup. It has no current unknown. As a
//! flow source it stamps its flow into KCL; as the zero potential source its
//! two nodes are merged by the simulator.
//!
//! The entries are structural: one stands for every pair of nodes whose
//! derivative is not zero in every arm of every selection, so the stamp is
//! the same at every bias and its value is that of the arm that runs. Nothing
//! is differentiated again at a bias: the derivative nodes are evaluated with
//! the rest of the DAG, and [`Lowered::evaluate`] reaches them from the
//! contributions.
//!
//! # `ddx`
//!
//! `ddx(e, V(p))` is the derivative of `e` with respect to the voltage of
//! `p` (4.5.6), and the lowering writes it as a node of the DAG with the
//! rules above, so that it shares its subexpressions with `e` and with the
//! Jacobian: for `e` reading `V(p, n)` alone, `ddx(e, V(p))` is the node the
//! stamp gives the `(p, p)` entry of a contribution of `e`. The second
//! argument names one node voltage, and a branch current that `e` reads is an
//! unknown of its own, held fixed. A voltage to the ground, `V(p)`, and a voltage to a ground declared
//! explicitly, `V(p, g)`, are the same unknown whichever way round the
//! branch is written, and `V(g, p)` is its negative. The first argument may
//! read the voltage of `p` through every branch that meets it, and each
//! branch potential the DAG reads contributes its derivative with the sign
//! of its incidence, `+1` where `p` is the terminal the branch starts from
//! and `-1` where it is the one it ends at: the derivative of
//! `k V(p, n) V(p, q)` with respect to `V(p)` is `k (V(p, q) + V(p, n))`,
//! and with respect to `V(n)` is `-k V(p, q)`. An expression that reads no
//! branch meeting `p` gives zero, and so contributes nothing. The second
//! argument is not read for its value, and adds no input to the DAG.
//!
//! ```
//! use compactc::ad::{self, Input, Inputs};
//! use compactc::preproc::{preprocess_source, Options as SourceOptions};
//! use compactc::sema::{self, Side, Terminal};
//! use compactc::syntax;
//!
//! let out = preprocess_source(
//!     "ddx.va",
//!     concat!(
//!         "`include \"disciplines.vams\"\n",
//!         "module m(p, n, q);\n",
//!         "  inout p, n, q;\n",
//!         "  electrical p, n, q;\n",
//!         "  parameter real k = 2.0;\n",
//!         "  analog begin\n",
//!         "    I(p, n) <+ ddx(k * V(p, n) * V(p, q), V(p));\n",
//!         "    I(q, n) <+ ddx(k * V(p, n) * V(p, q), V(n));\n",
//!         "  end\n",
//!         "endmodule\n",
//!     ),
//!     &SourceOptions::default(),
//! )
//! .unwrap();
//! let parsed = syntax::parse(&out, &syntax::Options::default());
//! let analyzed = sema::analyze(parsed.items(), &sema::Options::default());
//! let [module] = analyzed.modules() else { panic!("one module") };
//!
//! let lowered = ad::lower(module, &ad::Options::default());
//! assert!(!lowered.has_errors(), "{}", lowered.render(&out));
//! // The DAG reads the two potentials the first argument reads, and neither
//! // of the second arguments: those name an unknown, and read no value.
//! let branch = |from: &str, to: &str| {
//!     let (from, to) = (module.node(from).unwrap(), module.node(to).unwrap());
//!     module
//!         .branches
//!         .iter()
//!         .position(|branch| {
//!             (branch.from, branch.to) == (Terminal::Node(from), Terminal::Node(to))
//!         })
//!         .map(sema::BranchId)
//!         .expect("the unnamed branch")
//! };
//! let mut inputs = Inputs::new();
//! inputs.set(Input::Probe { branch: branch("p", "n"), side: Side::Potential }, 2.0);
//! inputs.set(Input::Probe { branch: branch("p", "q"), side: Side::Potential }, 1.0);
//! inputs.set(Input::Param(module.param("k").unwrap()), 2.0);
//! assert_eq!(lowered.inputs().len(), 3);
//! let evaluated = lowered.evaluate(&inputs);
//! let current = |from: &str, to: &str| {
//!     evaluated.contribution(&lowered, branch(from, to)).unwrap().0
//! };
//! // k (V(p, q) + V(p, n)) = 2 (1 + 2), and -k V(p, q) = -2.
//! assert_eq!(current("p", "n"), Some(6.0));
//! assert_eq!(current("q", "n"), Some(-2.0));
//! ```
//!
//! A second argument across two nets that are not the ground names no one
//! unknown, and the semantic stage reports it there. What the lowering
//! reports where it stands is a `ddx` with respect to the flow of a branch,
//! as the second argument takes node voltages only, and one
//! whose first argument holds `ddt`, which is neither a static expression
//! nor the time derivative of a charge.
//!
//! # Noise sources
//!
//! The noise functions `white_noise`, `flicker_noise`, `noise_table` and
//! `noise_table_log` (4.6.4) add a noise source to the flow of the branch a
//! contribution writes, and nothing to the value the contribution adds in
//! every other analysis: so the residuals and the Jacobian are those of the
//! contribution without them. Each source is one [`NoiseSource`] over the
//! same DAG. Its argument is the power times the square of the factor the
//! function is multiplied by, and the exponent of a flicker source is a node
//! of its own; the density of a white source is its argument, and that of a
//! flicker source is its argument over `f^exp`, which
//! [`Evaluated::noise_density`] evaluates. A table source keeps its table
//! as it was sorted by the semantic stage, and its argument is the square of
//! its factor alone: its density is the table interpolated at the frequency
//! (4.6.4.3, 4.6.4.4), linearly in the frequency or in the base-10
//! logarithms of both, times its argument. A
//! contribution under a condition that depends on the bias adds its noise
//! where the arm runs and nothing elsewhere: the argument is a selection
//! over zero. A noise source contributed to a potential, and a power or a
//! factor that holds `ddt`, are reported where they stand.
//!
//! # The system tasks
//!
//! The tasks that report a message or end the simulation (9.4, 9.7) are
//! [`Lowered::messages`], in the order they are written: each with the node
//! of every argument it displays, the format it displays it with, and the
//! conditions of the statements that lead to it with the way each goes. An
//! argument is a value, so one that holds `ddt` is reported where it
//! stands. What a task does with its message is for the stage that evaluates
//! the DAG: the generated library sends it through `osdi_log` where its rule
//! lets it report ([`crate::codegen`]).
//!
//! `$bound_step(expr)` is [`Lowered::bound_steps`], the same way: the node
//! of the largest time step allowed, and the conditions that lead to it.
//! [`Evaluated::bound_step`] is the smallest step the calls an evaluation
//! reaches ask for, and infinite where it reaches none, as a call that does
//! not run binds nothing. `$discontinuity` is lowered to nothing: what it
//! tells the simulator is for the stage that evaluates the DAG, and OSDI
//! v0.3 carries none of it ([`crate::codegen`]).
//!
//! # `$limit`
//!
//! `$limit(access, "name", args)` (9.17.3) is a [`NodeKind::Limit`] node
//! over the node of its access function and the nodes of its arguments. Its
//! value is the access function's value, limited from iteration to iteration
//! by the built-in function of the simulator the string names: what the
//! simulator returns for it, which depends on the value of the previous
//! iteration and is its business alone. Nothing here calls that function.
//! [`Lowered::evaluate`] gives the node the value of its access function, as
//! the generated library does where the simulator disables limiting (OSDI
//! v0.3 §6.5.9), and [`Lowered::limits`] lists the calls with the conditions
//! that lead to each, which a stage that calls the limiting function runs
//! where every one of them holds (§3.8-§3.9, [`crate::codegen`]). Every
//! call of the source is a node of its own, however alike two are written,
//! and so keeps a previous value of its access function of its own.
//!
//! The model is evaluated at the limited value, and its Jacobian is the one
//! it has there: the derivative of a `Limit` node with respect to its access
//! function is one, whatever its arguments, so the chain rule gives every
//! entry the derivative it would have without `$limit`. The SPICE
//! right-hand side of §2.4 needs more: evaluated at a limited value, the
//! linearization is taken from there, and the term that moves it there is
//! the derivative of each residual with respect to the `Limit` node times
//! the change the limiting function made. [`Jacobian::limit_gradient`] gives
//! that derivative of each residual part for each call, the two parts apart
//! as [`Jacobian::residual`] does, and [`Jacobian::limits`] counts the
//! calls. A residual that reads a call through a selection has the
//! derivative of the arm that runs, and the generated library multiplies it
//! by a change of zero where the call did not run.
//!
//! [`Jacobian::residual`]: Jacobian::residual
//!
//! # Diagnostics
//!
//! What the lowering does not take is reported where it stands: a statement
//! or an expression the semantic stage left out; `casex` and `casez`, which
//! compare bits; the analog operators other than `ddt`, `ddx`, `idt` and
//! `limexp`; the reset and the tolerance of `idt`;
//! a `ddx` with respect to the flow of a branch or of an expression that
//! holds `ddt`; a bias-dependent change of source type; a flow through a
//! port (`I(<p>)`); and a noise source contributed to a potential, or one
//! whose power or factor holds `ddt`. In an `analog
//! initial` block, a contribution, an access function, an analog operator
//! or a system task, which need the solution the block runs before or the
//! simulation it runs in, are reported where they stand as well. One pass
//! records at most
//! [`Options::max_diagnostics`] of them and counts the rest. Nothing in a HIR
//! makes a pass panic or loop.
//!
//! [`sema::analyze`]: crate::sema::analyze
//! [`Lowered::setup_values`]: Lowered::setup_values
//! [`Input::Setup`]: Input::Setup

mod loops;
mod table;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Index;

pub use crate::preproc::{Diagnostic, Diagnostics, Kind, Preprocessed, Span};
use crate::sema::NodeId as CircuitNode;
use crate::sema::NodeKind as CircuitNodeKind;
use crate::sema::{
    AnalogOperator, ArgumentSteps, BinaryOp, BranchId, CaseItem, CaseKind, Expr, ExprKind,
    Function, LoopKind, LoopStmt, MathFunction, Module, Number, Orientation, ParamId, Part, Probe,
    Side, Stmt, StmtKind, Task, Terminal, Type, UnaryOp, VarId,
};
pub use loops::MAX_RUNTIME_ITERATIONS;
pub(crate) use loops::{LoopTest, Loops, RuntimeLoop};

pub use crate::sema::{
    Format, LimitFunction, NoiseFunction, NoisePoint, SimParamId, TableId, TaskKind,
};

mod event;

/// How many iterations the loops of a module may run in all, counted as
/// the lowering unrolls them: one for every time any loop runs its
/// statement, with the loops it is nested in. Past this many, a loop is
/// reported where it stands and left out.
pub const MAX_ITERATIONS: usize = 1024;

/// The Boltzmann constant, in J/K: `P_K` of `constants.vams`, exact in the
/// SI. `$vt` multiplies a temperature by it (Accellera Verilog-AMS LRM,
/// clause 9).
const P_K: f64 = 1.380649e-23;

/// The elementary charge, in C: `P_Q` of `constants.vams`, exact in the SI.
/// `$vt` divides by it (Accellera Verilog-AMS LRM, clause 9).
const P_Q: f64 = 1.602176634e-19;

fn thermal_voltage(temperature: f64) -> f64 {
    P_K * temperature / P_Q
}

/// Settings of a lowering pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The greatest number of diagnostics one pass records.
    pub max_diagnostics: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_diagnostics: 100,
        }
    }
}

/// A node of the expression DAG. The nodes a node reads have smaller ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub usize);

/// The simulator conditions under which a system task evaluates its arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TaskPhase {
    /// A time-domain evaluation, in which `$bound_step` can set a bound.
    Transient,
    /// The first repeated time and bias, when ordinary message tasks run.
    FirstRepeat,
    /// No fatal message had been reported at the start of this evaluation.
    BeforeFatal,
}

impl TaskPhase {
    fn for_message(kind: TaskKind) -> Self {
        if kind == TaskKind::Fatal {
            Self::BeforeFatal
        } else {
            Self::FirstRepeat
        }
    }
}

/// An input of the DAG: a value the circuit or the instance supplies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Input {
    /// Whether a system task can run in this evaluation.
    TaskPhase(TaskPhase),
    /// The potential or the flow of a branch, in the orientation the branch
    /// is declared in (Accellera Verilog-AMS LRM, 5.4.1).
    Probe { branch: BranchId, side: Side },
    /// A parameter of the module (Accellera Verilog-AMS LRM, 3.4).
    Param(ParamId),
    /// The circuit temperature, `$temperature` (Accellera Verilog-AMS LRM,
    /// 9.15), in kelvin.
    Temperature,
    /// Simulation time in seconds during this evaluation (OSDI v0.3 §5.10.2).
    Abstime,
    /// Whether a parameter was given a value from outside the module,
    /// `$param_given` (Accellera Verilog-AMS LRM, clause 9): 1 or 0.
    Given(ParamId),
    /// Whether the simulator connected the port of the instance,
    /// `$port_connected` (Accellera Verilog-AMS LRM, clause 9): 1 or 0. The
    /// value is fixed when the instance is set up, and depends on no branch
    /// signal.
    Connected(CircuitNode),
    /// The number of identical devices the instance stands for, `$mfactor`
    /// (Accellera Verilog-AMS LRM, 6.3.6, 9.18).
    Mfactor,
    /// The value of a real simulation parameter the simulator supplies,
    /// `$simparam` (Accellera Verilog-AMS LRM, 9.15): `nan` where it
    /// supplies none. A call with a default separately tests presence.
    SimParam(SimParamId),
    /// The value a variable holds after its declaration and the
    /// `analog initial` blocks (Accellera Verilog-AMS LRM, 3.2, 5.2.1),
    /// which an instance computes once, when it is set up, from
    /// [`Lowered::setup_values`], and which stays constant in time as a
    /// parameter does.
    Setup(VarId),
    /// The value a variable has where an iteration of the loop `id` begins,
    /// read inside a loop that runs when an instance is set up.
    LoopStart { id: usize, var: VarId },
    /// The value the loop `id`, which runs when an instance is set up, left
    /// the variable with. It stays constant in time.
    LoopValue { id: usize, var: VarId },
    /// The value of an `idt` call (Accellera Verilog-AMS LRM, 4.5.4), by its
    /// index in [`Lowered::integrals`]: an unknown of the circuit.
    Integral(usize),
    /// Whether this evaluation holds every `idt` that has an initial value
    /// at it, as an operating point does (4.5.4): 1 or 0, and 1 where
    /// [`Inputs`] does not set it.
    HoldsInitialCondition,
    /// Whether the simulator is seeding charge history without a solved
    /// operating point, on the first evaluation of the first step.
    SeedingHistory,
    /// Duration of the first step without an operating point while Newton
    /// solves it, including retries. Zero elsewhere.
    InitialStepSize,
}

/// What a node of the DAG is.
#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    /// A constant.
    Const(f64),
    /// An input of the circuit or of the instance.
    Input(Input),
    /// Whether the simulator supplied a value for this name (LRM 9.15).
    SimParamGiven(SimParamId),
    /// The unary `-`, or the logical `!` of a real, over its operand
    /// (Accellera Verilog-AMS LRM, 4.2).
    Unary {
        /// The operator.
        op: UnaryOp,
        /// What it is applied to.
        operand: NodeId,
    },
    /// A binary operator over its two operands (Accellera Verilog-AMS LRM,
    /// 4.2): the arithmetic operators, `%` and the comparisons. `**` is
    /// [`NodeKind::Function`] with `pow`, as the language makes them one
    /// function.
    Binary {
        /// The operator.
        op: BinaryOp,
        /// The operand on the left.
        lhs: NodeId,
        /// The operand on the right.
        rhs: NodeId,
    },
    /// `condition ? then : otherwise` (Accellera Verilog-AMS LRM, 4.2), and
    /// the selection a conditional statement makes. Its value is `then` when
    /// the condition is not zero and `otherwise` when it is zero; the
    /// alternative not chosen is not evaluated.
    Select {
        /// What chooses between the two.
        condition: NodeId,
        /// The value when the condition is not zero.
        then: NodeId,
        /// The value when the condition is zero.
        otherwise: NodeId,
    },
    /// A mathematical function (Accellera Verilog-AMS LRM, 4.3).
    Function {
        /// The function.
        function: MathFunction,
        /// The arguments, in order.
        args: Vec<NodeId>,
    },
    /// `limexp`, kept apart from `exp` (Accellera Verilog-AMS LRM, 4.5.13).
    Limexp(NodeId),
    /// Linear interpolation on isolines (VAMS-2023 §9.21).
    TableModel {
        /// The immutable data of the source call.
        table: TableId,
        /// Lookup coordinates, outermost first.
        args: Vec<NodeId>,
        /// Take the partial derivative in each marked dimension.
        partial: [bool; 2],
    },
    /// Zero where a `$table_model` lookup is within the range its controls
    /// allow, and no value elsewhere. It keeps a forbidden extrapolation
    /// apart from a lookup whose arithmetic gives `nan`.
    TableRange {
        /// The immutable data of the source call.
        table: TableId,
        /// Lookup coordinates, outermost first.
        args: Vec<NodeId>,
        /// Check what the partial in the outer dimension reads.
        slope: bool,
    },
    /// `$limit(access, "name", args)` (Accellera Verilog-AMS LRM, 9.17.3):
    /// the value of `value`, the access function, as a built-in limiting
    /// function of the simulator `function` limits it from iteration to
    /// iteration, over `args`. The evaluation gives the value of the access
    /// function; the derivative with respect to `value` is one.
    Limit {
        /// The call site after macro expansion and function inlining.
        site: usize,
        /// The limiting function of the simulator.
        function: LimitFunction,
        /// The access function whose value is limited, in the orientation it
        /// is written in.
        value: NodeId,
        /// The arguments of the limiting function after its name.
        args: Vec<NodeId>,
    },
    /// `$vt`: the thermal voltage at the temperature given, or at the
    /// circuit temperature when none is (Accellera Verilog-AMS LRM, clause
    /// 9).
    Vt {
        /// The temperature, in kelvin, when the model gives one.
        temp: Option<NodeId>,
    },
    /// Its operand rounded to a whole real, as used in the derivative of a real remainder.
    Round(NodeId),
    /// Conversion to a signed 32-bit integer, rounding ties away from zero
    /// and saturating at either end (Accellera Verilog-AMS LRM, 4.2).
    ToInteger(NodeId),
    /// `-x` or `~x` over an integer of 32 bits (Accellera Verilog-AMS LRM,
    /// 4.2): its operand taken as an integer, and the result one, which
    /// wraps where it does not fit.
    IntUnary {
        /// The operator.
        op: UnaryOp,
        /// What it is applied to.
        operand: NodeId,
    },
    /// An operator over two integers of 32 bits (Accellera Verilog-AMS LRM,
    /// 4.2): the sum, the difference, the product, the quotient, the
    /// remainder and the power; the logical shifts; the case equality; and
    /// the bit-wise operators. Each operand is taken as an integer, and the
    /// result is one, which wraps where it does not fit. A remainder by
    /// zero and a power by a negative exponent have no value, which the
    /// evaluation reports ([`Lowered::evaluate`]).
    IntBinary {
        /// The operator.
        op: BinaryOp,
        /// The operand on the left.
        lhs: NodeId,
        /// The operand on the right.
        rhs: NodeId,
    },
}

impl NodeKind {
    /// The nodes this node reads, in the order they are written.
    pub fn operands(&self) -> Vec<NodeId> {
        use NodeKind::*;
        match self {
            Const(_) | Input(_) | SimParamGiven(_) => Vec::new(),
            Unary { operand, .. }
            | Limexp(operand)
            | Round(operand)
            | ToInteger(operand)
            | IntUnary { operand, .. } => {
                vec![*operand]
            }
            Binary { lhs, rhs, .. } | IntBinary { lhs, rhs, .. } => vec![*lhs, *rhs],
            Limit { value, args, .. } => std::iter::once(*value)
                .chain(args.iter().copied())
                .collect(),
            Select {
                condition,
                then,
                otherwise,
            } => vec![*condition, *then, *otherwise],
            Function { args, .. } | TableModel { args, .. } | TableRange { args, .. } => {
                args.clone()
            }
            Vt { temp } => temp.iter().copied().collect(),
        }
    }

    /// `path` holds the conditions that lead to the node, which tell the
    /// calls of `$limit` apart and no other node.
    fn key(&self, path: &[(NodeId, bool)]) -> Key {
        use NodeKind::*;
        match self {
            Const(value) => Key::Const(value.to_bits()),
            Input(input) => Key::Input(*input),
            SimParamGiven(id) => Key::SimParamGiven(*id),
            Unary { op, operand } => Key::Unary(*op, *operand),
            Binary { op, lhs, rhs } => Key::Binary(*op, *lhs, *rhs),
            // Loop iterations can share a site, but only under the same
            // conditions and with the same inputs.
            Limit {
                site, value, args, ..
            } => Key::Limit(*site, *value, args.clone(), path.to_vec()),
            Select {
                condition,
                then,
                otherwise,
            } => Key::Select(*condition, *then, *otherwise),
            Function { function, args } => Key::Function(*function, args.clone()),
            TableModel {
                table,
                args,
                partial,
            } => Key::TableModel(*table, args.clone(), *partial),
            TableRange { table, args, slope } => Key::TableRange(*table, args.clone(), *slope),
            Limexp(operand) => Key::Limexp(*operand),
            Vt { temp } => Key::Vt(*temp),
            Round(operand) => Key::Round(*operand),
            ToInteger(operand) => Key::ToInteger(*operand),
            IntUnary { op, operand } => Key::IntUnary(*op, *operand),
            IntBinary { op, lhs, rhs } => Key::IntBinary(*op, *lhs, *rhs),
        }
    }
}

/// What tells two nodes apart: a node's kind, with its constant by its bits
/// and a `$limit` call by its expanded site and the conditions that lead to
/// it, so that every call of the source is a node of its own.
#[derive(Hash, PartialEq, Eq)]
enum Key {
    Const(u64),
    Input(Input),
    SimParamGiven(SimParamId),
    Unary(UnaryOp, NodeId),
    Binary(BinaryOp, NodeId, NodeId),
    Limit(usize, NodeId, Vec<NodeId>, Vec<(NodeId, bool)>),
    Select(NodeId, NodeId, NodeId),
    Function(MathFunction, Vec<NodeId>),
    TableModel(TableId, Vec<NodeId>, [bool; 2]),
    TableRange(TableId, Vec<NodeId>, bool),
    Limexp(NodeId),
    Vt(Option<NodeId>),
    Round(NodeId),
    ToInteger(NodeId),
    IntUnary(UnaryOp, NodeId),
    IntBinary(BinaryOp, NodeId, NodeId),
}

/// One node of the DAG.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// What the node is.
    pub kind: NodeKind,
    /// Whether this expression can scale a charge without varying with time or bias.
    pub time_invariant: bool,
    /// Where the node was first written.
    pub span: Span,
}

/// What one branch signal accumulates (Accellera Verilog-AMS LRM, 5.6.1):
/// the static expression, plus the time derivative of the charge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contribution {
    /// The retained source type. For a switched source this is Potential
    /// and `potential_when` determines the active type.
    pub side: Side,
    /// For a switched source, the condition selecting a potential (true)
    /// or a flow (false). The retained expressions have the active units.
    pub potential_when: Option<NodeId>,
    /// The static part, in the orientation the branch is declared in.
    pub static_part: Option<NodeId>,
    /// The charge whose time derivative is added: a charge for a flow, a
    /// flux for a potential.
    pub charge: Option<NodeId>,
}

/// The equation of one `idt(x)` or `idt(x, ic)` call (Accellera Verilog-AMS
/// LRM, 4.5.4) over the DAG. The call reads an unknown `y` of its own,
/// [`Input::Integral`], and the equation of `y` is `s + ddt(q) = 0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Integral {
    /// The node that reads the unknown.
    pub value: NodeId,
    /// Static term of the row, including the initial-condition equation.
    pub static_part: NodeId,
    /// `y - q` for an integrand `s + ddt(q)`, zero in an inactive arm.
    pub charge: NodeId,
    /// From the name of the operator to the closing parenthesis.
    pub span: Span,
}

/// A branch whose potential source is identically zero, so that its two
/// nodes can be merged instead of carrying a current unknown (OSDI v0.3
/// collapsible node pairs, §5.1.7-5.1.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Collapsible {
    /// The branch.
    pub branch: BranchId,
    /// The internal node of the branch that merges into the other one. No
    /// node is this for two pairs.
    pub node: CircuitNode,
    /// The node it merges into, or `None` for the ground.
    pub into: Option<CircuitNode>,
    /// The condition under which the branch is the zero potential source, so
    /// its nodes are one; it is a flow source otherwise. It is fixed once an
    /// instance is set up. `None` for a branch that is always collapsed.
    pub when: Option<NodeId>,
}

/// A system task of the analog block that reports a message or ends the
/// simulation (Accellera Verilog-AMS LRM, 9.4, 9.7), over the DAG.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    /// Which task it is.
    pub kind: TaskKind,
    /// What it reports, in order.
    pub parts: Vec<MessagePart>,
    /// Whether a newline ends the message.
    pub newline: bool,
    /// The conditions of the statements that lead to the task, and the way
    /// each goes: the task reports where every one of them holds.
    pub conditions: Vec<(NodeId, bool)>,
    /// Fallible operations evaluated with the task arguments.
    pub(crate) checks: Vec<NodeId>,
    /// From the name of the task to the semicolon.
    pub span: Span,
}

impl Message {
    /// The roots to evaluate when this task runs.
    pub(crate) fn arguments(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.parts.iter().filter_map(|part| match part {
            MessagePart::Argument { node, .. } => Some(*node),
            MessagePart::Text(_) | MessagePart::ModuleName => None,
        })
    }
}

/// One piece of what a task reports.
#[derive(Clone, Debug, PartialEq)]
pub enum MessagePart {
    /// Literal text.
    Text(String),
    /// The name of the module, which `%m` prints.
    ModuleName,
    /// An argument of the task, with the format it is displayed with and
    /// whether the language gives it the type integer.
    Argument {
        /// The value.
        node: NodeId,
        /// How it is displayed (Accellera Verilog-AMS LRM, 9.4.3).
        format: Format,
        /// Whether the argument has the type integer.
        integer: bool,
    },
}

/// A `$bound_step` of the analog block (Accellera Verilog-AMS LRM, clause
/// 9), over the DAG: the largest time step it allows, where it runs.
#[derive(Clone, Debug, PartialEq)]
pub struct BoundStep {
    /// The largest time step allowed, in seconds.
    pub bound: NodeId,
    /// The conditions of the statements that lead to the call, and the way
    /// each goes: the call runs where every one of them holds.
    pub conditions: Vec<(NodeId, bool)>,
    /// Fallible operations evaluated with the argument.
    pub(crate) checks: Vec<NodeId>,
    /// From the name of the task to the semicolon.
    pub span: Span,
}

/// A `$limit` call of the analog block (Accellera Verilog-AMS LRM, 9.17.3)
/// over the DAG: the node of the call, and where it runs.
#[derive(Clone, Debug, PartialEq)]
pub struct LimitCall {
    /// The node of the call, a [`NodeKind::Limit`]: the value the limiting
    /// function gave for its access function.
    pub node: NodeId,
    /// The conditions of the statements that lead to the call, and the way
    /// each goes: the call runs where every one of them holds.
    pub conditions: Vec<(NodeId, bool)>,
    /// From the name of the function to the closing parenthesis.
    pub span: Span,
}

/// What becomes of a variable in the `analog initial` blocks (Accellera
/// Verilog-AMS LRM, 5.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Setup {
    /// The node of the value the blocks left it with.
    value: NodeId,
    /// Whether an output of the finished DAG reads this value.
    needed: bool,
}

/// What one lowering pass made of a module.
#[derive(Debug)]
pub struct Lowered {
    tables: Vec<std::sync::Arc<crate::sema::Table>>,
    nodes: Vec<Node>,
    inputs: Vec<Input>,
    contributions: Vec<Option<Contribution>>,
    /// Branches with a potential contribution or a current probe anywhere in the block.
    currents: HashSet<BranchId>,
    /// Branches that merge their nodes in place of a current unknown, in the
    /// order of the branches.
    collapsible: Vec<Collapsible>,
    /// The equations of the `idt` calls, by the index of each.
    integrals: Vec<Integral>,
    /// The noise sources of the module, in the order they are written.
    noise: Vec<NoiseSource>,
    /// The system tasks of the analog block that report or end the
    /// simulation, in the order they are written.
    messages: Vec<Message>,
    /// The `$bound_step` calls of the analog block, in the order they are
    /// written.
    bounds: Vec<BoundStep>,
    /// The `$limit` calls of the analog block, in the order of the DAG; the
    /// index of each is its state slot.
    limits: Vec<LimitCall>,
    /// For each variable, what the `analog initial` blocks made of it, when
    /// they assign it.
    setup: Vec<Option<Setup>>,
    /// Each output variable of the module, with the node of the value the
    /// analog block leaves it with.
    outputs: Vec<(VarId, NodeId)>,
    /// The roots the Jacobian extraction added, which the evaluation reaches
    /// with the contributions: the nodes of its entries and of its residuals.
    /// A lowering pass alone leaves none.
    roots: Vec<NodeId>,
    checks: Checks,
    /// The loops that run when an instance is set up.
    loops: Loops,
    diags: Diagnostics,
}

/// Values of fallible operators at their source execution sites. A skipped
/// site contributes zero, an executed site with no result contributes NaN.
#[derive(Debug, Default)]
pub(crate) struct Checks {
    pub(crate) initial: Vec<NodeId>,
    pub(crate) analog: Vec<NodeId>,
    pub(crate) noise: Vec<NodeId>,
    /// Checks of the outer table partials that the Jacobian and the limiting
    /// right-hand side read, each with the output that reads them.
    pub(crate) slopes: Vec<(SlopeReader, NodeId)>,
    /// Guarded checks that must also log a table extrapolation error.
    pub(crate) table_errors: HashSet<NodeId>,
    parameters: Vec<NodeId>,
}

impl Checks {
    fn output_checks(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.analog
            .iter()
            .chain(&self.noise)
            .chain(&self.parameters)
            .copied()
            .chain(self.slopes.iter().map(|&(_, check)| check))
    }
}

/// What an evaluation computes from derivatives. A simulator requests each
/// separately (OSDI v0.3 §6.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlopeReader {
    ResistiveJacobian,
    ReactiveJacobian,
    ResistiveLimit,
    ReactiveLimit,
}

/// A noise source of a module (Accellera Verilog-AMS LRM, 4.6.4): one call
/// of a noise function in a contribution to the flow of a branch.
#[derive(Clone, Debug, PartialEq)]
pub struct NoiseSource {
    /// The branch whose flow the source is contributed to.
    pub branch: BranchId,
    /// The orientation the contribution names the branch in: the positive
    /// terminal of the source is the first one written.
    pub orientation: Orientation,
    /// The noise function.
    pub function: NoiseFunction,
    /// The name given in Verilog-A, when one was.
    pub name: Option<String>,
    /// The argument of the source: its power times the square of the factor
    /// it is multiplied by, where the conditions that lead to the
    /// contribution hold and zero elsewhere. The density of a white source
    /// is its argument; a flicker source has the argument at 1 Hz; a table
    /// source has the square of its factor alone, as the table gives its
    /// power.
    pub argument: NodeId,
    /// The exponent `exp` of a flicker source, which its density varies in
    /// proportion to `1/f^exp` with; zero where the source contributes
    /// nothing.
    pub exponent: Option<NodeId>,
    /// The table of a `noise_table` or `noise_table_log` source
    /// (Accellera Verilog-AMS LRM, 4.6.4.3, 4.6.4.4), its points sorted by
    /// frequency; empty for any other source.
    pub table: Vec<NoisePoint>,
    /// From the name of the function to the closing parenthesis.
    pub span: Span,
}

impl Lowered {
    pub(crate) fn checks(&self) -> &Checks {
        &self.checks
    }

    pub(crate) fn loops(&self) -> &Loops {
        &self.loops
    }

    /// The nodes of the DAG, each after every node it reads.
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// The inputs the DAG reads, in the order they are first met.
    pub fn inputs(&self) -> &[Input] {
        &self.inputs
    }

    /// The equations of the `idt` calls of the analog block, in the order
    /// they are lowered. The index of each is that of its unknown,
    /// [`Unknown::Integral`].
    pub fn integrals(&self) -> &[Integral] {
        &self.integrals
    }

    /// The noise sources of the module, in the order they are written.
    pub fn noise_sources(&self) -> &[NoiseSource] {
        &self.noise
    }

    /// The system tasks of the analog block that report or end the
    /// simulation (Accellera Verilog-AMS LRM, 9.4, 9.7), in the order they
    /// are written, with the node of each argument they display.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// The `$bound_step` calls of the analog block (Accellera Verilog-AMS
    /// LRM, clause 9), in the order they are written, with the node of
    /// the step each allows and the conditions that lead to it.
    pub fn bound_steps(&self) -> &[BoundStep] {
        &self.bounds
    }

    /// Whether the analog block holds a `$bound_step`: the descriptor of
    /// the generated library then names a step bound, and none otherwise.
    pub fn has_bound_step(&self) -> bool {
        !self.bounds.is_empty()
    }

    /// Every node a message task or a `$bound_step` reads: its conditions,
    /// its arguments and its checks. This is for reachability;
    /// running a task has its own order.
    pub(crate) fn task_roots(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.messages
            .iter()
            .flat_map(|message| {
                message
                    .conditions
                    .iter()
                    .map(|&(node, _)| node)
                    .chain(message.arguments())
                    .chain(message.checks.iter().copied())
            })
            .chain(self.bounds.iter().flat_map(|step| {
                step.conditions
                    .iter()
                    .map(|&(node, _)| node)
                    .chain(std::iter::once(step.bound))
                    .chain(step.checks.iter().copied())
            }))
    }

    /// The `$limit` calls of the analog block (Accellera Verilog-AMS LRM,
    /// 9.17.3), in the order of the DAG: each with the node of the call and
    /// the conditions that lead to it. The index of a call is its state
    /// slot, where the simulator keeps the value of the access function
    /// from one iteration to the next for it (OSDI v0.3 §5.1.18-§5.1.19).
    /// Every call of the source is one entry, however alike two are written.
    pub fn limits(&self) -> &[LimitCall] {
        &self.limits
    }

    /// Whether the analog block holds a `$limit`: the descriptor of the
    /// generated library then names state slots, and none otherwise.
    pub fn has_limits(&self) -> bool {
        !self.limits.is_empty()
    }

    /// The variables the analog block reads with the value its declaration
    /// and the `analog initial` blocks left it, in the order they are
    /// declared, with the node of each value (Accellera Verilog-AMS LRM,
    /// 3.2, 5.2.1): what an instance computes once, when it is set up, over
    /// its parameters, its temperature and simulator inputs, and what the
    /// analog block then reads
    /// as [`Input::Setup`]. Only values that reach an output, including a
    /// noise source, task condition, task argument or integer error check, need instance storage.
    pub fn setup_values(&self) -> impl Iterator<Item = (VarId, NodeId)> + '_ {
        self.setup.iter().enumerate().filter_map(|(index, setup)| {
            let setup = setup.as_ref()?;
            setup.needed.then_some((VarId(index), setup.value))
        })
    }

    /// The output variables of the module
    /// ([`Var::is_output`](crate::sema::Var::is_output)), in the order they
    /// are declared, with the node of the value each holds at the end of the
    /// analog block (Accellera Verilog-AMS LRM, 3.2.1).
    pub fn output_variables(&self) -> impl Iterator<Item = (VarId, NodeId)> + '_ {
        self.outputs.iter().copied()
    }

    /// The contributions to the branches of the module, in the order of the
    /// branches, with the id of each branch contributed to.
    pub fn contributions(&self) -> impl Iterator<Item = (BranchId, &Contribution)> {
        self.contributions
            .iter()
            .enumerate()
            .filter_map(|(index, contribution)| {
                contribution
                    .as_ref()
                    .map(|contribution| (BranchId(index), contribution))
            })
    }

    /// The branches whose nodes an instance may merge (OSDI v0.3
    /// §5.1.7-5.1.9), in the order of the branches. None of them has a
    /// current unknown.
    pub fn collapsible(&self) -> &[Collapsible] {
        &self.collapsible
    }

    /// What the branch accumulates, or `None` when nothing contributes to it.
    pub fn contribution(&self, branch: BranchId) -> Option<&Contribution> {
        self.contributions.get(branch.0).and_then(|c| c.as_ref())
    }

    /// Whether the equation of the branch balances flows, and not potentials
    /// as that of a probe, a potential source or a switched source does.
    pub(crate) fn is_flow_source(&self, branch: BranchId) -> bool {
        is_flow_source(self.contribution(branch), &self.noise, branch)
    }

    /// What went wrong, in the order it was found.
    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diags
    }

    /// Whether anything went wrong, counted whether or not it was recorded.
    pub fn has_errors(&self) -> bool {
        self.diags.has_errors()
    }

    /// The diagnostics as text: one line each with the file, line and
    /// column it was found at and the line of every `include` that led
    /// there, and a last line counting those not recorded.
    pub fn render(&self, source: &Preprocessed) -> String {
        self.diags.render(source.source_map())
    }

    /// The DAG evaluated at `inputs`, from its contributions, from the
    /// noise sources and from the roots the Jacobian extraction added. The
    /// declared values and the `analog initial` blocks are evaluated first,
    /// once, and [`Input::Setup`] reads what they gave, as an instance set
    /// up once does. A node the evaluation does not reach, because a
    /// selection passes it over, has no
    /// value.
    /// Checks from executed statements run even if their assigned values have no users.
    /// Tasks evaluate their arguments and checks when their conditions hold
    /// in their [`TaskPhase`]. [`Evaluated::bound_step`] gathers the bounds
    /// from the calls that run.
    pub fn evaluate(&self, inputs: &Inputs) -> Evaluated {
        let mut values: Vec<Option<f64>> = vec![None; self.nodes.len()];
        // The loops in the order a generated library runs them at setup.
        let mut budget = MAX_RUNTIME_ITERATIONS;
        let mut touched = Vec::new();
        let initial = self.run_loops(
            &self.loops.initial,
            inputs,
            &mut values,
            &mut touched,
            &mut budget,
        );
        self.reach(
            self.setup_values()
                .map(|(_, node)| node)
                .chain(self.checks.initial.iter().copied()),
            inputs,
            &mut values,
        );
        let analog = initial.and_then(|initial| {
            self.run_loops(
                &self.loops.analog,
                inputs,
                &mut values,
                &mut touched,
                &mut budget,
            )
            .map(|analog| initial || analog)
        });
        self.reach(self.output_roots(), inputs, &mut values);
        // A loop past its limit fails the evaluation, as it fails the setup
        // of a generated library.
        let mut failed = analog.unwrap_or(true)
            || self
                .checks
                .initial
                .iter()
                .copied()
                .chain(self.checks.output_checks())
                .any(|node| values[node.0].is_some_and(f64::is_nan));
        let mut fatal_reported = false;
        for message in &self.messages {
            if (message.kind == TaskKind::Fatal && fatal_reported)
                || inputs.get(Input::TaskPhase(TaskPhase::for_message(message.kind))) == 0.0
            {
                continue;
            }
            let enabled = message.conditions.iter().all(|&(condition, when_true)| {
                self.reach(std::iter::once(condition), inputs, &mut values);
                (values[condition.0] != Some(0.0)) == when_true
            });
            if enabled {
                fatal_reported |= message.kind == TaskKind::Fatal;
                self.reach(
                    message.arguments().chain(message.checks.iter().copied()),
                    inputs,
                    &mut values,
                );
                failed |= message
                    .checks
                    .iter()
                    .any(|node| values[node.0].is_some_and(f64::is_nan));
            }
        }
        // The calls an evaluation reaches take the smallest of their steps;
        // an evaluation that reaches none leaves no bound, as the simulator
        // reads the slot after every evaluation.
        let bound_step = if self.bounds.is_empty() {
            None
        } else if inputs.get(Input::TaskPhase(TaskPhase::Transient)) == 0.0 {
            Some(f64::INFINITY)
        } else {
            Some(self.bounds.iter().fold(f64::INFINITY, |bound, step| {
                let enabled = step.conditions.iter().all(|&(condition, when_true)| {
                    self.reach(std::iter::once(condition), inputs, &mut values);
                    (values[condition.0] != Some(0.0)) == when_true
                });
                if !enabled {
                    return bound;
                }
                self.reach(
                    std::iter::once(step.bound).chain(step.checks.iter().copied()),
                    inputs,
                    &mut values,
                );
                failed |= step
                    .checks
                    .iter()
                    .any(|node| values[node.0].is_some_and(f64::is_nan));
                // A negative step and one that is not a number bind
                // nothing.
                match values[step.bound.0] {
                    Some(value) if value >= 0.0 => bound.min(value),
                    _ => bound,
                }
            }))
        };
        Evaluated {
            values,
            failed,
            bound_step,
        }
    }

    fn output_roots(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.contributions
            .iter()
            .flatten()
            .flat_map(|contribution| {
                [
                    contribution.static_part,
                    contribution.charge,
                    contribution.potential_when,
                ]
                .into_iter()
                .flatten()
            })
            .chain(self.noise.iter().flat_map(|source| {
                [Some(source.argument), source.exponent]
                    .into_iter()
                    .flatten()
            }))
            .chain(self.outputs.iter().map(|&(_, node)| node))
            .chain(
                self.integrals
                    .iter()
                    .flat_map(|integral| [integral.static_part, integral.charge]),
            )
            .chain(self.roots.iter().copied())
            .chain(self.checks.output_checks())
    }

    /// Both arms of a selection can run at different biases. Follow every
    /// operand here, even though evaluation at one bias chooses a single arm.
    fn mark_needed_setup(&mut self) {
        if self.setup.iter().all(Option::is_none) {
            return;
        }
        let mut live = vec![false; self.nodes.len()];
        // The access function and the arguments of a `$limit` may be the
        // only readers of a setup value.
        let limit_roots: Vec<NodeId> = self
            .limits
            .iter()
            .flat_map(|limit| {
                limit
                    .conditions
                    .iter()
                    .map(|&(node, _)| node)
                    .chain(self.nodes[limit.node.0].kind.operands())
            })
            .collect();
        let loop_roots = self.loops.all.iter().flat_map(RuntimeLoop::roots);
        // Task arguments and guards may be the only consumers of setup values,
        // and so may the argument of a `$bound_step`.
        for root in self
            .output_roots()
            .chain(self.task_roots())
            .chain(limit_roots)
            .chain(loop_roots)
        {
            live[root.0] = true;
        }
        // Each node comes after its operands, so one reverse pass suffices.
        for (index, node) in self.nodes.iter().enumerate().rev() {
            if let NodeKind::Input(Input::Setup(var)) = node.kind {
                self.setup[var.0]
                    .as_mut()
                    .expect("setup input has a value")
                    .needed = live[index];
            } else if live[index] {
                for operand in node.kind.operands() {
                    live[operand.0] = true;
                }
            }
        }
    }

    /// Evaluates the nodes `roots` reach, each after every node it reads.
    fn reach(
        &self,
        roots: impl Iterator<Item = NodeId>,
        inputs: &Inputs,
        values: &mut [Option<f64>],
    ) {
        self.reach_noting(roots, inputs, values, &mut Vec::new());
    }

    /// [`Self::reach`], adding to `touched` each node it computes.
    fn reach_noting(
        &self,
        roots: impl Iterator<Item = NodeId>,
        inputs: &Inputs,
        values: &mut [Option<f64>],
        touched: &mut Vec<usize>,
    ) {
        let mut stack: Vec<Visit> = roots.map(Visit::Enter).collect();
        while let Some(visit) = stack.pop() {
            let NodeId(index) = visit.node();
            if values[index].is_some() {
                continue;
            }
            match visit {
                Visit::Enter(_) => match &self.nodes[index].kind {
                    NodeKind::Select { condition, .. } => {
                        stack.push(Visit::Choose(NodeId(index)));
                        stack.push(Visit::Enter(*condition));
                    }
                    kind => {
                        stack.push(Visit::Compute(NodeId(index)));
                        stack.extend(kind.operands().into_iter().rev().map(Visit::Enter));
                    }
                },
                Visit::Choose(_) => {
                    if let NodeKind::Select {
                        condition,
                        then,
                        otherwise,
                    } = self.nodes[index].kind
                    {
                        let chosen = if values[condition.0] == Some(0.0) {
                            otherwise
                        } else {
                            then
                        };
                        stack.push(Visit::Compute(NodeId(index)));
                        stack.push(Visit::Enter(chosen));
                    }
                }
                Visit::Compute(_) => {
                    values[index] = Some(self.compute(index, values, inputs).unwrap_or(f64::NAN));
                    touched.push(index);
                }
            }
        }
    }

    /// The value of the node over the values of the nodes it reads, or
    /// `None` when an integer operation or table lookup has no value.
    fn compute(&self, index: usize, values: &[Option<f64>], inputs: &Inputs) -> Option<f64> {
        let value = |id: NodeId| values[id.0].unwrap_or(f64::NAN);
        // The operand of an integer operator, as an integer of 32 bits: a
        // value with none saturates, as the conversion of a real to an
        // integer does (Accellera Verilog-AMS LRM, 3.2).
        let integer = |id: NodeId| value(id) as i32;
        Some(match &self.nodes[index].kind {
            NodeKind::Const(value) => *value,
            // The value the `analog initial` blocks gave, evaluated first.
            NodeKind::Input(Input::Setup(var)) => self.setup[var.0]
                .map(|setup| value(setup.value))
                .unwrap_or(f64::NAN),
            NodeKind::Input(input) => inputs.get(*input),
            NodeKind::SimParamGiven(id) => {
                f64::from(inputs.values.contains_key(&Input::SimParam(*id)))
            }
            NodeKind::Unary { op, operand } => {
                let x = value(*operand);
                match op {
                    UnaryOp::Minus => -x,
                    UnaryOp::LogicalNot => f64::from(x == 0.0),
                    _ => f64::NAN,
                }
            }
            NodeKind::Binary { op, lhs, rhs } => binary(*op, value(*lhs), value(*rhs)),
            NodeKind::IntUnary { op, operand } => {
                let a = integer(*operand);
                f64::from(match op {
                    UnaryOp::Minus => a.wrapping_neg(),
                    UnaryOp::BitNot => !a,
                    _ => return None,
                })
            }
            NodeKind::IntBinary { op, lhs, rhs } => {
                crate::sema::integer_binary(*op, integer(*lhs), integer(*rhs))?.into()
            }
            NodeKind::Select {
                condition,
                then,
                otherwise,
            } => {
                if value(*condition) == 0.0 {
                    value(*otherwise)
                } else {
                    value(*then)
                }
            }
            NodeKind::Function { function, args } => {
                let args: Vec<f64> = args.iter().map(|id| value(*id)).collect();
                function.apply(&args)
            }
            NodeKind::Limexp(operand) => limexp(value(*operand)),
            NodeKind::TableModel {
                table,
                args,
                partial,
            } => self.tables[table.0].lookup(
                value(args[0]),
                args.get(1).copied().map(value),
                *partial,
            )?,
            NodeKind::TableRange { table, args, slope } => {
                self.tables[table.0].lookup(
                    value(args[0]),
                    args.get(1).copied().map(value),
                    [*slope, false],
                )?;
                0.0
            }
            // No limiting function is called here: the value of the access
            // function, as the generated library gives it where the
            // simulator disables limiting (OSDI v0.3 §6.5.9).
            NodeKind::Limit { value: limited, .. } => value(*limited),
            NodeKind::Vt { temp } => {
                let temperature = match temp {
                    Some(temp) => value(*temp),
                    None => inputs.get(Input::Temperature),
                };
                thermal_voltage(temperature)
            }
            NodeKind::Round(operand) => value(*operand).round(),
            NodeKind::ToInteger(operand) => {
                f64::from(crate::sema::real_to_integer(value(*operand)))
            }
        })
    }
}

impl Index<NodeId> for Lowered {
    type Output = Node;

    fn index(&self, id: NodeId) -> &Node {
        &self.nodes[id.0]
    }
}

impl Lowered {
    /// Stamps the branch equations and differentiates their static and
    /// reactive residuals with respect to independent voltages and currents.
    /// The derivative nodes join the same expression DAG.
    pub fn differentiate(self, module: &Module, options: &Options) -> Differentiated {
        Differentiator::over(module, self, options).run()
    }
}

/// A module lowered and differentiated: its DAG extended with derivatives,
/// and the circuit Jacobian extracted from them.
#[derive(Debug)]
pub struct Differentiated {
    lowered: Lowered,
    jacobian: Jacobian,
}

impl Differentiated {
    /// The DAG of the module, with the derivative nodes after those of the
    /// lowering, and the diagnostics of the lowering alone.
    pub fn lowered(&self) -> &Lowered {
        &self.lowered
    }

    /// The resistive and reactive Jacobian of the circuit equations.
    pub fn jacobian(&self) -> &Jacobian {
        &self.jacobian
    }

    /// Lowers parameter defaults and range bounds (Accellera Verilog-AMS LRM,
    /// 3.4.2) into the DAG for model or instance setup. Returns each expression's
    /// node and checks in input order so setup can run checks only for the
    /// expressions it reads. Lowering errors appear in [`Lowered::diagnostics`]
    /// at the source of the error.
    pub(crate) fn with_checked_expressions(
        mut self,
        module: &Module,
        expressions: &[&Expr],
    ) -> (Self, Vec<(NodeId, Vec<NodeId>)>) {
        let Lowered { roots, .. } = &self.lowered;
        let mut roots = roots.clone();
        let mut builder = Builder::over(module, self.lowered);
        let env = vec![None; module.vars.len()];
        // The lowering of the module already recorded the checks of the
        // local initializers: binding them again adds none.
        let recorded = builder.checks.analog.len();
        builder.bind_local_params(&env);
        builder.checks.analog.truncate(recorded);
        let nodes = expressions
            .iter()
            .map(|expr| {
                let start = builder.checks.analog.len();
                let form = builder.expr(expr, &env);
                let node = builder
                    .plain(form, "stands in a parameter expression", expr.span)
                    .unwrap_or(builder.zero);
                roots.push(node);
                let checks = builder.checks.analog.split_off(start);
                builder.checks.parameters.extend_from_slice(&checks);
                (node, checks)
            })
            .collect();
        self.lowered = builder.finish_with(roots);
        (self, nodes)
    }
}

/// A coordinate of the circuit equations. Voltages precede branch currents,
/// which precede the values of the `idt` calls, and each group follows
/// source order. The reference node has no coordinate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Unknown {
    /// Voltage at a node.
    Voltage(CircuitNode),
    /// Current in the declared orientation of a branch.
    Current(BranchId),
    /// The value of an `idt` call, by its index in [`Lowered::integrals`].
    Integral(usize),
}

impl From<CircuitNode> for Unknown {
    fn from(node: CircuitNode) -> Self {
        Self::Voltage(node)
    }
}

/// The residuals and sparse Jacobian of the circuit equations.
#[derive(Debug)]
pub struct Jacobian {
    entries: Vec<Entry>,
    residuals: BTreeMap<Unknown, Residual>,
    /// For each `$limit` call of the module, by state slot, the derivative of
    /// every residual that reads the call, which is none for a call that no
    /// residual reads.
    limits: Vec<BTreeMap<Unknown, Residual>>,
    diags: Diagnostics,
}

impl Jacobian {
    /// Entries ordered by row, then column.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The derivative of a row with respect to a solver unknown.
    pub fn entry(&self, row: impl Into<Unknown>, col: impl Into<Unknown>) -> Option<&Entry> {
        self.entries
            .binary_search_by_key(&(row.into(), col.into()), |entry| (entry.row, entry.col))
            .ok()
            .map(|index| &self.entries[index])
    }

    /// The residual of an unknown, if any branch stamps its row.
    pub fn residual(&self, node: impl Into<Unknown>) -> Option<&Residual> {
        self.residuals.get(&node.into())
    }

    /// The stamped rows in circuit equation order.
    pub fn residuals(&self) -> impl Iterator<Item = (Unknown, &Residual)> {
        self.residuals
            .iter()
            .map(|(&row, residual)| (row, residual))
    }

    /// How many `$limit` calls the module holds, which is
    /// [`Lowered::limits`](crate::ad::Lowered::limits) in length: the state
    /// slots of the instance (OSDI v0.3 §5.1.18), each the index of a call.
    pub fn limits(&self) -> usize {
        self.limits.len()
    }

    /// The derivative of the residual of `row` with respect to the `$limit`
    /// call of state slot `slot`: its static part and its charge, as
    /// [`Self::residual`] gives the residual itself, and either absent
    /// where the residual does not read the call through that part. `None`
    /// when the slot is none of the module or no residual of the row reads
    /// the call. The SPICE right-hand side of OSDI v0.3 §2.4 adds each part
    /// times the change the limiting function made.
    pub fn limit_gradient(&self, slot: usize, row: impl Into<Unknown>) -> Option<&Residual> {
        self.limits.get(slot)?.get(&row.into())
    }

    /// What went wrong, in the order it was found.
    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diags
    }

    /// Whether anything went wrong, counted whether or not it was recorded.
    pub fn has_errors(&self) -> bool {
        self.diags.has_errors()
    }

    /// The diagnostics as text, one line each.
    pub fn render(&self, source: &Preprocessed) -> String {
        self.diags.render(source.source_map())
    }
}

/// One sparse derivative of a circuit equation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The equation being differentiated.
    pub row: Unknown,
    /// The independent voltage or current.
    pub col: Unknown,
    /// The resistive derivative.
    pub static_part: Option<NodeId>,
    /// The reactive derivative, scaled by the simulator in time integration.
    pub charge: Option<NodeId>,
}

/// What a node's residual accumulates: the static part, plus the time
/// derivative of the charge, as for a [`Contribution`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Residual {
    /// The static part of the residual.
    pub static_part: Option<NodeId>,
    /// The charge whose time derivative is added.
    pub charge: Option<NodeId>,
}

/// A step of the evaluation of a node.
#[derive(Clone, Copy)]
enum Visit {
    Enter(NodeId),
    Choose(NodeId),
    Compute(NodeId),
}

impl Visit {
    fn node(self) -> NodeId {
        match self {
            Self::Enter(id) | Self::Choose(id) | Self::Compute(id) => id,
        }
    }
}

/// The values the inputs of a DAG take at one evaluation. A [`Input::Setup`]
/// is not one to set: the evaluation gives it the value the `analog initial`
/// blocks computed from these.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inputs {
    values: HashMap<Input, f64>,
}

impl Inputs {
    /// The inputs of an evaluation, none set yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `input` to `value`.
    pub fn set(&mut self, input: Input, value: f64) {
        self.values.insert(input, value);
    }

    /// Stand-alone DAG evaluation starts at time zero with task phases enabled.
    /// Unset branch signals and instance parameters have value `nan`.
    pub fn get(&self, input: Input) -> f64 {
        self.values.get(&input).copied().unwrap_or(match input {
            Input::TaskPhase(_) | Input::HoldsInitialCondition => 1.0,
            Input::Abstime | Input::SeedingHistory | Input::InitialStepSize => 0.0,
            _ => f64::NAN,
        })
    }
}

/// A DAG evaluated at one set of inputs.
#[derive(Clone, Debug, PartialEq)]
pub struct Evaluated {
    values: Vec<Option<f64>>,
    failed: bool,
    /// The step bound of [`Self::bound_step`]: `None` when the module holds
    /// no `$bound_step`.
    bound_step: Option<f64>,
}

impl Evaluated {
    /// The value of the node, or `None` when the evaluation did not reach it.
    pub fn value(&self, node: NodeId) -> Option<f64> {
        self.values.get(node.0).copied().flatten()
    }

    /// Whether evaluation exceeded a loop limit, reached an invalid integer
    /// operation (remainder by zero or power by a negative exponent), or
    /// tried to extrapolate beyond an `E` end of a `$table_model` axis.
    /// Operations skipped by a selection report nothing.
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// The largest time step this evaluation allows, in seconds, or `None`
    /// when the module holds no `$bound_step` (Accellera Verilog-AMS LRM,
    /// clause 9): the smallest step among the calls whose conditions hold,
    /// and infinite where none does, as a call that does not run binds
    /// nothing. A step that is not a number binds nothing either.
    pub fn bound_step(&self) -> Option<f64> {
        self.bound_step
    }

    /// The static part and the charge of what `branch` accumulates, as
    /// evaluated: `None` when nothing contributes to the branch.
    pub fn contribution(
        &self,
        lowered: &Lowered,
        branch: BranchId,
    ) -> Option<(Option<f64>, Option<f64>)> {
        lowered.contribution(branch).map(|contribution| {
            (
                contribution.static_part.and_then(|node| self.value(node)),
                contribution.charge.and_then(|node| self.value(node)),
            )
        })
    }

    /// The power spectral density that `source` of `lowered` contributes at
    /// the frequency `freq` hertz (Accellera Verilog-AMS LRM, 4.6.4): the
    /// argument of a white source, the argument of a flicker source over
    /// `freq^exp`, and the argument of a table source times its table at
    /// `freq` ([`noise_table_density`]). `None` when `source` is no source
    /// of `lowered`, or its table holds no point.
    pub fn noise_density(&self, lowered: &Lowered, source: usize, freq: f64) -> Option<f64> {
        let source = lowered.noise.get(source)?;
        let argument = self.value(source.argument)?;
        let density = match source.exponent {
            None => argument,
            Some(exponent) => argument * freq.powf(-self.value(exponent)?),
        };
        if !source.function.is_table() {
            return Some(density);
        }
        Some(
            density
                * noise_table_density(
                    &source.table,
                    freq,
                    source.function == NoiseFunction::TableLog,
                )?,
        )
    }
}

/// The power a noise table gives at the frequency `freq` (Accellera
/// Verilog-AMS LRM, 4.6.4.3, 4.6.4.4): `table` holds its points sorted by
/// frequency. Below the lowest frequency the power is the one there, and
/// above the highest the one there. Between two neighbours `(f1, p1)` and
/// `(f2, p2)` it is interpolated: linearly in the frequency for
/// `noise_table`, `p1 + (p2 - p1) (freq - f1) / (f2 - f1)`, and in the
/// base-10 logarithms of both for `noise_table_log`, which `logarithmic`
/// asks for, `10^(log p1 + (log p2 - log p1) (log freq - log f1) / (log f2
/// - log f1))`. At a point of the table the power is the one written there.
/// `None` when the table holds no point.
pub fn noise_table_density(table: &[NoisePoint], freq: f64, logarithmic: bool) -> Option<f64> {
    let mut below = 0;
    while below + 1 < table.len() && freq > table[below + 1].frequency {
        below += 1;
    }
    let first = *table.get(below)?;
    if below + 1 == table.len() || freq <= first.frequency {
        return Some(first.power);
    }
    let next = table[below + 1];
    if freq >= next.frequency {
        return Some(next.power);
    }
    let (f1, p1, f2, p2) = (first.frequency, first.power, next.frequency, next.power);
    Some(if logarithmic {
        let (lg, l1, l2) = (freq.log10(), f1.log10(), f2.log10());
        let (q1, q2) = (p1.log10(), p2.log10());
        10f64.powf(q1 + (q2 - q1) * (lg - l1) / (l2 - l1))
    } else {
        p1 + (p2 - p1) * (freq - f1) / (f2 - f1)
    })
}

/// Lowers the analog block of `module` to its static and charge expressions.
/// A module the semantic stage reported is lowered as far as it goes, and
/// what was left out is reported again where it stands.
pub fn lower(module: &Module, options: &Options) -> Lowered {
    let mut builder = Builder::new(module, options);
    builder.run();
    builder.settle_sources();
    builder.find_collapsible();
    builder.finish()
}

/// The values an expression of the analog block splits into: a static part
/// and a charge, either of which may be absent.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Form {
    static_part: Option<NodeId>,
    charge: Option<NodeId>,
}

impl Form {
    const fn zero() -> Self {
        Self {
            static_part: None,
            charge: None,
        }
    }

    fn of(node: NodeId) -> Self {
        Self {
            static_part: Some(node),
            charge: None,
        }
    }

    fn maybe(node: Option<NodeId>) -> Self {
        Self {
            static_part: node,
            charge: None,
        }
    }
}

/// One arm of the statement or expression currently being lowered.
#[derive(Clone, Copy)]
struct Guard {
    condition: NodeId,
    when_true: bool,
}

/// The value each variable holds at one point of the analog block.
type Env = Vec<Option<Form>>;

/// What the path being lowered has made of the source of one branch.
#[derive(Clone, Copy)]
struct Source {
    /// The source type: a node that is one where the branch is a potential
    /// source and zero where it is a flow source, which it is until a
    /// contribution says otherwise.
    potential: NodeId,
    /// A contribution responsible for this type, for a diagnostic if a
    /// bias-dependent choice survives to the final branch equation.
    switched_at: Span,
    /// Whether the path may retain a charge contributed to the flow, and to
    /// the potential. A charge of a sibling arm does not reach the path.
    charged: [bool; 2],
}

/// Whether the branch is a flow source, whose equation balances flows. A
/// noise source alone makes one; a branch nothing contributes to does not.
fn is_flow_source(
    contribution: Option<&Contribution>,
    noise: &[NoiseSource],
    branch: BranchId,
) -> bool {
    match contribution {
        Some(contribution) => contribution.side == Side::Flow,
        None => noise.iter().any(|source| source.branch == branch),
    }
}

struct Builder<'a> {
    module: &'a Module,
    nodes: Vec<Node>,
    keys: HashMap<Key, NodeId>,
    inputs: Vec<Input>,
    zero: NodeId,
    one: NodeId,
    contributions: Vec<Option<Contribution>>,
    /// Branches with a potential contribution or a current probe anywhere in the block.
    currents: HashSet<BranchId>,
    /// Branches whose current the module reads.
    probed: HashSet<BranchId>,
    /// Branches with a potential contribution that is not the constant zero.
    driven: HashSet<BranchId>,
    collapsible: Vec<Collapsible>,
    integrals: Vec<Integral>,
    /// The source of each branch on the path being lowered.
    sources: Vec<Source>,
    noise: Vec<NoiseSource>,
    messages: Vec<Message>,
    bounds: Vec<BoundStep>,
    limits: Vec<LimitCall>,
    guards: Vec<Guard>,
    /// The guard controlling emission of the enclosing message, if any.
    message_guard: Option<usize>,
    /// Checks of integral equations that run between message emissions.
    integral_checks: Vec<NodeId>,
    /// Whether a preceding `$fatal` has already run on this evaluation path.
    fatal_reached: Option<NodeId>,
    /// Defaults of scoped and local parameters, indexed by their lexical
    /// binding. Only public parameters are independent inputs to the device.
    local_params: HashMap<ParamId, Form>,
    /// The iterations of loops unrolled so far.
    unrolled: usize,
    /// The loops that run when an instance is set up.
    loops: Loops,
    /// Those of them nested directly in what is being lowered.
    region: Vec<usize>,
    /// How many of them what is being lowered stands in.
    open_loops: usize,
    /// Whether any loop of the nest being lowered stores a value that holds
    /// a charge, which the stored value does not keep.
    loop_holds_charge: bool,
    /// Whether a `$limit` call stands in the loops being lowered for setup.
    loop_limits: bool,
    /// The values assigned in them.
    loop_assigned: Vec<NodeId>,
    /// Set once a loop has been reported for running past [`MAX_ITERATIONS`],
    /// so that the loops nested in it and around it are not reported too.
    /// Every later loop that needs another iteration is left out unreported:
    /// the one report is an error, so no model is made of what is left.
    exhausted: bool,
    /// The value of a node that depends on nothing but constants, once
    /// asked for: `None` when it reads an input or has no defined value.
    constants: HashMap<NodeId, Option<f64>>,
    checks: Checks,
    /// For each variable, what the `analog initial` blocks made of it, when
    /// they assign it.
    setup: Vec<Option<Setup>>,
    /// Each output variable, with the node of its final value.
    outputs: Vec<(VarId, NodeId)>,
    /// Whether the statements being lowered stand in an `analog initial`
    /// block, which runs before the circuit has a solution.
    initial: bool,
    /// Whether those statements stand under `@(initial_step)`.
    event: bool,
    /// The branch signals the DAG reads, in the order of its inputs, and
    /// the node of each.
    probes: Vec<(Input, NodeId)>,
    /// For each probe, whether each node of the DAG reads it.
    reaches: Vec<Vec<bool>>,
    /// The derivative of a node with respect to a probe, once computed:
    /// `None` when it is zero.
    derivatives: HashMap<(NodeId, Seed), Option<NodeId>>,
    /// The check of the outer table partials a node reads, once computed:
    /// `None` when none of them can fail.
    slope_checks: HashMap<NodeId, Option<NodeId>>,
    diags: Diagnostics,
}

impl<'a> Builder<'a> {
    fn new(module: &'a Module, options: &Options) -> Self {
        let mut builder = Self {
            module,
            nodes: Vec::new(),
            keys: HashMap::new(),
            inputs: Vec::new(),
            zero: NodeId(0),
            one: NodeId(0),
            contributions: vec![None; module.branches.len()],
            currents: HashSet::new(),
            probed: HashSet::new(),
            driven: HashSet::new(),
            collapsible: Vec::new(),
            integrals: Vec::new(),
            sources: Vec::new(),
            noise: Vec::new(),
            messages: Vec::new(),
            bounds: Vec::new(),
            limits: Vec::new(),
            guards: Vec::new(),
            message_guard: None,
            integral_checks: Vec::new(),
            fatal_reached: None,
            local_params: HashMap::new(),
            unrolled: 0,
            loops: Loops::default(),
            region: Vec::new(),
            open_loops: 0,
            loop_holds_charge: false,
            loop_limits: false,
            loop_assigned: Vec::new(),
            exhausted: false,
            constants: HashMap::new(),
            checks: Checks::default(),
            setup: vec![None; module.vars.len()],
            outputs: Vec::new(),
            initial: false,
            event: false,
            probes: Vec::new(),
            reaches: Vec::new(),
            derivatives: HashMap::new(),
            slope_checks: HashMap::new(),
            diags: Diagnostics::with_limit(options.max_diagnostics),
        };
        builder.zero = builder.constant(&Number::Real(0.0), module.span);
        builder.one = builder.constant(&Number::Real(1.0), module.span);
        let flow = Source {
            potential: builder.zero,
            switched_at: module.span,
            charged: [false; 2],
        };
        builder.sources = vec![flow; module.branches.len()];
        builder
    }

    fn run(&mut self) {
        // A variable declared with a value holds it before anything else
        // (3.2). The `analog initial` blocks run first, in the order they
        // are written, and act as one block (5.2.1): each reads that value
        // and replaces it as it assigns the variable, and what they leave
        // each variable with is computed once, when an instance is set up.
        self.initial = true;
        let module = self.module;
        let none = Vec::new();
        // Block-scoped parameters first: an initial value can read one.
        self.bind_local_params(&none);
        let mut env: Env = module
            .vars
            .iter()
            .map(|var| {
                var.initial
                    .as_ref()
                    .map(|initial| self.expr(initial, &none))
            })
            .collect();
        for block in module.analog_initial() {
            self.statement(&block.statement, &mut env);
        }
        // What `@(initial_step)` guards runs after them (5.10.2), and is
        // computed with them.
        let (events, errors) = event::initial_steps(module);
        for (span, message) in errors {
            self.unsupported(span, message);
        }
        self.event = true;
        for statement in events {
            self.statement(statement, &mut env);
        }
        self.event = false;
        self.initial = false;
        self.loops.initial = std::mem::take(&mut self.region);
        for (var, value) in self.setup.iter_mut().zip(env) {
            *var = value
                .and_then(|value| value.static_part)
                .map(|value| Setup {
                    value,
                    needed: false,
                });
        }
        let mut env: Env = vec![None; module.vars.len()];
        for block in module.analog() {
            self.statement(&block.statement, &mut env);
        }
        self.loops.analog = std::mem::take(&mut self.region);
        self.output_values(&env);
    }

    /// Keeps the value each output variable holds at the end of the analog
    /// block. One the block assigns nothing holds what its declaration and
    /// the `analog initial` blocks left it, or zero. A value that holds
    /// `ddt` is reported: no evaluation of one bias point has a time
    /// derivative to give it.
    fn output_values(&mut self, env: &Env) {
        let module = self.module;
        for (index, var) in module.vars.iter().enumerate() {
            if !var.is_output() {
                continue;
            }
            let id = VarId(index);
            let form = env[index].unwrap_or_else(|| Form::maybe(self.setup_input(id)));
            if form.charge.is_some() {
                self.unsupported(
                    var.name.span,
                    format!(
                        "the output variable `{}` holds `ddt`, and the code generation has no time derivative to report as its value",
                        var.name.name
                    ),
                );
                continue;
            }
            let value = form.static_part.unwrap_or(self.zero);
            self.outputs.push((id, value));
        }
    }

    fn finish(self) -> Lowered {
        self.finish_with(Vec::new())
    }

    /// The DAG with the roots `roots` added to the ones the contributions
    /// give, which the evaluation reaches as well.
    fn finish_with(mut self, roots: Vec<NodeId>) -> Lowered {
        self.checks.analog.append(&mut self.integral_checks);
        let mut lowered = Lowered {
            tables: self.module.tables.clone(),
            nodes: self.nodes,
            inputs: self.inputs,
            contributions: self.contributions,
            currents: self.currents,
            collapsible: self.collapsible,
            integrals: self.integrals,
            noise: self.noise,
            messages: self.messages,
            bounds: self.bounds,
            limits: self.limits,
            setup: self.setup,
            outputs: self.outputs,
            roots,
            checks: self.checks,
            loops: self.loops,
            diags: self.diags,
        };
        lowered.mark_needed_setup();
        lowered
    }

    /// The builder over the DAG a lowering pass made, which a differentiation
    /// extends: a node it interns meets the node of the lowering that is the
    /// same operation, so that a derivative shares its subexpressions with
    /// the expressions it came from. The diagnostics are the lowering's,
    /// which the differentiation leaves as they are.
    fn over(module: &'a Module, lowered: Lowered) -> Self {
        let Lowered {
            nodes,
            inputs,
            contributions,
            currents,
            collapsible,
            integrals,
            noise,
            checks,
            messages,
            bounds,
            limits,
            setup,
            outputs,
            loops,
            diags,
            ..
        } = lowered;
        let keys = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let path = limits
                    .iter()
                    .find(|call| call.node.0 == index)
                    .map_or(&[][..], |call| &call.conditions);
                (node.kind.key(path), NodeId(index))
            })
            .collect();
        let mut builder = Self {
            module,
            keys,
            inputs,
            zero: NodeId(0),
            one: NodeId(0),
            nodes,
            contributions,
            currents,
            probed: HashSet::new(),
            driven: HashSet::new(),
            collapsible,
            integrals,
            sources: Vec::new(),
            noise,
            checks,
            messages,
            bounds,
            limits,
            guards: Vec::new(),
            message_guard: None,
            integral_checks: Vec::new(),
            fatal_reached: None,
            local_params: HashMap::new(),
            unrolled: 0,
            loops,
            region: Vec::new(),
            open_loops: 0,
            loop_holds_charge: false,
            loop_limits: false,
            loop_assigned: Vec::new(),
            exhausted: false,
            constants: HashMap::new(),
            setup,
            outputs,
            initial: false,
            event: false,
            probes: Vec::new(),
            reaches: Vec::new(),
            derivatives: HashMap::new(),
            slope_checks: HashMap::new(),
            diags,
        };
        // A node reads a probe when it is the probe, or reads a node that
        // does; the nodes come in order, so the nodes it reads are done.
        for index in 0..builder.nodes.len() {
            if let NodeKind::Input(input @ (Input::Probe { .. } | Input::Integral(_))) =
                builder.nodes[index].kind
            {
                builder.probes.push((input, NodeId(index)));
                builder.reaches.push(vec![false; index]);
            }
            builder.reach(NodeId(index));
        }
        builder.zero = builder.constant(&Number::Real(0.0), module.span);
        builder.one = builder.constant(&Number::Real(1.0), module.span);
        builder
    }

    fn unsupported(&mut self, span: Span, message: impl Into<String>) {
        self.diags
            .push(Diagnostic::error(Kind::Unsupported, Some(span), message));
    }

    /// The conditions that lead to what is being lowered, outermost first.
    fn path(&self) -> Vec<(NodeId, bool)> {
        self.guards
            .iter()
            .map(|guard| (guard.condition, guard.when_true))
            .collect()
    }

    fn intern(&mut self, kind: NodeKind, span: Span) -> NodeId {
        let key = match kind {
            NodeKind::Limit { .. } => kind.key(&self.path()),
            _ => kind.key(&[]),
        };
        if let Some(&id) = self.keys.get(&key) {
            return id;
        }
        let time_invariant = match &kind {
            NodeKind::Const(_) | NodeKind::SimParamGiven(_) => true,
            NodeKind::Input(
                Input::Probe { .. }
                | Input::Abstime
                | Input::TaskPhase(_)
                | Input::Integral(_)
                | Input::HoldsInitialCondition
                | Input::SeedingHistory
                | Input::InitialStepSize,
            ) => false,
            NodeKind::Input(_) => true,
            NodeKind::Unary { operand, .. }
            | NodeKind::Limexp(operand)
            | NodeKind::Round(operand)
            | NodeKind::ToInteger(operand)
            | NodeKind::IntUnary { operand, .. } => self.nodes[operand.0].time_invariant,
            NodeKind::Binary { lhs, rhs, .. } | NodeKind::IntBinary { lhs, rhs, .. } => {
                self.nodes[lhs.0].time_invariant && self.nodes[rhs.0].time_invariant
            }
            NodeKind::Select {
                condition,
                then,
                otherwise,
            } => {
                self.nodes[condition.0].time_invariant
                    && self.nodes[then.0].time_invariant
                    && self.nodes[otherwise.0].time_invariant
            }
            NodeKind::Function { args, .. }
            | NodeKind::TableModel { args, .. }
            | NodeKind::TableRange { args, .. } => {
                args.iter().all(|arg| self.nodes[arg.0].time_invariant)
            }
            NodeKind::Limit { value, args, .. } => {
                self.nodes[value.0].time_invariant
                    && args.iter().all(|arg| self.nodes[arg.0].time_invariant)
            }
            NodeKind::Vt { temp } => temp.is_none_or(|temp| self.nodes[temp.0].time_invariant),
        };
        if let NodeKind::Input(input) = kind {
            self.inputs.push(input);
            if matches!(input, Input::Probe { .. } | Input::Integral(_)) {
                self.probes.push((input, NodeId(self.nodes.len())));
                self.reaches.push(vec![false; self.nodes.len()]);
            }
        }
        let id = NodeId(self.nodes.len());
        self.nodes.push(Node {
            kind,
            time_invariant,
            span,
        });
        self.keys.insert(key, id);
        self.reach(id);
        id
    }

    /// Records which probes the node `id`, just added to the DAG, reads:
    /// the probe it is, or any a node it reads does. The nodes a node reads
    /// come before it, so they are done.
    fn reach(&mut self, id: NodeId) {
        for (probe, (input, _)) in self.probes.iter().enumerate() {
            let reached = match &self.nodes[id.0].kind {
                NodeKind::Input(found) => found == input,
                kind => kind
                    .operands()
                    .into_iter()
                    .any(|operand| self.reaches[probe][operand.0]),
            };
            self.reaches[probe].push(reached);
        }
    }

    fn constant(&mut self, number: &Number, span: Span) -> NodeId {
        let value = match number {
            Number::Int(value) => *value as f64,
            Number::WideBased(value) => f64::from(*value as i32),
            Number::Real(value) => *value,
        };
        self.intern(NodeKind::Const(value), span)
    }

    fn binary(&mut self, op: BinaryOp, lhs: NodeId, rhs: NodeId, span: Span) -> NodeId {
        let commutative = matches!(
            op,
            BinaryOp::Add | BinaryOp::Mul | BinaryOp::Eq | BinaryOp::Ne
        );
        let (lhs, rhs) = if commutative && lhs > rhs {
            (rhs, lhs)
        } else {
            (lhs, rhs)
        };
        self.intern(NodeKind::Binary { op, lhs, rhs }, span)
    }

    /// The checks for the current phase, including those a loop or a task
    /// will take with its body.
    fn check_list(&mut self) -> &mut Vec<NodeId> {
        if self.initial {
            &mut self.checks.initial
        } else {
            &mut self.checks.analog
        }
    }

    fn int_binary(&mut self, op: BinaryOp, lhs: NodeId, rhs: NodeId, span: Span) -> NodeId {
        let commutative = matches!(
            op,
            BinaryOp::Add
                | BinaryOp::Mul
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::CaseEq
        );
        let (lhs, rhs) = if commutative && lhs > rhs {
            (rhs, lhs)
        } else {
            (lhs, rhs)
        };
        let node = self.intern(NodeKind::IntBinary { op, lhs, rhs }, span);
        if matches!(op, BinaryOp::Rem | BinaryOp::Pow) {
            let check = self.guarded(node, span);
            self.check_list().push(check);
        }
        node
    }

    fn select(&mut self, condition: NodeId, then: NodeId, otherwise: NodeId, span: Span) -> NodeId {
        self.intern(
            NodeKind::Select {
                condition,
                then,
                otherwise,
            },
            span,
        )
    }

    /// The canonical signal before an access applies its orientation.
    fn signal(&mut self, branch: BranchId, side: Side, span: Span) -> NodeId {
        self.intern(NodeKind::Input(Input::Probe { branch, side }), span)
    }

    fn probe(&mut self, probe: &Probe) -> NodeId {
        let input = self.signal(probe.branch, probe.side, probe.span);
        if self.module[probe.branch].kind == crate::sema::BranchKind::Port {
            self.unsupported(
                probe.span,
                "the lowering does not support a flow probe through a port",
            );
        }
        if probe.side == Side::Flow {
            self.probed.insert(probe.branch);
            self.currents.insert(probe.branch);
        }
        match probe.orientation {
            Orientation::Forward => input,
            Orientation::Reverse => self.intern(
                NodeKind::Unary {
                    op: UnaryOp::Minus,
                    operand: input,
                },
                probe.span,
            ),
        }
    }

    /// What the statements lowered for setup stand in.
    fn setup_block(&self) -> &'static str {
        if self.event {
            "an `@(initial_step)` block"
        } else {
            "an `analog initial` block"
        }
    }

    fn statement(&mut self, stmt: &Stmt, env: &mut Env) {
        match &stmt.kind {
            StmtKind::Null => {}
            StmtKind::Block(statements) => {
                for statement in statements {
                    self.statement(statement, env);
                }
            }
            StmtKind::MessageIntegral(steps) => {
                let index = self.message_guard.take().expect("message argument");
                let guard = self.guards.remove(index);
                let start = self.checks.analog.len();
                for step in steps {
                    self.statement(step, env);
                }
                self.integral_checks
                    .extend(self.checks.analog.drain(start..));
                self.guards.insert(index, guard);
                self.message_guard = Some(index);
            }
            StmtKind::Assignment { target, value } => {
                let form = self.expr(value, env);
                if self.open_loops != 0 {
                    self.loop_assigned.extend(form.static_part);
                    self.loop_holds_charge |= form.charge.is_some();
                }
                env[target.0] = Some(form);
            }
            StmtKind::Contribution {
                target,
                value,
                noise,
            } => {
                if self.initial {
                    self.unsupported(
                        stmt.span,
                        "a contribution stands in an `analog initial` block, which runs before the circuit has a solution to contribute to",
                    );
                    return;
                }
                if let Some(value) = value {
                    let form = self.expr(value, env);
                    self.contribute(target, form, stmt.span);
                } else if self.sources[target.branch.0].potential != self.zero {
                    // A noise-only flow write can still replace a potential source.
                    self.contribute(target, Form::zero(), stmt.span);
                }
                let start = self.checks.analog.len();
                for source in noise {
                    self.noise_source(target, source, env);
                }
                self.checks.noise.extend(self.checks.analog.drain(start..));
            }
            StmtKind::If { arms, otherwise } => {
                let mut branches = Vec::with_capacity(arms.len());
                let depth = self.guards.len();
                let entry = self.sources.clone();
                for arm in arms {
                    let condition = self.expr(&arm.condition, env);
                    if let Some(condition) = self.plain(
                        condition,
                        "is the condition of an `if` statement",
                        arm.condition.span,
                    ) {
                        branches.push(self.branch(condition, &arm.statement, env, &entry));
                    }
                }
                let otherwise = otherwise.as_deref();
                self.finish_choice(depth, entry, branches, otherwise, env, stmt.span);
            }
            StmtKind::Case {
                kind,
                selector,
                items,
            } => {
                if *kind != CaseKind::Case {
                    self.unsupported(
                        stmt.span,
                        format!(
                            "the lowering does not support a `{}` statement yet, which compares bits",
                            kind.as_str()
                        ),
                    );
                    return;
                }
                let form = self.expr(selector, env);
                let Some(selected) =
                    self.plain(form, "is the selector of a `case` statement", selector.span)
                else {
                    return;
                };
                let mut branches = Vec::with_capacity(items.len());
                let mut fallback = None;
                let depth = self.guards.len();
                let entry = self.sources.clone();
                for item in items {
                    match item {
                        CaseItem::Default(statement) => fallback = Some(statement),
                        CaseItem::Labels { labels, statement } => {
                            let mut condition = None;
                            let label_depth = self.guards.len();
                            for label in labels {
                                let form = self.expr(label, env);
                                let Some(value) = self.plain(
                                    form,
                                    "is a label of a `case` statement",
                                    label.span,
                                ) else {
                                    continue;
                                };
                                let equal = self.binary(BinaryOp::Eq, selected, value, label.span);
                                self.guards.push(Guard {
                                    condition: equal,
                                    when_true: false,
                                });
                                condition = Some(match condition {
                                    None => equal,
                                    Some(condition) => {
                                        self.select(condition, self.one, equal, label.span)
                                    }
                                });
                            }
                            self.guards.truncate(label_depth);
                            if let Some(condition) = condition {
                                branches.push(self.branch(condition, statement, env, &entry));
                            }
                        }
                    }
                }
                self.finish_choice(depth, entry, branches, fallback, env, stmt.span);
            }
            StmtKind::Loop(loop_stmt) => self.unroll(loop_stmt, env, stmt.span),
            // Computed before the analog block, with the setup values.
            StmtKind::InitialStep(_) => {}
            StmtKind::Task(task) if self.initial => {
                self.unsupported(
                    task.span,
                    format!(
                        "the lowering does not support `{}` in {} yet",
                        task.kind.as_str(),
                        self.setup_block()
                    ),
                );
            }
            // OSDI v0.3 carries no discontinuity: the task lowers to nothing.
            StmtKind::Task(task) if task.kind == TaskKind::Discontinuity => {}
            StmtKind::Task(task) => self.with_task_arguments(
                &task.argument_steps,
                TaskPhase::for_message(task.kind),
                stmt.span,
                env,
                |builder, args, start| builder.task(task, args, start),
            ),
            StmtKind::BoundStep { .. } if self.initial => {
                self.unsupported(
                    stmt.span,
                    format!(
                        "the lowering does not support `$bound_step` in {} yet",
                        self.setup_block()
                    ),
                );
            }
            StmtKind::BoundStep {
                argument_steps,
                value,
            } => self.with_task_arguments(
                argument_steps,
                TaskPhase::Transient,
                stmt.span,
                env,
                |builder, args, start| builder.bound_step(value, stmt.span, args, start),
            ),
            StmtKind::Invalid => {
                self.unsupported(
                    stmt.span,
                    "a statement the semantic stage left out is not lowered",
                );
            }
        }
    }

    /// Lowers a loop (Accellera Verilog-AMS LRM, 5.9). A loop whose count
    /// the lowering can find is unrolled: its statement is lowered once for
    /// each time the loop runs it, from the first assignment and the
    /// condition of a `for` loop, from the condition of a `while` loop, or
    /// from the count of a `repeat` loop, which is read once, before the
    /// loop (5.9.1). One that, with the loops it is nested in, unrolls to
    /// more than [`MAX_ITERATIONS`] iterations is reported. From the first
    /// test or count the lowering cannot evaluate, the loop is left to run
    /// when an instance is set up ([`Self::runtime_loop`]).
    fn unroll(&mut self, loop_stmt: &LoopStmt, env: &mut Env, span: Span) {
        if let Some(initial) = &loop_stmt.initial {
            self.statement(initial, env);
        }
        let keyword = loop_stmt.kind.as_str();
        let mut remaining = match loop_stmt.kind {
            LoopKind::Repeat => {
                let Some(count) = self.loop_test(loop_stmt, env, "count") else {
                    return;
                };
                match self.known(count) {
                    Some(count) => Some(count.max(0.0) as usize),
                    None => {
                        self.open_loops += 1;
                        self.runtime_loop(loop_stmt, env, span, Some(count));
                        return;
                    }
                }
            }
            LoopKind::While | LoopKind::For => None,
        };
        loop {
            match &mut remaining {
                Some(0) => return,
                Some(n) => *n -= 1,
                None => {
                    // The calls of the condition run again if the loop is
                    // left to run at setup: keep what they would change.
                    // Not a full rollback: messages, step bounds and
                    // diagnostics the calls recorded are kept.
                    let before = env.clone();
                    let checks = (self.checks.initial.len(), self.checks.analog.len());
                    let loops = (self.loops.all.len(), self.region.len());
                    let unrolled = self.unrolled;
                    let Some(condition) = self.loop_test(loop_stmt, env, "condition") else {
                        return;
                    };
                    match self.known(condition) {
                        Some(0.0) => return,
                        Some(_) => {}
                        None => {
                            *env = before;
                            self.checks.initial.truncate(checks.0);
                            self.checks.analog.truncate(checks.1);
                            self.loops.all.truncate(loops.0);
                            self.region.truncate(loops.1);
                            self.unrolled = unrolled;
                            self.open_loops += 1;
                            self.runtime_loop(loop_stmt, env, span, None);
                            return;
                        }
                    }
                }
            }
            if self.unrolled == MAX_ITERATIONS {
                if !self.exhausted {
                    self.exhausted = true;
                    self.unsupported(
                        span,
                        format!(
                            "the `{keyword}` loop would exceed the module limit of {MAX_ITERATIONS} unrolled iterations. This and later iterations are skipped"
                        ),
                    );
                }
                return;
            }
            self.unrolled += 1;
            self.statement(&loop_stmt.body, env);
            if let Some(step) = &loop_stmt.step {
                self.statement(step, env);
            }
        }
    }

    /// The node of a repeat count, or of a while/for condition at one test.
    fn loop_test(&mut self, loop_stmt: &LoopStmt, env: &mut Env, part: &str) -> Option<NodeId> {
        for step in &loop_stmt.condition_steps {
            self.statement(step, env);
        }
        let form = self.expr(&loop_stmt.condition, env);
        self.plain(
            form,
            &format!("is the {part} of the `{}` loop", loop_stmt.kind.as_str()),
            loop_stmt.condition.span,
        )
    }

    /// For compile-time loop counting, follow an instance setup value
    /// back to its defining expression. A constant initializer is known,
    /// and an override or temperature dependency must still be diagnosed.
    fn loop_value(&self, node: NodeId) -> NodeId {
        match self.nodes[node.0].kind {
            NodeKind::Input(Input::Setup(var)) => {
                self.setup[var.0]
                    .expect("setup input has an initializer")
                    .value
            }
            _ => node,
        }
    }

    /// The value of `node` when everything it reads is a constant, as the
    /// evaluation computes it: what lets the lowering count the iterations
    /// of a loop. `None` when it reads an input of the circuit or of the
    /// instance, or when its value is not finite. The pass follows no
    /// recursion, however deep the DAG.
    fn known(&mut self, root: NodeId) -> Option<f64> {
        if let Some(known) = self.constants.get(&root) {
            return *known;
        }
        let mut stack = vec![(root, false)];
        while let Some((node, ready)) = stack.pop() {
            if self.constants.contains_key(&node) {
                continue;
            }
            let kind = self.nodes[self.loop_value(node).0].kind.clone();
            if !ready {
                stack.push((node, true));
                stack.extend(kind.operands().into_iter().map(|operand| (operand, false)));
                continue;
            }
            let known = |operand: NodeId| self.constants.get(&operand).copied().flatten();
            let value = match kind {
                NodeKind::Const(value) => Some(value),
                // A limited value follows a branch signal. Only a check reads
                // a table range.
                NodeKind::TableRange { .. } => None,
                NodeKind::Input(_) | NodeKind::SimParamGiven(_) | NodeKind::Limit { .. } => None,
                NodeKind::Vt { temp } => temp.and_then(known).map(thermal_voltage),
                NodeKind::Unary { op, operand } => known(operand).map(|x| match op {
                    UnaryOp::Minus => -x,
                    UnaryOp::LogicalNot => f64::from(x == 0.0),
                    _ => f64::NAN,
                }),
                NodeKind::Binary { op, lhs, rhs } => {
                    known(lhs).zip(known(rhs)).map(|(a, b)| binary(op, a, b))
                }
                NodeKind::Select {
                    condition,
                    then,
                    otherwise,
                } => match known(condition) {
                    Some(0.0) => known(otherwise),
                    Some(_) => known(then),
                    None => None,
                },
                NodeKind::Function { function, args } => args
                    .iter()
                    .map(|arg| known(*arg))
                    .collect::<Option<Vec<f64>>>()
                    .map(|args| function.apply(&args)),
                NodeKind::Limexp(operand) => known(operand).map(limexp),
                NodeKind::TableModel {
                    table,
                    args,
                    partial,
                } => {
                    let table = &self.module.tables[table.0];
                    known(args[0]).and_then(|first| match args.get(1) {
                        Some(&arg) => table.lookup(first, Some(known(arg)?), partial),
                        None => table.lookup(first, None, partial),
                    })
                }
                NodeKind::Round(operand) => known(operand).map(f64::round),
                // The integer operators, as `Lowered::evaluate` computes
                // them: a count of 32 bits wraps as it does at run time, and
                // one with no value is not a count.
                NodeKind::IntUnary { op, operand } => known(operand).and_then(|x| {
                    let a = x as i32;
                    match op {
                        UnaryOp::Minus => Some(f64::from(a.wrapping_neg())),
                        UnaryOp::BitNot => Some(f64::from(!a)),
                        _ => None,
                    }
                }),
                NodeKind::IntBinary { op, lhs, rhs } => {
                    known(lhs).zip(known(rhs)).and_then(|(a, b)| {
                        crate::sema::integer_binary(op, a as i32, b as i32).map(f64::from)
                    })
                }
                NodeKind::ToInteger(operand) => {
                    known(operand).map(|x| f64::from(crate::sema::real_to_integer(x)))
                }
            };
            self.constants
                .insert(node, value.filter(|value| value.is_finite()));
        }
        self.constants.get(&root).copied().flatten()
    }

    /// Lower the calls in the arguments with the task's checks. A nested task
    /// inherits the phase guard, and a later statement sees a copy-back only
    /// on the path where the call ran.
    fn with_task_arguments(
        &mut self,
        steps: &ArgumentSteps,
        phase: TaskPhase,
        span: Span,
        env: &mut Env,
        lower_task: impl FnOnce(&mut Self, &Env, usize),
    ) {
        let start = self.checks.analog.len();
        if steps.statements.is_empty() {
            lower_task(self, env, start);
            return;
        }
        let mut enabled = self.intern(NodeKind::Input(Input::TaskPhase(phase)), span);
        if phase == TaskPhase::BeforeFatal {
            if let Some(earlier) = self.fatal_reached {
                enabled = self.select(earlier, self.zero, enabled, span);
            }
        }
        self.guards.push(Guard {
            condition: enabled,
            when_true: true,
        });
        let outer = self.message_guard;
        self.message_guard = (phase != TaskPhase::Transient).then_some(self.guards.len() - 1);
        let mut taken = env.clone();
        for step in &steps.statements {
            self.statement(step, &mut taken);
        }
        self.message_guard = outer;
        self.guards.pop();
        lower_task(self, &taken, start);
        // A formal can hold a charge without the task reading it. Only
        // copy-backs into the caller survive the task's execution phase.
        taken.truncate(steps.caller_variables);
        self.merge(enabled, taken, env, span);
    }

    /// A system task that reports or ends the simulation (Accellera
    /// Verilog-AMS LRM, 9.4, 9.7): its arguments are nodes of the DAG, and
    /// it reports where the conditions that lead to it hold. What it does
    /// with its message is for the stage that evaluates the DAG.
    fn task(&mut self, task: &Task, env: &Env, start: usize) {
        if let Some(number) = &task.finish_number {
            self.expr(number, env);
        }
        let mut parts = Vec::with_capacity(task.parts.len());
        for part in &task.parts {
            match part {
                Part::Text(text) => parts.push(MessagePart::Text(text.clone())),
                Part::ModuleName => parts.push(MessagePart::ModuleName),
                Part::Argument { value, format } => {
                    let form = self.expr(value, env);
                    let Some(node) =
                        self.plain(form, "is an argument of a system task", value.span)
                    else {
                        return;
                    };
                    parts.push(MessagePart::Argument {
                        node,
                        format: format.clone(),
                        integer: value.ty == Type::Integer,
                    });
                }
            }
        }
        let conditions = self
            .guards
            .iter()
            .map(|guard| (guard.condition, guard.when_true))
            .collect();
        if task.kind == TaskKind::Fatal {
            let reached = self.guarded(self.one, task.span);
            self.fatal_reached = Some(match self.fatal_reached {
                None => reached,
                Some(earlier) => self.select(earlier, self.one, reached, task.span),
            });
        }
        self.messages.push(Message {
            kind: task.kind,
            parts,
            newline: task.newline,
            conditions,
            checks: self.checks.analog.split_off(start),
            span: task.span,
        });
    }

    /// `$bound_step(expr)` (Accellera Verilog-AMS LRM, clause 9): the step
    /// it allows is a node of the DAG, and the call runs where the
    /// conditions that lead to it hold. What becomes of the step is for the
    /// stage that evaluates the DAG.
    fn bound_step(&mut self, value: &Expr, span: Span, env: &Env, start: usize) {
        let form = self.expr(value, env);
        let Some(bound) = self.plain(form, "is an argument of `$bound_step`", value.span) else {
            return;
        };
        let conditions = self
            .guards
            .iter()
            .map(|guard| (guard.condition, guard.when_true))
            .collect();
        self.bounds.push(BoundStep {
            bound,
            conditions,
            checks: self.checks.analog.split_off(start),
            span,
        });
    }

    /// Lower the taken branch, then leave its false guard in place for the
    /// next condition and for the fallback.
    fn branch(
        &mut self,
        condition: NodeId,
        statement: &Stmt,
        env: &Env,
        entry: &[Source],
    ) -> (NodeId, Env, Vec<Source>) {
        let mut taken = env.clone();
        // Each arm starts from the source types that entered the selection.
        self.sources.clear();
        self.sources.extend_from_slice(entry);
        self.guards.push(Guard {
            condition,
            when_true: true,
        });
        self.statement(statement, &mut taken);
        self.guards.pop();
        self.guards.push(Guard {
            condition,
            when_true: false,
        });
        (condition, taken, self.sources.clone())
    }

    fn finish_choice(
        &mut self,
        depth: usize,
        entry: Vec<Source>,
        path: Vec<(NodeId, Env, Vec<Source>)>,
        otherwise: Option<&Stmt>,
        env: &mut Env,
        span: Span,
    ) {
        let mut skipped = env.clone();
        self.sources.clone_from(&entry);
        if let Some(stmt) = otherwise {
            self.statement(stmt, &mut skipped);
        }
        self.guards.truncate(depth);
        // The value after the last arm that could have run is merged back
        // through the arms before it, each with the value of its own arm.
        for (condition, taken, sources) in path.into_iter().rev() {
            self.join_sources(condition, &entry, sources, span);
            self.merge(condition, taken, &mut skipped, span);
        }
        *env = skipped;
    }

    /// Keeps the type selected by each path so later writes can accumulate
    /// or discard the value on the side that path actually retained.
    fn join_sources(
        &mut self,
        condition: NodeId,
        entry: &[Source],
        taken: Vec<Source>,
        span: Span,
    ) {
        for (branch, taken) in taken.into_iter().enumerate() {
            let skipped = self.sources[branch];
            for (charged, taken) in self.sources[branch].charged.iter_mut().zip(taken.charged) {
                *charged |= taken;
            }
            if taken.potential == skipped.potential {
                continue;
            }
            // Keep a write from the bias-dependent arm, or from the arm that
            // changed the incoming type when the selection introduces the switch.
            if !self.nodes[taken.potential.0].time_invariant
                || (self.nodes[skipped.potential.0].time_invariant
                    && taken.potential != entry[branch].potential)
            {
                self.sources[branch].switched_at = taken.switched_at;
            }
            self.sources[branch].potential =
                self.select(condition, taken.potential, skipped.potential, span);
        }
    }

    fn merge(&mut self, condition: NodeId, taken: Env, skipped: &mut Env, span: Span) {
        for (index, (a, slot)) in taken.into_iter().zip(skipped.iter_mut()).enumerate() {
            // A path that assigns a variable nothing leaves it at the value
            // it had: the one the `analog initial` blocks gave it, or zero.
            let b = *slot;
            *slot = match (a, b) {
                (Some(a), Some(b)) if a == b => Some(a),
                (Some(a), Some(b)) => Some(self.selected(condition, a, b, span)),
                (Some(a), None) => {
                    let fallback = Form::maybe(self.setup_input(VarId(index)));
                    Some(self.selected(condition, a, fallback, span))
                }
                (None, Some(b)) => {
                    let fallback = Form::maybe(self.setup_input(VarId(index)));
                    Some(self.selected(condition, fallback, b, span))
                }
                (None, None) => None,
            };
        }
    }

    /// Read an initial assignment through an instance input. A variable
    /// without an initial assignment has no setup input.
    fn setup_input(&mut self, var: VarId) -> Option<NodeId> {
        self.setup.get(var.0)?.as_ref()?;
        let span = self.module.vars[var.0].span;
        Some(self.intern(NodeKind::Input(Input::Setup(var)), span))
    }

    /// The value a variable takes after a conditional statement: the value of
    /// the arm that ran.
    fn selected(&mut self, condition: NodeId, then: Form, otherwise: Form, span: Span) -> Form {
        let static_part = match (then.static_part, otherwise.static_part) {
            (None, None) => None,
            (a, b) => Some(self.select(
                condition,
                a.unwrap_or(self.zero),
                b.unwrap_or(self.zero),
                span,
            )),
        };
        let charge = match (then.charge, otherwise.charge) {
            (None, None) => None,
            (a, b) if self.nodes[condition.0].time_invariant => Some(self.select(
                condition,
                a.unwrap_or(self.zero),
                b.unwrap_or(self.zero),
                span,
            )),
            _ => {
                self.unsupported(
                    span,
                    "a variable that holds `ddt` is assigned under a condition that depends on the bias or simulation time, and cannot be written as the time derivative of a charge",
                );
                None
            }
        };
        Form {
            static_part,
            charge,
        }
    }

    fn contribute(&mut self, target: &Probe, value: Form, span: Span) {
        if target.side == Side::Potential {
            self.currents.insert(target.branch);
            if value.charge.is_some() || value.static_part.is_some_and(|node| node != self.zero) {
                self.driven.insert(target.branch);
            }
        }
        let static_part = value.static_part.map(|node| self.guarded(node, span));
        let conditional = self
            .guards
            .iter()
            .any(|guard| !self.nodes[guard.condition.0].time_invariant);
        let charge = value.charge.and_then(|node| {
            if conditional {
                self.unsupported(
                    span,
                    "a contribution with `ddt` stands under a condition that depends on the bias or simulation time, and cannot be written as the time derivative of a charge",
                );
                None
            } else {
                Some(self.guarded(node, span))
            }
        });
        let (static_part, charge) = match target.orientation {
            Orientation::Forward => (static_part, charge),
            Orientation::Reverse => (
                static_part.map(|node| self.negated(node, span)),
                charge.map(|node| self.negated(node, span)),
            ),
        };
        let mut retained = self.contributions[target.branch.0].unwrap_or(Contribution {
            side: Side::Flow,
            potential_when: None,
            static_part: None,
            charge: None,
        });
        self.switch_source(&mut retained, target, conditional, span);
        if charge.is_some() {
            let side = usize::from(target.side == Side::Potential);
            self.sources[target.branch.0].charged[side] = true;
        }
        retained.static_part = self.sum(retained.static_part, static_part, span);
        retained.charge = self.sum(retained.charge, charge, span);
        self.contributions[target.branch.0] = Some(retained);
    }

    /// LRM 5.6.1.3: executing a contribution on the opposite side discards
    /// the previously retained value and changes the type of the source.
    fn switch_source(
        &mut self,
        retained: &mut Contribution,
        target: &Probe,
        conditional: bool,
        span: Span,
    ) {
        let potential = self.sources[target.branch.0].potential;
        let (kind, differs) = match target.side {
            Side::Potential if potential == self.one => return,
            Side::Flow if potential == self.zero => return,
            Side::Potential if potential == self.zero => (self.one, self.one),
            Side::Potential => {
                let flow = self.select(potential, self.zero, self.one, span);
                (self.one, flow)
            }
            Side::Flow => (self.zero, potential),
        };
        self.sources[target.branch.0].potential = kind;
        self.sources[target.branch.0].switched_at = span;
        let other = usize::from(target.side == Side::Flow);
        let charged = std::mem::take(&mut self.sources[target.branch.0].charged[other]);
        if conditional && charged {
            self.unsupported(span, "a bias-dependent or time-dependent condition discards a contribution with `ddt`, and what is left cannot be written as the time derivative of a charge");
            return;
        }
        let discard = self.guarded(differs, span);
        retained.static_part = self.clear_when(discard, retained.static_part, span);
        // Under a condition, a charge this path does not hold is that of a
        // sibling arm, and stays as it is.
        if charged || self.guards.is_empty() {
            retained.charge = self.clear_when(discard, retained.charge, span);
        }
        if target.side == Side::Potential {
            // Noise contributed to the flow is discarded on the same paths.
            let active = self.guarded(self.one, span);
            for index in 0..self.noise.len() {
                if self.noise[index].branch == target.branch {
                    let argument = self.noise[index].argument;
                    let exponent = self.noise[index].exponent;
                    self.noise[index].argument = self
                        .clear_when(active, Some(argument), span)
                        .unwrap_or(self.zero);
                    self.noise[index].exponent = exponent
                        .map(|id| self.clear_when(active, Some(id), span).unwrap_or(self.zero));
                }
            }
        }
    }

    /// Gives every retained contribution the source type its branch has at
    /// the end of the analog block.
    fn settle_sources(&mut self) {
        for branch in 0..self.sources.len() {
            let source = self.sources[branch];
            let potential = source.potential;
            if !self.nodes[potential.0].time_invariant {
                self.unsupported(source.switched_at, "switching a branch between potential and flow under a bias-dependent condition or one that reads simulation time is not supported");
            }
            if let Some(contribution) = &mut self.contributions[branch] {
                (contribution.side, contribution.potential_when) = if potential == self.zero {
                    (Side::Flow, None)
                } else if potential == self.one {
                    (Side::Potential, None)
                } else {
                    (Side::Potential, Some(potential))
                };
            }
        }
    }

    /// Picks the branches that merge their nodes where they are potential
    /// sources, and takes their current unknowns away. A branch qualifies
    /// when every potential contribution to it is the constant zero, its
    /// current is never read, and what selects its source type is fixed at
    /// setup.
    ///
    /// The pairs taken form a forest, each tree rooted at its terminal where
    /// it has one, so that no node merges into two others: a simulator need
    /// not follow that transitively, and ngspice 47 does not. It cannot merge
    /// two terminals, so no tree holds two. It also loses the nodes that had
    /// merged into one that merges into the ground (ngspice 47, measured
    /// 2026-12-29), so a pair with the ground stands alone. A branch these
    /// rules leave out, taken in the order of the branches with those to the
    /// ground last, keeps its current unknown.
    fn find_collapsible(&mut self) {
        let module = self.module;
        let ground = module.nodes.len();
        let terminal: Vec<bool> = module
            .nodes
            .iter()
            .map(|node| matches!(node.kind, CircuitNodeKind::Port { .. }))
            .chain(std::iter::once(false))
            .collect();
        let end = |end: Terminal| match end {
            Terminal::Node(node) if !module[node].is_ground() => node.0,
            _ => ground,
        };
        let mut candidates = Vec::new();
        for (index, path) in module.branches.iter().enumerate() {
            let branch = BranchId(index);
            let Some(contribution) = self.contributions[index] else {
                continue;
            };
            if contribution.side == Side::Potential
                && !self.driven.contains(&branch)
                && !self.probed.contains(&branch)
                && contribution
                    .potential_when
                    .is_none_or(|when| self.fixed_at_setup(when))
            {
                candidates.push((branch, end(path.from), end(path.to), contribution));
            }
        }
        candidates.sort_by_key(|&(_, from, to, _)| from == ground || to == ground);

        let mut parent: Vec<usize> = (0..=ground).collect();
        // Whether the tree of a root holds a terminal.
        let mut held = terminal.clone();
        let mut joined: Vec<Vec<usize>> = vec![Vec::new(); ground + 1];
        let root = |parent: &[usize], mut node: usize| {
            while parent[node] != node {
                node = parent[node];
            }
            node
        };
        let mut taken = Vec::new();
        for (branch, from, to, contribution) in candidates {
            let (a, b) = (root(&parent, from), root(&parent, to));
            let fits = if from == ground || to == ground {
                let node = if from == ground { to } else { from };
                node != ground && !terminal[node] && joined[node].is_empty()
            } else {
                !(held[a] && held[b])
            };
            if a == b || !fits {
                continue;
            }
            parent[a] = b;
            held[b] |= held[a];
            joined[from].push(to);
            joined[to].push(from);
            taken.push((branch, from, to, contribution.potential_when));
        }

        // Which way each pair goes: walk every tree from its root, the
        // ground or a terminal where it has one.
        let mut above: Vec<Option<usize>> = vec![None; ground + 1];
        let mut seen = vec![false; ground + 1];
        let roots = std::iter::once(ground)
            .chain((0..ground).filter(|&node| terminal[node]))
            .chain(0..ground);
        for start in roots {
            if std::mem::replace(&mut seen[start], true) {
                continue;
            }
            let mut stack = vec![start];
            while let Some(node) = stack.pop() {
                for &next in &joined[node] {
                    if !std::mem::replace(&mut seen[next], true) {
                        above[next] = Some(node);
                        stack.push(next);
                    }
                }
            }
        }
        taken.sort_by_key(|&(branch, ..)| branch.0);
        for (branch, from, to, when) in taken {
            let (node, into) = if above[from] == Some(to) {
                (from, to)
            } else {
                (to, from)
            };
            self.currents.remove(&branch);
            self.collapsible.push(Collapsible {
                branch,
                node: CircuitNode(node),
                into: (into != ground).then_some(CircuitNode(into)),
                when,
            });
        }
    }

    /// Whether `node` has one value from the setup of an instance on. That is
    /// less than [`Node::time_invariant`], as a simulator may change what
    /// `$simparam` reads between evaluations.
    fn fixed_at_setup(&self, node: NodeId) -> bool {
        self.nodes[node.0].time_invariant
            && !self.depends_on(node, |kind| {
                matches!(
                    kind,
                    NodeKind::Input(Input::SimParam(_))
                        | NodeKind::SimParamGiven(_)
                        | NodeKind::Limit { .. }
                )
            })
    }

    fn depends_on(&self, root: NodeId, matches: impl Fn(&NodeKind) -> bool) -> bool {
        let mut seen = vec![false; root.0 + 1];
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if std::mem::replace(&mut seen[node.0], true) {
                continue;
            }
            let kind = &self.nodes[node.0].kind;
            if matches(kind) {
                return true;
            }
            stack.extend(kind.operands());
        }
        false
    }

    fn clear_when(
        &mut self,
        condition: NodeId,
        part: Option<NodeId>,
        span: Span,
    ) -> Option<NodeId> {
        if condition == self.one {
            None
        } else {
            part.map(|value| self.select(condition, self.zero, value, span))
        }
    }

    /// A contribution or check has its value only when execution
    /// reaches it. The outermost guard must be tested first.
    fn guarded(&mut self, node: NodeId, span: Span) -> NodeId {
        self.guarded_or(node, self.zero, span)
    }

    /// Use `fallback` wherever execution leaves the current path.
    fn guarded_or(&mut self, mut node: NodeId, fallback: NodeId, span: Span) -> NodeId {
        for index in (0..self.guards.len()).rev() {
            let guard = self.guards[index];
            node = if guard.when_true {
                self.select(guard.condition, node, fallback, span)
            } else {
                self.select(guard.condition, fallback, node, span)
            };
        }
        node
    }

    /// A noise source contributed to the flow of `target` (Accellera
    /// Verilog-AMS LRM, 4.6.4). Its argument is the power times the square
    /// of the factor, under the conditions that lead to the contribution,
    /// and the square of the factor alone for a source whose power a table
    /// gives; the density has no sign, and the orientation of the target
    /// orders the terminals of the source.
    fn noise_source(&mut self, target: &Probe, source: &crate::sema::NoiseSource, env: &Env) {
        let span = source.span;
        if target.side != Side::Flow {
            self.unsupported(
                span,
                "a noise source is contributed to the flow of a branch, and this contribution writes its potential",
            );
            return;
        }
        let mut argument = match &source.power {
            Some(power) => {
                let power = self.expr(power, env);
                let Some(argument) = self.plain(power, "is the power of a noise source", span)
                else {
                    return;
                };
                argument
            }
            None => self.one,
        };
        if let Some(factor) = &source.factor {
            let factor = self.expr(factor, env);
            let Some(factor) = self.plain(factor, "is a factor of a noise source", span) else {
                return;
            };
            let square = self.binary(BinaryOp::Mul, factor, factor, span);
            argument = self.binary(BinaryOp::Mul, argument, square, span);
        }
        let argument = self.guarded(argument, span);
        let exponent = match &source.exponent {
            Some(exponent) => {
                let exponent = self.expr(exponent, env);
                let Some(exponent) =
                    self.plain(exponent, "is the exponent of a noise source", span)
                else {
                    return;
                };
                Some(self.guarded(exponent, span))
            }
            None => None,
        };
        self.noise.push(NoiseSource {
            branch: target.branch,
            orientation: target.orientation,
            function: source.function,
            name: source.name.clone(),
            argument,
            exponent,
            table: source.table.clone(),
            span,
        });
    }

    fn sum(&mut self, a: Option<NodeId>, b: Option<NodeId>, span: Span) -> Option<NodeId> {
        match (a, b) {
            (None, b) => b,
            (a, None) => a,
            (Some(a), Some(b)) => Some(self.binary(BinaryOp::Add, a, b, span)),
        }
    }

    fn negated(&mut self, node: NodeId, span: Span) -> NodeId {
        self.intern(
            NodeKind::Unary {
                op: UnaryOp::Minus,
                operand: node,
            },
            span,
        )
    }

    /// A local parameter reads its initializer, including any overridden
    /// module parameters. Bind in declaration order so a default can refer
    /// to earlier locals without recursively expanding their expressions.
    fn bind_local_params(&mut self, env: &Env) {
        for (index, param) in self.module.params.iter().enumerate() {
            if !param.is_public() {
                let value = self.expr(&param.default, env);
                self.local_params.insert(ParamId(index), value);
            }
        }
    }

    fn expr(&mut self, expr: &Expr, env: &Env) -> Form {
        let span = expr.span;
        match &expr.kind {
            ExprKind::Const(number) => Form::of(self.constant(number, span)),
            ExprKind::SimParamGiven(id) => {
                Form::of(self.intern(NodeKind::SimParamGiven(*id), span))
            }
            ExprKind::Param(id) => {
                self.local_params.get(id).copied().unwrap_or_else(|| {
                    Form::of(self.intern(NodeKind::Input(Input::Param(*id)), span))
                })
            }
            ExprKind::Var(id) => match env.get(id.0).copied().flatten() {
                Some(form) => form,
                None => Form::of(self.setup_input(*id).unwrap_or(self.zero)),
            },
            ExprKind::Probe(probe) => {
                if self.initial {
                    self.unsupported(
                        span,
                        "an access function reads the solution of the circuit, which does not exist when an `analog initial` block runs",
                    );
                    Form::zero()
                } else {
                    Form::of(self.probe(probe))
                }
            }
            ExprKind::Unary { op, operand } => {
                let operand = self.expr(operand, env);
                self.unary(*op, operand, expr.ty, span)
            }
            ExprKind::Binary {
                op: op @ (BinaryOp::LogAnd | BinaryOp::LogOr),
                lhs,
                rhs,
            } => {
                let phrase = format!("is the operand of `{}`", op.as_str());
                let lhs = self.expr(lhs, env);
                let Some(lhs) = self.plain(lhs, &phrase, span) else {
                    return Form::zero();
                };
                let condition = self.nonzero(lhs, span);
                let and = *op == BinaryOp::LogAnd;
                let rhs = self.expr_under(condition, and, rhs, env);
                let Some(rhs) = self.plain(rhs, &phrase, span) else {
                    return Form::zero();
                };
                let rhs = self.nonzero(rhs, span);
                Form::of(if and {
                    self.select(condition, rhs, self.zero, span)
                } else {
                    self.select(condition, self.one, rhs, span)
                })
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let lhs = self.expr(lhs, env);
                let rhs = self.expr(rhs, env);
                self.binary_form(*op, lhs, rhs, expr.ty, span)
            }
            ExprKind::Conditional {
                condition,
                then,
                otherwise,
            } => {
                let condition = self.expr(condition, env);
                let Some(condition) = self.plain(condition, "is the condition of `? :`", span)
                else {
                    return Form::zero();
                };
                let then = self.expr_under(condition, true, then, env);
                let otherwise = self.expr_under(condition, false, otherwise, env);
                self.selected(condition, then, otherwise, span)
            }
            ExprKind::Call {
                function: Function::Math(MathFunction::Abs),
                args,
            } if expr.ty == Type::Integer => self.integer_abs(args, span, env),
            ExprKind::Call { function, args } => self.call(*function, args, span, env),
            ExprKind::Limit(limit) => {
                // The access function is lowered as any probe, in the
                // orientation it is written in, and the call runs where the
                // statements that lead to it hold.
                self.loop_limits |= self.open_loops != 0;
                let value = self.probe(&limit.probe);
                let Some(args) = self.arguments(&limit.args, "$limit", env) else {
                    return Form::zero();
                };
                let kind = NodeKind::Limit {
                    site: limit.site,
                    function: limit.function,
                    value,
                    args,
                };
                let new = self.nodes.len();
                let node = self.intern(kind, limit.span);
                if node.0 == new {
                    self.limits.push(LimitCall {
                        node,
                        conditions: self.path(),
                        span: limit.span,
                    });
                }
                Form::of(node)
            }
            ExprKind::Nature(_) => {
                self.unsupported(
                    span,
                    "a nature stands where the lowering takes an expression alone",
                );
                Form::zero()
            }
            ExprKind::Convert { to, operand } => {
                let operand = self.expr(operand, env);
                self.converted(*to, operand, span)
            }
            ExprKind::Invalid => {
                self.unsupported(
                    span,
                    "an expression the semantic stage left out is not lowered",
                );
                Form::zero()
            }
        }
    }

    /// The static part of a form that holds no charge, or `None` when it
    /// holds one: an expression that holds `ddt` cannot be `phrase`.
    fn plain(&mut self, form: Form, phrase: &str, span: Span) -> Option<NodeId> {
        if form.charge.is_some() {
            self.unsupported(
                span,
                format!(
                    "an expression that holds `ddt` {phrase}, which cannot be written as a static expression plus the time derivative of a charge"
                ),
            );
            return None;
        }
        Some(form.static_part.unwrap_or(self.zero))
    }

    /// The static parts of two forms that hold no charge.
    fn pair(&mut self, lhs: Form, rhs: Form, phrase: &str, span: Span) -> Option<(NodeId, NodeId)> {
        let phrase = format!("is the operand of `{phrase}`");
        let lhs = self.plain(lhs, &phrase, span)?;
        let rhs = self.plain(rhs, &phrase, span)?;
        Some((lhs, rhs))
    }

    fn unary(&mut self, op: UnaryOp, operand: Form, ty: Type, span: Span) -> Form {
        // The negation of an integer wraps, where that of a real does not;
        // `~` takes integers alone. Each is an integer operator.
        match op {
            UnaryOp::Plus => return operand,
            UnaryOp::Minus if ty == Type::Integer => {}
            UnaryOp::Minus => {
                return Form {
                    static_part: operand.static_part.map(|node| self.negated(node, span)),
                    charge: operand.charge.map(|node| self.negated(node, span)),
                }
            }
            UnaryOp::LogicalNot => {
                let Some(operand) = self.plain(operand, "is the operand of `!`", span) else {
                    return Form::zero();
                };
                return Form::of(self.intern(
                    NodeKind::Unary {
                        op: UnaryOp::LogicalNot,
                        operand,
                    },
                    span,
                ));
            }
            UnaryOp::BitNot => {}
            _ => {
                self.unsupported(
                    span,
                    format!(
                        "the lowering does not support the unary `{}` operator yet",
                        op.as_str()
                    ),
                );
                return Form::zero();
            }
        }
        let phrase = format!("is the operand of the unary `{}`", op.as_str());
        let Some(operand) = self.plain(operand, &phrase, span) else {
            return Form::zero();
        };
        Form::of(self.intern(NodeKind::IntUnary { op, operand }, span))
    }

    fn binary_form(&mut self, op: BinaryOp, lhs: Form, rhs: Form, ty: Type, span: Span) -> Form {
        // An integer operator takes its operands as integers of 32 bits and
        // gives one: the arithmetic operators where both operands are
        // integers, and the shifts, the case equality and the bit-wise
        // operators, which take integers alone.
        let integer = match op {
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::Rem
            | BinaryOp::Pow => ty == Type::Integer,
            BinaryOp::Shl
            | BinaryOp::Shr
            | BinaryOp::CaseEq
            | BinaryOp::CaseNe
            | BinaryOp::BitAnd
            | BinaryOp::BitXor
            | BinaryOp::BitXnor
            | BinaryOp::BitOr => true,
            BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::LogAnd
            | BinaryOp::LogOr
            | BinaryOp::Ashl
            | BinaryOp::Ashr => false,
        };
        if integer {
            let operands = self.pair(lhs, rhs, op.as_str(), span);
            return Form::maybe(operands.map(|(a, b)| self.int_binary(op, a, b, span)));
        }
        match op {
            BinaryOp::Add => self.added(lhs, rhs, span),
            BinaryOp::Sub => Form {
                static_part: self.difference(lhs.static_part, rhs.static_part, span),
                charge: self.difference(lhs.charge, rhs.charge, span),
            },
            BinaryOp::Mul => self.product(lhs, rhs, span),
            BinaryOp::Div => self.quotient(lhs, rhs, span),
            BinaryOp::Rem => {
                let operands = self.pair(lhs, rhs, "%", span);
                Form::maybe(operands.map(|(a, b)| self.binary(op, a, b, span)))
            }
            BinaryOp::Pow => {
                let operands = self.pair(lhs, rhs, "**", span);
                Form::maybe(operands.map(|(a, b)| {
                    self.intern(
                        NodeKind::Function {
                            function: MathFunction::Pow,
                            args: vec![a, b],
                        },
                        span,
                    )
                }))
            }
            BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::Eq
            | BinaryOp::Ne => {
                let operands = self.pair(lhs, rhs, op.as_str(), span);
                Form::maybe(operands.map(|(a, b)| self.binary(op, a, b, span)))
            }
            BinaryOp::LogAnd | BinaryOp::LogOr => {
                unreachable!("short-circuit operands are lowered conditionally")
            }
            // The arithmetic shifts shall not stand in an analog block
            // (4.2.11), which the semantic stage reports.
            BinaryOp::Ashl | BinaryOp::Ashr => {
                self.unsupported(
                    span,
                    format!(
                        "the lowering does not support the binary `{}` operator in an analog block",
                        op.as_str()
                    ),
                );
                Form::zero()
            }
            // Written above, as the integer operators they are.
            BinaryOp::Shl
            | BinaryOp::Shr
            | BinaryOp::CaseEq
            | BinaryOp::CaseNe
            | BinaryOp::BitAnd
            | BinaryOp::BitXor
            | BinaryOp::BitXnor
            | BinaryOp::BitOr => unreachable!("an integer operator"),
        }
    }

    fn added(&mut self, lhs: Form, rhs: Form, span: Span) -> Form {
        Form {
            static_part: self.sum(lhs.static_part, rhs.static_part, span),
            charge: self.sum(lhs.charge, rhs.charge, span),
        }
    }

    /// `a - b` where either may be absent: the negative of `b` where `a` is.
    fn difference(&mut self, a: Option<NodeId>, b: Option<NodeId>, span: Span) -> Option<NodeId> {
        match (a, b) {
            (None, b) => b.map(|node| self.negated(node, span)),
            (a, None) => a,
            (Some(a), Some(b)) => Some(self.binary(BinaryOp::Sub, a, b, span)),
        }
    }

    /// `c * ddt(q)` is the derivative of `c * q` when `c` stays constant in
    /// time; a factor that depends on the bias cannot pass through `ddt`.
    fn scaled(
        &mut self,
        charge: NodeId,
        factor: Option<NodeId>,
        span: Span,
        verb: &str,
    ) -> Option<NodeId> {
        let factor = factor?;
        if !self.nodes[factor.0].time_invariant {
            self.unsupported(
                span,
                format!(
                    "a `ddt` is {verb} an expression that depends on the bias or simulation time, and cannot be written as the time derivative of a charge"
                ),
            );
            return None;
        }
        Some(self.binary(BinaryOp::Mul, factor, charge, span))
    }

    fn product(&mut self, lhs: Form, rhs: Form, span: Span) -> Form {
        let static_part = match (lhs.static_part, rhs.static_part) {
            (Some(a), Some(b)) => Some(self.binary(BinaryOp::Mul, a, b, span)),
            _ => None,
        };
        let charge = match (lhs.charge, rhs.charge) {
            (None, None) => None,
            (Some(charge), None) => self.scaled(charge, rhs.static_part, span, "multiplied by"),
            (None, Some(charge)) => self.scaled(charge, lhs.static_part, span, "multiplied by"),
            (Some(_), Some(_)) => {
                self.unsupported(
                    span,
                    "two `ddt` are multiplied, which cannot be written as a static expression plus the time derivative of a charge",
                );
                None
            }
        };
        Form {
            static_part,
            charge,
        }
    }

    fn quotient(&mut self, lhs: Form, rhs: Form, span: Span) -> Form {
        if rhs.charge.is_some() {
            self.unsupported(
                span,
                "a `ddt` stands in a denominator, which cannot be written as a static expression plus the time derivative of a charge",
            );
            return Form::zero();
        }
        let Some(denominator) = rhs.static_part else {
            return Form::zero();
        };
        let static_part = lhs
            .static_part
            .map(|numerator| self.binary(BinaryOp::Div, numerator, denominator, span));
        let charge = lhs.charge.and_then(|charge| {
            if self.nodes[denominator.0].time_invariant {
                Some(self.binary(BinaryOp::Div, charge, denominator, span))
            } else {
                self.unsupported(
                    span,
                    "a `ddt` is divided by an expression that depends on the bias or simulation time, and cannot be written as the time derivative of a charge",
                );
                None
            }
        });
        Form {
            static_part,
            charge,
        }
    }

    fn rounded(&mut self, node: NodeId, span: Span) -> NodeId {
        self.intern(NodeKind::Round(node), span)
    }

    /// `x != 0`: the truth of an operand of a logical operator (Accellera
    /// Verilog-AMS LRM, 4.2).
    fn nonzero(&mut self, node: NodeId, span: Span) -> NodeId {
        self.binary(BinaryOp::Ne, node, self.zero, span)
    }

    fn expr_under(&mut self, condition: NodeId, when_true: bool, expr: &Expr, env: &Env) -> Form {
        self.guards.push(Guard {
            condition,
            when_true,
        });
        let form = self.expr(expr, env);
        self.guards.pop();
        form
    }

    /// Check where the call runs that its value needs no forbidden
    /// extrapolation.
    fn check_table(&mut self, table: TableId, args: &[NodeId], span: Span) {
        if self.module.tables[table.0].can_fail() {
            let args = args.to_vec();
            let slope = false;
            let range = self.intern(NodeKind::TableRange { table, args, slope }, span);
            self.record_table_check(range, span);
        }
    }

    /// Run a table check under the guards of the current path.
    fn record_table_check(&mut self, check: NodeId, span: Span) {
        let check = self.guarded(check, span);
        self.check_list().push(check);
        self.checks.table_errors.insert(check);
    }

    /// The check of every outer table partial that `root` reads, if any can
    /// fail. It follows the selections `root` makes, so that a partial in an
    /// arm not taken is not checked. Like [`Self::derivative`], it visits
    /// each node once and follows no recursion.
    fn slope_check(&mut self, root: NodeId) -> Option<NodeId> {
        let tables = &self.module.tables;
        if !tables.iter().any(|t| t.dimensions() == 2 && t.can_fail()) {
            return None;
        }
        let mut stack = vec![(root, false)];
        while let Some((node, ready)) = stack.pop() {
            if self.slope_checks.contains_key(&node) {
                continue;
            }
            let kind = self.nodes[node.0].kind.clone();
            if !ready {
                stack.push((node, true));
                stack.extend(kind.operands().into_iter().map(|operand| (operand, false)));
                continue;
            }
            let span = self.nodes[node.0].span;
            let check = match kind {
                NodeKind::Select {
                    condition,
                    then,
                    otherwise,
                } => {
                    let arms = [then, otherwise].map(|arm| self.slope_checks[&arm]);
                    let chosen = arms.iter().any(Option::is_some).then(|| {
                        let [then, otherwise] = arms.map(|arm| arm.unwrap_or(self.zero));
                        self.select(condition, then, otherwise, span)
                    });
                    self.both_checks(self.slope_checks[&condition], chosen, span)
                }
                kind => {
                    let mut check = None;
                    for operand in kind.operands() {
                        check = self.both_checks(check, self.slope_checks[&operand], span);
                    }
                    match kind {
                        NodeKind::TableModel {
                            table,
                            args,
                            partial: [true, _],
                        } if args.len() == 2 && self.module.tables[table.0].can_fail() => {
                            let slope = true;
                            let range =
                                self.intern(NodeKind::TableRange { table, args, slope }, span);
                            self.both_checks(check, Some(range), span)
                        }
                        _ => check,
                    }
                }
            };
            self.slope_checks.insert(node, check);
        }
        self.slope_checks[&root]
    }

    /// Zero where both checks pass, and no value where either fails.
    fn both_checks(&mut self, a: Option<NodeId>, b: Option<NodeId>, span: Span) -> Option<NodeId> {
        if a == b {
            a
        } else {
            self.sum(a, b, span)
        }
    }

    fn call(&mut self, function: Function, args: &[Expr], span: Span, env: &Env) -> Form {
        match function {
            Function::TableModel(table) => {
                let Some(data) = self.module.tables.get(table.0) else {
                    self.unsupported(span, "missing `$table_model` data");
                    return Form::zero();
                };
                if args.len() != data.dimensions() {
                    self.unsupported(span, "wrong number of `$table_model` coordinates");
                    return Form::zero();
                }
                Form::maybe(self.arguments(args, "$table_model", env).map(|args| {
                    self.check_table(table, &args, span);
                    self.intern(
                        NodeKind::TableModel {
                            table,
                            args,
                            partial: [false; 2],
                        },
                        span,
                    )
                }))
            }
            Function::Math(math) => {
                let operands = self.arguments(args, math.as_str(), env);
                Form::maybe(operands.map(|args| {
                    self.intern(
                        NodeKind::Function {
                            function: math,
                            args,
                        },
                        span,
                    )
                }))
            }
            Function::Operator(operator) if self.initial => {
                self.unsupported(
                    span,
                    format!(
                        "the analog operator `{}` reads the solution of the circuit, which does not exist when an `analog initial` block runs",
                        operator.as_str()
                    ),
                );
                Form::zero()
            }
            Function::Operator(operator) => match operator {
                AnalogOperator::Ddt => match args.first() {
                    Some(operand) => {
                        let operand = self.expr(operand, env);
                        self.ddt(operand, span)
                    }
                    None => {
                        self.unsupported(span, "`ddt` is applied to no expression");
                        Form::zero()
                    }
                },
                AnalogOperator::Idt => self.idt(args, span, env),
                AnalogOperator::Limexp => {
                    let operand = self.argument(args, "limexp", env);
                    Form::maybe(operand.map(|operand| self.intern(NodeKind::Limexp(operand), span)))
                }
                AnalogOperator::Ddx => {
                    let operand = self.argument(args, "ddx", env);
                    let Some(variable) = args.get(1) else {
                        self.unsupported(
                            span,
                            "`ddx` names no branch signal to differentiate with respect to",
                        );
                        return Form::zero();
                    };
                    match operand {
                        Some(operand) => self.ddx(operand, variable, span),
                        None => Form::zero(),
                    }
                }
                _ => {
                    self.unsupported(
                        span,
                        format!(
                            "the lowering does not support the analog operator `{}` yet",
                            operator.as_str()
                        ),
                    );
                    Form::zero()
                }
            },
            Function::Vt => {
                let temp = match args.first() {
                    Some(arg) => {
                        let form = self.expr(arg, env);
                        self.plain(form, "is an argument of `$vt`", arg.span)
                    }
                    None => None,
                };
                Form::of(self.intern(NodeKind::Vt { temp }, span))
            }
            Function::Temperature => {
                Form::of(self.intern(NodeKind::Input(Input::Temperature), span))
            }
            Function::Abstime => Form::of(self.intern(NodeKind::Input(Input::Abstime), span)),
            Function::ParamGiven(id) if self.local_params.contains_key(&id) => Form::of(self.zero),
            Function::ParamGiven(id) => {
                Form::of(self.intern(NodeKind::Input(Input::Given(id)), span))
            }
            Function::User(_) => {
                self.unsupported(
                    span,
                    "a call of an analog function stands in the HIR: the semantic stage inlines every call, and the lowering takes none",
                );
                Form::zero()
            }
            Function::PortConnected(id) => {
                Form::of(self.intern(NodeKind::Input(Input::Connected(id)), span))
            }
            Function::Mfactor => Form::of(self.intern(NodeKind::Input(Input::Mfactor), span)),
            Function::SimParam(id) => {
                let supplied = self.intern(NodeKind::Input(Input::SimParam(id)), span);
                match args.first() {
                    None => Form::of(supplied),
                    Some(default) => {
                        let present = self.intern(NodeKind::SimParamGiven(id), span);
                        let form = self.expr_under(present, false, default, env);
                        let Some(default) =
                            self.plain(form, "is the default of `$simparam`", default.span)
                        else {
                            return Form::zero();
                        };
                        Form::of(self.select(present, supplied, default, span))
                    }
                }
            }
        }
    }

    /// `abs` of an integer: a choice between the operand and its integer
    /// negation, which wraps, so the result is an integer of 32 bits.
    fn integer_abs(&mut self, args: &[Expr], span: Span, env: &Env) -> Form {
        let Some(operand) = self.argument(args, "abs", env) else {
            return Form::zero();
        };
        let negative = self.binary(BinaryOp::Lt, operand, self.zero, span);
        let negated = self.intern(
            NodeKind::IntUnary {
                op: UnaryOp::Minus,
                operand,
            },
            span,
        );
        Form::of(self.select(negative, negated, operand, span))
    }

    /// The first argument of a call, when it holds no `ddt`: `None` when it
    /// does or when the call has no argument.
    fn argument(&mut self, args: &[Expr], name: &str, env: &Env) -> Option<NodeId> {
        let arg = args.first()?;
        let form = self.expr(arg, env);
        self.plain(form, &format!("is an argument of `{name}`"), arg.span)
    }

    /// The arguments of a call, when none holds `ddt`.
    fn arguments(&mut self, args: &[Expr], name: &str, env: &Env) -> Option<Vec<NodeId>> {
        let mut operands = Vec::with_capacity(args.len());
        for arg in args {
            let form = self.expr(arg, env);
            operands.push(self.plain(form, &format!("is an argument of `{name}`"), arg.span)?);
        }
        Some(operands)
    }

    /// `ddt(e)`: the charge is the whole of `e`, which holds no `ddt` of its
    /// own: a second derivative is not the derivative of a charge.
    fn ddt(&mut self, operand: Form, span: Span) -> Form {
        if operand.charge.is_some() {
            self.unsupported(
                span,
                "`ddt` is applied to an expression that holds `ddt`, and a second time derivative is neither a static expression nor the time derivative of a charge",
            );
            return Form::zero();
        }
        let charge = operand.static_part.unwrap_or(self.zero);
        if self.keys.contains_key(&Key::Input(Input::Abstime))
            && self.depends_on(charge, |kind| {
                matches!(kind, NodeKind::Input(Input::Abstime))
            })
        {
            self.unsupported(
                span,
                "`ddt` of an expression that reads `$abstime` is unsupported",
            );
            return Form::zero();
        }
        Form {
            static_part: None,
            charge: Some(charge),
        }
    }

    /// `idt(x)` and `idt(x, ic)` (4.5.4): the value is a new unknown `y`,
    /// with the equation `ddt(y) - x = 0`. With an initial value the
    /// equation is `y - ic = 0` where the evaluation holds it: an operating
    /// point. Without one an operating point has `x = 0`, which only a loop
    /// through the circuit can solve for `y`; where there is none the matrix
    /// is singular, and the simulator reports it. In an arm of a statement
    /// that does not run, `y = 0`; the operands of `&&`, `||` and `? :` do
    /// not count as arms, and the integrator runs whichever is read (4.2.3).
    /// The reset and the tolerance are reported.
    fn idt(&mut self, args: &[Expr], span: Span, env: &Env) -> Form {
        for (index, part) in [
            (2, "a reset, its third argument"),
            (3, "a tolerance, its fourth argument"),
        ] {
            if let Some(arg) = args.get(index) {
                self.unsupported(
                    arg.span,
                    format!("the lowering does not support `idt` with {part}, yet"),
                );
            }
        }
        if args.len() > 2 {
            return Form::zero();
        }
        let Some(arg) = args.first() else {
            self.unsupported(span, "`idt` is applied to no expression");
            return Form::zero();
        };
        let operand = self.expr(arg, env);
        let initial = if let Some(arg) = args.get(1) {
            let form = self.expr(arg, env);
            let Some(initial) = self.plain(form, "is the initial value of `idt`", arg.span) else {
                return Form::zero();
            };
            Some(initial)
        } else {
            None
        };

        let index = self.integrals.len();
        let value = self.intern(NodeKind::Input(Input::Integral(index)), span);
        let mut static_part = self
            .signed(operand.static_part, false, span)
            .unwrap_or(self.zero);
        let mut charge = self
            .difference(Some(value), operand.charge, span)
            .unwrap_or(self.zero);
        if let Some(ic) = initial {
            let holds = self.intern(NodeKind::Input(Input::HoldsInitialCondition), span);
            let seed = self.intern(NodeKind::Input(Input::SeedingHistory), span);
            let dt = self.intern(NodeKind::Input(Input::InitialStepSize), span);
            let difference = self.binary(BinaryOp::Sub, value, ic, span);

            // At the first history load ngspice copies the returned charge
            // before Newton has solved the bias. Seed with a known charge B
            // and solve y = ic + dt*s. Subsequent iterations add the missing
            // initial charge to the history via the static residual:
            // (y - q - B)/dt - s + (B - (ic - q))/dt = 0.
            // Once this point is accepted the host has the physical y - q.
            let origin = self
                .difference(Some(ic), operand.charge, span)
                .unwrap_or(self.zero);
            let (baseline, first_row) = if self.fixed_at_setup(origin) {
                (origin, static_part)
            } else {
                let missing_history = self.binary(BinaryOp::Div, origin, dt, span);
                (
                    self.zero,
                    self.binary(BinaryOp::Sub, static_part, missing_history, span),
                )
            };
            let seed_row = match operand.static_part {
                Some(s) => {
                    let step = self.binary(BinaryOp::Mul, dt, s, span);
                    self.binary(BinaryOp::Sub, difference, step, span)
                }
                None => difference,
            };
            let first_row = self.select(seed, seed_row, first_row, span);
            static_part = self.select(dt, first_row, static_part, span);
            static_part = self.select(holds, difference, static_part, span);
            charge = self.select(seed, baseline, charge, span);
        }
        // Off the call's execution path the equation is y = 0.
        let static_part = self.guarded_or(static_part, value, span);
        let charge = self.guarded(charge, span);
        self.integrals.push(Integral {
            value,
            static_part,
            charge,
            span,
        });
        Form::of(value)
    }

    /// `ddx(operand, V(p))`: the derivative of `operand` with respect to the
    /// voltage of one terminal (4.5.6), as the sum of what each branch
    /// potential the DAG reads that names the terminal contributes, with the
    /// sign of its incidence ([`Self::derivative`]). The second argument
    /// names one unknown, and reads no value: a voltage to the ground is the
    /// voltage of its net, and `V(g, p)` the negative of it. The derivative
    /// is the number zero when nothing `operand` reads names the terminal.
    /// A variable the lowering does not take is reported, and gives no
    /// value.
    fn ddx(&mut self, operand: NodeId, variable: &Expr, span: Span) -> Form {
        let ExprKind::Probe(probe) = &variable.kind else {
            self.unsupported(
                variable.span,
                "the second argument of `ddx` is an expression the semantic stage left out, and no unknown",
            );
            return Form::zero();
        };
        if probe.side != Side::Potential {
            self.unsupported(
                span,
                "the lowering does not support `ddx` with respect to the flow of a branch yet",
            );
            return Form::zero();
        }
        let path = &self.module.branches[probe.branch.0];
        let (node, forward) = match (path.from, path.to) {
            (Terminal::Node(node), Terminal::Ground) => (node, true),
            (Terminal::Ground, Terminal::Node(node)) => (node, false),
            (Terminal::Node(_), Terminal::Node(_)) | (Terminal::Ground, Terminal::Ground) => {
                self.unsupported(
                    variable.span,
                    "`ddx` is taken with respect to a potential across two nets, which is not one unknown of the circuit",
                );
                return Form::zero();
            }
        };
        let positive = forward != (probe.orientation == Orientation::Reverse);
        // Every probe of a potential that meets the terminal: its branch
        // reads the voltage with +1 where the terminal is the one the branch
        // starts from, and -1 where it is the one it ends at.
        let meeting: Vec<(usize, bool)> = self
            .probes
            .iter()
            .enumerate()
            .filter_map(|(index, (input, _))| {
                let Input::Probe {
                    branch,
                    side: Side::Potential,
                } = *input
                else {
                    return None;
                };
                let path = &self.module.branches[branch.0];
                [(path.from, true), (path.to, false)]
                    .into_iter()
                    .find(|(terminal, _)| *terminal == Terminal::Node(node))
                    .map(|(_, leaves)| (index, leaves))
            })
            .collect();
        let mut derivative = None;
        for (index, leaves) in meeting {
            let of_probe = self.derivative(operand, Seed::Probe(index));
            let of_voltage = self.signed(of_probe, leaves == positive, span);
            derivative = self.sum(derivative, of_voltage, span);
        }
        if let Some(check) = derivative.and_then(|slope| self.slope_check(slope)) {
            self.record_table_check(check, span);
        }
        // A partial that is zero is a value all the same: an expression
        // that reads it negates it and divides by it.
        Form::of(derivative.unwrap_or(self.zero))
    }

    fn converted(&mut self, to: Type, operand: Form, span: Span) -> Form {
        match to {
            Type::Real => operand,
            Type::Integer => {
                let Some(operand) = self.plain(operand, "is rounded to an integer", span) else {
                    return Form::zero();
                };
                Form::of(self.intern(NodeKind::ToInteger(operand), span))
            }
        }
    }
}

/// One circuit equation before its derivatives are taken: the rows it
/// stamps, with the sign of each, and what it adds to them.
struct Equation {
    rows: [Option<(Unknown, bool)>; 2],
    value: Form,
    span: Span,
}

/// The differentiation of a lowered DAG: the derivative of every contribution
/// with respect to every branch signal, and the circuit Jacobian gathered
/// from them.
struct Differentiator<'a> {
    module: &'a Module,
    /// The DAG of the lowering, extended with the derivative nodes. Its
    /// diagnostics are the lowering's, which this pass does not touch.
    dag: Builder<'a>,
    /// Diagnostics of stamp extraction, separate from the lowering pass.
    diags: Diagnostics,
}

impl<'a> Differentiator<'a> {
    fn over(module: &'a Module, lowered: Lowered, options: &Options) -> Self {
        Self {
            module,
            dag: Builder::over(module, lowered),
            diags: Diagnostics::with_limit(options.max_diagnostics),
        }
    }

    fn run(mut self) -> Differentiated {
        let equations = self.equations();
        self.stamp(equations)
    }
}

/// What a derivative is taken with respect to: a branch signal, by its
/// index among the probes, or the node of a `$limit` call, whose value
/// stands in place of the branch signal it limits wherever the model reads
/// the call.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Seed {
    /// A branch signal the DAG reads.
    Probe(usize),
    /// The node of a `$limit` call.
    Node(NodeId),
}

/// The differentiation of a DAG: the derivative of a node with respect to a
/// probe it reads, by the chain rule over each node, and with respect to a
/// `$limit` call it reads, the same way. The lowering takes the derivative
/// of a `ddx` as it goes, and the stamp extraction that of every
/// contribution once the DAG is whole; both find the same derivative nodes
/// in the same DAG.
impl Builder<'_> {
    /// The node, negated when `positive` is false. The negation of a
    /// negation is its operand.
    fn signed(&mut self, node: Option<NodeId>, positive: bool, span: Span) -> Option<NodeId> {
        node.map(|node| match positive {
            true => node,
            false => self.opposite(node, span),
        })
    }

    /// `factor` times a derivative. A factor of one is left out, and so is a
    /// derivative of one, as multiplying by one changes no value.
    fn times(&mut self, factor: NodeId, derivative: Option<NodeId>, span: Span) -> Option<NodeId> {
        let one = self.one;
        let derivative = derivative?;
        if factor == one {
            return Some(derivative);
        }
        if derivative == one {
            return Some(factor);
        }
        Some(self.binary(BinaryOp::Mul, factor, derivative, span))
    }

    /// `derivative / denominator`.
    fn divided_by(
        &mut self,
        derivative: Option<NodeId>,
        denominator: NodeId,
        span: Span,
    ) -> Option<NodeId> {
        derivative.map(|derivative| self.binary(BinaryOp::Div, derivative, denominator, span))
    }

    /// The constant `value`.
    fn scalar(&mut self, value: f64, span: Span) -> NodeId {
        self.intern(NodeKind::Const(value), span)
    }

    /// `operand * operand`.
    fn square(&mut self, operand: NodeId, span: Span) -> NodeId {
        self.binary(BinaryOp::Mul, operand, operand, span)
    }

    /// The node of the mathematical function `function` over `args`.
    fn of_function(&mut self, function: MathFunction, args: &[NodeId], span: Span) -> NodeId {
        self.intern(
            NodeKind::Function {
                function,
                args: args.to_vec(),
            },
            span,
        )
    }

    /// `-node`. The negation of a negation is its operand.
    fn opposite(&mut self, node: NodeId, span: Span) -> NodeId {
        match self.nodes[node.0].kind {
            NodeKind::Unary {
                op: UnaryOp::Minus,
                operand,
            } => operand,
            _ => self.negated(node, span),
        }
    }

    /// Which nodes read the `$limit` call `seed`: the call itself, and
    /// every node that reads a node that does. Each node comes after its
    /// operands, so one forward pass finds them all.
    fn readers_of(&self, seed: NodeId) -> Vec<bool> {
        let mut live = vec![false; self.nodes.len()];
        live[seed.0] = true;
        for index in seed.0 + 1..self.nodes.len() {
            live[index] = self.nodes[index]
                .kind
                .operands()
                .iter()
                .any(|operand| live[operand.0]);
        }
        live
    }

    /// Whether `node` reads `seed`: `live` says which nodes read a `$limit`
    /// call, and is not consulted for a probe.
    fn reads(&self, node: NodeId, seed: Seed, live: &[bool]) -> bool {
        match seed {
            Seed::Probe(probe) => self.reaches[probe][node.0],
            Seed::Node(_) => live[node.0],
        }
    }

    /// The derivative of `root` with respect to `seed`: `None` when `root`
    /// does not read it. The nodes `root` reads are differentiated first,
    /// each once, however many derivatives read it. The pass follows no
    /// recursion, however deep the DAG.
    fn derivative(&mut self, root: NodeId, seed: Seed) -> Option<NodeId> {
        let live = match seed {
            Seed::Probe(_) => Vec::new(),
            Seed::Node(seed) => self.readers_of(seed),
        };
        if !self.reads(root, seed, &live) {
            return None;
        }
        let mut stack = vec![(root, false)];
        while let Some((node, ready)) = stack.pop() {
            if !self.reads(node, seed, &live) || self.derivatives.contains_key(&(node, seed)) {
                continue;
            }
            if !ready {
                stack.push((node, true));
                stack.extend(
                    self.nodes[node.0]
                        .kind
                        .operands()
                        .into_iter()
                        .rev()
                        .map(|operand| (operand, false)),
                );
            } else {
                let derivative = self.rule(node, seed);
                self.derivatives.insert((node, seed), derivative);
            }
        }
        self.derivatives[&(root, seed)]
    }

    /// The derivative of `node` with respect to `seed`, by the chain rule
    /// over the derivatives of the nodes it reads, which are computed
    /// already.
    fn rule(&mut self, node: NodeId, seed: Seed) -> Option<NodeId> {
        let span = self.nodes[node.0].span;
        let kind = self.nodes[node.0].kind.clone();
        let d: Vec<Option<NodeId>> = kind
            .operands()
            .iter()
            .map(|operand| self.derivatives.get(&(*operand, seed)).copied().flatten())
            .collect();
        let one = self.one;
        match kind {
            NodeKind::Const(_) | NodeKind::SimParamGiven(_) => None,
            NodeKind::Input(input) => match seed {
                Seed::Probe(probe) => (input == self.probes[probe].0).then_some(one),
                Seed::Node(_) => None,
            },
            // The model is evaluated at the limited value: the derivative
            // with respect to the access function passes through the call,
            // and the call is the unit of its own derivative.
            NodeKind::Limit { .. } => match seed {
                Seed::Node(seed) if seed == node => Some(one),
                _ => d[0],
            },
            NodeKind::Unary {
                op: UnaryOp::Minus, ..
            } => self.signed(d[0], false, span),
            NodeKind::Unary { .. } => None,
            NodeKind::Binary {
                op: BinaryOp::Add, ..
            } => self.sum(d[0], d[1], span),
            NodeKind::Binary {
                op: BinaryOp::Sub, ..
            } => self.difference(d[0], d[1], span),
            NodeKind::Binary {
                op: BinaryOp::Mul,
                lhs,
                rhs,
            } => {
                let of_lhs = self.times(rhs, d[0], span);
                let of_rhs = self.times(lhs, d[1], span);
                self.sum(of_lhs, of_rhs, span)
            }
            NodeKind::Binary {
                op: BinaryOp::Div,
                rhs,
                ..
            } => self.quotient_derivative(node, rhs, d[0], d[1], span),
            NodeKind::Binary {
                op: BinaryOp::Rem,
                lhs,
                rhs,
            } => self.remainder(node, lhs, rhs, d[0], d[1], span),
            NodeKind::Binary { .. } => None,
            NodeKind::Select { condition, .. } => self.chosen(condition, d[1], d[2], span),
            NodeKind::Function { function, args } => self.function(node, function, &args, &d, span),
            NodeKind::TableModel {
                table,
                args,
                partial,
            } => {
                // Within a cell the function is affine in each coordinate
                // separately. Only the mixed second partial can survive ddx.
                let mut result = None;
                for (axis, derivative) in d.iter().enumerate() {
                    if derivative.is_none() || partial[axis] {
                        continue;
                    }
                    let mut next = partial;
                    next[axis] = true;
                    let slope = self.intern(
                        NodeKind::TableModel {
                            table,
                            args: args.clone(),
                            partial: next,
                        },
                        span,
                    );
                    let term = self.times(slope, *derivative, span);
                    result = self.sum(result, term, span);
                }
                result
            }
            NodeKind::Limexp(operand) => {
                let slope = self.limexp_slope(operand, span);
                self.times(slope, d[0], span)
            }
            NodeKind::Vt { temp } => match temp {
                None => None,
                Some(_) => {
                    let boltzmann = self.scalar(P_K / P_Q, span);
                    self.times(boltzmann, d[0], span)
                }
            },
            NodeKind::Round(_)
            | NodeKind::ToInteger(_)
            | NodeKind::IntUnary { .. }
            | NodeKind::TableRange { .. }
            | NodeKind::IntBinary { .. } => None,
        }
    }

    /// `condition ? then : otherwise` over two derivatives, with nothing
    /// where an alternative's derivative is zero; nothing at all when both
    /// are zero, as the selection is then constant between its jumps.
    fn chosen(
        &mut self,
        condition: NodeId,
        then: Option<NodeId>,
        otherwise: Option<NodeId>,
        span: Span,
    ) -> Option<NodeId> {
        let zero = self.zero;
        match (then, otherwise) {
            (None, None) => None,
            (then, otherwise) if then == otherwise => then,
            (then, otherwise) => Some(self.select(
                condition,
                then.unwrap_or(zero),
                otherwise.unwrap_or(zero),
                span,
            )),
        }
    }

    /// `(u / v)' = (u' - (u / v) v') / v`, with the quotient `u / v` the
    /// node `node` itself.
    fn quotient_derivative(
        &mut self,
        node: NodeId,
        denominator: NodeId,
        of_numerator: Option<NodeId>,
        of_denominator: Option<NodeId>,
        span: Span,
    ) -> Option<NodeId> {
        let numerator = match of_denominator {
            None => of_numerator,
            Some(of_denominator) => {
                let quotient = self.times(node, Some(of_denominator), span);
                self.difference(of_numerator, quotient, span)
            }
        };
        self.divided_by(numerator, denominator, span)
    }

    /// `(u % v)' = u' - n v'`, with `n` the whole quotient the remainder
    /// `node` leaves out. `n` is read back from `node` as `(u - u % v) / v`,
    /// rounded: the quotient `u / v` can round up to the next whole number
    /// where the remainder does not (`1.0 % 0.1` is just under `0.1`, while
    /// `1.0 / 0.1` is `10.0`).
    fn remainder(
        &mut self,
        node: NodeId,
        lhs: NodeId,
        rhs: NodeId,
        of_lhs: Option<NodeId>,
        of_rhs: Option<NodeId>,
        span: Span,
    ) -> Option<NodeId> {
        let Some(of_rhs) = of_rhs else {
            return of_lhs;
        };
        let multiple = self.binary(BinaryOp::Sub, lhs, node, span);
        let quotient = self.binary(BinaryOp::Div, multiple, rhs, span);
        let whole = self.rounded(quotient, span);
        let of_multiple = self.times(whole, Some(of_rhs), span);
        self.difference(of_lhs, of_multiple, span)
    }

    /// The derivative of the mathematical function `function` of `args`,
    /// whose node is `node`, over the derivatives `d` of its arguments.
    fn function(
        &mut self,
        node: NodeId,
        function: MathFunction,
        args: &[NodeId],
        d: &[Option<NodeId>],
        span: Span,
    ) -> Option<NodeId> {
        use MathFunction::*;
        let (one, zero) = (self.one, self.zero);
        let (x, y) = (args[0], args.get(1).copied().unwrap_or(zero));
        let (dx, dy) = (d[0], d.get(1).copied().flatten());
        match function {
            Ln => self.divided_by(dx, x, span),
            Ln1p => {
                let sum = self.binary(BinaryOp::Add, one, x, span);
                self.divided_by(dx, sum, span)
            }
            Log => {
                let decade = self.scalar(10.0f64.ln(), span);
                let denominator = self.binary(BinaryOp::Mul, x, decade, span);
                self.divided_by(dx, denominator, span)
            }
            Exp => self.times(node, dx, span),
            Expm1 => {
                let exponential = self.of_function(Exp, &[x], span);
                self.times(exponential, dx, span)
            }
            Sqrt => {
                let two = self.scalar(2.0, span);
                let twice = self.binary(BinaryOp::Mul, two, node, span);
                self.divided_by(dx, twice, span)
            }
            Abs => {
                let negative = self.binary(BinaryOp::Lt, x, zero, span);
                let negated = self.signed(dx, false, span);
                self.chosen(negative, negated, dx, span)
            }
            Floor | Ceil => None,
            Min => {
                let condition = self.binary(BinaryOp::Le, x, y, span);
                self.chosen(condition, dx, dy, span)
            }
            Max => {
                let condition = self.binary(BinaryOp::Ge, x, y, span);
                self.chosen(condition, dx, dy, span)
            }
            Pow => self.power(node, x, y, dx, dy, span),
            Sin => {
                let cosine = self.of_function(Cos, &[x], span);
                self.times(cosine, dx, span)
            }
            Cos => {
                let sine = self.of_function(Sin, &[x], span);
                let negated = self.opposite(sine, span);
                self.times(negated, dx, span)
            }
            Tan => {
                let cosine = self.of_function(Cos, &[x], span);
                let squared = self.square(cosine, span);
                self.divided_by(dx, squared, span)
            }
            Asin => {
                let square = self.square(x, span);
                let argument = self.difference(Some(one), Some(square), span);
                let root = self.of_function(Sqrt, &[argument?], span);
                self.divided_by(dx, root, span)
            }
            Acos => {
                let sine = self.function(node, Asin, args, d, span);
                self.signed(sine, false, span)
            }
            Atan => {
                let square = self.square(x, span);
                let sum = self.binary(BinaryOp::Add, one, square, span);
                self.divided_by(dx, sum, span)
            }
            Atan2 => {
                // The arguments are `y` and `x`: (x y' - y x') / (x^2 + y^2).
                let (y, x) = (args[0], args[1]);
                let (of_y, of_x) = (d[0], d.get(1).copied().flatten());
                let by_y = self.times(x, of_y, span);
                let by_x = self.times(y, of_x, span);
                let numerator = self.difference(by_y, by_x, span);
                let square_x = self.square(x, span);
                let square_y = self.square(y, span);
                let squares = self.sum(Some(square_x), Some(square_y), span);
                self.divided_by(numerator, squares?, span)
            }
            Hypot => {
                let of_x = self.times(x, dx, span);
                let of_y = self.times(y, dy, span);
                let numerator = self.sum(of_x, of_y, span);
                self.divided_by(numerator, node, span)
            }
            Sinh => {
                let hyperbolic = self.of_function(Cosh, &[x], span);
                self.times(hyperbolic, dx, span)
            }
            Cosh => {
                let hyperbolic = self.of_function(Sinh, &[x], span);
                self.times(hyperbolic, dx, span)
            }
            Tanh => {
                let hyperbolic = self.of_function(Cosh, &[x], span);
                let squared = self.square(hyperbolic, span);
                self.divided_by(dx, squared, span)
            }
            Asinh => {
                let square = self.square(x, span);
                let argument = self.binary(BinaryOp::Add, square, one, span);
                let root = self.of_function(Sqrt, &[argument], span);
                self.divided_by(dx, root, span)
            }
            Acosh => {
                let square = self.square(x, span);
                let argument = self.difference(Some(square), Some(one), span);
                let root = self.of_function(Sqrt, &[argument?], span);
                self.divided_by(dx, root, span)
            }
            Atanh => {
                let square = self.square(x, span);
                let denominator = self.difference(Some(one), Some(square), span);
                self.divided_by(dx, denominator?, span)
            }
        }
    }

    /// `(x^y)' = y x^(y-1) x' + x^y ln(x) y'`, with the power the node `node`
    /// itself, and the second term zero at a base of zero. A literal exponent of zero makes the power one, and of one
    /// makes it the base; an exponent known only when the model runs is
    /// tested there ([`Self::unless_constant_power`]).
    fn power(
        &mut self,
        node: NodeId,
        x: NodeId,
        y: NodeId,
        dx: Option<NodeId>,
        dy: Option<NodeId>,
        span: Span,
    ) -> Option<NodeId> {
        let one = self.one;
        let by_x = dx.and_then(|dx| {
            let slope = match self.nodes[y.0].kind {
                NodeKind::Const(0.0) => return None,
                NodeKind::Const(1.0) => return Some(dx),
                NodeKind::Const(exponent) => {
                    let below = self.scalar(exponent - 1.0, span);
                    let power = self.of_function(MathFunction::Pow, &[x, below], span);
                    self.binary(BinaryOp::Mul, y, power, span)
                }
                _ => {
                    let below = self.difference(Some(y), Some(one), span)?;
                    let power = self.of_function(MathFunction::Pow, &[x, below], span);
                    let slope = self.binary(BinaryOp::Mul, y, power, span);
                    self.unless_constant_power(x, y, slope, span)
                }
            };
            self.times(slope, Some(dx), span)
        });
        let by_y = dy.and_then(|dy| {
            let logarithm = self.of_function(MathFunction::Ln, &[x], span);
            let factor = self.binary(BinaryOp::Mul, node, logarithm, span);
            // `x^y ln(x)` tends to zero with the base for a positive
            // exponent, but evaluates to `0 * -inf`, and the `-inf` of a
            // zero exponent makes `-inf * 0` of a `y'` that vanishes.
            let at_zero = self.binary(BinaryOp::Eq, x, self.zero, span);
            let factor = self.select(at_zero, self.zero, factor, span);
            self.times(factor, Some(dy), span)
        });
        self.sum(by_x, by_y, span)
    }

    /// `slope`, the slope `y x^(y-1)` of a power over its base, or zero
    /// where the exponent is zero: the power is then constant, and the
    /// product is `0 * inf` at a base of zero. An exponent that reads a
    /// branch signal keeps the slope at every other base, as its derivative
    /// there, `1 / x` at an exponent of zero, is not zero.
    fn unless_constant_power(&mut self, x: NodeId, y: NodeId, slope: NodeId, span: Span) -> NodeId {
        let zero = self.zero;
        let mut condition = self.binary(BinaryOp::Eq, y, zero, span);
        if self.reaches.iter().any(|reaches| reaches[y.0]) {
            let at_zero = self.binary(BinaryOp::Eq, x, zero, span);
            condition = self.select(at_zero, condition, zero, span);
        }
        self.select(condition, zero, slope, span)
    }

    /// The slope of `limexp` (4.5.13): the exponential below the limit of
    /// the exponential, and the constant slope of the line from there on.
    fn limexp_slope(&mut self, operand: NodeId, span: Span) -> NodeId {
        let limit = f64::MAX.ln();
        let below = self.scalar(limit, span);
        let below = self.binary(BinaryOp::Lt, operand, below, span);
        let exponential = self.of_function(MathFunction::Exp, &[operand], span);
        let above = self.scalar(limit.exp(), span);
        self.select(below, exponential, above, span)
    }
}

impl<'a> Differentiator<'a> {
    /// Create the residual terms before finding probe dependencies, so that
    /// the implicit voltage and current on the left are differentiated by
    /// exactly the same rules as the expressions in the source. Each term
    /// goes to voltage rows (terminal KCL) or to the branch current row.
    fn equations(&mut self) -> Vec<Equation> {
        let mut equations = Vec::new();
        for (index, path) in self.module.branches.iter().enumerate() {
            let branch = BranchId(index);
            let contribution = self.dag.contributions[index];
            let value = contribution.map_or(Form::zero(), |c| Form {
                static_part: c.static_part,
                charge: c.charge,
            });
            // A branch that is always collapsed stamps nothing; a switched
            // one stamps its flow, as what it adds where it is a potential
            // source is zero, between nodes that are then one.
            if self
                .dag
                .collapsible
                .iter()
                .any(|pair| pair.branch == branch && pair.when.is_none())
            {
                continue;
            }
            if !self.dag.currents.contains(&branch) {
                if contribution.is_some() {
                    equations.push(self.equation(branch, Side::Potential, value));
                }
                continue;
            }
            let span = path.span;
            let current = self.dag.signal(branch, Side::Flow, span);
            equations.push(self.equation(branch, Side::Potential, Form::of(current)));
            // An unsourced current probe is an ideal ammeter (LRM 5.4.2.1).
            // The current row enforces V - S - ddt(Q) = 0 for a potential
            // source, or i - S - ddt(Q) = 0 for a probed current source.
            let flow_source = is_flow_source(contribution.as_ref(), &self.dag.noise, branch);
            let lhs = if !flow_source {
                let voltage = self.dag.signal(branch, Side::Potential, span);
                match contribution.and_then(|c| c.potential_when) {
                    Some(condition) => self.dag.select(condition, voltage, current, span),
                    None => voltage,
                }
            } else {
                current
            };
            let row = Form {
                static_part: self.dag.difference(Some(lhs), value.static_part, span),
                charge: self.dag.signed(value.charge, false, span),
            };
            equations.push(self.equation(branch, Side::Flow, row));
        }
        // The row of each `idt` call: `s + ddt(q) = 0` (4.5.4).
        for (index, integral) in self.dag.integrals.iter().enumerate() {
            equations.push(Equation {
                rows: [Some((Unknown::Integral(index), true)), None],
                value: Form {
                    static_part: Some(integral.static_part),
                    charge: Some(integral.charge),
                },
                span: integral.span,
            });
        }
        equations
    }

    fn equation(&self, branch: BranchId, side: Side, value: Form) -> Equation {
        Equation {
            rows: self.incidence(branch, side),
            value,
            span: self.module[branch].span,
        }
    }

    /// A potential uses signed terminal incidence; a current has its own
    /// coordinate. The same incidence maps equations to rows and probes to
    /// columns, with no row or column for ground.
    fn incidence(&self, branch: BranchId, side: Side) -> [Option<(Unknown, bool)>; 2] {
        if side == Side::Flow {
            return [Some((Unknown::Current(branch), true)), None];
        }
        let path = &self.module[branch];
        [(path.from, true), (path.to, false)].map(|(terminal, sign)| match terminal {
            Terminal::Node(node) => Some((Unknown::Voltage(node), sign)),
            Terminal::Ground => None,
        })
    }

    fn accumulate(&mut self, dest: &mut Residual, value: Form, positive: bool, span: Span) {
        let static_part = self.dag.signed(value.static_part, positive, span);
        dest.static_part = self.dag.sum(dest.static_part, static_part, span);
        let charge = self.dag.signed(value.charge, positive, span);
        dest.charge = self.dag.sum(dest.charge, charge, span);
    }

    /// Check the outer table partials that `derivative` reads when an
    /// evaluation computes `reader`.
    fn check_slopes(&mut self, reader: SlopeReader, derivative: Option<NodeId>) {
        let Some(check) = derivative.and_then(|node| self.dag.slope_check(node)) else {
            return;
        };
        let checks = &mut self.dag.checks;
        if !checks.slopes.contains(&(reader, check)) {
            checks.slopes.push((reader, check));
            checks.table_errors.insert(check);
        }
    }

    fn stamp(mut self, equations: Vec<Equation>) -> Differentiated {
        let mut entries = BTreeMap::new();
        let mut residuals = BTreeMap::new();
        for Equation { rows, value, span } in equations {
            for (row, positive) in rows.into_iter().flatten() {
                self.accumulate(residuals.entry(row).or_default(), value, positive, span);
            }
            for probe in 0..self.dag.probes.len() {
                let slope = Form {
                    static_part: value
                        .static_part
                        .and_then(|id| self.dag.derivative(id, Seed::Probe(probe))),
                    charge: value
                        .charge
                        .and_then(|id| self.dag.derivative(id, Seed::Probe(probe))),
                };
                if slope == Form::zero() {
                    continue;
                }
                let cols = match self.dag.probes[probe].0 {
                    Input::Probe { branch, side } => self.incidence(branch, side),
                    Input::Integral(index) => [Some((Unknown::Integral(index), true)), None],
                    _ => continue,
                };
                for (row, leaves) in rows.into_iter().flatten() {
                    for (col, positive) in cols.into_iter().flatten() {
                        self.accumulate(
                            entries.entry((row, col)).or_default(),
                            slope,
                            leaves == positive,
                            span,
                        );
                    }
                }
            }
        }
        // The evaluation reaches the entries and the residuals, whose nodes
        // of negated contributions the contributions alone do not reach.
        let mut roots: Vec<NodeId> = residuals
            .values()
            .chain(entries.values())
            .flat_map(|residual| {
                [residual.static_part, residual.charge]
                    .into_iter()
                    .flatten()
            })
            .collect();
        // The term that moves the linearization of §2.4 to the limited value
        // is the derivative of each residual with respect to the `$limit`
        // call times the change the limiting function made: the derivative of
        // every residual that reads the call, for each call, by state slot.
        let limits: Vec<NodeId> = self.dag.limits.iter().map(|call| call.node).collect();
        let mut gradients = Vec::with_capacity(limits.len());
        for limit in limits {
            let gradient: BTreeMap<Unknown, Residual> = residuals
                .iter()
                .filter_map(|(row, residual)| {
                    let static_part = residual
                        .static_part
                        .and_then(|id| self.dag.derivative(id, Seed::Node(limit)));
                    let charge = residual
                        .charge
                        .and_then(|id| self.dag.derivative(id, Seed::Node(limit)));
                    (static_part.is_some() || charge.is_some()).then_some((
                        *row,
                        Residual {
                            static_part,
                            charge,
                        },
                    ))
                })
                .collect();
            roots.extend(gradient.values().flat_map(|residual| {
                [residual.static_part, residual.charge]
                    .into_iter()
                    .flatten()
            }));
            gradients.push(gradient);
        }
        for residual in entries.values() {
            self.check_slopes(SlopeReader::ResistiveJacobian, residual.static_part);
            self.check_slopes(SlopeReader::ReactiveJacobian, residual.charge);
        }
        for residual in gradients.iter().flat_map(BTreeMap::values) {
            self.check_slopes(SlopeReader::ResistiveLimit, residual.static_part);
            self.check_slopes(SlopeReader::ReactiveLimit, residual.charge);
        }
        roots.sort_unstable();
        roots.dedup();
        let entries = entries
            .into_iter()
            .map(|((row, col), residual)| Entry {
                row,
                col,
                static_part: residual.static_part,
                charge: residual.charge,
            })
            .collect();
        let Self { dag, diags, .. } = self;
        Differentiated {
            lowered: dag.finish_with(roots),
            jacobian: Jacobian {
                entries,
                residuals,
                limits: gradients,
                diags,
            },
        }
    }
}

fn binary(op: BinaryOp, lhs: f64, rhs: f64) -> f64 {
    match op {
        BinaryOp::Add => lhs + rhs,
        BinaryOp::Sub => lhs - rhs,
        BinaryOp::Mul => lhs * rhs,
        BinaryOp::Div => lhs / rhs,
        BinaryOp::Rem => lhs % rhs,
        BinaryOp::Pow => lhs.powf(rhs),
        BinaryOp::Lt => f64::from(lhs < rhs),
        BinaryOp::Le => f64::from(lhs <= rhs),
        BinaryOp::Gt => f64::from(lhs > rhs),
        BinaryOp::Ge => f64::from(lhs >= rhs),
        BinaryOp::Eq => f64::from(lhs == rhs),
        BinaryOp::Ne => f64::from(lhs != rhs),
        BinaryOp::LogAnd => f64::from(lhs != 0.0 && rhs != 0.0),
        BinaryOp::LogOr => f64::from(lhs != 0.0 || rhs != 0.0),
        _ => f64::NAN,
    }
}

/// `limexp`: the exponential up to the logarithm of the largest finite real,
/// and beyond it a line of the slope the exponential has there, so that it
/// stays finite where `exp` overflows (Accellera Verilog-AMS LRM, 4.5.13).
fn limexp(x: f64) -> f64 {
    let limit = f64::MAX.ln();
    if x < limit {
        x.exp()
    } else {
        (x - limit + 1.0) * limit.exp()
    }
}
