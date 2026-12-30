#!/usr/bin/env bash
# Exercise the pinned update-tools guides for both runtimes in disposable
# repositories. Check overwrite previews, invocation-private lists, and
# preservation of updates and local changes when tooling landings race.
#
# usage: scripts/update-tools-landing-test.sh
# Block markers and hook fixtures below intentionally contain literal shell variables.
# shellcheck disable=SC2016
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REFERENCES=skills/repo/references
# The fixture repositories execute their own installer and Git hooks.
scratch_root="$(mktemp -d "$ROOT/.update-tools-test.XXXXXXXX")"
trap 'rm -rf "$scratch_root"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid

fail() { echo "FAIL: $*" >&2; exit 1; }

# The one fenced bash block of guide $1 that contains the literal string $2.
block() {
  MARK="$2" awk '
    /^[[:space:]]*```bash$/ { inside = 1; body = ""; next }
    inside && /^[[:space:]]*```$/ {
      inside = 0
      if (index(body, ENVIRON["MARK"])) { found++; out = body }
      next
    }
    inside { body = body $0 "\n" }
    END { if (found != 1) exit 1; printf "%s", out }
  ' "$1" || fail "$1: expected exactly one bash block containing: $2"
}

previews() { # $1 = update guide
  local alloc capture first second refused repo_skills loom interleave
  alloc="$(block "$1" 'mktemp -d "${TMPDIR')"
  capture="$(block "$1" '--dry-run ) >')"
  first="$(TMPDIR="$SCRATCH" bash -e -c "$alloc")"
  second="$(TMPDIR="$SCRATCH" bash -e -c "$alloc")"
  refused="$(TMPDIR="$SCRATCH" bash -e -c "$alloc")"

  repo_skills='
resync() {
  cat <<EOF
  would sync .claude/commands/repo/tidy.md
  would sync .claude/skills/repo/hooks/session-start-handoff.sh  (execute bit missing)
  would sync AGENTS.md
  would sync CLAUDE.md
  would add .claude/commands/repo/new.md
  would drop .claude/commands/repo/old.md
EOF
  return 2
}
RESYNC=(resync)'
  loom='
resync() {
  cat <<EOF
  would update roles/guide notes.md
  would update package.json (remove decoy version field)
  would create scripts/new.sh
  would remove scripts/old.sh
EOF
  return 2
}
RESYNC=(resync)'
  # Pause the first preview after capture. The second captures and filters
  # its own output before the first resumes filtering its saved preview.
  interleave='sed() { bash -e -c "$SECOND_PREVIEW" || return; command sed "$@"; }'
  LAND="$SCRATCH" SECOND_PREVIEW="$loom"$'\n'"${capture//<landing-dir>/$second}" \
    bash -e -c "$repo_skills"$'\n'"$interleave"$'\n'"${capture//<landing-dir>/$first}"
  [[ "$(cat "$first/overwrites.txt")" == $'.claude/commands/repo/tidy.md\n.claude/skills/repo/hooks/session-start-handoff.sh' ]] ||
    fail "$1: Repo Skills preview selected the wrong overwrite paths"
  [[ "$(cat "$second/overwrites.txt")" == $'roles/guide notes.md\npackage.json' ]] ||
    fail "$1: Loom preview selected the wrong overwrite paths"

  if LAND="$SCRATCH" bash -e -c 'RESYNC=(false)'$'\n'"${capture//<landing-dir>/$refused}" 2>/dev/null; then
    fail "$1: a failed preview could proceed to confirmation"
  fi
  [[ ! -e "$refused/overwrites.txt" ]] || fail "$1: a failed preview produced an overwrite list"
}

# Substitute the published instructions, then run each block in a fresh Bash.
run_block() {
  local code="$bind"$'\n'"$1"
  code=${code//<this-repo>/$ROOT}
  code=${code//<landing-dir>/$dir}
  code=${code//<tool-root>/${tool_root:-.test-tool}}
  bash -e -o pipefail -c "$code"
}

fixture() {
  local name=$1
  LAND_SHAPE=${2:-tooling}
  LAND="$SCRATCH/$name"
  BRANCH=tooling
  case $LAND_SHAPE in default) BRANCH=trunk ;; feature|uncommitted) BRANCH=feature ;; esac
  git init -q -b "$BRANCH" "$LAND"
  mkdir -p "$LAND/roles" "$LAND/.test-tool/scripts"
  echo unrelated > "$LAND/untouched"
  echo old > "$LAND/metadata"
  echo 'version 1' > "$LAND/AGENTS.md"
  echo old > "$LAND/roles/guide notes.md"
  cat > "$LAND/.test-tool/scripts/resync-installed.sh" <<'INSTALL'
#!/usr/bin/env bash
set -eu
if [[ ${1:-} == --dry-run ]]; then
  echo '  would sync AGENTS.md'
  echo '  would sync roles/guide notes.md'
  exit 2
fi
if [[ ${NOTES_DURING_APPLY:-0} == 1 ]]; then
  # A separate writer saves a draft in the destination during installation.
  echo 'still mine' > "$LAND/local-notes.txt"
fi
echo new > metadata
echo 'version 2' > AGENTS.md
echo new > 'roles/guide notes.md'
if [[ ${NEW_COMMAND:-0} == 1 ]]; then
  mkdir -p .claude/commands/repo
  echo upstream > .claude/commands/repo/branches.md
fi
INSTALL
  chmod +x "$LAND/.test-tool/scripts/resync-installed.sh"
  git -C "$LAND" add .
  git -C "$LAND" commit -qm base
  TOOL_BASE=$(git -C "$LAND" rev-parse HEAD)
  dir=$(TMPDIR="$SCRATCH" bash -e -c "$allocate")
  APPLY="$dir/worktree"
  export LAND LAND_SHAPE BRANCH TOOL_BASE APPLY PRIVATE_LAND=1 MSG=update
}

install_update() { run_block "$prepare" && run_block "$apply_block"; }
inspect_update() { run_block "$stage" && run_block "$inspect" >/dev/null; }
land_update() { run_block "$land"; }

must_refuse() {
  if "$@" >"$dir/output" 2>&1; then fail "unexpected success: $*"; fi
}

assert_complete() {
  local changed
  changed=$(git -C "$LAND" diff --name-only "$TOOL_BASE" "$BRANCH")
  [[ $changed == $'AGENTS.md\nmetadata\nroles/guide notes.md' ]] || fail "unexpected landed paths: $changed"
  [[ $(git -C "$LAND" show "$BRANCH:AGENTS.md") == 'version 2' ]] || fail 'missing version marker'
  [[ $(git -C "$LAND" show "$BRANCH:roles/guide notes.md") == new ]] || fail 'lost path containing spaces'
  [[ ! -e $APPLY ]] || fail 'left the installer worktree after success'
}

# A second invocation stages and lands while the first still holds its own
# output. All paths must come from the respective updater.
interleaved_installs() {
  fixture first
  install_update
  echo first-only > "$APPLY/first-only"
  (
    fixture second
    install_update
    inspect_update
    land_update
    assert_complete
  )
  inspect_update
  land_update
  [[ $(git -C "$LAND" show HEAD:first-only) == first-only ]] || fail 'lost first installation'
  [[ ! -e $SCRATCH/second/first-only && ! -e $APPLY ]] || fail 'installations were mixed'
}

direct_updates() {
  local shape expected
  for shape in default feature tooling; do
    fixture "concurrent-$shape" "$shape"
    NOTES_DURING_APPLY=1 install_update
    inspect_update
    expected=$(cat "$dir/inspected-tree")
    land_update
    assert_complete
    [[ $(git -C "$LAND" rev-parse 'HEAD^{tree}') == "$expected" ]] || fail 'landed tree differs'
    [[ $(git -C "$LAND" status --porcelain) == '?? local-notes.txt' &&
       $(cat "$LAND/local-notes.txt") == 'still mine' ]] || fail 'consumed concurrent draft'
  done
}

collisions() {
  local mode shape command=.claude/commands/repo/branches.md
  for mode in untracked ignored; do
    for shape in default uncommitted; do
      fixture "collision-$mode-$shape" "$shape"
      mkdir -p "$LAND/.claude/commands/repo"
      printf 'untracked draft\0with arbitrary bytes\377\n' > "$dir/original"
      cp "$dir/original" "$LAND/$command"
      NEW_COMMAND=1 install_update
      inspect_update
      # .git/info/exclude is shared with the installer worktree. Ignore the
      # draft at landing time, after the private output has been inspected.
      [[ $mode != ignored ]] || echo "$command" >> "$LAND/.git/info/exclude"
      must_refuse land_update
      cmp "$dir/original" "$LAND/$command" || fail 'lost an existing draft'
      [[ $(git -C "$LAND" rev-parse HEAD) == "$TOOL_BASE" &&
         $(cat "$LAND/metadata") == old && $(cat "$APPLY/$command") == upstream ]] ||
        fail 'collision partially landed the update'
      # Resolve the collision by moving the original draft aside, then retry
      # the same installation (including an already-created detached commit).
      mv "$LAND/$command" "$dir/saved-draft"
      land_update
      [[ $(cat "$LAND/$command") == upstream && ! -e $APPLY ]] || fail 'retry did not deliver installer output'
      if [[ $shape == uncommitted ]]; then
        [[ $(git -C "$LAND" rev-parse HEAD) == "$TOOL_BASE" ]] || fail 'committed --no-commit output'
        git -C "$LAND" diff --cached --quiet || fail 'staged --no-commit output'
      fi
    done
  done

  fixture tracked-overlap feature
  echo 'local note' >> "$LAND/AGENTS.md"
  install_update
  inspect_update
  must_refuse land_update
  [[ $(cat "$LAND/AGENTS.md") == $'version 1\nlocal note' && $(cat "$LAND/metadata") == old &&
     $(git -C "$APPLY" show HEAD:AGENTS.md) == 'version 2' ]] || fail 'partially installed over a tracked edit'
}

inspect_hooks() {
  local change hook
  for change in remove replace add; do
    fixture "pre-commit-$change"
    install_update
    inspect_update
    hook="$LAND/.git/hooks/pre-commit"
    cat > "$hook" <<'HOOK'
#!/usr/bin/env bash
set -eu
case "$HOOK_CHANGE" in
  remove) git restore --staged AGENTS.md ;;
  replace) echo 'wrong version' > AGENTS.md; git add AGENTS.md ;;
  add) echo unrelated > hook-output; git add hook-output ;;
