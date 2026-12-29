//! The `compactc` program, run as a user runs it: its exit codes, what it
//! writes where, and what it leaves alone.
//!
//! The last test loads a library the program made in ngspice. Without
//! ngspice it skips unless `COMPACTC_REQUIRE_NGSPICE` is set.

mod common;

use std::path::Path;
use std::process::Command;

use common::Scratch;
use compactc_harness::{Analysis, Deck, Harness};

const RESISTOR: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "module resistor(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "  (* units = \"Ohm\" *) parameter real r = 1k from (0:inf);\n",
    "  analog I(p, n) <+ V(p, n) / r;\n",
    "endmodule\n",
);

/// Which parameter the module declares, and its default, are set by macros.
const CONFIGURED: &str = concat!(
    "`include \"disciplines.vams\"\n",
    "module configured(p, n);\n",
    "  inout p, n;\n",
    "  electrical p, n;\n",
    "`ifdef NAMED_OHMS\n",
    "  parameter real ohms = `VALUE;\n",
    "  analog I(p, n) <+ V(p, n) / ohms;\n",
    "`else\n",
    "  parameter real r = `VALUE;\n",
    "  analog I(p, n) <+ V(p, n) / r;\n",
    "`endif\n",
    "endmodule\n",
);

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Runs the program in `directory`.
fn run(directory: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_compactc"))
        .args(args)
        .current_dir(directory)
        .output()
        .expect("run compactc");
    Run {
        code: output.status.code().expect("an exit code"),
        stdout: String::from_utf8(output.stdout).expect("UTF-8 output"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8 errors"),
    }
}

fn succeed(directory: &Path, args: &[&str]) -> String {
    let done = run(directory, args);
    assert_eq!(done.code, 0, "{args:?}: {}", done.stderr);
    assert_eq!(done.stderr, "", "{args:?}");
    done.stdout
}

/// Checks the exit code of a run that fails, and gives what it said.
fn fail(directory: &Path, args: &[&str], code: i32) -> String {
    let done = run(directory, args);
    assert_eq!(done.code, code, "{args:?}: {}", done.stderr);
    assert_eq!(done.stdout, "", "{args:?}");
    assert!(!done.stderr.contains("panicked"), "{}", done.stderr);
    done.stderr
}

/// The names of the files in `directory`, sorted.
fn files(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_model_compiles_to_a_library_or_to_c_text() {
    let scratch = Scratch::new("cli-good");
    let dir = scratch.path();
    scratch.write("model.va", RESISTOR);
    assert_eq!(succeed(dir, &["model.va", "-o", "out.osdi"]), "");
    succeed(dir, &["model.va"]);
    let c = succeed(dir, &["--emit-c", "model.va"]);
    assert!(c.contains("OSDI_DESCRIPTORS"), "{c}");
    assert!(!c.contains("compactc_batch_"));
    let batch = succeed(dir, &["--experimental-batch", "--emit-c", "model.va"]);
    assert!(batch.contains("uint32_t compactc_batch_0_eval("));
    succeed(dir, &["model.va", "--emit-c", "-o", "out.c"]);
    assert_eq!(std::fs::read_to_string(dir.join("out.c")).unwrap(), c);
    // No compiler is run for the C text.
    succeed(dir, &["model.va", "--emit-c", "--cc", "no-such-compiler"]);
    assert_eq!(
        files(dir),
        ["model.osdi", "model.va", "out.c", "out.osdi"],
        "nothing else is left"
    );
}

#[test]
fn include_directories_are_searched() {
    let scratch = Scratch::new("cli-include");
    let dir = scratch.path();
    scratch.write("headers/body.vams", RESISTOR);
    scratch.write("model.va", "`include \"body.vams\"\n");
    succeed(dir, &["model.va", "-I", "headers"]);
    succeed(dir, &["model.va", "-Iheaders"]);
}

#[test]
fn a_macro_of_the_command_line_selects_a_branch_and_expands() {
    let scratch = Scratch::new("cli-define");
    let dir = scratch.path();
    scratch.write("model.va", CONFIGURED);
    succeed(dir, &["model.va", "-D", "VALUE=2.5k"]);
    let listing = succeed(dir, &["info", "model.osdi"]);
    assert!(listing.contains("\"name\": \"r\""), "{listing}");
    assert!(listing.contains("\"default\": 2500.0"), "{listing}");
    succeed(dir, &["model.va", "-DNAMED_OHMS", "-DVALUE=(3 * 1k)"]);
    let listing = succeed(dir, &["info", "model.osdi"]);
    assert!(listing.contains("\"name\": \"ohms\""), "{listing}");
    assert!(listing.contains("\"default\": 3000.0"), "{listing}");
}

#[test]
fn compact_modeling_is_predefined_for_the_program() {
    let scratch = Scratch::new("cli-compact-modeling");
    let dir = scratch.path();
    scratch.write(
        "model.va",
        &CONFIGURED.replace("NAMED_OHMS", "__VAMS_COMPACT_MODELING__"),
    );
    succeed(dir, &["model.va", "-DVALUE=1k"]);
    let listing = succeed(dir, &["info", "model.osdi"]);
    assert!(listing.contains("\"name\": \"ohms\""), "{listing}");
}

#[test]
fn errors_of_the_source_exit_1_with_file_line_and_column() {
    let scratch = Scratch::new("cli-source");
    let dir = scratch.path();
    scratch.write("model.va", CONFIGURED);
    // The definitions of the command line move no line of the source.
    let stderr = fail(dir, &["model.va", "-DOTHER=1", "-DNAMED_OHMS"], 1);
    assert!(stderr.starts_with("model.va:6:25: error: "), "{stderr}");
    let stderr = fail(dir, &["model.va", "-DVALUE=nowhere"], 1);
    assert!(stderr.starts_with("<command-line>:1:"), "{stderr}");
    let stderr = fail(dir, &["model.va", "-D", "1x=2", "-DVALUE=1"], 1);
    assert!(
        stderr.starts_with("<command-line>:1:1: error: "),
        "{stderr}"
    );

    for value in ["VALUE=/* open", "VALUE=1\nmodule", "__VAMS_X=1"] {
        let stderr = fail(dir, &["model.va", "-D", value], 1);
        assert!(stderr.starts_with("<command-line>:1:"), "{stderr}");
    }

    scratch.write("missing.va", "// one\n`include \"nowhere.vams\"\n");
    let stderr = fail(dir, &["missing.va"], 1);
    assert!(stderr.starts_with("missing.va:2:1: error: "), "{stderr}");
    assert!(stderr.contains("nowhere.vams"), "{stderr}");

    scratch.write("many.va", &"`nope\n".repeat(500));
    let stderr = fail(dir, &["many.va", "--max-diagnostics", "3"], 1);
    assert!(stderr.lines().count() <= 4, "{stderr}");
    assert!(stderr.contains("497 further diagnostics"), "{stderr}");
}

#[test]
fn usage_toolchain_and_file_errors_have_their_own_codes() {
    let scratch = Scratch::new("cli-codes");
    let dir = scratch.path();
    scratch.write("model.va", RESISTOR);
    for args in [
        &[][..],
        &["model.va", "--no-such-option"],
        &["model.va", "other.va"],
        &["model.va", "-o"],
        &["model.va", "-o", "model.va"],
        &["info"],
        &["info", "model.va", "--temperature", "-1"],
    ] {
        fail(dir, args, 2);
    }
    let stderr = fail(dir, &["model.va", "--cc", "no-such-compiler"], 3);
    assert!(stderr.contains("no-such-compiler"), "{stderr}");
    fail(dir, &["model.va", "--c-flag", "--no-such-flag"], 3);
    fail(dir, &["absent.va"], 4);
    fail(dir, &["model.va", "-o", "no-such-directory/out.osdi"], 4);
    fail(
        dir,
        &["model.va", "--emit-c", "-o", "no-such-directory/out.c"],
        4,
    );
    std::fs::create_dir(dir.join("taken")).unwrap();
    fail(dir, &["model.va", "-o", "taken"], 4);
    fail(dir, &["model.va", "--emit-c", "-o", "taken"], 4);
    fail(dir, &["info", "absent.osdi"], 4);
    fail(dir, &["info", "model.va"], 5);
    assert_eq!(files(dir), ["model.va", "taken"]);
    let help = succeed(dir, &["--help"]);
    assert!(help.contains("Exit codes:"), "{help}");
    succeed(dir, &["--version"]);
}

#[test]
fn a_failed_run_leaves_the_output_as_it_was() {
    let scratch = Scratch::new("cli-keep");
    let dir = scratch.path();
    scratch.write("model.va", RESISTOR);
    scratch.write("bad.va", "module\n");
    let kept = scratch.write("kept", "as before");
    for (args, code) in [
        (&["bad.va", "-o", "kept"][..], 1),
        (&["bad.va", "--emit-c", "-o", "kept"], 1),
        (&["model.va", "-o", "kept", "--cc", "no-such-compiler"], 3),
        (&["model.va", "-o", "kept", "--c-flag", "--no-such-flag"], 3),
    ] {
        fail(dir, args, code);
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "as before");
    }
    assert_eq!(files(dir), ["bad.va", "kept", "model.va"]);
}

#[test]
fn the_listing_gives_terminals_parameters_and_noise_sources() {
    let scratch = Scratch::new("cli-info");
    let dir = scratch.path();
    let fixture = common::crate_dir().join("tests/fixtures/osdi/noisy_resistor.va");
    succeed(dir, &[fixture.to_str().unwrap(), "-o", "noisy.osdi"]);
    let listing = succeed(dir, &["info", "noisy.osdi"]);
    assert_eq!(listing, succeed(dir, &["info", "noisy.osdi"]));
    for expected in [
        "\"temperature_kelvin\": 300.15",
        "\"name\": \"noisy_resistor\"",
        "\"terminals\": [\"p\", \"n\"]",
        "\"setup_error\": null",
        "\"name\": \"m\", \"aliases\": [], \"kind\": \"instance\"",
        "\"units\": \"Ohm\", \"description\": null, \"default\": 1000.0",
        "{\"name\": \"thermal\", \"nodes\": [\"p\", \"n\"]}",
        "{\"name\": null, \"nodes\": [\"p\", \"n\"]}",
    ] {
        assert!(listing.contains(expected), "{expected}: {listing}");
    }
    let warm = succeed(dir, &["info", "noisy.osdi", "--temperature", "400"]);
    assert!(warm.contains("\"temperature_kelvin\": 400.0"), "{warm}");
}

#[test]
fn a_default_that_cannot_be_read_is_not_shown_as_a_number() {
    let scratch = Scratch::new("cli-unread");
    let dir = scratch.path();
    scratch.write(
        "model.va",
        concat!(
            "`include \"disciplines.vams\"\n",
            "module needy(p, n);\n",
            "  inout p, n;\n",
            "  electrical p, n;\n",
            "  parameter real g = 1.0;\n",
            "  real s;\n",
            "  analog initial s = $simparam(\"nope\");\n",
            "  analog I(p, n) <+ V(p, n) * g * s;\n",
            "endmodule\n",
        ),
    );
    succeed(dir, &["model.va"]);
    let listing = succeed(dir, &["info", "model.osdi"]);
    assert!(listing.contains("setup_instance failed"), "{listing}");
    assert!(listing.contains("nope"), "{listing}");
    assert!(
        listing
            .contains("\"default\": null, \"default_error\": \"the device could not be set up\""),
        "{listing}"
    );
    assert!(!listing.contains("\"default\": 1.0"), "{listing}");
}

#[test]
fn ngspice_loads_a_library_the_program_made() {
    let Some(harness) = Harness::for_test() else {
        return;
    };
    let scratch = Scratch::new("cli-ngspice");
    // `resistor` is a device type of the simulator's own.
    let source = RESISTOR.replace("module resistor", "module compiled_resistor");
    scratch.write("model.va", &source);
    succeed(scratch.path(), &["model.va", "-o", "resistor.osdi"]);
    let deck = Deck::new("command line resistor")
        .pre_osdi(scratch.path().join("resistor.osdi"))
        .line("V1 p 0 1")
        .line("N1 p 0 compiled_resistor")
        .line(".model compiled_resistor compiled_resistor r=2k")
        .saves(["i(v1)"]);
    let plot = harness.run(&deck, &Analysis::Op).unwrap();
    let current = plot.signal("i(v1)").unwrap().samples[0].re;
    assert!((current + 0.5e-3).abs() < 1e-9, "{current}");
}
