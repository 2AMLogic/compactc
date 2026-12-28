//! Operating-point variables of compiled models: the output variables of a
//! module (Accellera Verilog-AMS LRM, 3.2.1) as the `KIND_OPVAR` entries of
//! its descriptor (OSDI v0.3 §5.1.14-5.1.15), with their values checked
//! against closed forms.

mod common;

use std::ptr::null_mut;

use common::Scratch;
use compactc::codegen::{self, Error, Options};
use compactc::osdi::{
    access_flag, calc, eval_ret, param, Descriptor, Device, EvalError, Library, OsdiInitInfo,
    OsdiSimInfo, OsdiSimParas,
};

const DIODE: &str = include_str!("fixtures/osdi/opvar_diode.va");

/// `$vt` at 300.15 K, from the exact constants of the SI.
const VT: f64 = 1.380649e-23 * 300.15 / 1.602176634e-19;

fn compiled(name: &str, text: &str) -> (Scratch, Library) {
    let scratch = Scratch::new(&format!("opvars-{name}"));
    let output = scratch.path().join(format!("{name}.osdi"));
    codegen::compile_source(&format!("{name}.va"), text, &output, &Options::default())
        .unwrap_or_else(|err| panic!("{name} compiles: {err}"));
    let library = Library::open(&output).unwrap();
    (scratch, library)
}

fn module(declarations: &str, statements: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule dut(p,n);\ninout p,n; electrical p,n;\n\
         {declarations}\nanalog begin\n{statements}\nend\nendmodule\n"
    )
}

/// The names of the entries of `descriptor` that are operating-point
/// variables.
fn opvar_names(descriptor: Descriptor<'_>) -> Vec<String> {
    descriptor
        .param_opvar()
        .filter(|entry| entry.kind() == param::KIND_OPVAR)
        .map(|entry| entry.names().next().flatten().unwrap().to_owned())
        .collect()
}

fn near(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1e-12 * expected.abs().max(1e-30),
        "{what}: {actual:e} is not {expected:e}"
    );
}

#[test]
fn the_diode_exports_its_current_conductance_and_charge_after_its_parameters() {
    let (_scratch, library) = compiled("opvar_diode", DIODE);
    let descriptor = library.descriptor(0).unwrap();
    let raw = descriptor.raw();
    assert_eq!(
        (raw.num_params, raw.num_instance_params, raw.num_opvars),
        (3, 1, 5)
    );
    let entries: Vec<_> = descriptor
        .param_opvar()
        .map(|entry| {
            (
                entry.names().next().flatten().unwrap().to_owned(),
                entry.kind(),
                entry.ty(),
                entry.units().map(str::to_owned),
                entry.description().map(str::to_owned),
            )
        })
        .collect();
    let names: Vec<_> = entries.iter().map(|entry| entry.0.as_str()).collect();
    assert_eq!(names, ["m", "is", "tt", "id", "gd", "qd", "itotal", "rd"]);
    assert_eq!(
        entries[4],
        (
            "gd".to_owned(),
            param::KIND_OPVAR,
            param::TY_REAL,
            Some("S".to_owned()),
            Some("junction conductance".to_owned())
        )
    );
    assert_eq!(entries[6].4, None);

    for m in [1.0, 3.0] {
        let mut device = Device::setup(descriptor, 300.15, &[], &[("m", m)]).unwrap();
        for v in [-0.5, 0.0, 0.6] {
            let id = 1e-14 * ((v / VT).exp() - 1.0);
            let gd = 1e-14 * (v / VT).exp() / VT;
            let mut point = device.evaluate(&[v, 0.0]).unwrap();
            // The stamp carries the multiplier; a variable only where its
            // `multiplicity` attribute says so.
            near(point.residuals().unwrap()[0].resistive, m * id, "residual");
            near(point.opvar("id").unwrap(), id, "id");
            near(point.opvar("gd").unwrap(), gd, "gd");
            near(point.opvar("qd").unwrap(), 1e-9 * id, "qd");
            near(point.opvar("itotal").unwrap(), m * id, "itotal");
            near(point.opvar("rd").unwrap(), 1.0 / gd / m, "rd");
        }
    }
}

