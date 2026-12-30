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
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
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

run_block() { # $1 = script, $2 = run name, $3 = its landing directory
  local code=${1//<this-repo>/$ROOT}
  LAND="$SCRATCH/$2" APPLY="${DIRECT_APPLY:-$SCRATCH/$2-stage}" LAND_SHAPE=tooling BRANCH=tooling \
    TOOL_BASE="$(git -C "$SCRATCH/$2-stage" rev-parse HEAD)" \
    CUR=main PROTECTION_SOURCE=test MSG=update \
    bash -e -c "${code//<landing-dir>/$3}" >/dev/null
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

interleave() { # $1 = landing guide, $2 = update guide
  local alloc snapshot stage land run first second
  alloc="$(block "$2" 'mktemp -d "${TMPDIR')"
  snapshot="$(block "$1" 'comm -13')"
  stage="$(block "$1" 'git -C "$APPLY" add --')"
  land="$(block "$1" '"$LAND_SHAPE" = "tooling"')"

  rm -rf "$SCRATCH"/first* "$SCRATCH"/second*
  for run in first second; do
    git init -q -b tooling "$SCRATCH/$run"
    echo old > "$SCRATCH/$run/metadata"
    echo old > "$SCRATCH/$run/hook"
    git -C "$SCRATCH/$run" add metadata hook
    git -C "$SCRATCH/$run" commit -qm base
    git -C "$SCRATCH/$run" worktree add -q --detach "$SCRATCH/$run-stage"
    echo new > "$SCRATCH/$run-stage/metadata"
  done
  echo new > "$SCRATCH/first-stage/hook"
  echo local > "$SCRATCH/second/hook"

  first="$(TMPDIR="$SCRATCH" bash -e -c "$alloc")"
  second="$(TMPDIR="$SCRATCH" bash -e -c "$alloc")"
  # The second run records and lands while the first sits between its
  # snapshot and its staging.
  run_block "$snapshot" first "$first"
  run_block "$snapshot" second "$second"
  run_block "$stage" second "$second"
  run_block "$land" second "$second"
  run_block "$stage" first "$first"
  run_block "$land" first "$first"

  [[ "$(git -C "$SCRATCH/first" diff --name-only HEAD^ HEAD)" == $'hook\nmetadata' ]] ||
    fail "$1: the first landing did not commit exactly hook and metadata"
  [[ "$(git -C "$SCRATCH/second" diff --name-only HEAD^ HEAD)" == metadata ]] ||
    fail "$1: the second landing did not commit exactly metadata"
  [[ "$(cat "$SCRATCH/second/hook")" == local ]] ||
    fail "$1: the second landing lost its unrelated local edit"
  for run in first second; do
    [[ ! -e "$SCRATCH/$run-stage" ]] || fail "$1: $run left its staging worktree"
  done
}

# $1 = fixture name: a tooling branch beside a staging worktree that holds an
# update of `metadata`, with its own landing directory in $dir.
fixture() {
  git init -q -b main "$SCRATCH/$1-repo"
  echo old > "$SCRATCH/$1-repo/metadata"
  git -C "$SCRATCH/$1-repo" add metadata
  git -C "$SCRATCH/$1-repo" commit -qm base
  git -C "$SCRATCH/$1-repo" worktree add -q -b tooling "$SCRATCH/$1"
  git -C "$SCRATCH/$1" worktree add -q --detach "$SCRATCH/$1-stage"
  echo new > "$SCRATCH/$1-stage/metadata"
  dir="$(mktemp -d "$SCRATCH/dir.XXXXXXXX")"
  base="$(git -C "$SCRATCH/$1" rev-parse HEAD)"
}

refusals() { # $1 = guide
  local snapshot stage land shim dir base peer
  snapshot="$(block "$1" 'comm -13')"
  stage="$(block "$1" 'git -C "$APPLY" add --')"
  land="$(block "$1" '"$LAND_SHAPE" = "tooling"')"
  rm -rf "$SCRATCH"/staged* "$SCRATCH"/switched* "$SCRATCH"/midway* "$SCRATCH"/late-switch* "$SCRATCH"/advanced* "$SCRATCH"/ignored* "$SCRATCH"/peer* "$SCRATCH"/direct*

  # A hook staged its own version of a path the update also writes.
  fixture staged
  echo hook > "$SCRATCH/staged-stage/metadata"
  git -C "$SCRATCH/staged-stage" add metadata
  echo new > "$SCRATCH/staged-stage/metadata"
  run_block "$snapshot" staged "$dir"
  if run_block "$stage" staged "$dir" 2>/dev/null; then
    fail "$1: staged over a hook-staged index"
  fi
  [[ "$(git -C "$SCRATCH/staged-stage" show :metadata)" == hook ]] ||
    fail "$1: the hook-staged version was replaced"

  # The landing checkout left the selected branch before the landing block.
  fixture switched
  run_block "$snapshot" switched "$dir"
  run_block "$stage" switched "$dir"
  git -C "$SCRATCH/switched" switch -q -c other
  if run_block "$land" switched "$dir" 2>/dev/null; then
    fail "$1: landed with the checkout on another branch"
  fi
  [[ "$(git -C "$SCRATCH/switched" rev-parse other)" == "$base" ]] ||
    fail "$1: the other branch moved"
  [[ "$(git -C "$SCRATCH/switched-stage" diff --cached --name-only)" == metadata ]] ||
    fail "$1: the staged update was not kept"

  # A post-commit hook switches the landing checkout while the update is
  # being committed. Both branches must stay at base and the detached
  # commit must remain available.
  fixture midway
  run_block "$snapshot" midway "$dir"
  run_block "$stage" midway "$dir"
  git -C "$SCRATCH/midway" branch other
  cat > "$SCRATCH/midway-repo/.git/hooks/post-commit" <<'HOOK'
#!/usr/bin/env bash
unset $(git rev-parse --local-env-vars)
git -C "$LAND" switch -q other
HOOK
  chmod +x "$SCRATCH/midway-repo/.git/hooks/post-commit"
  if run_block "$land" midway "$dir" 2>/dev/null; then
    fail "$1: claimed success after the post-commit branch switch"
  fi
  [[ "$(git -C "$SCRATCH/midway" branch --show-current)" == other ]] ||
    fail "$1: the post-commit branch switch did not run"
  [[ "$(git -C "$SCRATCH/midway" rev-parse other)" == "$base" ]] ||
    fail "$1: moved the other branch during landing"
  [[ "$(git -C "$SCRATCH/midway" rev-parse tooling)" == "$base" ]] ||
    fail "$1: advanced tooling after detecting the branch switch"
  [[ "$(git -C "$SCRATCH/midway-stage" show HEAD:metadata)" == new ]] ||
    fail "$1: did not keep the detached update commit"

  # A peer acquires the branch after LAND detaches. The publisher must
  # refuse before moving the ref or changing the peer's index or files.
  fixture peer
  run_block "$snapshot" peer "$dir"
  run_block "$stage" peer "$dir"
  shim='git() {
    command git "$@" || return
    if [[ $1 == -C && $2 == "$LAND" && $3 == switch && $4 == --detach ]]; then
      command git -C "$LAND" worktree add -q "$LAND-peer" tooling
    fi
  }'
  if run_block "$shim"$'\n'"$land" peer "$dir" 2>/dev/null; then fail "landed under a peer"; fi
  peer="$SCRATCH/peer-peer"
  [[ "$(git -C "$peer" rev-parse HEAD)" == "$base" && -z "$(git -C "$peer" status --porcelain)" ]] ||
    fail "$1: the peer inherited a staged reversal"
  echo mine > "$peer/mine"
  git -C "$peer" add mine
  git -C "$peer" commit -qm mine
  [[ "$(git -C "$peer" diff --name-only HEAD^ HEAD)" == mine ]] || fail "peer commit included update files"
  [[ "$(git -C "$SCRATCH/peer-stage" show HEAD:metadata)" == new ]] || fail "lost the detached update"

  # A post-checkout hook on the publisher changes LAND after branch acquisition.
  fixture late-switch
  run_block "$snapshot" late-switch "$dir"
  run_block "$stage" late-switch "$dir"
  git -C "$SCRATCH/late-switch" branch other
  cat > "$SCRATCH/late-switch-repo/.git/hooks/post-checkout" <<'HOOK'
#!/usr/bin/env bash
if [[ "$PWD" == */publisher ]]; then
  unset $(git rev-parse --local-env-vars)
  git -C "$LAND" switch -q other
fi
HOOK
  chmod +x "$SCRATCH/late-switch-repo/.git/hooks/post-checkout"
  if run_block "$land" late-switch "$dir" 2>/dev/null; then fail "landed after a late switch"; fi
  [[ "$(git -C "$SCRATCH/late-switch" branch --show-current)" == other ]] || fail "late switch did not run"
  [[ "$(git -C "$SCRATCH/late-switch" rev-parse other)" == "$base" &&
     "$(git -C "$SCRATCH/late-switch" rev-parse tooling)" == "$base" ]] || fail "late switch moved a branch"
  [[ "$(git -C "$SCRATCH/late-switch-stage" show HEAD:metadata)" == new ]] || fail "lost interrupted update"

  # A concurrent real commit on tooling must survive. Even a fast-forwardable
  # or tree-identical tip cannot replace the selected old value.
  fixture advanced
  run_block "$snapshot" advanced "$dir"
  run_block "$stage" advanced "$dir"
  shim='git() {
    command git "$@" || return
    if [[ $1 == -C && $2 == "$LAND" && $3 == switch && $4 == --detach ]]; then
      command git -C "$LAND" worktree add -q "$LAND-writer" tooling || return
      command git -C "$LAND-writer" commit -q --allow-empty -m concurrent || return
      command git -C "$LAND" worktree remove "$LAND-writer"
    fi
  }'
  if run_block "$shim"$'\n'"$land" advanced "$dir" 2>/dev/null; then fail "overwrote a newer tip"; fi
  [[ "$(git -C "$SCRATCH/advanced" log -1 --format=%s tooling)" == concurrent ]] || fail "lost concurrent commit"
  [[ "$(git -C "$SCRATCH/advanced-stage" show HEAD:metadata)" == new ]] || fail "lost detached update"

  # Direct Repo Skills updates are committed in LAND. Switch the actual
  # committing worktree during pre-commit, after the entry branch check.
  fixture direct
  local direct="$SCRATCH/direct"
  git -C "$direct" branch other
  echo new > "$direct/metadata"
  git -C "$direct" add metadata
  echo metadata > "$dir/changed.txt"
  cat > "$SCRATCH/direct-repo/.git/hooks/pre-commit" <<'HOOK'
#!/bin/sh
git switch -q other
HOOK
  chmod +x "$SCRATCH/direct-repo/.git/hooks/pre-commit"
  if DIRECT_APPLY="$direct" run_block "$land" direct "$dir" 2>/dev/null; then fail "committed on other"; fi
  [[ "$(git -C "$direct" branch --show-current)" == other ]] || fail "pre-commit switch did not run"
  [[ "$(git -C "$direct" rev-parse tooling)" == "$base" && "$(git -C "$direct" rev-parse other)" == "$base" ]] ||
    fail "a switched direct commit advanced a branch"
  [[ "$(git -C "$direct" show :metadata)" == new ]] || fail "lost direct update index"

  # Preserve an existing reference-transaction hook's veto and stdin, even
  # under a custom hooksPath. After removing the veto the same index commits.
  git -C "$direct" switch -q tooling
  mkdir "$dir/custom hooks"
  git -C "$direct" config core.hooksPath "$dir/custom hooks"
  cat > "$dir/custom hooks/reference-transaction" <<'HOOK'
#!/bin/sh
if [ "$1" = prepared ]; then cat > "$RECORDS"; exit 1; fi
HOOK
  chmod +x "$dir/custom hooks/reference-transaction"
  if RECORDS="$dir/input" DIRECT_APPLY="$direct" run_block "$land" direct "$dir" 2>/dev/null; then
    fail "bypassed the reference hook"
  fi
  grep -q ' refs/heads/tooling$' "$dir/input" || fail "existing hook missed the branch transaction"
  [[ "$(git -C "$direct" rev-parse tooling)" == "$base" ]] || fail "ignored hook veto"
  mv "$dir/custom hooks/reference-transaction" "$dir/veto"
  DIRECT_APPLY="$direct" run_block "$land" direct "$dir"
  [[ "$(git -C "$direct" show tooling:metadata)" == new && "$(git -C "$direct" rev-parse other)" == "$base" ]] ||
    fail "direct retry did not land on tooling"

  # A file that becomes tracked in the update must not replace an ignored
  # local file on checkout.
  fixture ignored
  echo tracked > "$SCRATCH/ignored-stage/local"
  run_block "$snapshot" ignored "$dir"
  run_block "$stage" ignored "$dir"
  echo local > "$SCRATCH/ignored-repo/.git/info/exclude"
  echo preserve > "$SCRATCH/ignored/local"
  if run_block "$land" ignored "$dir" 2>/dev/null; then
    fail "$1: landed over an ignored file"
  fi
  [[ "$(cat "$SCRATCH/ignored/local")" == preserve ]] ||
    fail "$1: replaced an ignored file"
  [[ "$(git -C "$SCRATCH/ignored" rev-parse tooling)" == "$base" ]] ||
    fail "$1: advanced tooling despite the ignored file collision"
  [[ "$(git -C "$SCRATCH/ignored-stage" show HEAD:local)" == tracked ]] ||
    fail "$1: did not keep the update after the ignored file collision"
}

for tool_root in .claude .agents; do
  update="$tool_root/$REFERENCES/update-tools-update.md"
  landing="$tool_root/$REFERENCES/update-tools-landing.md"
  for rel in "$update" "$landing"; do
    grep -qxF -- "$rel" "$ROOT/.repo/resync-ignore" ||
      fail "$rel is not pinned in .repo/resync-ignore"
    if grep -qE '/tmp/update-tools-(dryrun|would-update|pre|post|changed)\.txt' "$ROOT/$rel"; then
      fail "$rel writes a shared file list"
    fi
  done
  previews "$ROOT/$update"
  interleave "$ROOT/$landing" "$ROOT/$update"
  refusals "$ROOT/$landing"
  echo "ok: $tool_root update-tools previews and landings"
done
