#!/usr/bin/env bash
set -euo pipefail

unset GITHUB_EVENT_NAME GITHUB_BASE_REF
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
GATE="$HERE/licence-gate.sh"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/licence-gate-selftest.XXXXXX")"
trap 'rm -rf "$SCRATCH"' EXIT

passed=0
failed=0
repo=''

pass() { printf 'ok    %s\n' "$1"; passed=$((passed + 1)); }
fail() { printf 'FAIL  %s\n' "$1"; failed=$((failed + 1)); }
show() { sed 's/^/        | /'; }

expect() {
  local want=$1 label=$2 needle=''
  shift 2
  if [[ ${1:-} == --grep ]]; then needle=$2; shift 2; fi
  if [[ ${1:-} != -- ]]; then fail "$label: expect: missing --"; return; fi
  shift
  local rc=0 out
  out="$("$@" 2>&1)" || rc=$?
  if [[ $rc -ne $want ]]; then
    fail "$label: want exit $want, got $rc"
    printf '%s\n' "$out" | show
  elif [[ -n $needle ]] && ! grep -qF -- "$needle" <<<"$out"; then
    fail "$label: output lacks '$needle'"
    printf '%s\n' "$out" | show
  else
    pass "$label"
  fi
}

in_repo() {
  local dir=$1
  shift
  (cd "$dir" && "$GATE" "$@")
}

in_env() {
  local dir=$1
  shift
  local -a vars=()
  while [[ $1 != -- ]]; do vars+=("$1"); shift; done
  shift
  (cd "$dir" && env "${vars[@]}" "$GATE" "$@")
}

commit() {
  git -C "$1" add -A
  git -C "$1" -c user.name=selftest -c user.email=selftest@example.invalid commit -q -m "$2"
}

plant_header() {
  local file=$1
  mkdir -p "$(dirname "$file")"
  cat >"$file" <<'EOF'
// SPDX-License-Identifier: GPL-3.0
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
pub fn planted() {}
EOF
}

new_repo() {
  local dir=$1
  git init -q -b main "$dir"
  cat >"$dir/README.md" <<'EOF'
# Fixture
Needs portable native builds with zero GPL compiler dependency.
EOF
  cat >"$dir/CONTRIBUTING.md" <<'EOF'
| Source | Licence | Rule |
|---|---|---|
| OpenVAF, ADMS, ngspice copyleft internals | GPL / LGPL / AGPL | Run as external black-box programs only |
EOF
  cat >"$dir/CLAUDE.md" <<'EOF'
- **Licence boundary.** OpenVAF (GPL-3.0) source may be opened only on a
  `Spec:` issue.
EOF
  printf '# Absent from the allow list: GPL, LGPL, AGPL.\nallow = ["MIT"]\n' >"$dir/deny.toml"
  mkdir -p "$dir/compactc/src" "$dir/docs/specs"
  printf '%s\n' '//! compactc seed crate, MIT.' >"$dir/compactc/src/lib.rs"
  printf '%s\n' '# Specifications' >"$dir/docs/specs/README.md"
  commit "$dir" init
}

fresh() {
  repo="$SCRATCH/$1"
  new_repo "$repo"
}

echo "# notice"
fresh clean
expect 0 "notice: clean MIT tree with documented mentions and a copyleft deny list passes" -- in_repo "$repo" notice
expect 0 "notice: the gate may be invoked from a subdirectory" -- in_repo "$repo/compactc" notice

fresh planted
plant_header "$repo/compactc/src/planted.rs"
git -C "$repo" add -A
expect 1 "notice: planted GPL header fails" --grep compactc/src/planted.rs -- in_repo "$repo" notice

fresh spelled-out
cat >"$repo/docs/notes.md" <<'EOF'
This program is free software; you can redistribute it and/or modify
it under the terms of the GNU General Public License as published by
the Free Software Foundation; either version 2 of the License, or
(at your option) any later version.
EOF
git -C "$repo" add -A
expect 1 "notice: spelled-out GNU General Public License header fails" --grep docs/notes.md -- in_repo "$repo" notice

