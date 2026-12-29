#!/usr/bin/env bash
# Offline setup regressions for scripts/psp103-compare.sh (Linux x86_64).
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT

# A caller may point PSP103_WORK at an existing development directory.
existing=$scratch/existing
for dir in openvaf ngspice ngspice-src; do
  mkdir -p "$existing/$dir"
  echo "$dir" >"$existing/$dir/marker"
done
echo 'prior lock file' >"$existing/.lock"
cp -R -- "$existing" "$scratch/original"
# Keep this test offline even if the directory guard regresses.
mkdir "$scratch/bin"
ln -s /bin/false "$scratch/bin/curl"
if PATH="$scratch/bin:$PATH" PSP103_WORK=$existing "$here/psp103-compare.sh" >"$scratch/log" 2>&1; then
  echo 'expected setup to refuse the existing work directory' >&2
  exit 1
fi
grep -Fq 'Choose an empty directory' "$scratch/log"
diff -r -- "$scratch/original" "$existing"

# Populate a cache using local fixture URLs, then give it an extra header and
# model library. Each run must stage exactly the files named in the manifest.
# shellcheck source=scripts/psp103-compare.sh
source "$here/psp103-compare.sh"
PDK_URL=file://$scratch/origin
source_dir=verilog-a/psp103
model_dir=ngspice/models
mkdir -p "$scratch/origin/$source_dir" "$scratch/origin/$model_dir"
echo '`include "discipline.h"' >"$scratch/origin/$source_dir/psp103.va"
echo '* nominal model' >"$scratch/origin/$model_dir/nominal.lib"
manifest=$scratch/manifest
(cd "$scratch/origin" && sha256sum "$source_dir/psp103.va" "$model_dir/nominal.lib") >"$manifest"
STAGE=$(mktemp -d -- "$scratch/run.XXXXXXXX")
stage_pdk "$scratch/cache" "$STAGE/pdk" "$manifest"

echo '`define __XYCE__' >"$scratch/cache/$source_dir/discipline.h"
echo '* unpinned' >"$scratch/cache/$model_dir/local.lib"
STAGE=$(mktemp -d -- "$scratch/run.XXXXXXXX")
stage_pdk "$scratch/cache" "$STAGE/pdk" "$manifest"
# Later cache edits must also leave the verified snapshot intact.
echo '* edited after staging' >"$scratch/cache/$model_dir/nominal.lib"
diff -r -- "$scratch/origin" "$STAGE/pdk"
test -f "$scratch/cache/$source_dir/discipline.h"
echo 'PSP103 work directory and input staging checks passed'
