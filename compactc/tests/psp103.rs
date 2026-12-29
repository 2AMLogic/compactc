//! PSP103 compiled by compactc against the same source compiled by OpenVAF,
//! on the four quasi-static IHP SG13G2 transistors.
//!
//! Ignored by default: it needs files that are not in this repository. Run it
//! with `scripts/psp103-compare.sh`, which fetches and verifies them and sets
//! `PSP103_WORK`, `PSP103_PDK`, `OPENVAF_BIN` and `NGSPICE_BIN`. The matrix,
//! limits and a recorded run are in `docs/psp103-verification.md`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use compactc_harness::{AcScale, Analysis, Deck, Harness, Ngspice};

#[path = "common/psp103_compare.rs"]
mod compare;
use compare::*;

/// Celsius.
const TEMPERATURES: [f64; 3] = [-40.0, 27.0, 125.0];

struct Device {
    name: &'static str,
    high_voltage: bool,
    pmos: bool,
    /// `(W, L)` in µm, inside the range the PDK parameter files state.
    sizes: [(f64, f64); 3],
}

impl Device {
    fn supply(&self) -> f64 {
        if self.high_voltage {
            3.3
        } else {
            1.2
        }
    }
}

const DEVICES: [Device; 4] = [
    Device {
        name: "sg13_lv_nmos",
        high_voltage: false,
        pmos: false,
        sizes: [(0.15, 0.13), (1.0, 0.13), (10.0, 10.0)],
    },
    Device {
        name: "sg13_lv_pmos",
        high_voltage: false,
        pmos: true,
        sizes: [(0.15, 0.13), (1.0, 0.13), (10.0, 10.0)],
    },
    Device {
        name: "sg13_hv_nmos",
        high_voltage: true,
        pmos: false,
        sizes: [(0.3, 0.45), (1.0, 0.45), (10.0, 10.0)],
    },
    Device {
        name: "sg13_hv_pmos",
        high_voltage: true,
        pmos: true,
        sizes: [(0.3, 0.4), (1.0, 0.4), (10.0, 10.0)],
    },
];

impl Run {
    /// DC transfer and output sweeps, AC terminal currents and noise of one
    /// device. The source is grounded; a PMOS takes negated voltages.
    fn single_device(&mut self, device: &Device, (w, l): (f64, f64), temperature: f64) {
        let sign = if device.pmos { -1.0 } else { 1.0 };
        let vdd = device.supply();
        let signed = |v: f64| if v == 0.0 { 0.0 } else { sign * v };
        let id = format!("{} W={w}u L={l}u T={temperature}C", device.name);
        let instance = format!("X1 d g s b {} w={w}u l={l}u", device.name);
        let circuit = |run: &Self, vd: f64, vg: f64, vb: f64, ac: &str| {
            let mut body = run.header(temperature, STATIC_OPTIONS);
            let excite = |node: &str| if ac == node { " ac 1" } else { "" };
            body.push(format!("VD d 0 dc {}{}", signed(vd), excite("d")));
            body.push(format!("VG g 0 dc {}{}", signed(vg), excite("g")));
            body.push("VS s 0 dc 0".to_owned());
            body.push(format!("VB b 0 dc {}", signed(vb)));
            body.push(instance.clone());
            body
        };
        let sweep = |source: &str| Analysis::Dc {
            source: source.to_owned(),
            start: 0.0,
            stop: signed(vdd),
            step: signed(vdd / 24.0),
        };
        let dc = ["i(vd)", "i(vg)", "i(vs)", "i(vb)"].map(|v| (v, DC_CURRENT));
        // Reverse body bias: half the supply.
        let reverse = -vdd / 2.0;

        for vd in [0.05, vdd] {
            for vb in [0.0, reverse] {
                let case = format!("{id} transfer Vd={} Vb={}", signed(vd), signed(vb));
                let body = circuit(self, vd, 0.0, vb, "");
                self.case("dc", &case, &sweep("VG"), &body, &dc);
            }
        }
        for vg in [vdd / 2.0, vdd] {
            let case = format!("{id} output Vg={} Vb=0", signed(vg));
            let body = circuit(self, 0.0, vg, 0.0, "");
            self.case("dc", &case, &sweep("VD"), &body, &dc);
        }

        let ac = Analysis::Ac {
            scale: AcScale::Dec,
            points: 3,
            start: 1.0e3,
            stop: 1.0e10,
        };
        let currents = ["i(vd)", "i(vg)", "i(vs)", "i(vb)"].map(|v| (v, AC_CURRENT));
        for (vd, vg, vb) in [(vdd, vdd, 0.0), (0.05, vdd / 2.0, 0.0), (vdd, vdd, reverse)] {
            for node in ["g", "d"] {
                let case = format!(
                    "{id} ac on {node} Vd={} Vg={} Vb={}",
                    signed(vd),
                    signed(vg),
                    signed(vb)
                );
                let body = circuit(self, vd, vg, vb, node);
                self.case("ac", &case, &ac, &body, &currents);
            }
        }

        let noise = Analysis::Noise {
            output: "v(out)".to_owned(),
            source: "VG".to_owned(),
            scale: AcScale::Dec,
            points: 5,
            start: 1.0,
            stop: 1.0e9,
        };
        for (vd, vg) in [(vdd, vdd), (vdd / 2.0, vdd / 3.0)] {
            let case = format!("{id} noise Vd={} Vg={} Vb=0", signed(vd), signed(vg));
            let mut body = circuit(self, vd, vg, 0.0, "g");
            // v(out) is the drain supply current through 1 ohm, noiselessly.
            body.push("H1 out 0 VD 1".to_owned());
            self.case(
                "noise",
                &case,
                &noise,
                &body,
                &[
                    ("onoise_spectrum", OUTPUT_NOISE),
                    ("inoise_spectrum", INPUT_NOISE),
                ],
            );
        }
    }