fresh wrapped-licence
printf '%s\n' '// GNU General Public' '// License' >"$repo/docs/wrapped.md"
git -C "$repo" add -A
expect 1 "notice: a wrapped licence name fails" --grep docs/wrapped.md:1 -- in_repo "$repo" notice

fresh wrapped-declaration
printf '%s\n' 'Licensed' 'under the GNU General Public' 'License.' >>"$repo/README.md"
git -C "$repo" add -A
expect 1 "notice: a wrapped declaration in governance docs fails" --grep README.md -- in_repo "$repo" notice

for encoding in UTF-16 UTF-16LE UTF-16BE UTF-32 UTF-32LE UTF-32BE; do
  fresh "encoded-$encoding"
  printf '%s\n' 'SPDX-License-Identifier: GPL-3.0' | iconv -f UTF-8 -t "$encoding" >"$repo/docs/encoded.md"
  git -C "$repo" add -A
  expect 1 "notice: a $encoding declaration fails" --grep docs/encoded.md:1 -- in_repo "$repo" notice
done

fresh encoded-mixed-language
printf '%s\n' '許可通知のための文書説明文' '許可通知のための文書説明文' 'GPL-3.0' | iconv -f UTF-8 -t UTF-16BE >"$repo/docs/encoded.md"
git -C "$repo" add -A
expect 1 "notice: BOM-less Unicode with mostly non-ASCII text fails" --grep docs/encoded.md:3 -- in_repo "$repo" notice

fresh missing-tracked-file
rm "$repo/compactc/src/lib.rs"
expect 2 "notice: an unreadable tracked file fails the scan" --grep "cannot scan compactc/src/lib.rs" -- in_repo "$repo" notice

fresh failed-file-list
real_git=$(command -v git)
mkdir "$repo/bin"
cat >"$repo/bin/git" <<EOF
#!/usr/bin/env bash
if [[ \$1 == ls-files ]]; then exit 42; fi
exec "$real_git" "\$@"
EOF
chmod +x "$repo/bin/git"
expect 2 "notice: a failed tracked file list fails the scan" --grep "cannot list tracked files" -- in_env "$repo" "PATH=$repo/bin:$PATH" -- notice

fresh bare-mention
printf '%s\n' 'The oracle is LGPL-2.1; run it as a black box.' >"$repo/docs/oracle.md"
git -C "$repo" add -A
expect 1 "notice: bare LGPL mention outside the governance docs fails" --grep docs/oracle.md -- in_repo "$repo" notice

fresh lowercase-mention
printf '%s\n' 'matched to the gpl-2.0 reference within 1e-9' >"$repo/docs/lower.md"
git -C "$repo" add -A
expect 1 "notice: a lowercase gpl mention fails" --grep docs/lower.md -- in_repo "$repo" notice

for token in GPL GPL-3.0-or-later AGPL-3.0 LGPL-2.1 GPLv2 Gplv3; do
  fresh "token-$token"
  printf 'The oracle is %s; run it as a black box.\n' "$token" >"$repo/docs/oracle.md"
  git -C "$repo" add -A
  expect 1 "notice: a bare $token mention outside the governance docs fails" --grep "docs/oracle.md:1:The oracle is $token" -- in_repo "$repo" notice
done

fresh word-boundary
printf '%s\n' 'The sigplot and magplane helpers and the _gpl_table lookup.' >"$repo/docs/words.md"
git -C "$repo" add -A
expect 0 "notice: gpl inside a longer word is not a licence name" -- in_repo "$repo" notice

DECLARATIONS=(
  '<!-- SPDX-License-Identifier: GPL-3.0 -->'
  'Licensed under the GNU General Public License.'
  'Licence: GPL-3.0'
  'Licence = AGPL-3.0'
  'This program is free software; see the GNU General Public License for terms.'
  'Redistribution and use are permitted under the GNU General Public License.'
  'The Free Software Foundation applies the GNU General Public License to this file.'
)

for doc in CONTRIBUTING.md CLAUDE.md README.md; do
  n=0
  for text in "${DECLARATIONS[@]}"; do
    n=$((n + 1))
    fresh "declares-$doc-$n"
    printf '\n%s\n' "$text" >>"$repo/$doc"
    git -C "$repo" add -- "$doc"
    expect 1 "notice: $doc may not declare a copyleft licence: $text" --grep "$doc" -- in_repo "$repo" notice
  done
