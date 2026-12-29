#!/usr/bin/env bash
# Opt-in comparison of PSP103 compiled by compactc and by an external OpenVAF
# on the IHP SG13G2 transistors. See docs/psp103-verification.md.
#
# Downloads and verifies every input, builds the pinned ngspice from its source
# tarball (first run only), then runs compactc/tests/psp103.rs. Linux x86_64.
# Needs curl, sha256sum, tar, make, a C/C++ compiler, bison, flex and cargo.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=$(mkdir -p "${PSP103_WORK:-$ROOT/target/psp103}" && cd "${PSP103_WORK:-$ROOT/target/psp103}" && pwd)

PDK_REV=e73adb4045731ddec21634146d536380057f6a26
PDK_URL=https://raw.githubusercontent.com/IHP-GmbH/IHP-Open-PDK/$PDK_REV/ihp-sg13g2/libs.tech
OPENVAF_DIST=openvaf-r-v24.0.2mob-linux-x86_64
OPENVAF_URL=https://github.com/OpenVAF/OpenVAF-Reloaded/releases/download/v24.0.2mob/$OPENVAF_DIST.tar.gz
OPENVAF_SHA=b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110
NGSPICE_URL=https://downloads.sourceforge.net/project/ngspice/ng-spice-rework/47/ngspice-47.tar.gz
NGSPICE_SHA=894e649651f1838a14095e5a5439e7d3aa63e87ede14d283173fda4fcdef675f
NGSPICE_CONFIGURE=(--enable-osdi --with-x=no --with-readline=no --disable-openmp --disable-debug)

die() {
  echo "psp103-compare: FAIL: $*" >&2
  exit 1
}

[[ $(uname -s)-$(uname -m) == Linux-x86_64 ]] || die "the pinned OpenVAF release needs Linux x86_64"

# fetch URL DESTINATION SHA256: reuse a file only when its hash still matches.
fetch() {
  local url=$1 dest=$2 sha=$3
  if ! echo "$sha  $dest" | sha256sum --check --status 2>/dev/null; then
    mkdir -p "$(dirname "$dest")"
    curl -sSfL --retry 3 -o "$dest" "$url" || die "download of $url"
    echo "$sha  $dest" | sha256sum --check --status || die "hash check of $dest (from $url)"
  fi
}

# The PDK files, each listed with its hash.
while read -r sha path; do
  fetch "$PDK_URL/$path" "$WORK/pdk/$path" "$sha"
done <"$ROOT/scripts/psp103.sha256"

fetch "$OPENVAF_URL" "$WORK/dist/$OPENVAF_DIST.tar.gz" "$OPENVAF_SHA"
rm -rf "$WORK/openvaf" && mkdir -p "$WORK/openvaf"
tar -xzf "$WORK/dist/$OPENVAF_DIST.tar.gz" -C "$WORK/openvaf" || die "unpacking OpenVAF"

fetch "$NGSPICE_URL" "$WORK/dist/ngspice-47.tar.gz" "$NGSPICE_SHA"
NGSPICE=$WORK/ngspice/bin/ngspice
if [[ ! -x $NGSPICE ]]; then
  echo "psp103-compare: building ngspice 47 (log: $WORK/ngspice-build.log)"
  rm -rf "$WORK/ngspice-src" && mkdir -p "$WORK/ngspice-src"
  tar -xzf "$WORK/dist/ngspice-47.tar.gz" -C "$WORK/ngspice-src" || die "unpacking ngspice"
  (
    cd "$WORK/ngspice-src/ngspice-47"
    ./configure "${NGSPICE_CONFIGURE[@]}" --prefix="$WORK/ngspice"
    make -j2
    make install
  ) >"$WORK/ngspice-build.log" 2>&1 || die "building ngspice; see $WORK/ngspice-build.log"
fi

cd "$ROOT"
PSP103_WORK=$WORK \
  PSP103_NGSPICE_CONFIGURE="${NGSPICE_CONFIGURE[*]}" \
  PSP103_OPENVAF_RELEASE="$OPENVAF_DIST (archive sha256 $OPENVAF_SHA)" \
  OPENVAF_BIN=$WORK/openvaf/$OPENVAF_DIST/bin/openvaf-r \
  NGSPICE_BIN=$NGSPICE \
  cargo test --release -j2 -p compactc --test psp103 -- --ignored --nocapture
