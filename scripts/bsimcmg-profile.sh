#!/bin/sh
# Where the simulator spends CPU time in the BSIM-CMG 107 ring oscillator of
# docs/bsimcmg.md, run for 1 ns with one compiled library.
#
#   NGSPICE_BIN=/path/to/ngspice-47 scripts/bsimcmg-profile.sh LIBRARY.osdi
#
# Prints ngspice's matrix load time, then the share of the samples in each
# part of the library and in each other mapped file.
set -eu

[ $# = 1 ] || { echo "usage: bsimcmg-profile.sh LIBRARY.osdi" >&2; exit 2; }
[ -x "${NGSPICE_BIN:-}" ] || { echo "bsimcmg-profile: set NGSPICE_BIN to an ngspice 47 executable" >&2; exit 1; }
ngspice=$(readlink -f -- "$NGSPICE_BIN")
here=$(cd "$(dirname "$0")" && pwd)
work=$(realpath "$(mktemp -d)")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

"${CC:-cc}" -O2 -shared -fPIC "$here/sampler.c" -o "$work/sampler.so" -ldl -lrt

# ngspice reads whitespace-separated names in pre_osdi. Give the model a
# private name that also identifies it in the loader's sample records.
cp -- "$1" "$work/model.osdi"
cd -P "$work"
{
    printf 'BSIM-CMG 107 ring profile\n.control\npre_osdi ./model.osdi\n.endc\n'
    printf '.options acct\n.temp 27\n.model nch bsimcmg devtype=1\n.model pch bsimcmg devtype=0\nVDD vdd 0 0.7\n'
    for stage in 1 2 3 4 5 6 7 8 9; do
        next=$((stage % 9 + 1))
        printf 'NP%s n%s n%s vdd vdd pch\n' "$stage" "$next" "$stage"
        printf 'NN%s n%s n%s 0 0 nch\n' "$stage" "$next" "$stage"
        printf 'C%s n%s 0 1f\n' "$stage" "$next"
    done
    printf '.ic v(n1)=0\n.save v(n1)\n.tran 1p 1n\n.option interp\n.end\n'
} >ring.cir

OMP_THREAD_LIMIT=1 SAMPLE_OUT="$PWD/samples" LD_PRELOAD=./sampler.so \
    "$ngspice" -n -b -r ring.raw ring.cir >log 2>&1 || {
    cat log >&2
    exit 1
}
grep 'Matrix load time' log

total=$(wc -l <samples)
echo "samples: $total"
: >library-pcs
awk -F '\t' '
    $2 == ENVIRON["PWD"] "/model.osdi" {
        print $1 > "library-pcs"
        next
    }
    { sub(/^.*\//, "", $2); print $2 }
' samples >other-samples
addr2line -f -e model.osdi <library-pcs >symbols
{
    sed -n 'p;n' symbols |
        sed -e 's/^m[0-9]*_values_.*/library: values computed in order/' \
            -e 's/^m[0-9]*_v[0-9].*/library: values computed on demand/' \
            -e 's/^m[0-9]*_eval$/library: eval itself/' \
            -e '/^library: /!s/.*/library: other/'
    cat other-samples
} | sort | uniq -c | sort -rn |
    awk -v total="$total" '{ n = $1; $1 = ""; printf "%5.1f%%%s\n", 100 * n / total, $0 }' | head -n 8