done

fresh excluded
for tree in .loom .claude .codex .agents; do plant_header "$repo/$tree/anything.rs"; done
plant_header "$repo/scripts/licence-gate.sh"
plant_header "$repo/scripts/licence-gate-selftest.sh"
mkdir -p "$repo/compactc/fixtures"
printf '\0\0GPL-3.0\0\0' >"$repo/compactc/fixtures/blob.bin"
git -C "$repo" add -A
expect 0 "notice: vendored toolkit trees, the gate itself and binary files are not scanned" -- in_repo "$repo" notice

fresh other-script
plant_header "$repo/scripts/anything.rs"
git -C "$repo" add -A
expect 1 "notice: a script outside the gate itself is still scanned" --grep scripts/anything.rs -- in_repo "$repo" notice

fresh nested-deny
printf 'allow = ["MIT"] # GPL-3.0 is rejected\n' >"$repo/compactc/deny.toml"
git -C "$repo" add -A
expect 1 "notice: only the top-level deny.toml is exempt" --grep compactc/deny.toml -- in_repo "$repo" notice

fresh agpl-title
printf '%s\n' '// Licensed under the GNU Affero General Public License.' >"$repo/compactc/src/agpl.rs"
git -C "$repo" add -A
expect 1 "notice: spelled-out GNU Affero General Public License fails" --grep compactc/src/agpl.rs -- in_repo "$repo" notice

fresh lgpl-title
printf '%s\n' '// Licensed under the GNU Lesser General Public License.' >"$repo/compactc/src/lgpl.rs"
git -C "$repo" add -A
expect 1 "notice: spelled-out GNU Lesser General Public License fails" --grep compactc/src/lgpl.rs -- in_repo "$repo" notice

for doc in CONTRIBUTING.md CLAUDE.md README.md; do
  fresh "multiline-$doc"
  cat >>"$repo/$doc" <<'EOF'

This program is free software: you can redistribute it and/or modify
it under the terms of the GNU General Public License as published by
the Free Software Foundation, either version 3 of the License.
EOF
  git -C "$repo" add -A
  expect 1 "notice: multiline GPL notice in $doc fails" --grep "$doc" -- in_repo "$repo" notice
done

fresh spec-source-licence
printf '%s\n' 'Source:    OpenVAF' 'Revision:  v1.0.0' 'Licence:   GPL-3.0-or-later' 'Read on:   2026-12-19' 'Scope:     analogue behavioural subset' '' 'Behavioural notes in prose.' >"$repo/docs/specs/openvaf.md"
git -C "$repo" add -A
expect 0 "notice: a spec may record its source licence in the header block" -- in_repo "$repo" notice

fresh spec-nested-licence
mkdir -p "$repo/docs/specs/nested"
printf '%s\n' 'Source:    OpenVAF' 'Licence:   LGPL-2.1-or-later' '' 'Behavioural notes in prose.' >"$repo/docs/specs/nested/openvaf.md"
git -C "$repo" add -A
expect 0 "notice: a nested spec may record its source licence in the header block" -- in_repo "$repo" notice

fresh spec-body-licence
printf '%s\n' 'Source:    OpenVAF' 'Scope:     analogue behavioural subset' '' 'Licence:   GPL-3.0' >"$repo/docs/specs/body.md"
git -C "$repo" add -A
expect 1 "notice: a Licence line in a spec body still fails" --grep docs/specs/body.md -- in_repo "$repo" notice

fresh spec-body-declaration
printf '%s\n' 'Source:    OpenVAF' 'Licence:   GPL-3.0' '' '// SPDX-License-Identifier: GPL-3.0' >"$repo/docs/specs/decl.md"
git -C "$repo" add -A
expect 1 "notice: a copyleft declaration in a spec body still fails" --grep docs/specs/decl.md -- in_repo "$repo" notice

fresh spec-header-declaration
printf '%s\n' 'Source:    OpenVAF' 'SPDX-License-Identifier: GPL-3.0' >"$repo/docs/specs/hdr.md"
git -C "$repo" add -A
expect 1 "notice: an SPDX declaration in a spec header still fails" --grep docs/specs/hdr.md -- in_repo "$repo" notice

