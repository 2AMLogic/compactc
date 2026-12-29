# BSIM-CMG 107 single-device transient

Issue [#155](https://github.com/2AMLogic/compactc/issues/155) reduces the
failing ASAP7 n-channel transient in the [#139 matrix](https://github.com/2AMLogic/compactc/issues/139)
to the stock model with `devtype=1 pvag=0`.

## Validation protocol

Keep the original pulse, bias, tolerances, initial operating point and 5 ps
output grid. Limit the internal step to 0.05 ps (1/100 of the output step
and 1/1000 of the gate rise time), then halve it to 0.025 ps. This limits
the spacing of the accepted points between which ngspice interpolates.
Compare both compilers at each cap. Also compare each compiler with itself
across caps, taking its finer run as the reference. All four comparisons
must satisfy the same bound at **every** point from 0 through 1 ns:

```text
abs(i_observed - i_reference) <= 1e-9 A + 1e-4 * abs(i_reference)
```

In the cross-compiler comparisons the reference is OpenVAF. Record the
original uncapped comparison under the same bound alongside these results.
