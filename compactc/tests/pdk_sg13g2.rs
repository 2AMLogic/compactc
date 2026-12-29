//! Opt-in comparison of five IHP SG13G2 models, each compiled by compactc
//! and by OpenVAF-Reloaded from the same unmodified Verilog-A and run in one
//! ngspice build: VBIC 1.3 on the PDK's `npn13G2` card, R3_CMC on `rsil`,
//! `rppd` and `rhigh`, MOSVAR on `sg13_hv_svaricap`, and the MoM capacitors
//! `cap_cmomi` and `cap_cmomf` in their own subcircuits. The PDK files are
//! fetched at a pinned revision and checked against pinned SHA-256 hashes;
//! nothing of the PDK is committed, and the normal test run skips the
//! comparison, running only the tests of its plot validation.
//!
//! ```sh
//! COMPACTC_PDK_SG13G2=1 NGSPICE_BIN=/path/to/ngspice \
//!   cargo test -p compactc --test pdk_sg13g2 -- --nocapture
//! ```
//!
//! `OPENVAF_BIN` names the reference compiler; without it the pinned
//! OpenVAF-Reloaded release archive is downloaded (Linux x86_64) and checked
//! against its hash, and `COMPACTC_OPENVAF_ARCHIVE` may name a copy of that
//! archive already on disk. `COMPACTC_PDK_CACHE` is where the inputs go,
//! `compactc/ihp-sg13g2` under `$XDG_CACHE_HOME` or `~/.cache` by default.
//! A failed download, hash, compilation, library load or simulation fails
//! the test naming the input or case. `COMPACTC_PDK_ONLY` restricts the run
//! to the cases whose name contains its value. The limits, the decks and
//! the results of a run are recorded in `docs/pdk-comparisons/ihp-sg13g2.md`.

mod common;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use common::Scratch;
use compactc::codegen;
use compactc_harness::{
    AcScale, Analysis, Deck, Error, Harness, RawData, Sample, Signal, Tolerance,
};

/// The PDK repository and the revision every input is read at.
const PDK: &str = "IHP-GmbH/IHP-Open-PDK";
const REVISION: &str = "e73adb4045731ddec21634146d536380057f6a26";
const PREFIX: &str = "ihp-sg13g2/libs.tech";

/// Every PDK file read, under `PREFIX`, with the SHA-256 of its content.
/// ngspice follows the includes of every section while it scans a corner
/// library, so the whole `ngspice/models` directory is pinned.
const FILES: &[(&str, &str)] = &[
    (
        "ngspice/models/cap_cmomf.lib",
        "410001def252a236f221442efcea6353874d1614db593db4142ea3b8a499a207",
    ),
    (
        "ngspice/models/cap_cmomi.lib",
        "ae6270ea4abf6ad409065d6d24df2a9aa5b121cba3d6facbc14d6a3ceb7b424f",
    ),
    (
        "ngspice/models/capacitors_mod.lib",
        "ff9eb4cc9fdccc0645d9db0bd37e25e9fee2a633765910a7f55ac2084c49695f",
    ),
    (
        "ngspice/models/capacitors_mod_mismatch.lib",
        "6c550362c762362e276f0ed0a4f875616ab6a9de853f1a8f6851b52676ea6f77",
    ),
    (
        "ngspice/models/capacitors_stat.lib",
        "68d2ef41174bcfae5997b355c4fd3dbe4f2b8ec4be30ff79d474052b3be1715a",
    ),
    (
        "ngspice/models/cornerCAP.lib",
        "4fc4a0f17ca2aef66ca38c2d2e7cead3307b69508d304ed073129565ec1c3e56",
    ),
    (
        "ngspice/models/cornerDIO.lib",
        "28e747e8f7437a3f539c5cc36f50c9d17c57c03ed463a4c9ee8f0a93a823fe0b",
    ),
    (
        "ngspice/models/cornerHBT.lib",
        "b907e1b9681d4ca389e511525dda0babe4193e9893d1ba07fad5751e6a08eddd",
    ),
    (
        "ngspice/models/cornerMOSCAP.lib",
        "68f3fc5450d6185cc45360662a0ca9d2640a31db3a082bc2af7ec589d2bfd807",
    ),
    (
        "ngspice/models/cornerMOShv.lib",
        "5a1f862dc304fdfe2fb9758b15d54809a688d83c3ce981dad2e8473b3e93481a",
    ),
    (
        "ngspice/models/cornerMOSlv.lib",
        "03d505847c880d233b341be115a1e5460edf4d8e9b3e8a7df791a52fa4455d67",
    ),
    (
        "ngspice/models/cornerRES.lib",
        "e0432415be26b0e530ea1acea44000c42d65904b406955464e4a7f97e95bfa2c",
    ),
    (
        "ngspice/models/diodes.lib",
        "e6211bd0318122fbeb707498ede893223c332098cbb21c441b28b9d8c365e83d",
    ),
    (
        "ngspice/models/resistors_mod.lib",
        "b79812f31c7b757013a872fe419ad8c1cea3416f77f82826ac3ba34a4506e60d",
    ),
    (
        "ngspice/models/resistors_stat.lib",
        "15b87c1af76d3a010ec28bf56f9a6f2f0c2874f95bc8f42dafba91f580380b02",
    ),
    (
        "ngspice/models/sg13g2_bondpad.lib",
        "19b3edd62d507bfaf03633b3dc3e89b4ab4d43187a309e8fc665cc5af28a0a4f",
    ),
    (
        "ngspice/models/sg13g2_dschottky_nbl1_mod.lib",
        "c3552c165acd21524043ff9a9b3938c71565722466e9568cf6b109408d5ff6da",
    ),
    (
        "ngspice/models/sg13g2_dschottky_nbl1_stat.lib",
        "730c857bbaabb0c7876eb21b9b60a6882955db388956d082615763559c61d262",
    ),
    (
        "ngspice/models/sg13g2_esd.lib",
        "4a4fb26a87f64bc6ed807f161cc7b3afaeb8d5ca7230b08ebba728e805caa925",
    ),
    (
        "ngspice/models/sg13g2_hbt_mod.lib",
        "370f15b1a125a58cc44964cc7291f7d018e7b74c6731bd332a00fab53f94503d",
    ),
    (
        "ngspice/models/sg13g2_hbt_stat.lib",
        "badafaca780a89ab2a7a2ebb4b3e04d0f482e0f52f6c6677f29c419fd99fccc2",
    ),
    (
        "ngspice/models/sg13g2_moscap_mismatch.lib",
        "347786491f820dc1b74720f543dea2ec2d84ee0c3c8bafd8bb334563bd4487da",
    ),
    (
        "ngspice/models/sg13g2_moscap_mod.lib",
        "4873c91eb09fbd167d3239683535d7cb72c6a66ff7419a08ef2817e80c4d2f8d",
    ),
    (
        "ngspice/models/sg13g2_moscap_mod_mismatch.lib",
        "a8f5c79bb5327569e6fb7fdc3c4e64995f817fbdbc00931f4e3b19151d0cf112",
    ),
    (
        "ngspice/models/sg13g2_moscap_parm.lib",
        "52e62c52e7097b3da032ba44127dd478821ee5263b065621f5cf45fc7ffc0490",
    ),
    (
        "ngspice/models/sg13g2_moscap_stat.lib",
        "38bb882ac751c3e33da6deeb55d00a7526f2057ad3baab9b4f91945361dff817",
    ),
    (
        "ngspice/models/sg13g2_moshv_mismatch.lib",
        "2e9612bdb8252c281f422511039dc9b3ea983892aec89f8ef3361592e68fed09",
    ),
    (
        "ngspice/models/sg13g2_moshv_mod.lib",
        "58ce3084c253f2d3753c3b95386e8f4b81dcadfed4f4503dce56862a556c3328",
    ),
    (
        "ngspice/models/sg13g2_moshv_mod_mismatch.lib",
        "75c30f6975aad4cfe95af7c80fcea142ab0df6c9d7667c09120c7d0c9b814801",
    ),
    (
        "ngspice/models/sg13g2_moshv_parm.lib",
        "eea5bbed39184cb1e2654ae29425a9ed6ee2f2341d6cb76c472591c75237bd35",
    ),
    (
        "ngspice/models/sg13g2_moshv_stat.lib",
        "cd30f22637e41fdbbaba506ebe0f17746b8438027e4651a7a87b241a39d68903",
    ),
    (
        "ngspice/models/sg13g2_moslv_mismatch.lib",
        "2d3251e2d42eadb0f8af152a4915fdc60a68bceb95a2d17a52f90cfb34b7e63e",
    ),
    (
        "ngspice/models/sg13g2_moslv_mod.lib",
        "84ec57080b9dd4666417f05db6f7b34c8dd3f12118929f9b308018613bece16e",
    ),
    (
        "ngspice/models/sg13g2_moslv_mod_mismatch.lib",
        "fac66b4344da4e31dece9a95c32d7af5aac7b40a60b4e029201e1904fb4e8acd",
    ),
    (
        "ngspice/models/sg13g2_moslv_parm.lib",
        "cbf10b8453a18bb70b8ad0d6e40faa0937338e699b5460947a94900db6c92a6e",
    ),
    (
        "ngspice/models/sg13g2_moslv_stat.lib",
        "8d807e0ae41be381e655bf51f0eecf72269c8eaa022a2da59a1c90b0772e229a",
    ),
    (
        "ngspice/models/sg13g2_svaricaphv_mod.lib",
        "b6ae39c7334c75c222ecdee9d6b04c9be48657e91351429aebac47d1192a9abb",
    ),
    (
        "ngspice/models/sg13g2_svaricaphv_mod_mismatch.lib",
        "064e1c751508149f2674914c1791c418195c55fff7d82236d20c2c79f49030fe",
    ),
    (
        "verilog-a/cap_cmomf/cap_cmomf.va",
        "f0f8c3c3c31a6b553c365f36ec04e6f1a5870d3ff06b6eba90ddefbc2f48cc6e",
    ),
    (
        "verilog-a/cap_cmomi/cap_cmomi.va",
        "f8618465b9aa74d596983ded0e10780a9bccba3103b3a2daf58a44243ab5c210",
    ),
    (
        "verilog-a/mosvar/discipline.h",
        "c57d71f2da4fe1dcd8212259cdfed8d5ec9846db93b9cc83ab3f5ca64cfda330",
    ),
    (
        "verilog-a/mosvar/macrosAndDefines_cmc.va",
        "dda168152714f25ec1c92f75166f22627ff568a3aebe73581c95cef3caaf655a",
    ),
    (
        "verilog-a/mosvar/mosvar.va",
        "146eec0c2a9c3c437c53109f8ec42af68f75bd9d341e79797d2feda0340a19f6",
    ),
    (
        "verilog-a/mosvar/mosvarpspMacros.va",
        "c981ee834d00424c43fef2638b6e924d412f29115d2c8f40f8854efafe154cf5",
    ),
    (
        "verilog-a/r3_cmc/r3_cmc.va",
        "398746f45048a9e075913e85a982258b929c9042257339bf1fc47d7e25303551",
    ),
    (
        "verilog-a/r3_cmc/r3_cmc_macros.include",
        "66e1bf0b43495a9c17454a1ac203171db5488edc7e19563f4f645389ba7eebb4",
    ),
    (
        "verilog-a/vbic_1p3/cmcGeneralMacrosAndDefines.va",
        "b920ece34e29e4df75fa164dd65a551f47d007e26fd8da46892e20a40db26db0",
    ),
    (
        "verilog-a/vbic_1p3/cmcStandardModelMacros.va",
        "878a04c899234ea0075f1875048ba0c59292f8a5f1bb698f1ef2f637e5b6c72f",
    ),
    (
        "verilog-a/vbic_1p3/vbic_1p3.va",
        "93f2e9a73e74e89a30445fa43e11e34351c51c5e6898e0e8e3efb4bd25f96121",
    ),
];