esac
HOOK
    chmod +x "$hook"
    HOOK_CHANGE="$change" must_refuse land_update
    grep -Fq 'differs from the inspected installer output' "$dir/output" || fail "missed $change during commit"
    [[ $(git -C "$LAND" rev-parse HEAD) == "$TOOL_BASE" &&
       $(git -C "$APPLY" rev-parse HEAD) == "$TOOL_BASE" ]] || fail 'published an uninspected tree'
  done

  fixture staged-index
  install_update
  echo hook > "$APPLY/metadata"
  git -C "$APPLY" add metadata
  echo new > "$APPLY/metadata"
  must_refuse inspect_update
  [[ $(git -C "$APPLY" show :metadata) == hook ]] || fail 'overwrote hook-staged file'

  fixture destination-index feature
  install_update
  inspect_update
  echo staged > "$LAND/mine"
  git -C "$LAND" add mine
  must_refuse land_update
  [[ $(git -C "$LAND" diff --cached --name-only) == mine && $(git -C "$LAND" show :mine) == staged ]] ||
    fail 'changed destination index'
}

branches() {
  local event state
  for event in switched peer advanced late-default; do
    fixture "$event" default
    git -C "$LAND" branch other-work
    install_update
    inspect_update
    # Switch the destination from a separate Git process just as the detached
    # commit finishes. A peer can acquire the old branch in its own worktree.
    cat > "$LAND/.git/hooks/post-commit" <<'HOOK'
#!/usr/bin/env bash
set -eu
unset $(git rev-parse --local-env-vars)
case "$EVENT" in
  switched|peer)
    git -C "$LAND" switch -q other-work
    if [[ $EVENT == peer ]]; then git -C "$LAND" worktree add -q "$LAND-peer" "$BRANCH"; fi ;;
  advanced) git -C "$LAND" -c core.hooksPath=/dev/null commit -q --allow-empty -m concurrent ;;
