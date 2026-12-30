#!/usr/bin/env bash
# Run a commit or fast-forward and print the SHA from its ref transaction.
# Usage: update-tools-land-ref.sh WORKTREE REF OLD_SHA commit|merge ARGS...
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
    # Git also writes per-worktree bookkeeping refs such as ORIG_HEAD.
    # Gate the HEAD/branch transaction and pass bookkeeping to existing hooks.
    touched=false
    seen_ref=false
    while read -r old new ref; do
      case "$ref" in
        HEAD|refs/heads/*)
          touched=true
          if [[ $old != "$UPDATE_TOOLS_BASE" || ( $ref != HEAD && $ref != "$UPDATE_TOOLS_REF" ) ]]; then
            echo "Refused unexpected update of $ref from $old." >&2
            exit 1
          fi
          [[ "$ref" != "$UPDATE_TOOLS_REF" ]] || seen_ref=true
          tip=$new
          ;;
      esac
    done <<< "$records"
    if [[ $touched == true ]]; then
      if actual=$(git symbolic-ref --quiet HEAD); then
        # Normal worktree operations cannot acquire an occupied branch.
        # Also refuse a branch already checked out twice with --force.
        worktrees=$(git worktree list --porcelain)
        owners=$(grep -Fxc "branch $actual" <<< "$worktrees") || exit 1
        [[ $owners == 1 ]] || { echo "Multiple worktrees own $actual." >&2; exit 1; }
      else
        [[ $? == 1 ]] || exit 1
        actual=HEAD
      fi
      if [[ $actual != "$UPDATE_TOOLS_REF" || $seen_ref != true ]]; then
        echo "Refused a commit or fast-forward outside $UPDATE_TOOLS_REF." >&2
        exit 1
      fi
    fi
    # Check the proposed commit, including changes made by pre-commit,
    # before Git publishes it. A dirty index after staging must not widen it.
    if [[ $touched == true && -n ${UPDATE_TOOLS_PATHS:-} ]]; then
      # Both lists are NUL-delimited: no quoting or splitting of pathnames.
      proposed="${UPDATE_TOOLS_RECEIPT%/*}/paths"
      git diff-tree -z --no-commit-id --no-renames --name-only -r "$UPDATE_TOOLS_BASE" "$tip" -- > "$proposed"
      while IFS= read -r -d '' path; do
        listed=false
        while IFS= read -r -d '' wanted; do
          [[ $wanted != "$path" ]] || listed=true
        done < "$UPDATE_TOOLS_PATHS"
        if [[ $listed != true ]]; then
          echo "Refused unexpected update path: $path" >&2
          exit 1
        fi
      done < "$proposed"
    fi
    if [[ -x "$original" ]]; then "$original" "$@" <<< "$records"; fi
    if [[ $touched == true ]]; then printf '%s\n' "$tip" > "$UPDATE_TOOLS_RECEIPT"; fi
  elif [[ -x "$original" ]]; then
    exec "$original" "$@"
  fi
  exit 0
fi

checkout=$1
export UPDATE_TOOLS_REF=$2 UPDATE_TOOLS_BASE=$3
shift 3
case "$1" in commit|merge) ;; *) echo "Expected commit or merge." >&2; exit 2 ;; esac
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
# Install dispatchers for events, even when the current checkout has no
# hook yet. A fast-forward can install post-merge or change its target.
for hook in pre-commit prepare-commit-msg commit-msg post-commit post-rewrite \
            pre-merge-commit post-merge post-index-change; do
  ln -s reference-transaction "$guard/$hook"
done
git -C "$checkout" -c core.hooksPath="$guard" "$@" >&2
cat "$UPDATE_TOOLS_RECEIPT"
