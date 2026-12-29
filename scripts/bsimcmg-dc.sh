#!/bin/sh
# Opt-in BSIM-CMG 107 default-parameter DC smoke check in ngspice.
# Usage and requirements: docs/bsimcmg.md.
#
#   NGSPICE_BIN=/path/to/ngspice-47 scripts/bsimcmg-dc.sh
BSIMCMG_TEST=bsimcmg_dc exec "$(dirname "$0")/bsimcmg.sh"
