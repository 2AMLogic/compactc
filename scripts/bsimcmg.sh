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
exec "$(dirname "$0")/cmc-compare.sh" "${BSIMCMG_TEST:-bsimcmg}"
