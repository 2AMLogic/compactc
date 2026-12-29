#!/bin/sh
# Opt-in strict DC gate sweep of the IHP SG13G2 PMOS through PSP103 libraries
# compiled by compactc and by OpenVAF, in one ngspice. The deck, its controls
# and the recorded baseline: docs/psp103-strict-dc.md.
#
#   NGSPICE_BIN=/path/to/ngspice-47 scripts/psp103-strict-dc.sh
#
# Downloads stay in a temporary directory, which is removed on exit.
set -eu

PDK_REV=e73adb4045731ddec21634146d536380057f6a26
PDK_URL=https://raw.githubusercontent.com/IHP-GmbH/IHP-Open-PDK/$PDK_REV/ihp-sg13g2/libs.tech
VAF=openvaf-r-v24.0.2mob-linux-x86_64
VAF_URL=https://github.com/OpenVAF/OpenVAF-Reloaded/releases/download/v24.0.2mob/$VAF.tar.gz
VAF_SHA=b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110
# The strict sweeps are killed after this many seconds; the issue's bound is
# 500, which a sweep that does not complete spends in full.
STRICT_BOUND=${PSP103_STRICT_BOUND:-60}

fail() {
    echo "psp103-strict-dc: $*" >&2
    exit 1
}

[ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] || fail "the pinned OpenVAF binary needs Linux x86_64"
[ -n "${NGSPICE_BIN:-}" ] || fail "set NGSPICE_BIN to an ngspice 47 executable"
[ -x "$NGSPICE_BIN" ] || fail "NGSPICE_BIN is not executable: $NGSPICE_BIN"
NGSPICE_BIN=$(readlink -f "$NGSPICE_BIN")
case "$STRICT_BOUND" in
    ''|*[!0-9]*) fail "PSP103_STRICT_BOUND is a number of seconds: $STRICT_BOUND" ;;
esac

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

# fetch URL SHA256 DIRECTORY: download, verify, unpack.
fetch() {
    mkdir "$3"
    curl -fsSL -o "$3.tar.gz" "$1"
    echo "$2  $3.tar.gz" | sha256sum -c - >/dev/null || fail "hash mismatch for $1"
    tar -xzf "$3.tar.gz" -C "$3"
}

# The PDK files, each listed with its hash in scripts/psp103-strict-dc.sha256.
while read -r sha path; do
    mkdir -p "$work/pdk/$(dirname "$path")"
    curl -fsSL -o "$work/pdk/$path" "$PDK_URL/$path"
    echo "$sha  $work/pdk/$path" | sha256sum -c - >/dev/null || fail "hash mismatch for $path"
done <"$root/scripts/psp103-strict-dc.sha256"
fetch "$VAF_URL" "$VAF_SHA" "$work/openvaf"

PSP103_SOURCE=$work/pdk/verilog-a/psp103/psp103.va
PSP103_MODELS=$work/pdk/ngspice/models
OPENVAF_BIN=$work/openvaf/$VAF/bin/openvaf-r
export PSP103_SOURCE PSP103_MODELS OPENVAF_BIN NGSPICE_BIN

echo "compactc revision: $(git -C "$root" describe --always --dirty)"
echo "C compiler: $("${CC:-cc}" --version | head -n 1)"
sha256sum "$OPENVAF_BIN" "$NGSPICE_BIN"
"$NGSPICE_BIN" -v | grep -E 'ngspice-|Creation Date'

cd "$root"
# The test binary holds the compactc compiler; record its hash too.
cargo test --release -p compactc --test psp103_strict_dc --no-run >"$work/build.log" 2>&1 || {
    cat "$work/build.log" >&2
    fail "the test did not build"
}
binary=$(sed -n 's/.*Executable .*(\(.*\))$/\1/p' "$work/build.log")
[ -n "$binary" ] || fail "cargo named no test executable"
sha256sum "$binary"
PSP103_STRICT_BOUND=$STRICT_BOUND \
    cargo test --release -p compactc --test psp103_strict_dc -- --ignored --nocapture
