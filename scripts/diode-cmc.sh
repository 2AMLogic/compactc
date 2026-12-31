#!/bin/sh
# NGSPICE_BIN=/absolute/path/to/ngspice-47 scripts/diode-cmc.sh
# Inputs, limits and recorded matrix: docs/diode-cmc.md.
exec "$(dirname "$0")/cmc-compare.sh" diode_cmc