/// The pinned reference compiler: the OpenVAF-Reloaded release, its Linux
/// x86_64 archive and the SHA-256 of the archive.
const OPENVAF_VERSION: &str = "v24.0.2mob";
const OPENVAF_ARCHIVE: &str = "openvaf-r-v24.0.2mob-linux-x86_64.tar.gz";
const OPENVAF_SHA256: &str = "b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110";

/// The limit on a terminal current in A, in DC and transient and in each
/// part of an AC current: 1e-6 relative, and the `abstol` of the decks,
/// 1e-15 A.
const CURRENT: Tolerance = Tolerance::new(1e-15, 1e-6);

/// The limit on a terminal current of a zero-resistance deck, in A: 1e-6
/// relative and 1e-11. The model clamps a zero parasitic resistance at
/// 1 mOhm, and a current through 1e3 S picks up the resolution of the node
/// voltages, about 1e-15 V, as 1e-12 A; the floor is ten times that.
const CURRENT_ZERO: Tolerance = Tolerance::new(1e-11, 1e-6);

/// The limit on a node voltage in V and on the thermal node in K: 1e-6
/// relative and the `vntol` of the decks, 1e-12 V.
const VOLTAGE: Tolerance = Tolerance::new(1e-12, 1e-6);

/// The limit on a noise spectrum in V over the square root of hertz: 1e-6
/// relative and 1e-16, far below the smallest spectrum compared.
const NOISE: Tolerance = Tolerance::new(1e-16, 1e-6);

/// The limit on a derived quantity, the current gain, the transit frequency
/// in Hz and the capacitance in F: 1e-6 relative alone.
const DERIVED: Tolerance = Tolerance::new(0.0, 1e-6);

/// The ambient temperatures of the matrix, in °C: the ends of the range
/// the PDK card is valid for and its nominal temperature.
const TEMPERATURES: [f64; 3] = [-40.0, 27.0, 125.0];

/// The three resistor sizes, width and length in m: the default of the
/// PDK subcircuits, and two longer and wider ones.
const SIZES: [(f64, f64); 3] = [(0.5e-6, 0.5e-6), (1.0e-6, 2.0e-6), (2.0e-6, 10.0e-6)];

/// The gate voltages of the varactor sweep, in V, over the 3.3 V supply
/// range of the PDK device and below it.
const VARACTOR_VOLTAGES: [f64; 15] = [
    -0.5, -0.25, 0.0, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 2.75, 3.0,
];

/// The solver settings of every DC, AC and noise deck.
const DC_OPTIONS: &str = ".option reltol=1e-9 abstol=1e-15 vntol=1e-12";

/// The solver settings of every transient deck.
const TRAN_OPTIONS: &str = ".option reltol=1e-8 abstol=1e-15 vntol=1e-12";

/// The solver settings of the MoM capacitor transient decks, whose output
/// step, 0.5 ps, is also ngspice's largest internal step. The error control
/// is loose enough that this limit, not the estimate of the truncation
/// error, sets the steps: both libraries then solve on one time grid. At
/// `reltol=1e-8` the estimate is made of rounding noise at some settings,
/// the two grids part, and currents differ by up to about 1e-8 A.
const MOM_TRAN_OPTIONS: &str = ".option reltol=1e-5 abstol=1e-15 vntol=1e-12";

/// The geometry and metal stack of the MoM capacitor cases, and the feed
/// that `cap_cmomi` has in addition.
const MOM_SIZES: [(&str, &str); 4] = [
    ("w=5u l=5u mmin=1 mmax=5", "double"),
    ("w=30u l=30u mmin=1 mmax=5", "double"),
    ("w=10u l=60u mmin=3 mmax=5", "double"),
    ("w=20u l=10u mmin=2 mmax=3", "same"),
];

/// The neighbouring frequencies of the AC grid, in Hz, between which the
/// imaginary part of the driven-port current of `cap_cmomi` changes sign, at
/// the geometries of [`MOM_SIZES`] that resonate below 100 GHz.
const MOM_RESONANCES: [(&str, f64, f64); 2] = [
    ("w=30u l=30u mmin=1 mmax=5", 4.216965e10, 4.466836e10),
    ("w=10u l=60u mmin=3 mmax=5", 3.758374e10, 3.981072e10),
];

/// Why the as-compiled decks are excused off nominal temperature and with
/// self-heating: compactc's default build evaluates `TESTGIVEN` to 1, so
/// the parasitic resistances lose the temperature dependence the card's
/// `xrc` and `xrb` give them (#147). The aligned decks set the override
/// exponents to those values, which removes the cause, and are held to the
/// limits everywhere.
const VARIANT_CAUSE: &str =
    "compactc's default build takes the TESTGIVEN branches of the CMC macros";

#[test]
fn the_sg13g2_models_match_openvaf_in_ngspice() {
    if std::env::var_os("COMPACTC_PDK_SG13G2").is_none() {
        eprintln!("skipping: set COMPACTC_PDK_SG13G2=1 to fetch the IHP SG13G2 inputs and compare");
        return;
    }
    let cache = cache_dir();
    let pdk = fetch_pdk(&cache);
    let (openvaf, openvaf_source) = openvaf(&cache);
    let harness = Harness::from_env()
        .expect("NGSPICE_BIN names an ngspice binary")
        .expect("the comparison needs an ngspice binary: set NGSPICE_BIN");
    let scratch = Scratch::new("pdk-sg13g2");
    let mut report = Report::new(&ngspice_version(harness.ngspice().path()), &openvaf_source);

    let built = build(&pdk, &openvaf, scratch.path(), &mut report);
    for (module, pair) in [
        ("vbic13_4t", &built[0]),
        ("vbic13_5t", &built[1]),
        ("r3_cmc", &built[2]),
        ("mosvar", &built[3]),
        ("cap_cmomi", &built[4]),
        ("cap_cmomf", &built[5]),
    ] {
        check_load(&harness, module, pair, &mut report);
    }

    let hbt_card = read(&pdk.join("ngspice/models/sg13g2_hbt_mod.lib"));
    let corner = read(&pdk.join("ngspice/models/cornerHBT.lib"));
    let params = scratch.write("hbt_typ_params.lib", &section_params(&corner, "hbt_typ"));
    let (xrc, xrb) = card_exponents(&hbt_card);
    let context = HbtContext {
        variants: adapt_variants(&hbt_card, &xrc, &xrb, scratch.path()),
        params: params.clone(),
    };

    let mut cases = Vec::new();
    hbt_cases(&mut cases, &context, &built[0]);
    five_terminal_cases(&mut cases, &context, &built[1]);
    resistor_cases(&mut cases, &pdk, &built[2]);
    varactor_cases(&mut cases, &pdk, &built[3]);
    mom_cases(&mut cases, &pdk, "cmomi", &built[4]);
    mom_cases(&mut cases, &pdk, "cmomf", &built[5]);
    report.decks(&cases);

    let only = std::env::var("COMPACTC_PDK_ONLY").ok();
    let started = Instant::now();
    let mut failures = Vec::new();
    let mut excused = 0;
    let mut skipped = 0;
    for case in &cases {
        if only.as_ref().is_some_and(|only| !case.name.contains(only)) {
            skipped += 1;
            continue;
        }
        match run_case(&harness, case) {
            Ok(outcome) => {
                report.case(&outcome);
                if outcome.excused {
                    excused += 1;
                }
                failures.extend(outcome.failures);
            }
            Err(err) => {
                let failure = format!("case {}: {err}", case.name);
                report.detail(&failure);
                failures.push(failure);
            }
        }
    }
    report.finished(cases.len() - skipped, excused, started.elapsed(), &failures);
    assert!(
        failures.is_empty(),
        "{} case(s) above the limits:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// One library as the report records it.
struct Built<'a> {
    time: Duration,
    size: u64,
    hash: &'a str,
}

/// Both libraries of one source, as the report records them.
struct BuildRecord<'a> {
    name: &'a str,
    modules: &'a [String],
    ours: Built<'a>,
    theirs: Built<'a>,
}

