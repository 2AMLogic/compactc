# Work Log

Chronological record of completed work in this repository, maintained by the Guide role.

Entries are grouped by date, newest first. Each entry references the merged PR or closed issue.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

## Archives

## Entries

### 2026-12-31

- **PR #199**: Share the direct ngspice version and batch-run code across integration tests
- **PR #198**: Derive C compiler failure diagnostics from the launched command
- **PR #194**: Share the OSDI evaluator's paired residual load checks
- **PR #197**: Share the Rust evaluator for Verilog-A math builtins
- **PR #190**: Share nature and discipline name lookups between Analyzer and Analyzed
- **PR #191**: Remove descriptor-index round trips from OSDI limiting gradients
- **PR #195**: Share the port-name lookup between Analyzer::port and $port_connected
- **PR #193**: Re-export Scratch directly from the integration test helpers
- **PR #192**: Share the DAG roots for message tasks and step bounds
- **PR #188**: Re-run the SG13G2 comparison after #147 and drop the excusal
- **PR #187**: docs: refresh the BSIM-CMG 107 matrix results
- **PR #184**: Compare DIODE_CMC against OpenVAF in ngspice 47
- **PR #183**: Bring the roadmap up to date with model comparisons and active work
- **Issue #153** (closed): Share the direct ngspice version and batch-run code across integration tests
- **Issue #149** (closed): Derive C compiler failure diagnostics from the launched command
- **Issue #160** (closed): Share the OSDI evaluator’s paired residual load checks
- **Issue #169** (closed): Use one Rust evaluator for Verilog-A math builtins
- **Issue #132** (closed): Share nature and discipline name lookups between Analyzer and Analyzed
- **Issue #146** (closed): Remove descriptor-index round trips from OSDI limiting gradients
- **Issue #165** (closed): Share the port-name lookup between Analyzer::port and $port_connected
- **Issue #189** (closed): Re-export the integration test Scratch struct directly
- **Issue #175** (closed): Share the DAG roots for message tasks and step bounds
- **Issue #185** (closed): Re-run the SG13G2 VBIC as-compiled decks after #147 and stop excusing them off nominal temperature
- **Issue #186** (closed): Re-run the BSIM-CMG 107 matrix and correct the stale asap7-n transient FAIL in docs, README and ROADMAP
- **Issue #181** (closed): Compare the CMC diode model (diode_cmc) compiled by compactc with OpenVAF in ngspice
- **Issue #182** (closed): Bring ROADMAP.md up to date with main

### 2026-12-30

- **PR #180**: refactor(ad): remove the unused public with_expressions wrapper
- **PR #179**: Remove the OSDI log callback setter and evaluation log lock
- **PR #178**: Reclaim the synthetic OSDI fixture after each loader test
- **Issue #106** (closed): Remove the uncalled public wrapper Differentiated::with_expressions
- **Issue #46** (closed): Remove the uncalled Library::set_log_callback and the read lock it requires
- **Issue #82** (closed): Let the in-process OSDI loader tests reclaim their synthetic fixture
- **Issue #55** (closed): Remove redundant error counters from front-end diagnostics
- **Issue #163** (closed): BSIM-CMG 107: reduce time spent computing values on demand
- **PR #176**: Reduce BSIM-CMG 107 on-demand value computation by splitting guard entries

### 2026-12-29

