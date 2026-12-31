#!/bin/sh
# Shared runner for the opt-in CMC.jl comparisons. The suite selects the
# model, any external card and the Cargo integration test.
set -eu

MODEL_REV=548cc7aec3fabcc6765b38eaa8ecef1b2630607a
MODEL_URL=https://codeload.github.com/CedarEDA/CMC.jl/tar.gz/$MODEL_REV
MODEL_SHA=7be9a1b7d7bff2c14d5391be4670ecd85cb5c266b55273c09d821055fcefc116
VAF=openvaf-r-v24.0.2mob-linux-x86_64
VAF_URL=https://github.com/OpenVAF/OpenVAF-Reloaded/releases/download/v24.0.2mob/$VAF.tar.gz
VAF_SHA=b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110
CARD_REV=58d72c9d291e186a77468586ab0c43d8a21eda6a
CARD_URL=https://raw.githubusercontent.com/The-OpenROAD-Project/asap7_pdk_r1p7/$CARD_REV/models/hspice/7nm_TT_160803.pm
CARD_SHA=684708eec0f7d5960be1df6a045de811c8dd2d6b0e1ed7d0f805a3f697f262fc
MODEL111_URL=https://www.bsim.berkeley.edu/BSIMCMG/BSIM-CMG_111.2.1_06062022.tar.gz
MODEL111_SHA=39f9ab340b24e51d56488b64b5d689314e0583d111a7c1c297ca0db2e013e266

fail() {
    echo "$suite: $*" >&2
    exit 1
}

suite=$1
target=$suite
# The positional parameters become the test harness filter.
case "$suite" in
    diode_cmc|bsimcmg) set -- --exact compactc_agrees_with_openvaf ;;
    bsimcmg_dc)
        target=bsimcmg
        set -- --exact default_dc_sweeps_agree_with_openvaf
        ;;
    bsimcmg111) set -- --exact compactc_111_is_verified ;;
    *) set -- ;;
esac

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

# download URL SHA256 FILE: download and verify.
download() {
    curl -fsSL -o "$3" "$1"
    echo "$2  $3" | sha256sum -c - >/dev/null || fail "hash mismatch for $1"
}

# fetch URL SHA256 DIRECTORY: download, verify, unpack.
fetch() {
    mkdir "$3"
    download "$1" "$2" "$3.tar.gz"
    tar -xzf "$3.tar.gz" -C "$3"
}

if [ "$suite" != bsimcmg_jacobian ]; then
    [ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] || fail "the pinned OpenVAF binary needs Linux x86_64"
    [ -n "${NGSPICE_BIN:-}" ] || fail "set NGSPICE_BIN to an ngspice 47 executable"
    [ -x "$NGSPICE_BIN" ] || fail "NGSPICE_BIN is not executable: $NGSPICE_BIN"
    NGSPICE_BIN=$(readlink -f "$NGSPICE_BIN")
    version=$("$NGSPICE_BIN" -v)
    case "$suite" in
        diode_cmc|bsimcmg111)
            echo "$version" | grep -Eq 'ngspice-47([[:space:]]|$)' || fail "expected ngspice 47"
            ;;
    esac
    fetch "$VAF_URL" "$VAF_SHA" "$work/openvaf"
    OPENVAF_BIN=$work/openvaf/$VAF/bin/openvaf-r
    export OPENVAF_BIN NGSPICE_BIN
    echo "input SHA-256: openvaf $VAF_SHA"
    "$OPENVAF_BIN" --version
    sha256sum "$OPENVAF_BIN" "$NGSPICE_BIN"
    echo "$version" | grep -E 'ngspice-|Creation Date'
fi

if [ "$suite" = bsimcmg111 ]; then
    # The release archive also carries the manuals; take only the sources,
    # and check each of the eight before anything compiles them.
    download "$MODEL111_URL" "$MODEL111_SHA" "$work/model.tar.gz"
    mkdir "$work/model"
    while read -r _ file; do
        tar -xzf "$work/model.tar.gz" -C "$work/model" --strip-components 1 "code/$file"
    done <"$root/scripts/bsimcmg111.sha256"
    (cd "$work/model" && sha256sum -c "$root/scripts/bsimcmg111.sha256") ||
        fail "a model source does not match scripts/bsimcmg111.sha256"
    BSIMCMG111_SOURCE=$work/model/bsimcmg.va
    export BSIMCMG111_SOURCE
    echo "input SHA-256: model $MODEL111_SHA"
else
    fetch "$MODEL_URL" "$MODEL_SHA" "$work/model"
    models=$work/model/CMC.jl-$MODEL_REV/cmc_models
    if [ "$suite" = diode_cmc ]; then
        DIODE_CMC_SOURCE=$models/diode_cmc_160823/diode_cmc.va
        export DIODE_CMC_SOURCE
    else
        BSIMCMG_SOURCE=$models/bsimcmg107/bsimcmg.va
        export BSIMCMG_SOURCE
    fi
    echo "input SHA-256: model $MODEL_SHA"
fi

if [ "$suite" = bsimcmg ]; then
    ASAP7_MODELCARD=$work/7nm_TT_160803.pm
    download "$CARD_URL" "$CARD_SHA" "$ASAP7_MODELCARD"
    export ASAP7_MODELCARD
    echo "input SHA-256: cards $CARD_SHA"
fi

echo "compactc revision: $(git -C "$root" describe --always --dirty)"
echo "C compiler: $("${CC:-cc}" --version | head -n 1)"
sed -n 's/^model name[^:]*: /CPU: /p' /proc/cpuinfo | head -n 1
echo "logical CPUs: $(nproc)"

cd "$root"
# The test binary holds the compactc compiler; record its hash too.
cargo test --release -p compactc --test "$target" --no-run >"$work/build.log" 2>&1 || {
    cat "$work/build.log" >&2
    fail "the test did not build"
}
binary=$(sed -n 's/.*Executable .*(\(.*\))$/\1/p' "$work/build.log")
[ -n "$binary" ] || fail "cargo named no test executable"
sha256sum "$binary"
# The harness exits 0 when nothing matches, so require a test to run.
"$binary" --ignored --list "$@" | grep -q ': test$' || fail "no ignored test to run for $suite"
cargo test --release -p compactc --test "$target" -- --ignored --nocapture "$@"