/// A library pair: one source built by each compiler.
struct Pair {
    compactc: PathBuf,
    openvaf: PathBuf,
}

/// One case: the deck for a library, its analysis, the quantities derived
/// from its plot, and the filed cause that excuses it, if any.
struct Case {
    name: String,
    compactc: PathBuf,
    openvaf: PathBuf,
    deck: Rc<dyn Fn(&Path) -> Deck>,
    analysis: Analysis,
    derived: Vec<Derived>,
    excused: Option<&'static str>,
    /// Whether the deck sets the parasitic resistances to zero, which
    /// moves the current floor to [`CURRENT_ZERO`].
    zero_resistors: bool,
    /// What the driven-port current of an AC case must show on both sides.
    shape: Option<Shape>,
}

/// A property of `i(v1)` over frequency, required of each library by
/// itself. The source current is the port current negated, so a negative
/// imaginary part is capacitive.
#[derive(Clone, Copy)]
enum Shape {
    /// Capacitive at every frequency.
    Capacitive,
    /// Capacitive at the grid point `below` and inductive at the grid point
    /// `above`, in Hz.
    Resonance { below: f64, above: f64 },
}

/// A quantity computed from a plot rather than read from it.
#[derive(Clone, Copy)]
enum Derived {
    /// `|Ic| / |Ib|` where `|Ib|` is at least 1e-10 A, compared by
    /// [`compare_beta`] against the currents of both plots.
    Beta,
    /// The frequency where `|Ic / Ib|` falls through 1, by log-log
    /// interpolation between the two neighbouring points.
    TransitFrequency,
    /// `|imag I| / (2 pi f)` of the current, in F, at each frequency.
    Capacitance(&'static str),
}

impl Derived {
    fn name(self) -> &'static str {
        match self {
            Self::Beta => "beta",
            Self::TransitFrequency => "fT",
            Self::Capacitance(_) => "capacitance",
        }
    }
}

/// One compared vector.
struct VectorStat {
    name: String,
    points: usize,
    max_abs: f64,
    max_rel: f64,
    at: f64,
    reference: f64,
    mismatches: usize,
    first: String,
}

/// The outcome of one case.
struct Outcome {
    name: String,
    excused: bool,
    vectors: Vec<VectorStat>,
    failures: Vec<String>,
    /// The samples that showed the [`Shape`] of the case.
    notes: String,
}

// ---------------------------------------------------------------- inputs ---

fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("COMPACTC_PDK_CACHE") {
        return PathBuf::from(dir);
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .expect("COMPACTC_PDK_CACHE, XDG_CACHE_HOME or HOME names the cache directory");
    base.join("compactc").join("ihp-sg13g2")
}

/// The text of a netlist file; a few PDK comments hold a Latin-1 byte,
/// which is read as the replacement character.
fn read(path: &Path) -> String {
    let bytes =
        fs::read(path).unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()));
    String::from_utf8_lossy(&bytes).into_owned()
}

fn sha256(path: &Path) -> Result<String, String> {
    let output = Command::new("sha256sum")
        .arg(path)
        .output()
        .map_err(|err| format!("cannot run sha256sum on {}: {err}", path.display()))?;
    if !output.status.success() {
        return Err(format!(
            "sha256sum failed on {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned())
}

/// Makes `target` the file at `url`, downloaded unless a copy with the
/// pinned hash is there.
fn fetch(url: &str, target: &Path, expected: &str, what: &str) -> Result<(), String> {
    if target.is_file() && sha256(target).is_ok_and(|found| found == expected) {
        return Ok(());
    }
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir).map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    }
    let part = target.with_extension("part");
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", "900", "-o"])
        .arg(&part)
        .arg(url)
        .output()
        .map_err(|err| format!("cannot start curl to fetch {what}: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "fetch of {what} from {url} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let found = sha256(&part)?;
    if found != expected {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "hash of {what} ({url}) is {found}, pinned {expected}"
        ));
    }
    fs::rename(&part, target).map_err(|err| format!("cannot move {what} into place: {err}"))
}

/// Downloads every pinned file into the cache and checks its hash.
fn fetch_pdk(cache: &Path) -> PathBuf {
    let pdk = cache.join("pdk");
    for (file, hash) in FILES {
        let url = format!("https://raw.githubusercontent.com/{PDK}/{REVISION}/{PREFIX}/{file}");
        if let Err(err) = fetch(&url, &pdk.join(file), hash, file) {
            panic!("{err}");
        }
    }
    pdk
}

/// The reference compiler: `OPENVAF_BIN`, or the pinned release extracted
/// into the cache; with a description of which.
fn openvaf(cache: &Path) -> (OsString, String) {
    if let Some(bin) = std::env::var_os("OPENVAF_BIN") {
        let version = Command::new(&bin)
            .arg("--version")
            .output()
            .ok()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .unwrap_or_default();
        return (bin, format!("OPENVAF_BIN, --version prints {version:?}"));
    }
    let dir = cache.join("openvaf");
    let binary = dir
        .join(OPENVAF_ARCHIVE.trim_end_matches(".tar.gz"))
        .join("bin/openvaf-r");
    let description = format!(
        "OpenVAF-Reloaded {OPENVAF_VERSION}, archive {OPENVAF_ARCHIVE}, SHA-256 {OPENVAF_SHA256}"
    );
    if binary.is_file() {
        return (binary.into_os_string(), description);
    }
    let archive = std::env::var_os("COMPACTC_OPENVAF_ARCHIVE")
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.join(OPENVAF_ARCHIVE));
    let url = format!(
        "https://github.com/OpenVAF/OpenVAF-Reloaded/releases/download/{OPENVAF_VERSION}/{OPENVAF_ARCHIVE}"
    );
    if let Err(err) = fetch(
        &url,
        &archive,
        OPENVAF_SHA256,
        "the OpenVAF-Reloaded archive",
    ) {
        panic!("{err}");
    }
    fs::create_dir_all(&dir).expect("create the OpenVAF directory");
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&dir)
        .status()
        .expect("run tar to unpack the OpenVAF archive");
    assert!(
        status.success(),
        "tar could not unpack {}",
        archive.display()
    );
    assert!(
        binary.is_file(),
        "{} is not in the archive",
        binary.display()
    );
    (binary.into_os_string(), description)
}

fn ngspice_version(binary: &Path) -> String {
    let output = Command::new(binary)
        .arg("-v")
        .output()
        .expect("run ngspice -v");
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    text.lines()
        .map(str::trim)
        .filter(|line| line.contains("ngspice-") || line.contains("Creation"))
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>()
        .join("; ")
}

// ----------------------------------------------------------------- build ---

/// Compiles the sources with both compilers and records the wall
/// times and the library sizes.
fn build(pdk: &Path, openvaf: &OsString, scratch: &Path, report: &mut Report) -> Vec<Pair> {
    /// The name of a library, its source under `PREFIX`, and the macros it
    /// is compiled with.
    struct Source {
        name: &'static str,
        file: &'static str,
        defines: &'static [&'static str],
    }
    let sources = [
        Source {
            name: "vbic_1p3",
            file: "verilog-a/vbic_1p3/vbic_1p3.va",
            defines: &[],
        },
        Source {
            name: "vbic_1p3_5t",
            file: "verilog-a/vbic_1p3/vbic_1p3.va",
            defines: &["fiveTerminal"],
        },
        Source {
            name: "r3_cmc",
            file: "verilog-a/r3_cmc/r3_cmc.va",
            defines: &[],
        },
        Source {
            name: "mosvar",
            file: "verilog-a/mosvar/mosvar.va",
            defines: &[],
        },
        Source {
            name: "cap_cmomi",
            file: "verilog-a/cap_cmomi/cap_cmomi.va",
            defines: &[],
        },
        Source {
            name: "cap_cmomf",
            file: "verilog-a/cap_cmomf/cap_cmomf.va",
            defines: &[],
        },
    ];
    let mut pairs = Vec::new();
    for Source {
        name,
        file,
        defines,
    } in sources
    {
        let source = pdk.join(file);
        assert!(source.is_file(), "{} is missing", source.display());
        let options = codegen::Options {
            defines: defines
                .iter()
                .map(|name| ((*name).to_owned(), String::new()))
                .collect(),
            ..codegen::Options::default()
        };
        let ours = scratch.join(format!("{name}_compactc.osdi"));
        let started = Instant::now();
        let compiled = codegen::compile(&source, &ours, &options)
            .unwrap_or_else(|err| panic!("compactc cannot compile {}: {err}", source.display()));
        let ours_time = started.elapsed();
        let theirs = scratch.join(format!("{name}_openvaf.osdi"));
        let started = Instant::now();
        let mut command = Command::new(openvaf);
        command.arg("-o").arg(&theirs);
        for name in defines {
            command.arg("-D").arg(name);
        }
        command.arg(&source);
        run_compiler(&mut command, &source);
        let theirs_time = started.elapsed();
        report.build(BuildRecord {
            name,
            modules: &compiled.modules,
            ours: Built {
                time: ours_time,
                size: fs::metadata(&ours).expect("size").len(),
                hash: &sha256(&ours).expect("hash"),
            },
            theirs: Built {
                time: theirs_time,
                size: fs::metadata(&theirs).expect("size").len(),
                hash: &sha256(&theirs).expect("hash"),
            },
        });
        pairs.push(Pair {
            compactc: ours,
            openvaf: theirs,
        });
    }
    pairs
}