esac
HOOK
    chmod +x "$LAND/.git/hooks/post-commit"
    if [[ $event == late-default ]]; then
      # Switch in a second process immediately before the fast-forward's
      # Git command, after the landing helper has finished its branch checks.
      mkdir "$dir/bin"
      cat > "$dir/bin/git" <<'SHIM'
#!/usr/bin/env bash
set -eu
if [[ ${1:-} == -C && ${2:-} == "$LAND" && ${3:-} == -c &&
      ( ${5:-} == update-ref || ${5:-} == merge ) ]]; then
  "$REAL_GIT" -C "$LAND" switch -q other-work
fi
exec "$REAL_GIT" "$@"
SHIM
      chmod +x "$dir/bin/git"
      REAL_GIT=$(type -P git) PATH="$dir/bin:$PATH" EVENT="$event" must_refuse land_update
    else
      EVENT="$event" must_refuse land_update
    fi
    [[ $(git -C "$APPLY" show HEAD:metadata) == new ]] || fail "$event discarded installer commit"
    if [[ $event == advanced ]]; then
      [[ $(git -C "$LAND" log -1 --format=%s) == concurrent ]] || fail 'overwrote concurrent commit'
    else
      state=$(git -C "$LAND" status --porcelain)
      [[ $(git -C "$LAND" branch --show-current) == other-work && -z $state &&
         $(git -C "$LAND" rev-parse other-work) == "$TOOL_BASE" &&
         $(git -C "$LAND" rev-parse "$BRANCH") == "$TOOL_BASE" ]] || fail "$event wrote to a switched checkout"
    fi
    if [[ $event == peer ]]; then
      [[ -z $(git -C "$LAND-peer" status --porcelain) ]] || fail 'dirtied peer checkout'
      echo mine > "$LAND-peer/mine"
      git -C "$LAND-peer" add mine
      git -C "$LAND-peer" -c core.hooksPath=/dev/null commit -qm peer
      [[ $(git -C "$LAND-peer" diff --name-only HEAD^ HEAD) == mine ]] || fail 'peer committed a reversal'
    fi
  done

  fixture before-commit
  install_update
  inspect_update
  git -C "$LAND" switch -qc other-work
  must_refuse land_update
  [[ $(git -C "$APPLY" rev-parse HEAD) == "$TOOL_BASE" ]] || fail 'committed after an entry branch switch'

  fixture shared
  install_update
  inspect_update
  PRIVATE_LAND=0 must_refuse land_update
  grep -Fq "$(git -C "$APPLY" rev-parse HEAD)" "$dir/output" || fail 'missing manual landing SHA'
  [[ $(git -C "$LAND" rev-parse HEAD) == "$TOOL_BASE" && -z $(git -C "$LAND" status --porcelain) ]] ||
    fail 'changed a reused managed checkout'

  fixture veto
  install_update
  inspect_update
  mkdir "$dir/custom hooks"
  git -C "$LAND" config core.hooksPath "$dir/custom hooks"
  cat > "$dir/custom hooks/reference-transaction" <<'HOOK'