#[test]
fn scaled_integer_outputs_round_ties_away_from_zero() {
    let text = module(
        r#"(* units="V", multiplicity="divide" *) integer count;
           (* units="V", multiplicity="divide" *) real voltage;"#,
        "count = V(p,n); voltage = V(p,n); I(p,n) <+ V(p,n);",
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[("m", 2.0)]).unwrap();
    for (bias, count) in [(3.0, 2.0), (-3.0, -2.0)] {
        let mut point = device.evaluate(&[bias, 0.0]).unwrap();
        assert_eq!(point.opvar("count").unwrap(), count);
        assert_eq!(point.opvar("voltage").unwrap(), bias / 2.0);
    }
}

#[test]
fn each_value_is_the_one_held_at_the_end_of_the_analog_block() {
    let text = module(
        r#"
        parameter real k = 2.0;
        (* desc="both arms" *) real both;
        (* desc="one arm" *) real one;
        (* desc="one arm over a declared value" *) real kept = 7.0;
        (* desc="both arms, integer" *) integer region;
        (* desc="one arm, integer" *) integer on;
        (* desc="rounded" *) integer rounded;
        (* desc="declared" *) real declared = 3.0 * k;
        (* desc="initial" *) real initialised;
        (* units="K" *) integer twice;
        (* desc="never assigned" *) real never;
        (* desc="read by no residual" *) real unused;
        (* desc="derivative" *) real slope;
        (* desc="assigned twice" *) real last;
        real silent;
        (* op="yes" *) real other;
        analog initial initialised = k + 1.0;
        analog initial twice = 2 * $temperature;
        "#,
        r#"
        if (V(p,n) > 0.0) begin both = 2.0 * V(p,n); region = 1; end
        else begin both = -V(p,n); region = -1; end
        if (V(p,n) > 0.0) begin one = 5.0; kept = 8.0; on = 1; end
        rounded = 2.6 * V(p,n);
        unused = k * V(p,n) * V(p,n);
        slope = ddx(unused, V(p));
        last = 1.0;
        last = last + V(p,n);
        silent = 1.0;
        other = 1.0;
        begin : named
            (* desc="local" *) real local;
            local = V(p,n);
            I(p,n) <+ local;
        end
        "#,
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(
        opvar_names(descriptor),
        [
            "both",
            "one",
            "kept",
            "region",
            "on",
            "rounded",
            "declared",
            "initialised",
            "twice",
            "never",
            "unused",
            "slope",
            "last"
        ]
    );
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    for v in [1.5, -0.5, 1.5] {
        let mut point = device.evaluate(&[v, 0.0]).unwrap();
        let up = v > 0.0;
        for (name, expected) in [
            ("both", if up { 2.0 * v } else { -v }),
            ("one", if up { 5.0 } else { 0.0 }),
            ("kept", if up { 8.0 } else { 7.0 }),
            ("region", if up { 1.0 } else { -1.0 }),
            ("on", if up { 1.0 } else { 0.0 }),
            ("rounded", (2.6 * v).round()),
            ("declared", 6.0),
            ("initialised", 3.0),
            ("twice", 600.0),
            ("never", 0.0),
            ("unused", 2.0 * v * v),
            ("slope", 4.0 * v),
            ("last", 1.0 + v),
        ] {
            near(point.opvar(name).unwrap(), expected, name);
        }
        assert!(matches!(
            point.opvar("silent"),
            Err(EvalError::UnknownParameter(_))
        ));
    }
    assert_eq!(
        descriptor
            .param_opvar()
            .find(|entry| entry.names().any(|name| name == Some("region")))
            .unwrap()
            .ty(),
        param::TY_INT
    );
}

#[test]
fn an_inlined_function_keeps_its_locals_out_of_the_operating_point_table() {
    let text = module(
        r#"parameter real gain = 1;
           (* units="V" *) real report;
           analog function real scale;
               input x;
               real x;
               parameter real report = 2 * gain from (0:10);
               (* units="V" *) real measured;
               begin measured = report * x; scale = measured; end
           endfunction"#,
        "report = scale(V(p,n)); I(p,n) <+ V(p,n);",
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(descriptor.raw().num_params, 2); // m, gain
    assert_eq!(opvar_names(descriptor), ["report"]);
    let mut device = Device::setup(descriptor, 300.15, &[("gain", 3.0)], &[]).unwrap();
    let mut point = device.evaluate(&[2.0, 0.0]).unwrap();
    assert_eq!(point.opvar("report").unwrap(), 12.0);
    assert!(matches!(
        Device::setup(descriptor, 300.15, &[("gain", 5.0)], &[]),
        Err(EvalError::Setup {
            stage: "setup_instance",
            flags: eval_ret::FATAL,
            ..
        })
    ));
}

#[test]
fn a_name_that_clashes_without_regard_to_case_is_exported_as_va_name() {
    let text = module(
        r#"
        parameter real gm = 2.0;
        (* desc="a" *) real Gm;
        (* desc="b" *) real M;
        (* desc="c" *) real x;
        (* desc="d" *) real X;
        (* desc="e" *) real va_M;
        "#,
        "Gm = 1.0; M = 2.0; x = 3.0; X = 4.0; va_M = 5.0; I(p,n) <+ gm * V(p,n);",
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(
        opvar_names(descriptor),
        ["va_Gm", "va_M_", "x", "va_X", "va_M"]
    );
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[1.0, 0.0]).unwrap();
    for (name, expected) in [
        ("va_Gm", 1.0),
        ("va_M_", 2.0),
        ("x", 3.0),
        ("va_X", 4.0),
        ("va_M", 5.0),
    ] {
        assert_eq!(point.opvar(name).unwrap(), expected, "{name}");
    }
}

#[test]
fn what_cannot_be_exported_is_diagnosed_where_it_is_written() {
    let report = |declarations: &str, statements: &str| {
        let text = module(declarations, statements);
        match codegen::c_source_text("dut.va", &text, &Options::default()) {
            Err(Error::Source(rendered)) => rendered,
            other => panic!("{declarations}: {other:?}"),
        }
    };
    // `ddt` in the value, directly, through another variable and in one arm
    // of a selection over a parameter.
    for statements in [
        "q = ddt(V(p,n)); I(p,n) <+ q;",
        "t = ddt(V(p,n)); q = 2.0 * t + V(p,n);",
        "if (k > 0.0) q = ddt(V(p,n));",
    ] {
        let rendered = report(
            "parameter real k = 1.0; (* desc=\"q\" *) real q; real t;",
            statements,
        );
        assert!(
            rendered.contains("dut.va:4:") && rendered.contains("output variable `q` holds `ddt`"),
            "{rendered}"
        );
    }
    for (attributes, expected) in [
        ("desc=1", "`desc` of the variable `x` is not a string"),
        (
            "desc=\"x\", units=2",
            "`units` of the variable `x` is not a string",
        ),
        ("desc", "`desc` of the variable `x` is not a string"),
        (
            "units=\"V\", units=3",
            "`units` of the variable `x` is not a string",
        ),
        (
            "desc=3, desc=\"x\"",
            "`desc` of the variable `x` is not a string",
        ),
        (
            "desc=\"x\", multiplicity=\"none\", multiplicity=\"twice\"",
            "`multiplicity` of the variable `x` is not",
        ),
        (
            "desc=\"x\", multiplicity=\"twice\"",
            "`multiplicity` of the variable `x` is not",
        ),
    ] {
        let rendered = report(&format!("(* {attributes} *) real x;"), "x = 1.0;");
        assert!(
            rendered.contains("dut.va:4:") && rendered.contains(expected),
            "{rendered}"
        );
    }
    // A `ddt` that the value no longer holds is no error.
    let text = module(
        "(* desc=\"q\" *) real q;",
        "q = ddt(V(p,n)); I(p,n) <+ q; q = 1.0;",
    );
    codegen::c_source_text("dut.va", &text, &Options::default()).unwrap();
}

/// `eval` through the callbacks themselves, as `Device::evaluate` always
/// asks for the operating point.
#[test]
fn eval_stores_the_values_only_when_the_operating_point_is_asked_for() {
    let text = module(
        "(* desc=\"twice the bias\" *) real x;",
        "x = 2.0 * V(p,n); I(p,n) <+ V(p,n);",
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    let raw = descriptor.raw();
    let id = raw.num_params;
    let storage = |bytes: u32| vec![0u128; (bytes as usize).div_ceil(16).max(1)];
    let mut model = storage(raw.model_size);
    let mut instance = storage(raw.instance_size);
    let model = model.as_mut_ptr().cast();
    let inst = instance.as_mut_ptr().cast();
    let mut paras = OsdiSimParas {
        names: null_mut(),
        vals: null_mut(),
        names_str: null_mut(),
        vals_str: null_mut(),
    };
    let mut result = OsdiInitInfo {
        flags: 0,
        num_errors: 0,
        errors: null_mut(),
    };
    // SAFETY: §§3.1-3.4 and 5.10. The buffers have the sizes and alignment
    // the descriptor asks for, the node mapping stays within `solve`, and no
    // setup reports an error to free.
    unsafe {
        raw.setup_model.unwrap()(null_mut(), model, &mut paras, &mut result);
        assert_eq!((result.flags, result.num_errors), (0, 0));
        raw.setup_instance.unwrap()(
            null_mut(),
            inst,
            model,
            300.15,
            raw.num_terminals,
            &mut paras,
            &mut result,
        );
        assert_eq!((result.flags, result.num_errors), (0, 0));
        let mapping = inst
            .cast::<u8>()
            .add(raw.node_mapping_offset as usize)
            .cast::<u32>();
        mapping.write(0);
        mapping.add(1).write(1);
        let value = raw.access.unwrap()(inst, model, id, access_flag::INSTANCE).cast::<f64>();
        assert!(!value.is_null());
        // An operating-point variable cannot be set.
        assert!(raw.access.unwrap()(inst, model, id, access_flag::SET).is_null());
        let eval = |bias: f64, flags: u32| {
            let mut solve = [bias, 0.0];
            let mut info = OsdiSimInfo {
                paras,
                abstime: 0.0,
                prev_solve: solve.as_mut_ptr(),
                prev_state: null_mut(),
                next_state: null_mut(),
                flags,
            };
            assert_eq!(raw.eval.unwrap()(null_mut(), inst, model, &mut info), 0);
        };
        let others = calc::RESIST_RESIDUAL | calc::RESIST_JACOBIAN | calc::NOISE;
        eval(1.0, others);
        assert_eq!(value.read(), 0.0);
        eval(1.0, others | calc::OP);
        assert_eq!(value.read(), 2.0);
        eval(3.0, others);
        assert_eq!(value.read(), 2.0);
        eval(3.0, calc::OP);
        assert_eq!(value.read(), 6.0);
    }
}

#[test]
fn the_last_definition_of_a_repeated_attribute_holds() {
    let text = module(
        "(* units=\"V\", units=\"A\" *) real x;",
        "x = 1.0; I(p,n) <+ V(p,n);",
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    let units: Vec<_> = descriptor
        .param_opvar()
        .filter(|entry| entry.kind() == param::KIND_OPVAR)
        .map(|entry| entry.units().map(str::to_owned))
        .collect();
    assert_eq!(units, [Some("A".to_owned())]);
}

#[test]
fn a_variable_shadowed_by_one_of_a_named_block_keeps_its_own_value() {
    let text = module(
        "(* units=\"V\" *) real x = 1;",
        "begin : inner real x = 2; I(p,n) <+ x; end",
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[0.0, 0.0]).unwrap();
    assert_eq!(point.opvar("x").unwrap(), 1.0);
    assert_eq!(point.residuals().unwrap()[0].resistive, 2.0);
}

#[test]
fn escaped_names_of_one_macro_use_have_their_own_values() {
    let text = format!(
        "`define OUTPUT_PAIR(a,b) (* units=\"V\" *) real \\sense.``a , \\sense.``b ;\n{}",
        module(
            "`OUTPUT_PAIR(left,right)",
            "\\sense.left = V(p,n); \\sense.right = -V(p,n); I(p,n) <+ V(p,n);",
        )
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    assert_eq!(opvar_names(descriptor), ["sense.left", "sense.right"]);
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    let mut point = device.evaluate(&[1.5, 0.0]).unwrap();
    assert_eq!(point.opvar("sense.left").unwrap(), 1.5);
    assert_eq!(point.opvar("sense.right").unwrap(), -1.5);
}

/// Sets up one instance with `meter_scale` supplied. Each evaluation takes
/// its own flags and optional scale, and returns the flags and first opvar.
fn eval_meter_scale(
    descriptor: Descriptor<'_>,
    bias: f64,
    calls: &[(u32, Option<f64>)],
) -> Vec<(u32, f64)> {
    let raw = descriptor.raw();
    let storage = |bytes: u32| vec![0u128; (bytes as usize).div_ceil(16).max(1)];
    let mut model = storage(raw.model_size);
    let mut instance = storage(raw.instance_size);
    let model = model.as_mut_ptr().cast();
    let inst = instance.as_mut_ptr().cast();
    let mut names = [c"meter_scale".as_ptr().cast_mut(), null_mut()];
    let mut values = [2.0];
    let mut end = null_mut();
    let mut supplied = OsdiSimParas {
        names: names.as_mut_ptr(),
        vals: values.as_mut_ptr(),
        names_str: &raw mut end,
        vals_str: null_mut(),
    };
    let empty = OsdiSimParas {
        names: &raw mut end,
        vals: null_mut(),
        names_str: &raw mut end,
        vals_str: null_mut(),
    };
    let mut result = OsdiInitInfo {
        flags: 0,
        num_errors: 0,
        errors: null_mut(),
    };
    let mut solve = [bias, 0.0];
    let mut info = OsdiSimInfo {
        paras: empty,
        abstime: 0.0,
        prev_solve: solve.as_mut_ptr(),
        prev_state: null_mut(),
        next_state: null_mut(),
        flags: 0,
    };
    // SAFETY: §§3.1-3.4 and 5.10. The buffers have the sizes and alignment
    // the descriptor asks for, the parameter lists are null-terminated, the
    // node mapping stays within `solve`, and `eval` logs through no handle it
    // reads.
    unsafe {
        raw.setup_model.unwrap()(null_mut(), model, &mut supplied, &mut result);
        assert_eq!((result.flags, result.num_errors), (0, 0));
        raw.setup_instance.unwrap()(
            null_mut(),
            inst,
            model,
            300.15,
            raw.num_terminals,
            &mut supplied,
            &mut result,
        );
        assert_eq!((result.flags, result.num_errors), (0, 0));
        let mapping = inst
            .cast::<u8>()
            .add(raw.node_mapping_offset as usize)
            .cast::<u32>();
        mapping.write(0);
        mapping.add(1).write(1);
        calls
            .iter()
            .map(|&(flags, scale)| {
                info.flags = flags;
                info.paras = if let Some(scale) = scale {
                    supplied.vals.write(scale);
                    supplied
                } else {
                    empty
                };
                let returned = raw.eval.unwrap()(null_mut(), inst, model, &mut info);
                let value = raw.access.unwrap()(inst, model, raw.num_params, access_flag::INSTANCE);
                (returned, value.cast::<f64>().read())
            })
            .collect()
    }
}

/// A parameter only an output variable reads is asked for by the evaluation
/// that computes it; one a residual reads is asked for by every one.
#[test]
fn a_simulation_parameter_of_an_output_alone_is_checked_under_calc_op() {
    let others = calc::RESIST_RESIDUAL;
    for (statements, shared) in [
        ("x = $simparam(\"meter_scale\"); I(p,n) <+ V(p,n);", false),
        (
            "x = $simparam(\"meter_scale\"); I(p,n) <+ x * V(p,n);",
            true,
        ),
    ] {
        let text = module("(* desc=\"report\" *) real x;", statements);
        let (_scratch, library) = compiled("dut", &text);
        let descriptor = library.descriptor(0).unwrap();
        let fatal = eval_ret::FATAL;
        let expected = if shared { fatal } else { 0 };
        assert_eq!(
            eval_meter_scale(descriptor, 1.0, &[(others, None)]),
            [(expected, 0.0)],
            "{statements}"
        );
        assert_eq!(
            eval_meter_scale(descriptor, 1.0, &[(others | calc::OP, None)])[0].0,
            fatal,
            "{statements}"
        );
    }
}

/// A read with a default asks for nothing, though the same parameter is read
/// without one elsewhere: by `analog initial`, which only setup runs.
#[test]
fn a_defaulted_read_does_not_require_a_parameter_that_setup_requires() {
    let text = module(
        "real gain; (* desc=\"meter\" *) real report; \
         analog initial gain = $simparam(\"meter_scale\");",
        "I(p,n) <+ gain * V(p,n); report = $simparam(\"meter_scale\", 7.0);",
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    let residual = calc::RESIST_RESIDUAL;
    assert_eq!(
        eval_meter_scale(
            descriptor,
            1.0,
            &[
                (residual, None),
                (residual | calc::OP, None),
                (residual, None)
            ]
        ),
        [(0, 0.0), (0, 7.0), (0, 7.0)]
    );
}

#[test]
fn only_the_selected_output_arm_requires_its_simulation_parameter() {
    let text = module(
        r#"(* desc="reported scale" *) real report;"#,
        r#"if (V(p,n) < 0.0) report = $simparam("meter_scale");
           else report = $simparam("meter_scale", 7.0);
           I(p,n) <+ V(p,n);"#,
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    let residual = calc::RESIST_RESIDUAL;
    let op = residual | calc::OP;
    let calls = [(residual, None), (op, None), (op, Some(2.0))];
    assert_eq!(
        eval_meter_scale(descriptor, 1.0, &calls),
        [(0, 0.0), (0, 7.0), (0, 2.0)]
    );
    let negative = eval_meter_scale(descriptor, -1.0, &calls);
    assert_eq!(negative[0], (0, 0.0));
    assert_eq!(negative[1].0, eval_ret::FATAL);
    assert!(negative[1].1.is_nan());
    assert_eq!(negative[2], (eval_ret::FATAL, 2.0));
}

extern "C" {
    fn feclearexcept(excepts: i32) -> i32;
    fn fetestexcept(excepts: i32) -> i32;
}

/// `FE_INVALID` of `<fenv.h>`: bit 0 on both x86-64 and AArch64.
const FE_INVALID: i32 = 1;

/// The two output values at `bias`, and whether computing them raised the
/// invalid-operation exception.
fn outputs_and_invalid(descriptor: Descriptor<'_>, bias: f64) -> ([f64; 2], bool) {
    let mut device = Device::setup(descriptor, 300.15, &[], &[]).unwrap();
    // SAFETY: C11 7.6.2 allows both calls; they touch this thread's
    // floating-point status flags alone.
    unsafe { feclearexcept(FE_INVALID) };
    let mut point = device.evaluate(&[bias, 0.0]).unwrap();
    // SAFETY: as above.
    let invalid = unsafe { fetestexcept(FE_INVALID) } != 0;
    let values = [point.opvar("a").unwrap(), point.opvar("b").unwrap()];
    (values, invalid)
}

#[test]
fn a_shared_expression_is_computed_only_where_a_reader_selects_it() {
    let text = module(
        r#"(* units="V" *) real a, b;"#,
        "if (V(p,n) > 0.0) a = sqrt(V(p,n));
         if (V(p,n) > 1.0) b = sqrt(V(p,n));
         I(p,n) <+ V(p,n);",
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    for (bias, expected) in [(-1.0, [0.0, 0.0]), (0.25, [0.5, 0.0]), (4.0, [2.0, 2.0])] {
        assert_eq!(
            outputs_and_invalid(descriptor, bias),
            (expected, false),
            "at {bias}"
        );
    }
}

/// Each square root is read in the condition that selects the other, under
/// different outer conditions, so neither can be written first in
/// straight-line code.
#[test]
fn shared_expressions_that_select_one_another_are_computed_on_demand() {
    let text = module(
        r#"(* units="V" *) real a, b;"#,
        "if (V(p,n) > 0.0) begin
             if (V(p,n) < 2.0) if (sqrt(2.0 - V(p,n)) > 0.5) a = sqrt(V(p,n));
             if (V(p,n) < 1.5) if (sqrt(V(p,n)) > 0.5) b = sqrt(2.0 - V(p,n));
         end
         I(p,n) <+ V(p,n);",
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    for bias in [-1.0_f64, 0.04, 1.0, 1.6, 1.9, 3.0] {
        let (low, high) = (bias.max(0.0).sqrt(), (2.0 - bias).max(0.0).sqrt());
        let a = if bias < 2.0 && high > 0.5 { low } else { 0.0 };
        let b = if bias < 1.5 && low > 0.5 { high } else { 0.0 };
        assert_eq!(
            outputs_and_invalid(descriptor, bias),
            ([a, b], false),
            "at {bias}"
        );
    }
}

#[test]
fn a_shared_expression_requires_its_parameter_when_either_user_selects_it() {
    let text = module(
        r#"(* desc="reported scale" *) real report;"#,
        r#"report = (V(p,n) < -1.0 ? 2.0 * $simparam("meter_scale") : 3.0)
                  + (V(p,n) >  1.0 ? 2.0 * $simparam("meter_scale") : 4.0);
           I(p,n) <+ V(p,n);"#,
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    let calls = [(calc::OP, None)];
    assert_eq!(eval_meter_scale(descriptor, 0.0, &calls), [(0, 7.0)]);
    for bias in [-2.0, 2.0] {
        assert_eq!(
            eval_meter_scale(descriptor, bias, &calls)[0].0,
            eval_ret::FATAL
        );
    }
}

#[test]
fn a_defaulted_output_can_share_a_parameter_with_a_guarded_step_bound() {
    let text = module(
        r#"(* desc="reported scale" *) real report;"#,
        r#"report = $simparam("meter_scale", 7.0);
           if (V(p,n) < 0.0) $bound_step($simparam("meter_scale"));
           I(p,n) <+ V(p,n);"#,
    );
    let (_scratch, library) = compiled("dut", &text);
    let descriptor = library.descriptor(0).unwrap();
    let tran = calc::OP | calc::ANALYSIS_TRAN;
    assert_eq!(
        eval_meter_scale(descriptor, 1.0, &[(tran, None)]),
        [(0, 7.0)]
    );
    assert_eq!(
        eval_meter_scale(
            descriptor,
            -1.0,
            &[(calc::OP, None), (tran, Some(2.0)), (tran, None)]
        ),
        [(0, 7.0), (0, 2.0), (eval_ret::FATAL, 7.0)]
    );
}

#[test]
fn a_module_without_output_variables_has_none_and_the_same_library_text() {
    let body = "x = 2.0 * V(p,n); I(p,n) <+ x + ddt(V(p,n));";
    let source = |declarations| {
        codegen::c_source_text("dut.va", &module(declarations, body), &Options::default()).unwrap()
    };
    // An attribute other than `desc` and `units` changes nothing.
    let plain = source("real x;");
    assert_eq!(plain, source("(* op=\"yes\" *) real x;"));
    assert!(!plain.contains("in->op_") && !plain.contains("OSDI_PARAM_KIND_OPVAR |"));
}