/// Runs the reference compiler on `source`, killing it after ten minutes.
fn run_compiler(command: &mut Command, source: &Path) {
    let started = Instant::now();
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|err| panic!("cannot start OpenVAF: {err}"));
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let mut output = String::new();
                    if let Some(mut stderr) = child.stderr.take() {
                        use std::io::Read;
                        let _ = stderr.read_to_string(&mut output);
                    }
                    panic!(
                        "OpenVAF cannot compile {}: {status}\n{output}",
                        source.display()
                    );
                }
                return;
            }
            Ok(None) => {
                if started.elapsed() > Duration::from_secs(600) {
                    let _ = child.kill();
                    panic!(
                        "OpenVAF did not finish {} within ten minutes",
                        source.display()
                    );
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => panic!("cannot wait for OpenVAF: {err}"),
        }
    }
}

/// Instantiates each module of each library in a deck of its own, so a
/// library ngspice refuses is named before any case runs.
fn check_load(harness: &Harness, module: &str, pair: &Pair, report: &mut Report) {
    let terminals = match module {
        "vbic13_4t" | "r3_cmc" => 4,
        "vbic13_5t" => 5,
        "mosvar" | "cap_cmomi" => 3,
        "cap_cmomf" => 2,
        _ => unreachable!(),
    };
    let nodes = (0..terminals)
        .map(|node| format!("n{node}"))
        .collect::<Vec<_>>()
        .join(" ");
    for (side, library) in [("compactc", &pair.compactc), ("openvaf", &pair.openvaf)] {
        let mut deck = Deck::new(format!("load {module}")).pre_osdi(library);
        for node in 0..terminals {
            deck = deck.line(format!("V{node} n{node} 0 0"));
        }
        let deck = deck
            .line(format!(".model probe {module}"))
            .line(format!("N1 {nodes} probe"))
            .saves(["v(n0)"]);
        harness.run(&deck, &Analysis::Op).unwrap_or_else(|err| {
            panic!(
                "{module} {side} library {} did not load: {err}",
                library.display()
            )
        });
        report.loaded(module, side, library);
    }
}

// ------------------------------------------------------------- HBT decks ---

/// The files the HBT decks include: the adapted subcircuits and the
/// parameters of the corner section.
#[derive(Clone)]
struct HbtContext {
    variants: Vec<HbtVariant>,
    params: PathBuf,
}

/// One adapted copy of the PDK subcircuit.
#[derive(Clone)]
struct HbtVariant {
    name: &'static str,
    file: PathBuf,
    subckt: &'static str,
}

/// The settings of the four-terminal HBT cases.
#[derive(Clone, Copy)]
struct Vbic {
    /// Whether the override exponents are set so that both builds take the
    /// same temperature mapping of the parasitic resistances.
    aligned: bool,
    temperature: f64,
    /// The PDK's self-heating switch, 0 or 1.
    selft: u8,
    /// Whether the parasitic resistances are set to zero.
    zero: bool,
    /// The PDK's excess-phase switch, 0 or 1.
    nqs: u8,
}

impl Vbic {
    fn variant(&self) -> &'static str {
        match (self.aligned, self.zero) {
            (false, false) => "4t",
            (false, true) => "4t_zero",
            (true, false) => "4t_aligned",
            (true, true) => "4t_zero_aligned",
        }
    }

    fn tag(&self) -> String {
        format!(
            "aligned={} temp={} selft={} resistors={} nqs={}",
            usize::from(self.aligned),
            self.temperature,
            self.selft,
            if self.zero { "zero" } else { "pdk" },
            self.nqs
        )
    }

    /// The filed cause when the as-compiled decks are off the nominal
    /// temperature or self-heating, and none otherwise.
    fn excused(&self) -> Option<&'static str> {
        (!self.aligned && (self.temperature != 27.0 || self.selft == 1)).then_some(VARIANT_CAUSE)
    }

    /// The lines every HBT deck shares up to the device, which ends at the
    /// substrate node `bn` and is driven through `bi` by the base source.
    fn common(&self, library: &Path, context: &HbtContext) -> Deck {
        let variant = context
            .variants
            .iter()
            .find(|variant| variant.name == self.variant())
            .expect("the variant");
        Deck::new(format!("hbt {}", self.tag()))
            .pre_osdi(library)
            .line(format!(".option temp={}", self.temperature))
            .line(".param temper=27")
            .line(format!(".include {}", context.params.display()))
            .line(format!(".include {}", variant.file.display()))
    }

    /// The device with its base on `base`: the base source `b` itself, or
    /// `bi` behind the base resistor of the transient decks.
    fn instance(&self, context: &HbtContext, base: &str) -> String {
        let variant = context
            .variants
            .iter()
            .find(|variant| variant.name == self.variant())
            .expect("the variant");
        format!(
            "Xq c {base} e bn {} Nx=1 selft={} sw_nqs={}",
            variant.subckt, self.selft, self.nqs
        )
    }
}

/// Writes the adapted subcircuits of the four-terminal device and of the
/// five-terminal one. The zero-resistance decks zero the emitter, the
/// extrinsic collector and base and the substrate resistances, which the
/// model clamps at 1 mOhm. `rbp`, `rbi` and `rci` stay at their PDK values:
/// at zero, ngspice finds no operating point for one library or the other
/// over part of the Gummel and output sweeps (it reports a singular matrix
/// and stops), and with the zero resistances neither library has one for
/// the transient decks, which therefore run with the PDK resistances only.
fn adapt_variants(card: &str, xrc: &str, xrb: &str, scratch: &Path) -> Vec<HbtVariant> {
    let zero = "re=0 rcx=0 rbx=0 rs=0";
    let aligned = format!("xrcx={xrc} xrci={xrc} xrbp={xrc} xrbx={xrb} xrbi={xrb}");
    let both = format!("{zero} {aligned}");
    let mut variants = Vec::new();
    for (name, subckt, module, extra) in [
        ("4t", "npn13G2", "vbic13_4t", ""),
        ("4t_zero", "npn13G2", "vbic13_4t", zero),
        ("4t_aligned", "npn13G2", "vbic13_4t", aligned.as_str()),
        ("4t_zero_aligned", "npn13G2", "vbic13_4t", both.as_str()),
        ("5t", "npn13G2_5t", "vbic13_5t", ""),
        ("5t_aligned", "npn13G2_5t", "vbic13_5t", aligned.as_str()),
    ] {
        let text = adapt_hbt(card, subckt, module, extra)
            .unwrap_or_else(|err| panic!("cannot adapt subcircuit {subckt}: {err}"));
        let file = scratch.join(format!("hbt_{name}.lib"));
        fs::write(&file, text).expect("write the adapted subcircuit");
        variants.push(HbtVariant { name, file, subckt });
    }
    variants
}

/// The `.param` lines of a `.LIB` section of a corner library, without its
/// includes.
fn section_params(corner: &str, section: &str) -> String {
    let mut inside = false;
    let mut out = String::new();
    for line in corner.lines() {
        let trimmed = line.trim();
        if !inside {
            inside = trimmed.eq_ignore_ascii_case(&format!(".LIB {section}"));
            continue;
        }
        if trimmed.to_ascii_uppercase().starts_with(".ENDL") {
            break;
        }
        if trimmed.to_ascii_lowercase().starts_with(".param") {
            out.push_str(trimmed);
            out.push('\n');
        }
    }
    assert!(
        !out.is_empty(),
        "section {section} of the corner library has no parameters"
    );
    out
}

/// The values the PDK's `npn13G2` card gives `xrc` and `xrb`, as written,
/// to repeat them as the override exponents of the aligned decks.
fn card_exponents(card: &str) -> (String, String) {
    let model = logical_lines(card)
        .into_iter()
        .find(|line| line.starts_with(".model npn13G2_NX_vbic "))
        .expect("the npn13G2 model card");
    let tokens = tokens(&model);
    let value = |name: &str| {
        tokens
            .iter()
            .position(|token| token.eq_ignore_ascii_case(name))
            .filter(|&at| tokens.get(at + 1).map(String::as_str) == Some("="))
            .map(|at| tokens[at + 2].clone())
            .unwrap_or_else(|| panic!("the card does not set {name}"))
    };
    (value("xrc"), value("xrb"))
}

/// Splits a card into its tokens, keeping a quoted expression whole.
fn tokens(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find(|c: char| !c.is_whitespace()) {
        rest = &rest[start..];
        let end = match rest.chars().next() {
            Some(quote @ ('\'' | '"')) => rest[1..].find(quote).map_or(rest.len(), |at| at + 2),
            _ => rest.find(char::is_whitespace).unwrap_or(rest.len()),
        };
        out.push(rest[..end].to_owned());
        rest = &rest[end..];
    }
    out
}

/// Joins the continuation lines of a netlist file into logical lines.
fn logical_lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.lines() {
        if let Some(stripped) = raw.strip_prefix('+') {
            if let Some(last) = out.last_mut() {
                last.push(' ');
                last.push_str(stripped.trim());
                continue;
            }
        }
        out.push(raw.trim_end().to_owned());
    }
    out
}