fresh spec-header-two-licences
printf '%s\n' 'Source:    OpenVAF' 'Licence:   GPL-3.0' 'Licence:   AGPL-3.0' '' 'Behavioural notes in prose.' >"$repo/docs/specs/two.md"
git -C "$repo" add -A
expect 1 "notice: a second Licence field in a spec header fails" --grep docs/specs/two.md -- in_repo "$repo" notice

fresh spec-no-blank-line
printf '%s\n' 'Source: OpenVAF' 'Licence:   GPL-3.0' 'Licence:   AGPL-3.0' 'Licence:   LGPL-2.1' 'Notes with no blank line at all.' >"$repo/docs/specs/blankless.md"
git -C "$repo" add -A
expect 1 "notice: a spec with no blank line cannot exempt several Licence fields" --grep 'docs/specs/blankless.md:3:Licence:   AGPL-3.0' -- in_repo "$repo" notice

fresh spec-header-budget
{
  printf '%s\n' 'Source:    OpenVAF'
  printf 'Note %s: filler\n' {1..8}
  printf '%s\n' 'Licence:   GPL-3.0' '' 'Behavioural notes in prose.'
} >"$repo/docs/specs/budget.md"
git -C "$repo" add -A
expect 0 "notice: a Licence field on the tenth header line still passes" -- in_repo "$repo" notice

fresh spec-late-licence
{
  printf '%s\n' 'Source:    OpenVAF'
  printf 'Note %s: filler\n' {1..9}
  printf '%s\n' 'Licence:   GPL-3.0' '' 'Behavioural notes in prose.'
} >"$repo/docs/specs/late.md"
git -C "$repo" add -A
expect 1 "notice: a Licence field past the header line budget fails" --grep docs/specs/late.md -- in_repo "$repo" notice

fresh sources-licence
printf '%s\n' 'Source:    OpenVAF' 'Revision:  v1.0.0' 'Licence:   GPL-3.0' '' '| Source | Revision | Spec |' '|---|---|---|' '| OpenVAF | v1.0.0 | specs/openvaf.md |' >"$repo/docs/sources.md"
git -C "$repo" add -A
expect 0 "notice: docs/sources.md may record a source licence in its header block" -- in_repo "$repo" notice

fresh sources-body-licence
printf '%s\n' 'Source:    OpenVAF' 'Scope:     analogue behavioural subset' '' 'Licence:   GPL-3.0' >"$repo/docs/sources.md"
git -C "$repo" add -A
expect 1 "notice: a Licence line in the docs/sources.md body still fails" --grep docs/sources.md -- in_repo "$repo" notice

fresh sources-body-declaration
printf '%s\n' 'Source:    OpenVAF' 'Licence:   GPL-3.0' '' '// SPDX-License-Identifier: GPL-3.0' >"$repo/docs/sources.md"
git -C "$repo" add -A
expect 1 "notice: a copyleft declaration in the docs/sources.md body still fails" --grep docs/sources.md -- in_repo "$repo" notice

fresh sources-sentence-value
printf '%s\n' 'Source:    OpenVAF' 'Licence: This document is licensed under GPL-3.0' '' 'Register body.' >"$repo/docs/sources.md"
git -C "$repo" add -A
expect 1 "notice: a sentence as the sources.md Licence value fails" --grep docs/sources.md -- in_repo "$repo" notice

fresh spec-sentence-value
printf '%s\n' 'Source:    OpenVAF' 'Licence: This document is licensed under GPL-3.0' '' 'Behavioural notes.' >"$repo/docs/specs/sentence.md"
git -C "$repo" add -A
expect 1 "notice: a sentence as a spec Licence value fails" --grep docs/specs/sentence.md -- in_repo "$repo" notice

fresh sources-uncounted-first-field
printf '%s\n' 'Source:    OpenVAF' 'Licence: MIT, see LICENSE' 'Licence: GPL-3.0' '' 'Register body.' >"$repo/docs/sources.md"
git -C "$repo" add -A
expect 1 "notice: a non-identifier first Licence field still counts toward the duplicate check" --grep 'docs/sources.md:3:Licence: GPL-3.0' -- in_repo "$repo" notice

