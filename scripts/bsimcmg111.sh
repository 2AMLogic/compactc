#!/bin/sh
# Opt-in BSIM-CMG 111.2.1 verification: build, Jacobian, and comparisons with
# OpenVAF in ngspice. Usage and requirements: docs/bsimcmg111.md.
#
#   NGSPICE_BIN=/path/to/ngspice-47 scripts/bsimcmg111.sh
exec "$(dirname "$0")/cmc-compare.sh" bsimcmg111
