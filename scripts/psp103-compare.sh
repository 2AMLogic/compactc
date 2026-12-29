#!/usr/bin/env bash
# Opt-in comparison of PSP103 compiled by compactc and by an external OpenVAF
# on the IHP SG13G2 transistors. See docs/psp103-verification.md.
#
# Downloads and verifies every input, builds the pinned ngspice from its source
# tarball if no verified build is cached, then runs compactc/tests/psp103.rs.
# Linux x86_64. Needs curl, sha256sum, flock, tar, make, a C/C++ compiler,
# bison, flex and cargo.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)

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

# ngspice's pre_osdi command splits library paths on whitespace even when
# quoted. Restrict the resolved path to characters safe in the deck and build.
IFS= read -r -d '' WORK < <(realpath -zm -- "${PSP103_WORK:-$ROOT/target/psp103}") ||
  die "cannot resolve PSP103_WORK"
if [[ $WORK == *[!a-zA-Z0-9_./-]* ]]; then
  die "PSP103_WORK resolves to '$WORK'; use only letters, digits, dots, underscores, hyphens and slashes (no spaces)"
fi
mkdir -p "$WORK"
# One invocation owns the downloads, simulator installation and reports.
exec 9>"$WORK/.lock"
flock 9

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
NGSPICE_STAMP=$WORK/ngspice/build-stamp
NGSPICE_ARGS=("${NGSPICE_CONFIGURE[@]}" "--prefix=$WORK/ngspice")

ngspice_stamp() {
  [[ -f $NGSPICE && -x $NGSPICE ]] || return 1
  local hash
  hash=$(sha256sum <"$NGSPICE") || return 1
  printf '%s\n' "archive_sha256=$NGSPICE_SHA" "configure=${NGSPICE_ARGS[*]}" "binary_sha256=${hash%% *}"
}

if ! [[ -f $NGSPICE_STAMP ]] ||
   ! installed=$(ngspice_stamp) ||
   ! cmp -s "$NGSPICE_STAMP" <(printf '%s\n' "$installed"); then
  echo "psp103-compare: building ngspice 47 (log: $WORK/ngspice-build.log)"
  rm -rf "$WORK/ngspice-src" "$WORK/ngspice"
  mkdir -p "$WORK/ngspice-src"
  tar -xzf "$WORK/dist/ngspice-47.tar.gz" -C "$WORK/ngspice-src" || die "unpacking ngspice"
  (
    cd "$WORK/ngspice-src/ngspice-47" &&
    ./configure "${NGSPICE_ARGS[@]}" &&
    make -j2 &&
    make install
  ) >"$WORK/ngspice-build.log" 2>&1 || die "building ngspice; see $WORK/ngspice-build.log"
  installed=$(ngspice_stamp) || die "cannot hash the installed executable at $NGSPICE"
  printf '%s\n' "$installed" >"$NGSPICE_STAMP.tmp"
  mv -- "$NGSPICE_STAMP.tmp" "$NGSPICE_STAMP"
fi

cd "$ROOT"
PSP103_WORK=$WORK \
  PSP103_NGSPICE_ARCHIVE_SHA256=$NGSPICE_SHA \
  PSP103_NGSPICE_CONFIGURE="${NGSPICE_CONFIGURE[*]}" \
  PSP103_OPENVAF_RELEASE="$OPENVAF_DIST (archive sha256 $OPENVAF_SHA)" \
  OPENVAF_BIN=$WORK/openvaf/$OPENVAF_DIST/bin/openvaf-r \
  NGSPICE_BIN=$NGSPICE \
  cargo test --release -j2 -p compactc --test psp103 -- psp103_compactc_matches_openvaf --ignored --exact --nocapture