fresh spec-uncounted-first-field
printf '%s\n' 'Source:    OpenVAF' 'Licence: MIT, see LICENSE' 'Licence: GPL-3.0' '' 'Behavioural notes.' >"$repo/docs/specs/uncounted.md"
git -C "$repo" add -A
expect 1 "notice: a non-identifier first spec Licence field still counts toward the duplicate check" --grep 'docs/specs/uncounted.md:3:Licence: GPL-3.0' -- in_repo "$repo" notice

for doc in docs/sources.md docs/specs/sample.md; do
  fresh "crlf-${doc##*/}"
  printf '%s\r\n' 'Source: OpenVAF' '' 'Licence: GPL-3.0' >"$repo/$doc"
  git -C "$repo" add -- "$doc"
  expect 1 "notice: a Licence field after a CRLF blank line in $doc fails" --grep "$doc:3:Licence: GPL-3.0" -- in_repo "$repo" notice

  printf '%s\r\n' 'Source: OpenVAF' 'Licence: GPL-3.0' '' 'Body text.' >"$repo/$doc"
  git -C "$repo" add -- "$doc"
  expect 0 "notice: a single Licence field in the CRLF header of $doc passes" -- in_repo "$repo" notice
done

for doc in CONTRIBUTING.md CLAUDE.md README.md; do
  fresh "stepped-over-$doc"
  {
    printf '\n\nPolicy note about the GNU General Public License follows.\n'
    printf 'filler line %s\n' {1..4}
    printf '%s\n' 'This program is free software; you can redistribute it under the Free Software Foundation terms.'
  } >>"$repo/$doc"
  git -C "$repo" add -A
  expect 1 "notice: a $doc notice whose licence name and declaration sit far apart fails" --grep "$doc" -- in_repo "$repo" notice
done

fresh untracked
plant_header "$repo/compactc/src/untracked.rs"
expect 0 "notice: an untracked file is not scanned until it is added" -- in_repo "$repo" notice

echo "# spec-route"
repo="$SCRATCH/spec-route"
new_repo "$repo"
git -C "$repo" update-ref refs/remotes/origin/main main

git -C "$repo" checkout -q -b feature/spec-plus-code
printf 'Source: OpenVAF\n' >"$repo/docs/specs/foo.md"
printf '// engine change\n' >>"$repo/compactc/src/lib.rs"
commit "$repo" "spec plus code"
expect 1 "spec-route: docs/specs/foo.md + compactc/src/lib.rs fails" --grep compactc/src/lib.rs -- in_repo "$repo" spec-route --base main
expect 1 "spec-route: GITHUB_BASE_REF resolves the base on a pull_request" --grep compactc/src/lib.rs -- in_env "$repo" GITHUB_EVENT_NAME=pull_request GITHUB_BASE_REF=main -- spec-route

git -C "$repo" checkout -q -b feature/spec-plus-sources main
printf 'Source: OpenVAF\n' >"$repo/docs/specs/foo.md"
printf '%s\n' '# Sources' >"$repo/docs/sources.md"
commit "$repo" "spec plus sources"
expect 0 "spec-route: docs/specs/foo.md + new docs/sources.md passes" -- in_repo "$repo" spec-route --base main

git -C "$repo" checkout -q -b feature/spec-plus-governance main
printf 'Source: OpenVAF\n' >"$repo/docs/specs/foo.md"
printf '%s\n' 'edit' >>"$repo/CONTRIBUTING.md"
commit "$repo" "spec plus governance doc"
expect 1 "spec-route: docs/specs/foo.md + CONTRIBUTING.md fails" --grep CONTRIBUTING.md -- in_repo "$repo" spec-route --base main

git -C "$repo" checkout -q -b feature/spec-only main
mkdir -p "$repo/docs/specs/nested"
printf 'Source: OpenVAF\n' >"$repo/docs/specs/nested/foo.md"
commit "$repo" "spec only"
expect 0 "spec-route: nested docs/specs/nested/foo.md alone passes" -- in_repo "$repo" spec-route --base main

