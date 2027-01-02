#!/usr/bin/env bash
# Stage and inspect a private installer worktree, then deliver that exact tree.
# stage DIR BASE
# land  DIR BASE LAND BRANCH SHAPE PRIVATE_LAND MESSAGE
set -eu

action=$1
dir=$2
base=$3
apply="$dir/worktree"
paths="$dir/changed.txt"
inspect="$dir/inspected-tree"

die() { echo "$*" >&2; exit 1; }
root=$(git -C "$apply" rev-parse --show-toplevel) || die "Missing installer worktree at $apply."
[[ $root == "$(cd "$apply" && pwd -P)" ]] || die "Expected a worktree root at $apply."

stage() {
  [[ $(git -C "$apply" rev-parse HEAD) == "$base" ]] || die "Installer base moved in $apply."
  git -C "$apply" diff --cached --quiet --no-ext-diff --ignore-submodules=none HEAD -- ||
    die "Inspect the existing index in $apply before staging the update."

  git -C "$apply" diff --name-only --no-renames -z HEAD -- > "$paths"
  git -C "$apply" ls-files --others --exclude-standard -z >> "$paths"
  if [[ -s $paths ]]; then
    git -C "$apply" --literal-pathspecs add --pathspec-from-file="$paths" --pathspec-file-nul
  fi
  # Hooks may run during staging. All installer output must be in the index.
  git -C "$apply" diff --quiet --no-ext-diff --ignore-submodules=none -- ||
    die "Unstaged changes remain in $apply."
  git -C "$apply" ls-files --others --exclude-standard -z > "$dir/unstaged"
  [[ ! -s "$dir/unstaged" ]] || die "Untracked files remain in $apply."
  tree=$(git -C "$apply" write-tree)
  git -C "$apply" diff --stat "$base" "$tree" --
  git -C "$apply" diff --numstat "$base" "$tree" --
  printf '%s\n' "$tree" > "$inspect"
}

deliver_uncommitted() {
  # Apply the inspected delta without writing the operator's index.
  git -C "$apply" diff --binary --full-index --no-ext-diff --no-textconv --no-renames \
    --src-prefix=a/ --dst-prefix=b/ "$base" "$tree" -- > "$dir/update.patch"
  git -C "$land" apply --whitespace=nowarn -- "$dir/update.patch" ||
    die "Could not apply the update cleanly. Inspect $apply."
  echo "Applied the update in $land for manual review."
  # Remove only the delivered changes from the private checkout. Later edits
  # there stop cleanup and the regular worktree remove stays safe.
  git -C "$apply" apply --reverse --index --whitespace=nowarn -- "$dir/update.patch" ||
    die "Update delivered. Inspect the remaining files in $apply."
}

fast_forward() {
  local current update helper
  helper="$(dirname "$0")/update-tools-land-ref.sh"
  [[ -z $(git -C "$apply" branch --show-current) ]] || die "Expected a detached worktree at $apply."
  current=$(git -C "$apply" rev-parse HEAD)
  if [[ $current == "$base" ]]; then
    update=$("$helper" "$apply" HEAD "$base" commit "$tree" "$msg") ||
      die "Commit refused. Inspect the index in $apply."
  else
    # Retry a refused landing with the original detached installer commit.
    [[ $(git -C "$apply" rev-parse "$current^{tree}") == "$tree" &&
       $(git -C "$apply" show -s --format=%P "$current") == "$base" ]] ||
      die "Unexpected commit in $apply."
    update=$current
  fi

  if [[ $shape == tooling && $private_land != 1 ]]; then
    die "Manual landing required. Update $update is kept in $apply for the owner of $land."
  fi
  "$helper" "$land" "refs/heads/$branch" "$base" merge "$update" ||
    die "Fast-forward refused. Update $update is kept in $apply."
  git -C "$land" merge-base --is-ancestor "$update" "refs/heads/$branch" ||
    die "Branch $branch does not contain $update. Inspect $apply."
  echo "Landed $update on $branch."
}

land_update() {
  local land=$1 branch=$2 shape=$3 private_land=$4 msg=$5 tree
  case "$shape" in
    default|feature|tooling) [[ -n $branch ]] || die "Expected a destination branch." ;;
    uncommitted) ;;
    *) die "Unknown landing shape: $shape" ;;
  esac
  [[ $(git -C "$land" branch --show-current) == "$branch" && $(git -C "$land" rev-parse HEAD) == "$base" ]] ||
    die "The selected branch or tip moved. Inspect the update in $apply."
  tree=$(cat "$inspect")
  [[ $(git -C "$apply" cat-file -t "$tree") == tree ]] || die "Missing inspected tree in $apply."
  if [[ $tree == "$(git -C "$apply" rev-parse "$base^{tree}")" ]]; then
    echo "Already current."
  elif [[ $shape == uncommitted ]]; then
    deliver_uncommitted
  else
    fast_forward
  fi
  git -C "$land" -c status.showUntrackedFiles=normal worktree remove "$apply" ||
    die "Inspect the remaining working files in $apply."
}

case "$action" in
  stage) stage ;;
  land) shift 3; land_update "$@" ;;
  *) die "Expected stage or land." ;;
esac
