# Work Log

Chronological record of completed work in this repository, maintained by the Guide role.

Entries are grouped by date, newest first. Each entry references the merged PR or closed issue.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

## Archives

## Entries

### 2026-12-27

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
