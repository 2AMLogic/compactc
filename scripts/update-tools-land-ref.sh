#!/usr/bin/env bash
# Run a commit or fast-forward and print the SHA from its ref transaction.
# Usage: update-tools-land-ref.sh WORKTREE REF OLD_SHA commit TREE MESSAGE | merge COMMIT
# Git calls the prepared hook after resolving and locking the destination.
set -eu

name=${0##*/}
if [[ $name != update-tools-land-ref.sh ]]; then
  # Child commands launched by repository hooks should see their original
  # config and hooks. Only the guarded command uses the temporary hooksPath.
  if [[ -n ${UPDATE_TOOLS_GIT_PARAMS:-} ]]; then
    export GIT_CONFIG_PARAMETERS=$UPDATE_TOOLS_GIT_PARAMS
  else
    unset GIT_CONFIG_PARAMETERS
  fi
  # Relative hooksPath can point into the tree just installed by a merge.
  original="$(git rev-parse --path-format=absolute --git-path hooks)/$name"
  if [[ $name == reference-transaction && $1 == prepared ]]; then
    records=$(cat)
    # Git includes HEAD in a named branch transaction in its owning checkout.
    # Require both records before changing files: both refs are then locked.
    seen_head=false
    seen_ref=false
    tip=
    while read -r old new ref; do
      case "$ref" in
        HEAD|refs/heads/*)
          if [[ $old != "$UPDATE_TOOLS_BASE" || ( $ref != HEAD && $ref != "$UPDATE_TOOLS_REF" ) ]]; then
            echo "Refused unexpected update of $ref from $old." >&2
            exit 1
          fi
          [[ $ref != HEAD ]] || seen_head=true
          [[ $ref != "$UPDATE_TOOLS_REF" ]] || seen_ref=true
          tip=$new
          ;;
      esac
    done <<< "$records"
    if [[ -n $tip ]]; then
      if [[ $seen_head != true || $seen_ref != true ]]; then
        echo "Refused transaction outside the owning worktree for $UPDATE_TOOLS_REF." >&2
        exit 1
      fi
      if actual=$(git symbolic-ref --quiet HEAD); then
        # Also refuse a branch already checked out twice using --force.
        worktrees=$(git worktree list --porcelain)
        owners=$(grep -Fxc "branch $actual" <<< "$worktrees") || exit 1
        [[ $owners == 1 ]] || { echo "Multiple worktrees own $actual." >&2; exit 1; }
      else
        [[ $? == 1 ]] || exit 1
        actual=HEAD
      fi
      [[ $actual == "$UPDATE_TOOLS_REF" ]] || exit 1
      if [[ -n ${UPDATE_TOOLS_TREE:-} ]]; then
        if [[ $(git rev-parse --verify "$tip^{tree}") != "$UPDATE_TOOLS_TREE" ]]; then
          echo "Refused commit: its tree differs from the inspected installer output." >&2
          exit 1
        fi
      elif [[ $tip != "$UPDATE_TOOLS_COMMIT" ]]; then
        echo "Refused fast-forward to an unexpected commit." >&2
        exit 1
      fi
    fi
    if [[ -x "$original" ]]; then "$original" "$@" <<< "$records"; fi
    if [[ -n $tip ]]; then
      if [[ -n ${UPDATE_TOOLS_COMMIT:-} ]]; then
        # Ordinary merge updates the index before locking the branch. Apply
        # this delta only after the branch and HEAD are locked and all vetoes
        # have cleared. --index requires the affected working files to match.
        for operation in MERGE_HEAD CHERRY_PICK_HEAD REVERT_HEAD rebase-merge rebase-apply sequencer; do
          state=$(git rev-parse --git-path "$operation")
          [[ ! -e "$state" ]] || { echo "Git operation in progress: $state" >&2; exit 1; }
        done
        git diff --cached --quiet --no-ext-diff --ignore-submodules=none HEAD -- ||
          { echo "Refused fast-forward over a changed index." >&2; exit 1; }
        git apply --index --whitespace=nowarn -- "$UPDATE_TOOLS_PATCH"
        [[ $(git write-tree) == "$(git rev-parse "$tip^{tree}")" ]] ||
          { echo "Index differs from installer tree. Inspect the checkout." >&2; exit 1; }
      fi
      printf '%s\n' "$tip" > "$UPDATE_TOOLS_RECEIPT"
    fi
  elif [[ -x "$original" ]]; then
    exec "$original" "$@"
  fi
  exit 0
fi

checkout=$1
export UPDATE_TOOLS_REF=$2
UPDATE_TOOLS_BASE=$(git -C "$checkout" rev-parse --verify --end-of-options "$3^{commit}")
export UPDATE_TOOLS_BASE
shift 3
unset UPDATE_TOOLS_TREE UPDATE_TOOLS_COMMIT
case "$1" in
  commit)
    export UPDATE_TOOLS_TREE=${2:?expected tree}
    set -- commit -m "${3:?commit subject}"
    ;;
  merge)
    UPDATE_TOOLS_COMMIT=$(git -C "$checkout" rev-parse --verify --end-of-options "${2:?expected commit}^{commit}")
    export UPDATE_TOOLS_COMMIT
    [[ $UPDATE_TOOLS_REF == refs/heads/* ]] || { echo "Expected a branch ref." >&2; exit 1; }
    git check-ref-format "$UPDATE_TOOLS_REF" || exit 1
    git -C "$checkout" merge-base --is-ancestor "$UPDATE_TOOLS_BASE" "$UPDATE_TOOLS_COMMIT" ||
      { echo "Expected a fast-forward." >&2; exit 1; }
    set -- update-ref -m "merge $UPDATE_TOOLS_COMMIT: Fast-forward" --stdin
    ;;
  *) echo "Expected commit or merge." >&2; exit 2 ;;
esac
export UPDATE_TOOLS_GIT_PARAMS=${GIT_CONFIG_PARAMETERS-}
# Keep the temporary hooks on the repository filesystem, including when the
# file lists under TMPDIR are on a noexec mount.
git_dir=$(git -C "$checkout" rev-parse --absolute-git-dir)
guard=$(mktemp -d "$git_dir/update-tools-hooks.XXXXXXXX")
trap 'rm -f -- "$guard"/*; rmdir -- "$guard"' EXIT
export UPDATE_TOOLS_RECEIPT="$guard/commit"

# Keep a private executable copy through commit hooks and the ref write.
# Git silently skips a hook on a noexec mount, so check before committing.
cp "$0" "$guard/reference-transaction"
chmod +x "$guard/reference-transaction"
if [[ ! -x "$guard/reference-transaction" ]]; then
  echo "Cannot execute the transaction hook in $guard. Inspect $checkout." >&2
  exit 1
fi
# Forward hooks invoked during commit using their original configuration.
for hook in pre-commit prepare-commit-msg commit-msg post-commit post-rewrite post-index-change; do
  ln -s reference-transaction "$guard/$hook"
done
if [[ -n ${UPDATE_TOOLS_COMMIT:-} ]]; then
  export UPDATE_TOOLS_PATCH="$guard/update.patch"
  git -C "$checkout" diff --binary --full-index --no-ext-diff --no-textconv --no-renames \
    --src-prefix=a/ --dst-prefix=b/ "$UPDATE_TOOLS_BASE" "$UPDATE_TOOLS_COMMIT" -- > "$UPDATE_TOOLS_PATCH"
  git -C "$checkout" -c core.hooksPath="$guard" "$@" >&2 <<TRANSACTION
update $UPDATE_TOOLS_REF $UPDATE_TOOLS_COMMIT $UPDATE_TOOLS_BASE
update ORIG_HEAD $UPDATE_TOOLS_BASE
TRANSACTION
  # Resolve post-merge against the newly installed tree.
  git -C "$checkout" hook run --ignore-missing post-merge -- 0 >&2 || true
else
  git -C "$checkout" -c core.hooksPath="$guard" "$@" >&2
fi
cat "$UPDATE_TOOLS_RECEIPT"
