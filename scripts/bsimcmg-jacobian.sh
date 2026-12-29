#!/bin/sh
# Opt-in finite-difference check of the Jacobian of the compactc build of
# BSIM-CMG 107. Usage and requirements: docs/bsimcmg.md.
#
#   scripts/bsimcmg-jacobian.sh
BSIMCMG_TEST=bsimcmg_jacobian exec "$(dirname "$0")/bsimcmg-dc.sh"