    /// An inverter of the NMOS and PMOS of one voltage family at their
    /// `index`th sizes, driven by one pulse.
    fn inverter(&mut self, nmos: &Device, pmos: &Device, index: usize, temperature: f64) {
        let vdd = nmos.supply();
        let (wn, ln) = nmos.sizes[index];
        let (wp, lp) = pmos.sizes[index];
        // The delay grows with L squared, so the long devices need a longer
        // window. 800 steps in each.
        let step = match (nmos.high_voltage, index) {
            (false, 2) => 2.0e-10,
            (false, _) => 5.0e-12,
            (true, 2) => 1.0e-9,
            (true, _) => 1.0e-11,
        };
        let stop = step * 800.0;
        let case = format!(
            "inverter {} W={wn}u L={ln}u / {} W={wp}u L={lp}u T={temperature}C Vdd={vdd}",
            nmos.name, pmos.name
        );
        let mut body = self.header(temperature, TRAN_OPTIONS);
        body.push(format!("VDD vdd 0 {vdd}"));
        body.push(format!(
            "VIN in 0 pulse(0 {vdd} {} {} {} {})",
            stop * 0.1,
            step * 20.0,
            step * 20.0,
            stop * 0.4
        ));
        body.push(format!("XN out in 0 0 {} w={wn}u l={ln}u", nmos.name));
        body.push(format!("XP out in vdd vdd {} w={wp}u l={lp}u", pmos.name));
        body.push("CL out 0 1f".to_owned());
        self.case(
            "tran",
            &case,
            &Analysis::Tran { step, stop },
            &body,
            &[
                ("v(in)", TRAN_VOLTAGE),
                ("v(out)", TRAN_VOLTAGE),
                ("i(vdd)", TRAN_CURRENT),
            ],
        );
    }
}

