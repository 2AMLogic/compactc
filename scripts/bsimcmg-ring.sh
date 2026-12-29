#!/bin/sh
# Opt-in BSIM-CMG 107 ring-oscillator comparison of compactc and OpenVAF in
# ngspice. Usage and requirements: docs/bsimcmg.md.
#
#   NGSPICE_BIN=/path/to/ngspice-47 scripts/bsimcmg-ring.sh
BSIMCMG_TEST=bsimcmg_ring exec "$(dirname "$0")/bsimcmg-dc.sh"
