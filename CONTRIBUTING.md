# Contributing

## The one hard rule: written from scratch, and MIT-clean

`compactc` is released under MIT. Everything in this repository is written from
scratch from published specifications, peer-reviewed papers, textbooks, and our
own measurements. No code, comments, lookup tables, error messages, or test
fixtures are copied or transliterated from another tool.

| Source | Licence | Rule |
|---|---|---|
| Published Accellera Verilog-AMS Language Reference Manuals, published OSDI v0.3/v0.4 interface specifications, peer-reviewed compact-model papers (BSIM-CMG, PSP, HICUM, EKV), and BSD/Apache/ECL-2.0 CMC standard `.va` model releases | n/a / permissive | Read freely; cite the paper, standard, or clause in the implementing module |
| OpenVAF / OpenVAF-reloaded, ADMS, ngspice copyleft internals | GPL / LGPL / AGPL | Run as external black-box programs only. Source strictly through the spec route below |

## The spec route for copyleft sources

1. **A spec issue names the source.** Title starts with `Spec:` and records the
   project, revision, and licence.
2. **The reading session writes only the spec.** Its PR touches `docs/specs/`
   and `docs/sources.md` only — zero Rust code, tests, or fixtures.
3. **The spec holds behaviour, not expression.** Mathematical definitions,
   observable semantics, file grammar, edge cases, and defaults — zero code
   excerpts or mirrored identifiers.
4. **A separate session reviews the spec** before merge.
5. **Implementing sessions read the spec, never the copyleft repository.**
