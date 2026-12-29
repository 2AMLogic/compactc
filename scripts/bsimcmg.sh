#!/bin/sh
# Opt-in BSIM-CMG 107 DC, AC, noise and transient comparison of compactc and
# OpenVAF in ngspice.
# Usage and requirements: docs/bsimcmg.md.
#
#   NGSPICE_BIN=/path/to/ngspice-47 scripts/bsimcmg.sh
#
# BSIMCMG_TEST names the Cargo integration target to run (default: bsimcmg, the
# full matrix). bsimcmg_dc selects only the DC check within that target. Any
# other target runs all of its ignored tests. bsimcmg_jacobian needs only the
# pinned model for its in-process check.
# Downloads stay in a temporary directory, which is removed on exit.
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

fail() {
    echo "bsimcmg: $*" >&2
    exit 1
}

suite=${BSIMCMG_TEST:-bsimcmg}
target=$suite
# The positional parameters become the test harness filter.
case "$suite" in
    bsimcmg) set -- --exact compactc_agrees_with_openvaf ;;
    bsimcmg_dc)
        target=bsimcmg
        set -- --exact default_dc_sweeps_agree_with_openvaf
        ;;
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
    fetch "$VAF_URL" "$VAF_SHA" "$work/openvaf"
    OPENVAF_BIN=$work/openvaf/$VAF/bin/openvaf-r
    export OPENVAF_BIN NGSPICE_BIN
    echo "input SHA-256: openvaf $VAF_SHA"
    "$OPENVAF_BIN" --version
    sha256sum "$OPENVAF_BIN" "$NGSPICE_BIN"
    "$NGSPICE_BIN" -v | grep -E 'ngspice-|Creation Date'
fi

fetch "$MODEL_URL" "$MODEL_SHA" "$work/model"
BSIMCMG_SOURCE=$work/model/CMC.jl-$MODEL_REV/cmc_models/bsimcmg107/bsimcmg.va
export BSIMCMG_SOURCE
echo "input SHA-256: model $MODEL_SHA"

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
