#!/usr/bin/env bash
# Reduced #155 transient. Keep each run's deck, simulator log and raw plot.
set -euo pipefail

BSIMCMG_RESULTS=$(mktemp -d "${TMPDIR:-/tmp}/bsimcmg-transient.XXXXXXXX")
export BSIMCMG_RESULTS
echo "Transient results in $BSIMCMG_RESULTS"
BSIMCMG_TEST=bsimcmg_tran "$(dirname "$0")/bsimcmg-dc.sh" 2>&1 | tee "$BSIMCMG_RESULTS/report.log"
