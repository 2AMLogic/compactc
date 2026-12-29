#!/bin/sh
# Offline symbolization check for the Linux x86_64 sampler.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Put .text at an ELF virtual address different from its file offset.
# Only the virtual address will resolve to the function doing the work.
cat >"$work/model.c" <<'C'
void m0_values_42(void) {
    for (volatile unsigned i = 0; i < 50000000; ++i) {}
}
C
library="$work/sample model.osdi"
"${CC:-cc}" -O2 -fPIC -shared -Wl,-Ttext=0x20000 "$work/model.c" -o "$library"

# Read the model directive exactly as whitespace-separated path arguments.
cat >"$work/simulator" <<'PY'
#!/usr/bin/env python3
import ctypes
from pathlib import Path
import sys

deck = Path(sys.argv[-1]).read_text().splitlines()
directive, = (line for line in deck if line.startswith("pre_osdi "))
_, library = directive.split()
ctypes.CDLL("./" + library).m0_values_42()
print("Matrix load time (fixture)")
PY
chmod +x "$work/simulator"
mkdir "$work/profile runs"
TMPDIR="$work/profile runs" NGSPICE_BIN="$work/simulator" \
    "$here/bsimcmg-profile.sh" "$library" >"$work/report"
cat "$work/report"
grep -q 'library: values computed in order$' "$work/report"