#[test]
#[ignore = "needs the pinned PDK, OpenVAF and ngspice: run scripts/psp103-compare.sh"]
fn psp103_compactc_matches_openvaf() {
    let work = required("PSP103_WORK");
    let openvaf = required("OPENVAF_BIN");
    let ngspice = required("NGSPICE_BIN");
    let pdk = required("PSP103_PDK");
    let source = pdk.join("verilog-a/psp103/psp103.va");
    let cc = c_compiler();
    let (libraries, compile) = compile_both(&work, "psp103", &source, &openvaf, &cc);

    let mut run = Run {
        harness: Harness::new(Ngspice::new(&ngspice))
            .timeout(Duration::from_secs(120))
            .strict_dc(),
        libraries,
        models: pdk.join("ngspice/models"),
        quantities: BTreeMap::new(),
        times: BTreeMap::new(),
        failures: Vec::new(),
    };

    // Each library must load and give all four devices before the matrix
    // starts; the harness reports a failed `pre_osdi` as an error.
    for (side, library) in run.libraries.clone().into_iter().enumerate() {
        for device in &DEVICES {
            let case = format!("{} load check for {}", SIDES[side], device.name);
            let mut deck = Deck::new(&case).pre_osdi(&library);
            for line in run.header(27.0, STATIC_OPTIONS) {
                deck = deck.line(line);
            }
            let (w, l) = device.sizes[1];
            let deck = deck
                .line("VD d 0 0.1")
                .line(format!("X1 d d 0 0 {} w={w}u l={l}u", device.name))
                .saves(["i(vd)"]);
            if let Err(err) = run.harness.run(&deck, &Analysis::Op) {
                run.fail(&case, err.to_string());
            }
        }
    }

    if run.failures.is_empty() {
        for device in &DEVICES {
            for size in device.sizes {
                for temperature in TEMPERATURES {
                    run.single_device(device, size, temperature);
                }
            }
            eprintln!("done: {}", device.name);
        }
        for family in DEVICES.chunks(2) {
            for index in 0..3 {
                for temperature in TEMPERATURES {
                    run.inverter(&family[0], &family[1], index, temperature);
                }
            }
        }
    }

    let compiled: Vec<_> = (0..2)
        .map(|side| Compiled {
            label: SIDES[side].to_owned(),
            library: run.libraries[side].clone(),
            time: compile[side],
        })
        .collect();
    report(
        &work,
        &ReportNames {
            stem: "report",
            schema: "compactc.psp103-compare.v2",
        },
        &run,
        &identities(&openvaf, &ngspice, &cc),
        &compiled,
        ("", ""),
    );

    assert!(
        run.failures.is_empty(),
        "{} failures; see {}",
        run.failures.len(),
        work.join("report.json").display()
    );
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use compactc_harness::RawData;

    use super::*;

    fn noise_plot(frequencies: &[f64]) -> RawData {
        let mut raw = format!(
            "Title: Noise grid probe\nPlotname: Noise Spectral Density Curves\nFlags: real\n\
             No. Variables: 2\nNo. Points: {}\nVariables:\n\
             \t0\tfrequency\tfrequency\n\t1\tonoise_spectrum\tvoltage-density\nValues:\n",
            frequencies.len()
        );
        for (index, frequency) in frequencies.iter().enumerate() {
            let _ = writeln!(raw, "{index}\t{frequency:e}\n\t1e-12");
        }
        RawData::parse(raw.as_bytes()).unwrap()
    }

    #[test]
    fn noise_frequency_alignment_is_local_even_on_a_wide_log_sweep() {
        let expected: Vec<_> = (0..=45).map(|i| 10f64.powf(f64::from(i) / 5.0)).collect();
        assert!(samples(&noise_plot(&expected), "onoise_spectrum", &expected).is_ok());

        let mut actual = expected.clone();
        for frequency in [0.98, 1.02] {
            actual[0] = frequency;
            let error = samples(&noise_plot(&actual), "onoise_spectrum", &expected).unwrap_err();
            assert!(error.contains("point 0"), "{error}");
        }
    }

    #[test]
    fn grid_refuses_an_analysis_on_the_simulator_time_steps() {
        let analysis = Analysis::TranUic {
            step: 1e-9,
            stop: 1e-6,
        };
        assert!(grid(&analysis).unwrap_err().contains("fixed grid"));
    }

    #[test]
    fn json_keeps_failed_cases_beyond_the_markdown_limit() {
        let mut run = Run {
            harness: Harness::new(Ngspice::new("unused")),
            libraries: [PathBuf::new(), PathBuf::new()],
            models: PathBuf::new(),
            quantities: BTreeMap::new(),
            times: BTreeMap::new(),
            failures: Vec::new(),
        };
        for index in 0..MAX_REPORTED {
            run.fail(&format!("device {index}"), "above limit".to_owned());
        }
        run.fail("late simulator case", "simulation timed out".to_owned());

        let mut md = String::new();
        let mut js = String::new();
        append_failures(&mut md, &mut js, &run.failures);
        assert_eq!(
            md.lines().filter(|line| line.starts_with("- ")).count(),
            MAX_REPORTED
        );
        assert!(!md.contains("late simulator case"));
        assert!(md.contains("See report.json"));
        assert!(js.contains("\"failure_count\":51"));
        assert_eq!(js.matches("\"case\":").count(), MAX_REPORTED + 1);
        assert!(
            js.contains("{\"case\":\"late simulator case\",\"reason\":\"simulation timed out\"}")
        );
    }
}
