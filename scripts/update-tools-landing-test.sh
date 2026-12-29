#!/usr/bin/env bash
# Regression for the local patch to the update-tools landing guides (PR #76):
# two interleaved landings must each commit exactly their own files, a
# hook-staged index must survive, and a landing checkout switched to another
# branch must not be written to. Runs the
# bash blocks of the installed guides in disposable repositories, and checks
# that both guides stay pinned against a resync.
#
# usage: scripts/update-tools-landing-test.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
GUIDE=skills/repo/references/update-tools-landing.md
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
  LAND="$SCRATCH/$2" APPLY="$SCRATCH/$2-stage" LAND_SHAPE=tooling BRANCH=tooling \
    CUR=main PROTECTION_SOURCE=test MSG=update \
    bash -e -c "${1//<landing-dir>/$3}" >/dev/null
}

interleave() { # $1 = guide
  local alloc snapshot stage land run first second
  alloc="$(block "$1" 'mktemp -d')"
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
  for run in first second; do
    [[ ! -e "$SCRATCH/$run-stage" ]] || fail "$1: $run left its staging worktree"
  done
}

# $1 = fixture name: a tooling branch beside a staging worktree that holds an
# update of `metadata`, with its own landing directory in $dir.
fixture() {
  git init -q -b tooling "$SCRATCH/$1"
  echo old > "$SCRATCH/$1/metadata"
  git -C "$SCRATCH/$1" add metadata
  git -C "$SCRATCH/$1" commit -qm base
  git -C "$SCRATCH/$1" worktree add -q --detach "$SCRATCH/$1-stage"
  echo new > "$SCRATCH/$1-stage/metadata"
  dir="$(mktemp -d "$SCRATCH/dir.XXXXXXXX")"
  base="$(git -C "$SCRATCH/$1" rev-parse HEAD)"
}

refusals() { # $1 = guide
  local snapshot stage land shim dir base
  snapshot="$(block "$1" 'comm -13')"
  stage="$(block "$1" 'git -C "$APPLY" add --')"
  land="$(block "$1" '"$LAND_SHAPE" = "tooling"')"
  rm -rf "$SCRATCH"/staged* "$SCRATCH"/switched* "$SCRATCH"/midway*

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

  # It left between the on-branch check and the fast-forward.
  fixture midway
  run_block "$snapshot" midway "$dir"
  run_block "$stage" midway "$dir"
  git -C "$SCRATCH/midway" branch other
  shim='git() { if [[ " $* " == *" merge --ff-only "* ]]; then command git -C "$LAND" switch -q other; fi; command git "$@"; }'
  if run_block "$shim"$'\n'"$land" midway "$dir" 2>/dev/null; then
    fail "$1: claimed a landing the branch does not hold"
  fi
  [[ -d "$SCRATCH/midway-stage" ]] || fail "$1: removed the staging worktree"
}

for tool_root in .claude .agents; do
  rel="$tool_root/$GUIDE"
  grep -qxF -- "$rel" "$ROOT/.repo/resync-ignore" ||
    fail "$rel is not pinned in .repo/resync-ignore"
  if grep -qE '/tmp/update-tools-(pre|post|changed)\.txt' "$ROOT/$rel"; then
    fail "$rel writes a shared file list"
  fi
  interleave "$ROOT/$rel"
  refusals "$ROOT/$rel"
  echo "ok: $rel"
done