git -C "$repo" checkout -q -b feature/code-only main
printf '// engine change\n' >>"$repo/compactc/src/lib.rs"
commit "$repo" "code only"
expect 0 "spec-route: compactc/src/lib.rs alone passes" -- in_repo "$repo" spec-route --base main

git -C "$repo" checkout -q -b feature/sources-only main
printf '%s\n' '# Sources' >"$repo/docs/sources.md"
commit "$repo" "sources only"
expect 0 "spec-route: docs/sources.md alone passes" -- in_repo "$repo" spec-route --base main

git -C "$repo" checkout -q -b feature/spec-quoted-path main
printf 'Source: OpenVAF\n' >"$repo/docs/specs/délai.md"
printf '// engine change\n' >>"$repo/compactc/src/lib.rs"
commit "$repo" "quoted spec path plus code"
expect 1 "spec-route: a non-ASCII spec filename plus code fails" --grep compactc/src/lib.rs -- in_repo "$repo" spec-route --base main

git -C "$repo" checkout -q -b feature/spec-quoted-only main
printf 'Source: OpenVAF\n' >"$repo/docs/specs/délai.md"
commit "$repo" "quoted spec path only"
expect 0 "spec-route: a non-ASCII spec filename alone passes" -- in_repo "$repo" spec-route --base main

git -C "$repo" checkout -q -b feature/spec-after-base-moved main
printf 'Source: OpenVAF\n' >"$repo/docs/specs/foo.md"
commit "$repo" "spec only, base about to move"
git -C "$repo" checkout -q main
printf '// engine change on main\n' >>"$repo/compactc/src/lib.rs"
commit "$repo" "base moves on"
git -C "$repo" checkout -q feature/spec-after-base-moved
expect 0 "spec-route: base commits made after the branch point are not part of the diff" -- in_repo "$repo" spec-route --base main
git -C "$repo" update-ref refs/remotes/origin/main main
expect 0 "spec-route: a moved origin base does not flag a spec-only pull request" -- in_env "$repo" GITHUB_EVENT_NAME=pull_request GITHUB_BASE_REF=main -- spec-route

git -C "$repo" checkout -q main
printf 'Source: OpenVAF\n' >"$repo/docs/specs/foo.md"
commit "$repo" "spec on main"
git -C "$repo" checkout -q -b feature/move-out main
git -C "$repo" mv docs/specs/foo.md compactc/foo.md
commit "$repo" "move spec out"
expect 1 "spec-route: moving a spec out of docs/specs/ counts as touching both" --grep docs/specs/foo.md -- in_repo "$repo" spec-route --base main

git -C "$repo" checkout -q -b feature/delete-spec main
git -C "$repo" rm -q docs/specs/foo.md
commit "$repo" "delete spec"
expect 0 "spec-route: deleting a spec without touching anything else passes" -- in_repo "$repo" spec-route --base main

expect 0 "spec-route: push event without a base is a no-op" -- in_env "$repo" GITHUB_EVENT_NAME=push -- spec-route
expect 0 "spec-route: merge_group event without a base is a no-op" -- in_env "$repo" GITHUB_EVENT_NAME=merge_group -- spec-route
expect 2 "spec-route: no base outside CI is a usage error" -- in_repo "$repo" spec-route
expect 2 "spec-route: unresolvable base is a usage error" --grep "spec-route: cannot resolve base 'no-such-ref'" -- in_repo "$repo" spec-route --base no-such-ref
expect 2 "spec-route: unknown argument is a usage error" -- in_repo "$repo" spec-route --base main --force

git -C "$repo" checkout -q --orphan feature/orphan
commit "$repo" "orphan root"
expect 2 "spec-route: an unrelated history cannot be diffed, a usage error" --grep "git diff against 'main' failed" -- in_repo "$repo" spec-route --base main
expect 2 "licence-gate: unknown command is a usage error" -- in_repo "$repo" no-such-command
expect 2 "licence-gate: no command is a usage error" -- in_repo "$repo"
expect 0 "licence-gate: --help prints the usage" --grep "usage: scripts/licence-gate.sh <command>" -- in_repo "$repo" --help

printf '%d passed, %d failed\n' "$passed" "$failed"
[[ $failed -eq 0 ]]