/// Rewrites the PDK subcircuit `subckt` for the compiled module `module`:
/// its `Q` instance becomes an `N` instance on the module's terminals, and
/// its model takes the module's type, loses the built-in-only `level`,
/// `vbe_max`, `vbc_max` and `vce_max`, gains `extra`, and carries the
/// instance's `dtemp` argument as `trise`, the name the compiled model
/// exports. The rest of the subcircuit is kept as it is.
fn adapt_hbt(card: &str, subckt: &str, module: &str, extra: &str) -> Result<String, String> {
    let lines = logical_lines(card);
    let start = lines
        .iter()
        .position(|line| {
            let mut words = line.split_whitespace().map(str::to_ascii_lowercase);
            words.next().is_some_and(|word| word == ".subckt")
                && words
                    .next()
                    .is_some_and(|word| word == subckt.to_ascii_lowercase())
        })
        .ok_or_else(|| format!("subcircuit {subckt} not found"))?;
    let end = lines[start..]
        .iter()
        .position(|line| line.to_ascii_lowercase().starts_with(".ends"))
        .ok_or_else(|| format!("subcircuit {subckt} has no .ends"))?
        + start;
    let five = module.ends_with("5t");
    let mut out = String::new();
    let mut instance = false;
    let mut model = false;
    for line in &lines[start..=end] {
        let lower = line.to_ascii_lowercase();
        let mut written = line.clone();
        if lower.starts_with('q') {
            let mut parts = line
                .split_whitespace()
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>();
            if parts.len() < 7 {
                return Err(format!("unexpected instance line: {line}"));
            }
            parts[0].replace_range(..1, "N");
            if !five {
                parts.remove(5);
            }
            parts.retain(|part| part != "dtemp=dtemp");
            written = parts.join(" ");
            instance = true;
        } else if lower.starts_with(".model ") {
            let parts = tokens(line);
            if parts.len() < 3 {
                return Err(format!("unexpected model line: {line}"));
            }
            let mut kept = parts[..3].to_vec();
            kept[2] = module.to_owned();
            let mut at = 3;
            while at < parts.len() {
                let name = parts[at].to_ascii_lowercase();
                let assigned = parts.get(at + 1).map(String::as_str) == Some("=");
                if assigned && ["level", "vbe_max", "vbc_max", "vce_max"].contains(&name.as_str()) {
                    at += 3;
                    continue;
                }
                kept.push(parts[at].clone());
                at += 1;
            }
            kept.push("trise=dtemp".to_owned());
            if !extra.is_empty() {
                kept.push(extra.to_owned());
            }
            written = kept.join(" ");
            model = true;
        } else if lower.starts_with("rt t 0") && !five {
            continue;
        }
        out.push_str(&written);
        out.push('\n');
    }
    if !(instance && model) {
        return Err(format!(
            "subcircuit {subckt} has no instance or no model card"
        ));
    }
    Ok(out)
}

/// The circuit around the HBT of a case family: its lines after the
/// device, and the vectors saved.
struct Circuit {
    /// The node the base is driven at.
    base: &'static str,
    lines: &'static [&'static str],
    saves: &'static [&'static str],
}

const GUMMEL: Circuit = Circuit {
    base: "b",
    lines: &["Vc c 0 1.5", "Ve e 0 0", "Vbn bn 0 0", "Vb b 0 0.85"],
    saves: &["i(vc)", "i(vb)"],
};

const OUTPUT: Circuit = Circuit {
    base: "b",
    lines: &["Vb b 0 0.85", "Ve e 0 0", "Vbn bn 0 0", "Vc c 0 0"],
    saves: &["i(vc)", "i(vb)"],
};

const TRANSIT: Circuit = Circuit {
    base: "b",
    lines: &["Vc c 0 1.5", "Ve e 0 0", "Vbn bn 0 0", "Vb b 0 0.85 ac 1"],
    saves: &["i(vc)", "i(vb)"],
};

const NOISE_BIAS: Circuit = Circuit {
    base: "b",
    lines: &[
        "Vvcc vcc 0 1.5",
        "Rc c vcc 1.5k",
        "Ve e 0 0",
        "Vbn bn 0 0",
        "Vb b 0 0.85 ac 1",
    ],
    saves: &["onoise_spectrum"],
};

const SWITCH: Circuit = Circuit {
    base: "bi",
    lines: &[
        "Vvcc vcc 0 1.5",
        "Rc c vcc 1.5k",
        "Rb b bi 50k",
        "Ve e 0 0",
        "Vbn bn 0 0",
        "Vb b 0 PULSE(0 2.5 0.5n 0.1n 0.1n 2n 5n)",
    ],
    saves: &["v(c)", "i(vvcc)", "v(bi)"],
};

const THERMAL: Circuit = Circuit {
    base: "bi",
    lines: &[
        "Vvcc vcc 0 1.5",
        "Rc c vcc 1.5k",
        "Rb b bi 50k",
        "Ve e 0 0",
        "Vbn bn 0 0",
        "Vb b 0 PULSE(0 2.5 100n 10n 10n 10u 20u)",
    ],
    saves: &["v(c)", "i(vvcc)"],
};