- **Issue #170** (closed): Compile and differentially verify IHP SG13G2 non-quasi-static PSPNQS103VA (psp103_nqs.va) against OpenVAF in ngspice
- **PR #174**: Verify PSPNQS103VA (psp103_nqs.va) against OpenVAF in ngspice
- **Issue #168** (closed): Guard scalar EKV derivatives against speculative divide-by-zero on arm64 macOS
- **PR #171**: Keep guarded divisions from raising FE_DIVBYZERO under clang
- **Issue #172** (closed): test: extend pdk_sg13g2 differential comparison to IHP SG13G2 cap_cmomi and cap_cmomf RF MoM capacitors
- **PR #173**: test: compare the SG13G2 MoM capacitors; fix transient load rounding
- **Issue #136** (closed): Evaluate many instances of a model in one call: first slice of the batched backend
- **PR #167**: feat: add an experimental batched DC evaluator
- **Issue #140** (closed): Qualify the BSIM-CMG 107 Jacobian by finite differences at ten bias points
- **Issue #151** (closed): BSIM-CMG 107 model evaluation is much slower in the compactc library than in the OpenVAF one
- **PR #164**: perf: compute eval's values in order under their guards (BSIM-CMG 3.4x faster)
- **Issue #161** (closed): BSIM-CMG 107 subthreshold dI/dV is inconclusive in the finite-difference check: residual noise at the fixed step
- **PR #166**: Resolve subthreshold Jacobian checks under residual cancellation
- **Issue #139** (closed): Compare BSIM-CMG 107 DC, AC, noise and transient results between compactc and OpenVAF
- **PR #156**: Compare BSIM-CMG 107 DC, AC, noise and transient results with OpenVAF
- **Issue #155** (closed): BSIM-CMG asap7-n transient differs between builds under chgtol=1e-18
- **PR #158**: Trace and qualify the BSIM-CMG single-device transient
- **Issue #135** (closed): Compare PSP103 compiled by compactc with OpenVAF on the IHP SG13G2 transistors
- **PR #145**: Compare compactc PSP103 with OpenVAF on the IHP SG13G2 transistors
- **Issue #143** (closed): compactc PSP103 library stalls ngspice's transient-op fallback where the OpenVAF library finishes
- **PR #159**: Record the PSP103 strict DC sweep stall and its controls
- **PR #162**: Add the BSIM-CMG 107 finite-difference Jacobian check (does not pass in subthreshold yet)
- **Issue #154** (closed): Value at a scaled closed range bound is accepted by compactc and rejected by OpenVAF
- **PR #157**: test: cover model overrides at a scaled closed lower bound
- **Issue #134** (closed): Compile the idt operator, which PSP103 with non-quasi-static effects needs
- **PR #142**: Compile the idt operator, which PSP103 with non-quasi-static effects needs
- **Issue #141** (closed): Compare a nine-stage BSIM-CMG 107 ring oscillator between compactc and OpenVAF builds
- **PR #152**: Compare a BSIM-CMG 107 ring oscillator between compactc and OpenVAF
- **Issue #147** (closed): Predefine __VAMS_COMPACT_MODELING__: CMC models compiled with default settings take the generic macro branches
- **PR #150**: Predefine __VAMS_COMPACT_MODELING__
- **Issue #137** (closed): Compare VBIC, R3_CMC and MOSVAR compiled by compactc with OpenVAF on IHP SG13G2 devices
- **PR #148**: test: compare the IHP SG13G2 VBIC, R3_CMC and MOSVAR models with OpenVAF in ngspice
- **Issue #138** (closed): Compare BSIM-CMG 107 compiled by compactc with OpenVAF in ngspice
- **PR #144**: Fix NaN Jacobian of pow at a zero base (BSIM-CMG DC failure)

- **Issue #119** (closed): Share OSDI fixture compilation and loading across codegen and opvars tests
- **PR #129**: test: share OSDI fixture compilation and loading
- **Issue #89** (closed): Define operator spellings once on UnaryOp and BinaryOp instead of three copies per function
- **PR #131**: Define operator spellings once on UnaryOp and BinaryOp
- **Issue #104** (closed): Share the place, table_power and relative test helpers instead of copying them per test binary
- **PR #130**: test: share source location and noise comparison helpers
- **Issue #3** (closed): Add symbolic/AD Jacobian differentiator (dI/dV, dQ/dV) and OSDI v0.3 shared-library codegen for 2-terminal R/C/diode models
- **Issue #14** (closed): Verify native OSDI portability and ngspice DC, AC and transient parity
- **PR #128**: Check ngspice parity of the R, C and diode libraries and test on macOS arm64
- **Issue #111** (closed): Compile loops whose iteration count depends on a parameter
- **PR #126**: Compile loops whose iteration count depends on a parameter
- **Issue #73** (closed): Lower `ddx`, the integer operators, bit-compare cases and `analog initial`
- **Issue #125** (closed): Accept $simparam in parameter defaults and the discipline.h include, which the IHP R3_CMC resistor needs
- **PR #127**: Accept $simparam in parameter defaults and the discipline.h include
- **Issue #113** (closed): Compile `@(initial_step)` event blocks, which VBIC 1.3 needs
- **PR #116**: Compile @(initial_step) event blocks
- **Issue #78** (closed): Match wildcard integer labels in casex and casez
- **Issue #122** (closed): Compile collapsible internal nodes (V(a, b) <+ 0.0) into OSDI v0.3 collapsible node pairs
- **PR #124**: Compile zero-volt branches into OSDI v0.3 collapsible node pairs
- **Issue #121** (closed): test flake: ngspice_prints_the_module_name_for_the_hierarchical_name_conversion fails intermittently on test (ubuntu-24.04)
- **PR #123**: test: run ngspice single-threaded when reading its console output
- **Issue #112** (closed): Shrink the generated C so large device models build in reasonable time
- **PR #117**: Split eval so large device models build in reasonable time

