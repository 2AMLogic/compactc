# BSIM-CMG 107 in ngspice: the DC smoke comparison

An opt-in check that the unmodified BSIM-CMG 107.0.0 source, compiled by
`compactc` and by OpenVAF, gives the same default-parameter DC gate sweep in
one ngspice. It is not part of `cargo test`: the inputs are external
downloads and neither they nor any binary is committed.

It covers DC at default parameters and 27 °C only. AC, noise, transient,
other parameter sets and the Jacobian qualification are tracked in #139,
#140 and #141.

## Run it

Linux x86_64, with a Rust toolchain, a C compiler, `curl` and ngspice 47:

```sh
NGSPICE_BIN=/absolute/path/to/ngspice scripts/bsimcmg-dc.sh
```

The script downloads and hash-checks the two inputs below, prints the hashes
of the OpenVAF, ngspice and test executables (the test executable contains the
`compactc` compiler), and runs `compactc/tests/bsimcmg.rs`. Give
`NGSPICE_BIN` the ngspice executable itself rather than a wrapper script, so
that the recorded hash identifies the simulator.

| Input | Source | SHA-256 |
|---|---|---|
| BSIM-CMG 107.0.0, with its includes | [CMC.jl](https://github.com/CedarEDA/CMC.jl) at `548cc7aec3fabcc6765b38eaa8ecef1b2630607a`, source archive | `7be9a1b7d7bff2c14d5391be4670ecd85cb5c266b55273c09d821055fcefc116` |
| Reference compiler | [OpenVAF-Reloaded v24.0.2mob](https://github.com/OpenVAF/OpenVAF-Reloaded/releases/tag/v24.0.2mob), `openvaf-r-v24.0.2mob-linux-x86_64.tar.gz` | `b12b7b1726d103e18c2588c3a1f91f8475cf03df8a3bde14d919797d221e3110` |

The model carries its own UC Berkeley notice; read it in the downloaded
source. OpenVAF is run as a black box ([`CONTRIBUTING.md`](../CONTRIBUTING.md)).

## Get ngspice 47

The reference library is OSDI 0.4, which the ngspice 42 package of Ubuntu
24.04 refuses. Build ngspice 47 from the upstream release
[`ngspice-47.tar.gz`](https://sourceforge.net/projects/ngspice/files/ng-spice-rework/47/)
(SHA-256
`894e649651f1838a14095e5a5439e7d3aa63e87ede14d283173fda4fcdef675f`):

```sh
curl -fsSLO https://downloads.sourceforge.net/project/ngspice/ng-spice-rework/47/ngspice-47.tar.gz
echo "894e649651f1838a14095e5a5439e7d3aa63e87ede14d283173fda4fcdef675f  ngspice-47.tar.gz" | sha256sum -c -
tar -xzf ngspice-47.tar.gz
mkdir build && cd build
../ngspice-47/configure --prefix="$PWD/../inst" --enable-osdi --with-x=no --disable-debug
make -j2 && make install
```

The simulator is then `inst/bin/ngspice`. An executable built this way is not
reproducible bit for bit, so its hash is recorded by each run rather than
pinned here.

## Cases and limits

Both libraries run these two decks, with `VG` swept in 17 points:

| Polarity | `devtype` | `VD` | `.dc VG` |
|---|---|---|---|
| n | 1 | 0.7 | `0 0.8 0.05` |
| p | 0 | -0.7 | `0 -0.8 -0.05` |

The command fails on a library that does not load, a run that aborts, a sweep
without 17 points or with a non-finite sample, and on any point where

```text
|i(vd) compactc - i(vd) openvaf| > 1e-15 A + 1e-6 * |i(vd) openvaf|
```

The limits are constants in the test. It prints the worst deviation of each
polarity.