#!/bin/sh
if [ "$1" = prepared ]; then cat > "$RECORDS"; exit 1; fi
HOOK
  chmod +x "$dir/custom hooks/reference-transaction"
  RECORDS="$dir/records" must_refuse land_update
  grep -q ' HEAD$' "$dir/records" || fail 'custom hook missed transaction stdin'
  [[ $(git -C "$APPLY" rev-parse HEAD) == "$TOOL_BASE" ]] || fail 'ignored transaction veto'
  mv "$dir/custom hooks/reference-transaction" "$dir/veto"
  land_update
  assert_complete

  fixture installed-hook
  git -C "$LAND" config core.hooksPath .githooks
  install_update
  mkdir "$APPLY/.githooks"
  cat > "$APPLY/.githooks/post-merge" <<'HOOK'
#!/bin/sh
echo "$1 $(git rev-parse HEAD)" >> "$NOTICE"
HOOK
  chmod +x "$APPLY/.githooks/post-merge"
  inspect_update
  NOTICE="$dir/notice" land_update
  [[ $(cat "$dir/notice") == "0 $(git -C "$LAND" rev-parse HEAD)" ]] || fail 'missed or repeated installed hook'
}

working_files() {
  fixture file-types default
  install_update
  mkdir "$APPLY/new"
  mv "$APPLY/roles/guide notes.md" "$APPLY/new/[guide]"$'\n''notes'
  printf '\0\1\377' > "$APPLY/new/blob"
  chmod +x "$APPLY/new/blob"
  ln -s metadata "$APPLY/link"
  echo local > "$LAND/untouched"
  inspect_update
  land_update
  [[ $(git -C "$LAND" rev-parse 'HEAD^{tree}') == "$(cat "$dir/inspected-tree")" &&
     $(git -C "$LAND" diff --name-only) == untouched &&
     $(cat "$LAND/untouched") == local && $(readlink "$LAND/link") == metadata &&
     -x "$LAND/new/blob" && ! -e "$LAND/roles/guide notes.md" ]] || fail 'failed file-type transfer'
  printf '\0\1\377' | cmp - "$LAND/new/blob" || fail 'changed binary contents'

  fixture checkout-hook
  cat > "$LAND/.git/hooks/post-checkout" <<'HOOK'
#!/bin/sh
echo hook > metadata
git add metadata
HOOK
  chmod +x "$LAND/.git/hooks/post-checkout"
  must_refuse run_block "$prepare"
  [[ $(git -C "$APPLY" show :metadata) == hook && $(cat "$LAND/metadata") == old ]] ||
    fail 'lost checkout hook output'

  fixture ff-veto default
  install_update
  inspect_update
  cat > "$LAND/.git/hooks/reference-transaction" <<'HOOK'
#!/bin/sh
if [ "$1" = prepared ] && grep -q ' refs/heads/trunk$'; then exit 1; fi
HOOK
  chmod +x "$LAND/.git/hooks/reference-transaction"
  must_refuse land_update
  [[ -z $(git -C "$LAND" status --porcelain) && $(git -C "$LAND" rev-parse HEAD) == "$TOOL_BASE" &&
     $(git -C "$APPLY" show HEAD:metadata) == new ]] || fail 'veto dirtied the destination'

  fixture noop
  run_block "$prepare"
  inspect_update
  land_update
  [[ ! -e $APPLY && $(git -C "$LAND" rev-parse HEAD) == "$TOOL_BASE" ]] || fail 'no-op made a commit'
}