- **PR #118**: Compile aliasparam and localparam declarations
- **Issue #110** (closed): Compile `aliasparam` and `localparam` declarations

### 2026-12-28

- **PR #115**: Accept the %m hierarchical-name format in message tasks
- **PR #109**: Compile $limit to the limiting table and state slots of OSDI v0.3
- **PR #105**: Export operating-point variables from compiled models
- **PR #85**: feat(syntax,sema,ad): compile analog functions and loops
- **PR #107**: test: compile a long-channel EKV 2.6 model written from its published equations
- **PR #108**: feat: add a compactc command that compiles a Verilog-A file
- **PR #100**: test: compare a compiled four-terminal MOSFET with ngspice level 1
- **PR #98**: Accept $port_connected, $discontinuity and $bound_step, and the $ math functions
- **PR #99**: feat: compile noise_table and noise_table_log from an inline table
- **PR #97**: Compile initial values in variable declarations
- **PR #88**: feat: compile the signed 32-bit integer operators in analog equations
- **PR #91**: Reuse the skipped variable vector in AD conditional merges
- **PR #84**: feat: accept the system tasks and simulator parameters device models use
- **PR #81**: feat: stamp branch currents and potential-source equations
- **PR #87**: feat(ad,codegen): initialize analog variables during OSDI instance setup
- **PR #83**: feat(ad): lower ddx with respect to a node voltage
- **PR #86**: test: reuse the noisy resistor fixture in the ngspice spectrum test
- **PR #70**: refactor(codegen): write the no-op OSDI callbacks once per library
- **Issue #114** (closed): Accept the `%m` hierarchical-name format in message tasks
- **Issue #103** (closed): Compile $limit so that junction voltages converge in ngspice
- **Issue #102** (closed): Export operating-point variables from compiled models
- **Issue #71** (closed): Compile analog functions and loops
- **Issue #96** (closed): Compile an EKV 2.6 long-channel model written from its published equations
- **Issue #101** (closed): Add a compactc command that compiles a Verilog-A file
- **Issue #92** (closed): Compile a four-terminal MOSFET model and compare it with ngspice level 1
- **Issue #95** (closed): Accept $port_connected, $discontinuity and $bound_step
- **Issue #94** (closed): Compile noise_table and noise_table_log
- **Issue #93** (closed): Compile initial values in variable and net declarations
- **Issue #77** (closed): Compile signed 32-bit integer operators in analog equations
- **Issue #90** (closed): Reuse the skipped variable vector in AD conditional merges
- **Issue #74** (closed): Accept the system tasks and simulator parameters that device models use
- **Issue #72** (closed): Give branches a current unknown: potential contributions, inductors and current probes
- **Issue #79** (closed): Initialize analog variables during OSDI instance setup
- **Issue #75** (closed): Compile symbolic ddx with respect to a node voltage
- **Issue #80** (closed): Reuse the noisy resistor fixture in the ngspice spectrum test
- **Issue #66** (closed): Emit shared no-op OSDI callbacks once per generated library

### 2026-12-27