/// Adds the four-terminal HBT cases: for each deck variant, temperature,
/// self-heating switch and parasitic resistances, the Gummel and output
/// sweeps, the noise spectrum and the thermal transient, and with both
/// excess-phase switches the AC sweep and the switching transient.
fn hbt_cases(cases: &mut Vec<Case>, context: &HbtContext, pair: &Pair) {
    for aligned in [false, true] {
        for temperature in TEMPERATURES {
            for selft in [0, 1] {
                for zero in [false, true] {
                    for nqs in [0, 1] {
                        let settings = Vbic {
                            aligned,
                            temperature,
                            selft,
                            zero,
                            nqs,
                        };
                        let tag = settings.tag();
                        let excused = settings.excused();
                        let mut add =
                            |family: &str,
                             options: &'static str,
                             circuit: &'static Circuit,
                             analysis: Analysis,
                             derived: Vec<Derived>| {
                                let (context, settings) = (context.clone(), settings);
                                cases.push(Case {
                                    name: format!("vbic/{family}/{tag}"),
                                    compactc: pair.compactc.clone(),
                                    openvaf: pair.openvaf.clone(),
                                    deck: Rc::new(move |library| {
                                        let mut deck = settings
                                            .common(library, &context)
                                            .line(options)
                                            .line(settings.instance(&context, circuit.base));
                                        for line in circuit.lines {
                                            deck = deck.line(*line);
                                        }
                                        deck.saves(circuit.saves.iter().copied())
                                    }),
                                    analysis,
                                    derived,
                                    excused,
                                    zero_resistors: zero,
                                    shape: None,
                                });
                            };
                        if nqs == 0 {
                            add(
                                "gummel",
                                DC_OPTIONS,
                                &GUMMEL,
                                Analysis::Dc {
                                    source: "Vb".to_owned(),
                                    start: 0.3,
                                    stop: 1.0,
                                    step: 0.005,
                                },
                                vec![Derived::Beta],
                            );
                            add(
                                "output",
                                DC_OPTIONS,
                                &OUTPUT,
                                Analysis::Dc {
                                    source: "Vc".to_owned(),
                                    start: 0.0,
                                    stop: 2.0,
                                    step: 0.02,
                                },
                                vec![],
                            );
                            add(
                                "noise",
                                DC_OPTIONS,
                                &NOISE_BIAS,
                                Analysis::Noise {
                                    output: "v(c)".to_owned(),
                                    source: "Vb".to_owned(),
                                    scale: AcScale::Dec,
                                    points: 10,
                                    start: 1.0,
                                    stop: 1.0e9,
                                },
                                vec![],
                            );
                            if !zero {
                                add(
                                    "thermal",
                                    TRAN_OPTIONS,
                                    &THERMAL,
                                    Analysis::Tran {
                                        step: 20.0e-9,
                                        stop: 20.0e-6,
                                    },
                                    vec![],
                                );
                            }
                        }
                        add(
                            "ac",
                            DC_OPTIONS,
                            &TRANSIT,
                            Analysis::Ac {
                                scale: AcScale::Dec,
                                points: 10,
                                start: 1.0e7,
                                stop: 1.0e12,
                            },
                            vec![Derived::TransitFrequency],
                        );
                        if !zero {
                            add(
                                "switch",
                                TRAN_OPTIONS,
                                &SWITCH,
                                Analysis::Tran {
                                    step: 5.0e-12,
                                    stop: 5.0e-9,
                                },
                                vec![],
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Adds the five-terminal cases at the nominal temperature with
/// self-heating on: the operating point with the thermal node free, which
/// reads the temperature rise, and with it held 50 K above ambient, which
/// reads the temperature mapping alone.
fn five_terminal_cases(cases: &mut Vec<Case>, context: &HbtContext, pair: &Pair) {
    for aligned in [false, true] {
        for rise in [None, Some(50.0)] {
            let settings = Vbic {
                aligned,
                temperature: 27.0,
                selft: 1,
                zero: false,
                nqs: 0,
            };
            let (context, settings) = (context.to_owned(), settings);
            let name = format!(
                "vbic/thermal-node-5t/aligned={}/{}",
                usize::from(aligned),
                if rise.is_some() { "forced=50K" } else { "free" }
            );
            let variant_name = if aligned { "5t_aligned" } else { "5t" };
            cases.push(Case {
                name,
                compactc: pair.compactc.clone(),
                openvaf: pair.openvaf.clone(),
                deck: Rc::new(move |library| {
                    let variant = context
                        .variants
                        .iter()
                        .find(|variant| variant.name == variant_name)
                        .expect("the five-terminal variant");
                    let mut deck = Deck::new("hbt 5t op")
                        .pre_osdi(library)
                        .line(".option temp=27")
                        .line(DC_OPTIONS)
                        .line(".param temper=27")
                        .line(format!(".include {}", context.params.display()))
                        .line(format!(".include {}", variant.file.display()))
                        .line("Vc c 0 1.5")
                        .line("Vb b 0 1.0")
                        .line("Ve e 0 0")
                        .line("Vbn bn 0 0")
                        .line(format!(
                            "Xq c b e bn t {} Nx=1 selft={} sw_nqs={}",
                            variant.subckt, settings.selft, settings.nqs
                        ));
                    if let Some(rise) = rise {
                        deck = deck.line(format!("Vt t 0 {rise}"));
                    }
                    let mut deck = deck.saves(["i(vc)", "i(vb)", "v(t)"]);
                    if rise.is_some() {
                        deck = deck.saves(["i(vt)"]);
                    }
                    deck
                }),
                analysis: Analysis::Op,
                derived: vec![],
                excused: settings.excused(),
                zero_resistors: false,
                shape: None,
            });
        }
    }
}

// -------------------------------------------------------- resistor decks ---

/// Adds the resistor cases: for each of the three PDK resistors, its DC
/// current over bias at three sizes and three temperatures, and its noise
/// spectrum at the nominal temperature and size, with 1 mA through it.
fn resistor_cases(cases: &mut Vec<Case>, pdk: &Path, pair: &Pair) {
    let corner = pdk.join("ngspice/models/cornerRES.lib");
    for kind in ["rsil", "rppd", "rhigh"] {
        for &(width, length) in &SIZES {
            for temperature in TEMPERATURES {
                let corner = corner.clone();
                cases.push(Case {
                    name: format!("resistor/{kind}/dc/w={width} l={length} temp={temperature}"),
                    compactc: pair.compactc.clone(),
                    openvaf: pair.openvaf.clone(),
                    deck: Rc::new(move |library| {
                        Deck::new(format!("resistor {kind} dc"))
                            .pre_osdi(library)
                            .line(format!(".option temp={temperature}"))
                            .line(DC_OPTIONS)
                            .line(format!(".lib {} res_typ", corner.display()))
                            .line("Vbn bn 0 0")
                            .line("V2 2 0 0")
                            .line(format!("X1 1 2 bn {kind} w={width} l={length}"))
                            .line("V1 1 0 1")
                            .saves(["i(v1)"])
                    }),
                    analysis: Analysis::Dc {
                        source: "V1".to_owned(),
                        start: -2.0,
                        stop: 2.0,
                        step: 0.1,
                    },
                    derived: vec![],
                    excused: None,
                    zero_resistors: false,
                    shape: None,
                });
            }
        }
        let corner = corner.clone();
        cases.push(Case {
            name: format!("resistor/{kind}/noise/temp=27"),
            compactc: pair.compactc.clone(),
            openvaf: pair.openvaf.clone(),
            deck: Rc::new(move |library| {
                Deck::new(format!("resistor {kind} noise"))
                    .pre_osdi(library)
                    .line(".option temp=27")
                    .line(DC_OPTIONS)
                    .line(format!(".lib {} res_typ", corner.display()))
                    .line("Vbn bn 0 0")
                    .line("V1 out 0 1 ac 1")
                    .line("I1 0 in 1m")
                    .line(format!("X1 in out bn {kind}"))
                    .saves(["onoise_spectrum"])
            }),
            analysis: Analysis::Noise {
                output: "v(in)".to_owned(),
                source: "V1".to_owned(),
                scale: AcScale::Dec,
                points: 10,
                start: 1.0,
                stop: 1.0e7,
            },
            derived: vec![],
            excused: None,
            zero_resistors: false,
            shape: None,
        });
    }
}

// -------------------------------------------------------- varactor decks ---

/// Adds the varactor cases: the gate current of `sg13_hv_svaricap` at
/// 1, 10 and 100 MHz against the gate voltage at three temperatures, from
/// which the capacitance is read.
fn varactor_cases(cases: &mut Vec<Case>, pdk: &Path, pair: &Pair) {
    let corner = pdk.join("ngspice/models/cornerMOShv.lib");
    for temperature in TEMPERATURES {
        for gate in VARACTOR_VOLTAGES {
            let corner = corner.clone();
            cases.push(Case {
                name: format!("varactor/ac/vg={gate} temp={temperature}"),
                compactc: pair.compactc.clone(),
                openvaf: pair.openvaf.clone(),
                deck: Rc::new(move |library| {
                    Deck::new("varactor ac")
                        .pre_osdi(library)
                        .line(format!(".option temp={temperature}"))
                        .line(DC_OPTIONS)
                        .line(format!(".lib {} mos_tt", corner.display()))
                        .line(format!("Vg1 g1 0 {gate} ac 1"))
                        .line(format!("Vg2 g2 0 {gate}"))
                        .line("Vw w 0 0")
                        .line("Vbn bn 0 0")
                        .line("X1 g1 w g2 bn sg13_hv_svaricap l=600e-9 w=3e-6")
                        .saves(["i(vg1)", "i(vg2)", "i(vw)"])
                }),
                analysis: Analysis::Ac {
                    scale: AcScale::Dec,
                    points: 1,
                    start: 1.0e6,
                    stop: 1.0e8,
                },
                derived: vec![Derived::Capacitance("i(vg1)")],
                excused: None,
                zero_resistors: false,
                shape: None,
            });
        }
    }
}

// ------------------------------------------------- MoM capacitor decks ---

/// Adds the cases of `cap_<kind>` in its PDK subcircuit: at each geometry and
/// temperature, the currents of both ports over a DC sweep of the voltage on
/// PLUS, an AC sweep from 1 MHz to 100 GHz and a pulse through 50 Ohm. MINUS
/// is held at 0.5 V, and the substrate of `cap_cmomi` is the ground of the
/// subcircuit.
fn mom_cases(cases: &mut Vec<Case>, pdk: &Path, kind: &'static str, pair: &Pair) {
    let wrapper = pdk.join(format!("ngspice/models/cap_{kind}.lib"));
    let analyses = [
        (
            "dc",
            DC_OPTIONS,
            &["V1 p 0 0"][..],
            Analysis::Dc {
                source: "V1".to_owned(),
                start: -3.0,
                stop: 3.0,
                step: 0.25,
            },
        ),
        (
            "ac",
            DC_OPTIONS,
            &["V1 p 0 0 ac 1"][..],
            Analysis::Ac {
                scale: AcScale::Dec,
                points: 40,
                start: 1.0e6,
                stop: 1.0e11,
            },
        ),
        (
            "tran",
            MOM_TRAN_OPTIONS,
            &["V1 s 0 PULSE(0 1 100p 300p 300p 1n 3n)", "R1 s p 50"][..],
            Analysis::Tran {
                step: 0.5e-12,
                stop: 2.0e-9,
            },
        ),
    ];
    for (family, options, drive, analysis) in analyses {
        for (geometry, feed) in MOM_SIZES {
            let device = if kind == "cmomi" {
                format!("{geometry} feed={feed}")
            } else {
                geometry.to_owned()
            };
            let resonance = MOM_RESONANCES
                .iter()
                .find(|(resonant, ..)| kind == "cmomi" && *resonant == geometry);
            let shape = match resonance {
                _ if family != "ac" => None,
                Some(&(_, below, above)) => Some(Shape::Resonance { below, above }),
                None => (kind == "cmomf").then_some(Shape::Capacitive),
            };
            for temperature in TEMPERATURES {
                let (wrapper, instance) = (wrapper.clone(), format!("X1 p m cap_{kind} {device}"));
                cases.push(Case {
                    name: format!("cmom/{kind}/{family}/{device} temp={temperature}"),
                    compactc: pair.compactc.clone(),
                    openvaf: pair.openvaf.clone(),
                    deck: Rc::new(move |library| {
                        let mut deck = Deck::new(format!("cap_{kind} {family}"))
                            .pre_osdi(library)
                            .line(format!(".option temp={temperature}"))
                            .line(options)
                            .line(format!(".include {}", wrapper.display()));
                        for line in drive {
                            deck = deck.line(*line);
                        }
                        deck.line("V2 m 0 0.5")
                            .line(instance.clone())
                            .saves(["i(v1)", "i(v2)"])
                    }),
                    analysis: analysis.clone(),
                    derived: vec![],
                    excused: None,
                    zero_resistors: false,
                    shape,
                });
            }
        }
    }
}

// ------------------------------------------------------------- comparison ---

/// Runs both libraries on the case and compares every vector of the
/// reference plot, and every derived quantity, point by point.
fn run_case(harness: &Harness, case: &Case) -> Result<Outcome, Error> {
    let reference = run_side(harness, case, &case.openvaf, "OpenVAF")?;
    let candidate = run_side(harness, case, &case.compactc, "compactc")?;
    let sweep = reference
        .sweep_variable()
        .map(|variable| variable.name.as_str());
    if reference.sweep() != candidate.sweep() {
        return Err(failed(case, "the two plots are on different sweep grids"));
    }
    let notes = match case.shape {
        Some(shape) => format!(
            " | OpenVAF {}; compactc {}",
            check_shape(case, shape, &reference)?,
            check_shape(case, shape, &candidate)?
        ),
        None => String::new(),
    };
    let mut vectors = Vec::new();
    for variable in reference.variables() {
        if Some(variable.name.as_str()) == sweep {
            continue;
        }
        let expected = reference.signal(&variable.name).expect("the vector");
        let found = candidate
            .signal(&variable.name)
            .ok_or_else(|| failed(case, &format!("compactc has no {}", variable.name)))?;
        let limit = tolerance_for(&variable.name);
        let limit = if case.zero_resistors && limit.abs_tol == CURRENT.abs_tol {
            CURRENT_ZERO
        } else {
            limit
        };
        compare_vector(&expected, &found, limit, &mut vectors);
    }
    for derived in &case.derived {
        let floor = if case.zero_resistors {
            CURRENT_ZERO.abs_tol
        } else {
            CURRENT.abs_tol
        };
        match derived {
            Derived::Beta => compare_beta(&reference, &candidate, floor, &mut vectors),
            _ => {
                let expected = derive_one(*derived, &reference);
                let found = derive_one(*derived, &candidate);
                match (expected, found) {
                    (Some(expected), Some(found)) => {
                        compare_vector(&expected, &found, DERIVED, &mut vectors);
                    }
                    (None, None) => {}
                    _ => vectors.push(VectorStat {
                        name: derived.name().to_owned(),
                        points: 0,
                        max_abs: 0.0,
                        max_rel: 0.0,
                        at: 0.0,
                        reference: 0.0,
                        mismatches: 1,
                        first: "the quantity is in one plot only".to_owned(),
                    }),
                }
            }
        }
    }
    let failures = vectors
        .iter()
        .filter(|vector| vector.mismatches > 0 && case.excused.is_none())
        .map(|vector| {
            format!(
                "{}: {} has {} value(s) outside {}, first {}",
                case.name,
                vector.name,
                vector.mismatches,
                show(tolerance_for(&vector.name)),
                vector.first
            )
        })
        .collect();
    Ok(Outcome {
        name: case.name.clone(),
        excused: case.excused.is_some() && vectors.iter().any(|vector| vector.mismatches > 0),
        vectors,
        failures,
        notes,
    })
}

fn failed(case: &Case, what: &str) -> Error {
    Error::Failed {
        status: case.name.clone(),
        output: what.to_owned(),
    }
}

/// Requires `shape` of `i(v1)` in one plot and describes the samples read.
fn check_shape(case: &Case, shape: Shape, plot: &RawData) -> Result<String, Error> {
    let current = plot
        .signal("i(v1)")
        .ok_or_else(|| failed(case, "no i(v1)"))?;
    match shape {
        Shape::Capacitive => {
            if current.samples.iter().any(|sample| sample.im >= 0.0) {
                return Err(failed(case, "i(v1) is not capacitive at every frequency"));
            }
            Ok(format!("capacitive at {} points", current.samples.len()))
        }
        Shape::Resonance { below, above } => {
            let at = |frequency: f64| {
                current
                    .sweep
                    .iter()
                    .position(|found| (found / frequency - 1.0).abs() < 1e-5)
                    .map(|index| current.samples[index].im)
                    .ok_or_else(|| failed(case, &format!("no sample at {frequency:e} Hz")))
            };
            let (low, high) = (at(below)?, at(above)?);
            if !(low < 0.0 && high > 0.0) {
                return Err(failed(
                    case,
                    &format!("no resonance: im i(v1) is {low:e} at {below:e} Hz, {high:e} at {above:e} Hz"),
                ));
            }
            Ok(format!(
                "resonates: im i(v1) {low:.6e} A at {below:.6e} Hz, {high:.6e} A at {above:.6e} Hz"
            ))
        }
    }
}

/// Runs one library and names the side and the deck when ngspice fails.
fn run_side(harness: &Harness, case: &Case, library: &Path, side: &str) -> Result<RawData, Error> {
    let deck = (case.deck)(library);
    let text = deck
        .render(&case.analysis, compactc_harness::RawFormat::Ascii)
        .unwrap_or_default();
    let plot = harness
        .run(&deck, &case.analysis)
        .map_err(|err| Error::Failed {
            status: format!("{side} library {}", library.display()),
            output: format!("{err}\ndeck:\n{text}"),
        })?;
    check_plot(&case.analysis, &plot).map_err(|what| failed(case, &format!("{side} {what}")))?;
    Ok(plot)
}

/// Requires one plot to be what `analysis` declares, whatever the other
/// library's plot holds: ngspice can exit 0 with a plot that ends early or
/// lacks its imaginary parts. A transient chooses its own points and has to
/// reach its stop time; every other analysis has a declared grid, and only
/// an AC plot is complex. Every value has to be finite.
fn check_plot(analysis: &Analysis, plot: &RawData) -> Result<(), String> {
    let complex = matches!(analysis, Analysis::Ac { .. });
    if plot.is_complex() != complex {
        let expected = if complex { "complex" } else { "real" };
        return Err(format!("plot is not {expected}"));
    }
    if let Analysis::Tran { stop, .. } | Analysis::TranUic { stop, .. } = *analysis {
        let last = plot.sweep().and_then(|sweep| sweep.last().copied());
        if !last.is_some_and(|last| last >= stop * (1.0 - 1e-9)) {
            return Err(format!("stopped at {last:?} s, before {stop} s"));
        }
    } else if let Some(grid) = declared_grid(analysis) {
        let sweep = plot.sweep().ok_or("plot has no sweep")?;
        if sweep.len() != grid.len() {
            return Err(format!(
                "plot has {} points, expected {}",
                sweep.len(),
                grid.len()
            ));
        }
        // Rounding of coordinates, apart from the limits on the values.
        let rounding = Tolerance::new(1e-12, 1e-9);
        for (index, (&got, &expected)) in sweep.iter().zip(&grid).enumerate() {
            if !rounding.allows(got, expected) {
                return Err(format!(
                    "sweep point {index} is {got:.12e}, expected {expected:.12e}"
                ));
            }
        }
    } else if plot.points() != 1 {
        return Err(format!("plot has {} points, expected 1", plot.points()));
    }
    for variable in plot.variables() {
        let finite = plot.signal(&variable.name).is_some_and(|signal| {
            signal
                .samples
                .iter()
                .all(|sample| sample.re.is_finite() && sample.im.is_finite())
        });
        if !finite {
            return Err(format!("{} is not finite", variable.name));
        }
    }
    Ok(())
}

/// The sweep coordinates of a DC, AC or noise analysis; `None` for the
/// others.
fn declared_grid(analysis: &Analysis) -> Option<Vec<f64>> {
    // The steps from the first coordinate to the last one not past the end.
    let steps = |span: f64| (span + 1e-6).floor() as u32;
    Some(match *analysis {
        Analysis::Dc {
            start, stop, step, ..
        } => (0..=steps((stop - start) / step))
            .map(|index| start + step * f64::from(index))
            .collect(),
        Analysis::Ac {
            scale,
            points,
            start,
            stop,
        }
        | Analysis::Noise {
            scale,
            points,
            start,
            stop,
            ..
        } => {
            let base: f64 = match scale {
                AcScale::Dec => 10.0,
                AcScale::Oct => 2.0,
                AcScale::Lin => {
                    let step = (stop - start) / f64::from(points.max(2) - 1);
                    return Some(
                        (0..points)
                            .map(|index| start + step * f64::from(index))
                            .collect(),
                    );
                }
            };
            let points = f64::from(points);
            (0..=steps(points * (stop / start).log(base)))
                .map(|index| start * base.powf(f64::from(index) / points))
                .collect()
        }
        Analysis::Op | Analysis::Tran { .. } | Analysis::TranUic { .. } => return None,
    })
}

fn tolerance_for(name: &str) -> Tolerance {
    if name.starts_with("i(") {
        CURRENT
    } else if name.starts_with("v(") {
        VOLTAGE
    } else if name == "onoise_spectrum" {
        NOISE
    } else {
        DERIVED
    }
}

fn show(tolerance: Tolerance) -> String {
    format!(
        "abs {:.0e} + rel {:.0e}",
        tolerance.abs_tol, tolerance.rel_tol
    )
}

/// Compares two vectors part by part and records their widest deviations
/// and the first value outside the tolerance.
fn compare_vector(
    expected: &Signal,
    found: &Signal,
    limit: Tolerance,
    vectors: &mut Vec<VectorStat>,
) {
    let mut stat = VectorStat {
        name: expected.name.clone(),
        points: expected.samples.len(),
        max_abs: 0.0,
        max_rel: 0.0,
        at: 0.0,
        reference: 0.0,
        mismatches: 0,
        first: String::new(),
    };
    for (index, (reference, candidate)) in expected.samples.iter().zip(&found.samples).enumerate() {
        let at = expected.sweep.get(index).copied().unwrap_or(0.0);
        for (part, reference, candidate) in [
            ("re", reference.re, candidate.re),
            ("im", reference.im, candidate.im),
        ] {
            let abs = (candidate - reference).abs();
            let rel = abs / reference.abs().max(1e-300);
            if abs > stat.max_abs {
                stat.max_abs = abs;
                stat.at = at;
                stat.reference = reference;
            }
            stat.max_rel = stat.max_rel.max(rel);
            if !limit.allows(candidate, reference) {
                stat.mismatches += 1;
                if stat.first.is_empty() {
                    stat.first = format!(
                        "{part} at point {index}, sweep value {at:.6e}: compactc {candidate:.9e}, \
                         OpenVAF {reference:.9e}, |difference| {abs:.3e}"
                    );
                }
            }
        }
    }
    if expected.samples.len() != found.samples.len() {
        stat.mismatches += 1;
        stat.first = format!(
            "{} points in the reference and {} in the candidate",
            expected.samples.len(),
            found.samples.len()
        );
    }
    vectors.push(stat);
}

/// Compares the current gain `|Ic| / |Ib|` point by point where both
/// plots have `|Ib|` of at least 1e-10 A. The gain inherits the absolute
/// floor `floor` of its two currents: a point is within the limit when
/// `|difference|` is at most `gain * (1e-6 + floor * (1/|Ic| + 1/|Ib|))`.
fn compare_beta(
    reference: &RawData,
    candidate: &RawData,
    floor: f64,
    vectors: &mut Vec<VectorStat>,
) {
    let (Some(rc), Some(rb), Some(cc), Some(cb)) = (
        reference.signal("i(vc)"),
        reference.signal("i(vb)"),
        candidate.signal("i(vc)"),
        candidate.signal("i(vb)"),
    ) else {
        vectors.push(VectorStat {
            name: "beta".to_owned(),
            points: 0,
            max_abs: 0.0,
            max_rel: 0.0,
            at: 0.0,
            reference: 0.0,
            mismatches: 1,
            first: "the base or collector current is missing".to_owned(),
        });
        return;
    };
    let mut stat = VectorStat {
        name: "beta".to_owned(),
        points: 0,
        max_abs: 0.0,
        max_rel: 0.0,
        at: 0.0,
        reference: 0.0,
        mismatches: 0,
        first: String::new(),
    };
    for index in 0..rc.samples.len() {
        let (ic, ib) = (rc.samples[index].re.abs(), rb.samples[index].re.abs());
        if ib < 1e-10 || cb.samples[index].re.abs() < 1e-10 {
            continue;
        }
        let (expected, found) = (
            ic / ib,
            cc.samples[index].re.abs() / cb.samples[index].re.abs(),
        );
        let abs = (found - expected).abs();
        let allowed = expected * (DERIVED.rel_tol + floor * (1.0 / ic + 1.0 / ib));
        stat.points += 1;
        if abs > stat.max_abs {
            stat.max_abs = abs;
            stat.at = rc.sweep[index];
            stat.reference = expected;
        }
        stat.max_rel = stat.max_rel.max(abs / expected);
        if !abs.is_finite() || abs > allowed {
            stat.mismatches += 1;
            if stat.first.is_empty() {
                stat.first = format!(
                    "at point {index}, sweep value {:.6e}: compactc {found:.9e}, OpenVAF \
                     {expected:.9e}, |difference| {abs:.3e} > {allowed:.3e}",
                    rc.sweep[index]
                );
            }
        }
    }
    vectors.push(stat);
}

/// The derived quantity of one plot, or `None` where it has none.
fn derive_one(derived: Derived, plot: &RawData) -> Option<Signal> {
    match derived {
        Derived::Beta => None,
        Derived::TransitFrequency => {
            let collector = plot.signal("i(vc)")?;
            let base = plot.signal("i(vb)")?;
            let frequencies = plot.sweep()?;
            let magnitude = |sample: Sample| sample.re.hypot(sample.im);
            let gain =
                |index: usize| magnitude(collector.samples[index]) / magnitude(base.samples[index]);
            let mut samples = Vec::new();
            for index in 0..frequencies.len().saturating_sub(1) {
                let (here, next) = (gain(index), gain(index + 1));
                if here >= 1.0 && next < 1.0 {
                    let share = here.ln() / (here.ln() - next.ln());
                    let crossing = frequencies[index]
                        * (frequencies[index + 1] / frequencies[index]).powf(share);
                    samples.push(Sample::real(crossing));
                }
            }
            (samples.len() == 1).then_some(Signal {
                name: "fT".to_owned(),
                sweep: vec![1.0],
                samples,
            })
        }
        Derived::Capacitance(current) => {
            let current = plot.signal(current)?;
            let frequencies = plot.sweep()?;
            let samples = current
                .samples
                .iter()
                .zip(&frequencies)
                .map(|(sample, frequency)| {
                    Sample::real(sample.im.abs() / (2.0 * std::f64::consts::PI * frequency))
                })
                .collect();
            Some(Signal {
                name: "capacitance".to_owned(),
                sweep: frequencies,
                samples,
            })
        }
    }
}

// ------------------------------------------------------- plot validation ---

/// A plot of one current over `sweep`, as ngspice would write it.
fn fixture(complex: bool, sweep: &[f64]) -> RawData {
    let (flags, zero) = if complex {
        ("complex", ",0")
    } else {
        ("real", "")
    };
    let mut text = format!(
        "Flags: {flags}\nNo. Variables: 2\nNo. Points: {}\nVariables:\n\
         \t0\tsweep\tnotype\n\t1\ti(v1)\tcurrent\nValues:\n",
        sweep.len()
    );
    for (index, at) in sweep.iter().enumerate() {
        text.push_str(&format!("{index}\t{at:e}{zero}\n\t-1e-3{zero}\n"));
    }
    RawData::parse(text.as_bytes()).expect("the fixture parses")
}

/// The DC and AC analyses of the MoM capacitor cases.
fn mom_analyses() -> (Analysis, Analysis) {
    let dc = Analysis::Dc {
        source: "V1".to_owned(),
        start: -3.0,
        stop: 3.0,
        step: 0.25,
    };
    let ac = Analysis::Ac {
        scale: AcScale::Dec,
        points: 40,
        start: 1.0e6,
        stop: 1.0e11,
    };
    (dc, ac)
}

#[test]
fn a_plot_that_ends_early_is_rejected() {
    let (dc, ac) = mom_analyses();
    for (analysis, complex, points, kept) in [(dc, false, 25, 13), (ac, true, 201, 193)] {
        let grid = declared_grid(&analysis).expect("a declared grid");
        assert_eq!(grid.len(), points);
        assert_eq!(check_plot(&analysis, &fixture(complex, &grid)), Ok(()));
        // Both libraries stopping at the same point gives equal grids, so
        // each plot has to be rejected by itself.
        let short = fixture(complex, &grid[..kept]);
        assert_eq!(
            check_plot(&analysis, &short),
            Err(format!("plot has {kept} points, expected {points}"))
        );
        let mut moved = grid.clone();
        moved[points - 1] *= 0.99;
        assert!(check_plot(&analysis, &fixture(complex, &moved)).is_err());
    }
}

#[test]
fn a_real_ac_plot_is_rejected() {
    let (_, ac) = mom_analyses();
    let grid = declared_grid(&ac).expect("a declared grid");
    assert_eq!(
        check_plot(&ac, &fixture(false, &grid)),
        Err("plot is not complex".to_owned())
    );
}

// ---------------------------------------------------------------- report ---

/// The record of the run, printed at the end.
struct Report {
    header: Vec<String>,
    builds: Vec<String>,
    loaded: Vec<String>,
    decks: Vec<String>,
    cases: Vec<String>,
    details: Vec<String>,
}

impl Report {
    fn new(ngspice: &str, openvaf: &str) -> Self {
        Self {
            header: vec![
                format!("PDK {PDK} at {REVISION}, {} files checked against pinned SHA-256", FILES.len()),
                format!("ngspice: {ngspice}"),
                format!("OpenVAF: {openvaf}"),
                format!("limits: currents {}; voltages and thermal nodes {}; noise spectra {}; gain, fT and capacitance {}", show(CURRENT), show(VOLTAGE), show(NOISE), show(DERIVED)),
                format!("solver: DC, AC and noise '{DC_OPTIONS}'; transient '{TRAN_OPTIONS}', of the MoM capacitors '{MOM_TRAN_OPTIONS}'"),
            ],
            builds: Vec::new(),
            loaded: Vec::new(),
            decks: Vec::new(),
            cases: Vec::new(),
            details: Vec::new(),
        }
    }

    fn build(&mut self, record: BuildRecord<'_>) {
        let Built {
            time: ours_time,
            size: ours_size,
            hash: ours_hash,
        } = record.ours;
        let Built {
            time: theirs_time,
            size: theirs_size,
            hash: theirs_hash,
        } = record.theirs;
        self.builds.push(format!(
            "{} ({}): compactc {ours_time:.2?}, {ours_size} B, SHA-256 {ours_hash}; \
             OpenVAF {theirs_time:.2?}, {theirs_size} B, SHA-256 {theirs_hash}",
            record.name,
            record.modules.join(", ")
        ));
    }

    fn loaded(&mut self, module: &str, side: &str, library: &Path) {
        self.loaded
            .push(format!("{module} {side}: {} loaded", library.display()));
    }

    /// One rendered deck per family, as the record of geometry, bias,
    /// temperature and settings.
    fn decks(&mut self, cases: &[Case]) {
        let mut families = Vec::new();
        for case in cases {
            let family = case
                .name
                .rsplit_once('/')
                .map_or(case.name.as_str(), |(family, _)| family);
            if families.contains(&family) {
                continue;
            }
            families.push(family);
            let deck = (case.deck)(&case.openvaf)
                .render(&case.analysis, compactc_harness::RawFormat::Ascii);
            self.decks.push(format!(
                "--- {family}\n{}\n",
                deck.unwrap_or_else(|err| format!("cannot render: {err}"))
            ));
        }
    }

    fn detail(&mut self, failure: &str) {
        self.details.push(failure.to_owned());
    }

    fn case(&mut self, outcome: &Outcome) {
        let mut line = format!("case {}", outcome.name);
        for vector in &outcome.vectors {
            line.push_str(&format!(
                " | {} {} pts, max |difference| {:.3e} at {:.6e} (reference {:.6e}), max relative {:.3e}, {}",
                vector.name,
                vector.points,
                vector.max_abs,
                vector.at,
                vector.reference,
                vector.max_rel,
                if vector.mismatches == 0 {
                    "within".to_owned()
                } else if outcome.excused {
                    format!("{} excused", vector.mismatches)
                } else {
                    format!("{} ABOVE", vector.mismatches)
                }
            ));
        }
        line.push_str(&outcome.notes);
        self.cases.push(line);
        for failure in &outcome.failures {
            self.details.push(failure.clone());
        }
    }

    fn finished(&mut self, cases: usize, excused: usize, elapsed: Duration, failures: &[String]) {
        let mut lines = self.header.clone();
        lines.push(String::from("builds:"));
        lines.extend(self.builds.iter().cloned());
        lines.push(String::from("loads:"));
        lines.extend(self.loaded.iter().cloned());
        lines.push(format!(
            "cases: {cases} run in {:.1} s; {excused} above their limit and excused by the filed cause; {} above the limits",
            elapsed.as_secs_f64(),
            failures.len()
        ));
        lines.extend(self.cases.iter().cloned());
        lines.push(String::from("above the limits:"));
        lines.extend(self.details.iter().cloned());
        lines.push(String::from("decks:"));
        lines.extend(self.decks.iter().cloned());
        for line in &lines {
            eprintln!("{line}");
        }
    }
}