loom_output() {
  local code tool_root=.loom
  for code in 75 3; do
    fixture "loom-$code" feature
    mkdir -p "$LAND/.loom/scripts"
    cat > "$LAND/.loom/scripts/resync-installed.sh" <<'LOOM'
#!/bin/sh
set -eu
[ "$1" = --output ] && [ "$2" = "$APPLY" ] && [ "$3" = --base ] && [ "$4" = "$TOOL_BASE" ] || exit 1
git worktree add -q --detach "$2" "$4"
echo resynced > "$2/metadata"
exit "$LOOM_RC"
LOOM
    chmod +x "$LAND/.loom/scripts/resync-installed.sh"
    git -C "$LAND" add .loom
    git -C "$LAND" commit -qm loom
    TOOL_BASE=$(git -C "$LAND" rev-parse HEAD)
    run_block "$prepare"
    [[ ! -e $APPLY ]] || fail 'precreated a Loom --output worktree'
    if [[ $code == 75 ]]; then
      LOOM_RC=$code run_block "$apply_block"
      inspect_update
      land_update
      [[ $(git -C "$LAND" show HEAD:metadata) == resynced ]] || fail 'missed staged Loom update'
    else
      LOOM_RC=$code must_refuse run_block "$apply_block"
      [[ $(git -C "$LAND" rev-parse HEAD) == "$TOOL_BASE" && -e $APPLY/metadata && ! -e $dir/inspected-tree ]] ||
        fail 'landed partial Loom resync'
    fi
  done
}

for runtime in .claude .agents; do
  SCRATCH="$scratch_root/$runtime"
  mkdir "$SCRATCH"
  update="$runtime/$REFERENCES/update-tools-update.md"
  landing="$runtime/$REFERENCES/update-tools-landing.md"
  entry=.claude/commands/repo/update-tools.md
  [[ $runtime != .agents ]] || entry=.agents/skills/repo-update-tools/SKILL.md
  for rel in "$update" "$landing" "$entry"; do
    grep -qxF -- "$rel" "$ROOT/.repo/resync-ignore" || fail "missing pin for $rel"
  done
  allocate=$(block "$ROOT/$update" 'mktemp -d "${TMPDIR')
  bind=$(block "$ROOT/$update" 'TOOL_ROOT="<tool-root>"')
  prepare=$(block "$ROOT/$update" 'worktree add --detach "$APPLY"')
  apply_block=$(block "$ROOT/$update" 'run_in="$APPLY"')
  stage=$(block "$ROOT/$landing" 'landing.sh" stage')
  inspect=$(block "$ROOT/$landing" '/inspected-tree")')
  land=$(block "$ROOT/$landing" 'landing.sh" land')
  previews "$ROOT/$update"
  interleaved_installs
  direct_updates
  collisions
  inspect_hooks
  branches
  working_files
  loom_output
  echo "ok: $runtime update-tools previews and landings"
done