- **PR #68**: feat: emit white_noise and flicker_noise as OSDI noise sources
- **Issue #67** (closed): Emit noise sources from Verilog-A into the compiled device library
- **PR #64**: feat(codegen): compile Verilog-A modules to OSDI v0.3 libraries in standalone C
- **PR #62**: feat(ad): differentiate the DAGs and extract sparse node Jacobian stamps
- **PR #63**: refactor(sema): collect parameter range diagnostics as they are found
- **PR #61**: feat(ad): lower contributions to static and charge expression DAGs with CSE
- **Issue #13** (closed): Compile Verilog-A resistor, capacitor and diode models to native OSDI libraries
- **Issue #11** (closed): Differentiate static and dynamic DAGs and extract sparse node Jacobian stamps
- **Issue #60** (closed): Remove the temporary buffer for parameter-range diagnostics
- **Issue #10** (closed): Lower analog contributions to static and dynamic expression DAGs with CSE

### 2026-12-26

- **PR #59**: refactor(preproc): resolve each include location once and borrow file names
- **PR #57**: feat(sema): resolve and type-check the analog behavior into a typed HIR
- **PR #56**: feat(syntax): parse analog blocks, statements and contributions
- **PR #42**: feat: expand macros and conditional directives in the preprocessor
- **Issue #2** (closed): Implement Verilog-AMS analog preprocessor, lexer, parser, and AST type-checker for disciplines, parameters, and branch contributions
- **Issue #58** (closed): Resolve each include location once and borrow file names when rendering diagnostics
- **Issue #9** (closed): Resolve and type-check Verilog-A into a typed HIR with branch orientation
- **Issue #8** (closed): Parse Verilog-A analog statements, branch contributions and expressions
- **Issue #5** (closed): Expand Verilog-A macros and nested conditional directives
- **PR #53**: refactor: compare ngspice plot columns without building temporary signals
- **PR #52**: refactor(harness): read the plot metadata from the parsed header
- **PR #50**: test: run the parser unit tests through the public syntax entry point
- **PR #48**: test: share Scratch with the compactc unit tests
- **PR #47**: test: clean up the ngspice layout fixture's scratch directory
- **PR #41**: feat: evaluate OSDI devices and check Jacobians by finite differences
- **Issue #51** (closed): Compare ngspice plot columns without building temporary signals
- **Issue #49** (closed): Use the parsed header as the source of ngspice plot metadata
- **Issue #44** (closed): Run parser unit tests through the public syntax entry point
- **Issue #43** (closed): Share Scratch with compactc unit tests so stale directories survive cleanup
- **Issue #45** (closed): Remove the ngspice layout fixture cache so its temporary library is cleaned up
- **Issue #33** (closed): Add an in-process evaluator for OSDI devices and check Jacobians against finite differences

### 2026-12-25

- **PR #40**: test: require ngspice on both Linux CI architectures
- **Issue #32** (closed): Run the ngspice differential tests in CI, where every one of them skips today
- **PR #38**: test: share one scratch-directory helper across the compactc tests
- **PR #35**: docs: correct ROADMAP.md status to match main and the tracker
- **Issue #37** (closed): Consolidate the duplicated scratch-directory and generator helpers in the compactc tests
- **Issue #34** (closed): Correct ROADMAP.md, which still says that no compiler code, licence gate or harness is on main

### 2026-12-24

- **PR #30**: feat: lex Verilog-A and parse its declarations
- **Issue #6** (closed): Lex Verilog-A and parse nature, discipline, module and parameter declarations
- **PR #28**: Add the OSDI v0.3 ABI declarations and an in-process loader
- **PR #27**: feat: add the include stage of the front end with standard headers
- **PR #26**: docs: back the harness README OSDI version claims with measurements
- **PR #16**: feat: add licence gate and black-box ngspice OSDI test harness
- **PR #24**: Reword two ROADMAP.md lines so the licence gate in PR #16 passes
- **Issue #12** (closed): Establish OSDI v0.3 ABI declarations, descriptor exports and in-process loader
- **Issue #4** (closed): Verilog-A source mapping, include resolution and clean-room standard headers
- **Issue #17** (closed): Correct the OSDI version claim in compactc-harness/README.md (ngspice 47 rejects OSDI 0.4)
- **Issue #1** (closed): Add licence gate (cargo-deny, copyleft notice scan, spec-route PR isolation) and black-box ngspice OSDI test harness
- **Issue #23** (closed): Reword two ROADMAP.md lines so the licence gate in PR #16 passes on main

### 2026-12-21

- **PR #20**: docs: write the roadmap
- **PR #19**: Bump Repo Skills 0.29.27 -> 0.29.29

### 2026-12-20


