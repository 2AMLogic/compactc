# `/repo:update-tools` Reference — Update (step 4)

Companion to `commands/repo/update-tools.md` (step 4). Read this before running step 4 of the command, before the first `--dry-run`. Follow the inline order, including the confirmation gates and private installer worktree, before applying.

**Never offer a dev-mode tool (step 1/3) an update here — not even when its
source clone reports behind in step 3.** There is nothing to update: the
installed files already are the source clone. Running an installer/updater
over a dev install anyway would replace its symlinks with rendered copies,
silently ending the live-editing setup `--dev` exists to provide, with no
signal to the operator that it happened — exactly the harm this whole check
exists to prevent. If the report showed the source clone behind its remote,
the fix is a plain `git -C <source> pull` on that clone, run by the operator
directly — outside this update flow, not through it.

**Commit drift is offered on exactly the same terms as version drift.** A tool
reported `current, but N commits behind source HEAD` (step 3) goes into the same
confirmation prompt as a `STALE` one, with its distance shown, and is updated
only if the user approves it. The update mechanism does not care which signal
triggered it: the resync/installer paths below are idempotent and re-runnable
(Safety Rule 2) and they install whatever is at the source clone's
`origin/HEAD` — which *is* the unreleased work the commit-drift row is
reporting. Two things do not change: it is never auto-applied just because an
unchanged version number makes it look like a no-op (Safety Rule 1 applies
unchanged — it is a real code change), and a tool whose commit drift came back
**unknown** is never offered an update on that basis, because nothing was
actually compared.

**Frozen components are the one status an ordinary re-run does NOT fix, so
report the trade-off instead of quietly escalating.** A skill lands in
`skipped_overrides` precisely because the consumer edited it; the installer's
default is to preserve that edit, and re-running the installer without
`--force` skips it again and reports the identical status next pass. Only
`<source>/scripts/install-anvil.sh --force <this-repo>` overwrites it — and `--force` is
**global, not per-skill**: it overwrites *every* consumer-modified skill body
plus the lib override assets, with no undo. So for a tool reported
`current, but N skill(s) frozen behind`:

- Offer the plain (non-`--force`) re-run only if the status line also
  reports commit drift (`; also M commits behind source HEAD`) — that still upgrades the unmodified components, and leaves the
  frozen ones exactly where they were.
- Never add `--force` on your own initiative, and never treat a frozen count as
  license to escalate. Surface the choice explicitly, with the per-skill frozen
  versions from step 3 and the preview command, and let the operator decide
  which local edits they are willing to lose:

  ```bash
  # Preview exactly what --force would overwrite, per frozen skill:
  diff -ru <source>/anvil/skills/<name> <this-repo>/.anvil/skills/<name>
  ```

- A frozen component the operator intends to keep edited is a legitimate steady
  state, not a defect. Say so rather than re-reporting it as an action item
  every pass: the value of the row is that the gap is *visible*, not that it
  must be closed. It belongs in the report unconditionally, but in the
  confirmation prompt only as information unless the operator asks for
  `--force`.

#### Select the landing checkout before anything is previewed, applied or staged

Select the destination checkout (`$LAND`), branch and original commit before
the first preview. The confirmed installer writes into a private worktree
(`$APPLY`) at that commit. Step 5 delivers its inspected tree to the
selected destination.

Detect whether `<this-repo>`'s own default branch is push-protected,
mirroring `.loom/scripts/land-resync-commit.sh`'s
`default_branch_requires_pr()` exactly — same fail-closed-on-error /
fail-open-when-undetectable split, same `PROTECTION_SOURCE` side effect
(lines 598–625 as of commit `082176e`). Reuse the *pattern* here; this
command does not source that script:

```bash
DEFAULT=$(git -C <this-repo> symbolic-ref --quiet --short refs/remotes/origin/HEAD | sed 's#^origin/##')
DEFAULT=${DEFAULT:-main}
CUR=$(git -C <this-repo> branch --show-current) || exit 1

# Try the rulesets API, fall back to legacy branch protection, and treat
# ANY API failure or unparseable answer as protected — never assume
# unprotected on ambiguity. {owner}/{repo} here is gh's own placeholder for
# *this* repo's `origin` remote (the consumer being updated) — resolved
# from cwd, exactly like step 1's tool discovery. Do NOT substitute the
# tool-source-repo slug step 2's version check reads; that is a different
# repo answering a different question.
#
# Records WHY in PROTECTION_SOURCE at each protected return, so step 5's
# report can name the reason instead of just "protected" (same side effect,
# same strings as the mirrored function).
PROTECTION_SOURCE=""
default_branch_requires_pr() {
  if [ "$FORCE_BRANCH" = "1" ]; then
    PROTECTION_SOURCE="--branch forced the branch + PR path (detection skipped)"
    return 0
  fi
  # Fail OPEN in the two cases where detection cannot run *at all*, exactly
  # as the mirrored function does — a Gitea forge, or no `gh` on PATH.
  # This is deliberate, not an oversight: these are the scenarios `--branch`
  # exists for, and failing closed here would both diverge silently from
  # land-resync-commit.sh and make the flag redundant (every non-GitHub repo
  # would take the branch + PR path whether or not it needed one).
  case "$(printf '%s' "${LOOM_FORGE_TYPE:-}" | tr '[:upper:]' '[:lower:]')" in
    gitea) return 1 ;;                         # fail open — pass --branch if it does need a PR
  esac
  command -v gh >/dev/null 2>&1 || return 1    # fail open — same reason
  # From here on the forge *was* asked, so an unhelpful answer fails CLOSED.
  local rule_types
  if ! rule_types="$(cd <this-repo> && gh api "repos/{owner}/{repo}/rules/branches/$DEFAULT" --jq '.[].type' 2>/dev/null)"; then
    PROTECTION_SOURCE="rules API call failed — assumed protected (fail closed)"
    return 0
  fi
  if grep -qvE '^[A-Za-z0-9_]*$' <<< "$rule_types"; then
    PROTECTION_SOURCE="rules API answer unparseable — assumed protected (fail closed)"
    return 0
  fi
  if grep -qxE 'pull_request|required_status_checks' <<< "$rule_types"; then
    PROTECTION_SOURCE="ruleset rule(s): $(grep -xE 'pull_request|required_status_checks' <<< "$rule_types" | tr '\n' ' ' | sed 's/ $//')"
    return 0
  fi
  local legacy
  legacy="$(cd <this-repo> && gh api "repos/{owner}/{repo}/branches/$DEFAULT/protection" \
    --jq '[.required_pull_request_reviews, .required_status_checks] | map(select(. != null)) | length' 2>/dev/null || true)"
  if [[ "$legacy" =~ ^[0-9]+$ && "$legacy" -gt 0 ]]; then
    PROTECTION_SOURCE="legacy branch protection (PR reviews / status checks required)"
    return 0
  fi
  return 1   # the forge definitively answered "no rules"
}
```

`FORCE_BRANCH=1` is what `--branch` sets — the escape hatch for exactly the
two fail-open cases above, where the detection cannot run at all (a
non-GitHub remote with no `gh api` to answer it, or a Gitea forge). On
those remotes the detector reports "unprotected" because it has no evidence
either way, so `--branch` is how the operator supplies that evidence by
hand and forces the branch + PR path.

Now choose the checkout, in this priority order: `--branch` wins from
**either** branch; a feature checkout keeps its ordinary path only when the
flag is absent; an ordinary default-branch call still gets the protection
check. With `--no-commit` / `--stage-only` (`NO_COMMIT=1`), the current
checkout receives the uncommitted update.

```bash
# Destination for the finished update.
LAND="<this-repo>"
BRANCH="$CUR"
PRIVATE_LAND=0  # Loom may return a checkout already in use.
if [ "${NO_COMMIT:-0}" = "1" ]; then
  LAND_SHAPE="uncommitted"        # --no-commit / --stage-only: nothing is landed
elif [ -z "$CUR" ] && [ "${FORCE_BRANCH:-0}" != 1 ]; then
  echo "Select a branch for the update or use --branch." >&2; exit 1
elif [ "${FORCE_BRANCH:-0}" = "1" ]; then
  default_branch_requires_pr      # FORCE_BRANCH short-circuits it: "protected", with PROTECTION_SOURCE set
  LAND_SHAPE="tooling"            # --branch wins from EITHER branch
elif [ "$CUR" != "$DEFAULT" ]; then
  LAND_SHAPE="feature"            # deliver to the current feature branch
elif default_branch_requires_pr; then
  LAND_SHAPE="tooling"            # on the default branch, and it is protected
else
  LAND_SHAPE="default"            # on the default branch, unprotected: land on it
fi

if [ "$LAND_SHAPE" = "tooling" ]; then
  WANT_BRANCH="tooling/update-<tool>-<new>"   # requested name; may be rewritten below
  git -C <this-repo> fetch origin "$DEFAULT" --quiet
  if [ -x <this-repo>/.loom/scripts/worktree.sh ] && [ -n "${ISSUE_NUMBER:-}" ]; then
    # A Loom-managed repo, and this run is already attached to a real issue
    # number: use the repo's own worktree helper — never a bare
    # `git worktree add` — it is what writes the `.loom-managed` sentinel
    # that authorizes later cleanup. Do not invent an issue number to
    # unlock this arm; the ordinary ad hoc invocation has none.
    #
    # Ask for JSON and take the path the helper REPORTS. Its directory is
    # not always `.loom/worktrees/issue-$ISSUE_NUMBER`: under an external
    # worktree root (`worktree.root`, LOOM_WORKTREE_ROOT) it is namespaced
    # as `.loom/worktrees/<repo-basename>/issue-$ISSUE_NUMBER`, and a path
    # reconstructed from the number does not exist (repo#1404).
    #
    # NOTE: worktree.sh ALWAYS rewrites a custom branch argument to
    # `feature/<arg>` (BRANCH_NAME="feature/$CUSTOM_BRANCH", and it prints
    # "Custom branch '…' resolved to '…' (feature/ prefix applied)"), so the
    # branch this creates is `feature/tooling/update-<tool>-<new>`, NOT the
    # name passed in — read the real one below, never $WANT_BRANCH.
    if ! WT_JSON="$(<this-repo>/.loom/scripts/worktree.sh --json "$ISSUE_NUMBER" "$WANT_BRANCH")"; then
      echo "ERROR: worktree.sh could not prepare the tooling worktree for issue $ISSUE_NUMBER — stopping before any update." >&2
      exit 1
    fi
    WT="$(printf '%s\n' "$WT_JSON" | jq -r '.worktreePath // empty' 2>/dev/null)"
  else
    # No issue number in scope (the normal case for an ad hoc
    # /repo:update-tools run): a plain worktree following the same
    # conventions the helper would use — off origin/$DEFAULT, not off
    # local $DEFAULT, under .loom/worktrees/ when this is a Loom-managed
    # repo, otherwise a sibling scratch directory. `git worktree add -b`
    # takes the name literally — no prefix is applied on this path.
    WT_ROOT="<this-repo>/.loom/worktrees"; [ -d "<this-repo>/.loom" ] || WT_ROOT="${TMPDIR:-$(dirname "$LAND")}"
    mkdir -p "$WT_ROOT" || exit 1
    private_root=$(mktemp -d "$WT_ROOT/tooling-update-XXXXXXXX") || exit 1
    WT="$private_root/worktree"
    git -C <this-repo> worktree add -b "$WANT_BRANCH" "$WT" "origin/$DEFAULT" \
      || { echo "ERROR: could not create the tooling worktree $WT — stopping before any update." >&2; exit 1; }
    PRIVATE_LAND=1
  fi
  # Either arm: $WT must be an existing checkout that is its own repo root.
  # `git -C` on any other existing directory under <this-repo> walks UP into
  # <this-repo>, and the commit would land on whatever branch it is on — the
  # very thing the tooling shape exists to avoid.
  if [ ! -d "$WT" ] || [ "$(cd "$WT" && pwd -P)" != "$(git -C "$WT" rev-parse --show-toplevel 2>/dev/null)" ]; then
    echo "ERROR: no usable tooling worktree at '$WT' — stopping before any update." >&2
    exit 1
  fi
  # The two paths above end up with differently-shaped branch names
  # (`feature/tooling/update-…` vs. `tooling/update-…`). Never reuse
  # $WANT_BRANCH for the push or the PR — ask the worktree what it is
  # actually on, which also covers worktree.sh's "directory already exists"
  # fast path (it reuses that worktree's current branch, typically
  # `feature/issue-$ISSUE_NUMBER`, and creates nothing new):
  BRANCH="$(git -C "$WT" symbolic-ref --short HEAD)"
  # …and because of that fast path the answer must be CHECKED, not just read
  # (repo#1611). When `.loom/worktrees/issue-$ISSUE_NUMBER` already exists,
  # worktree.sh hands it back as is — on whatever branch it is on,
  # `feature/issue-$ISSUE_NUMBER` typically — while its JSON still reports
  # the REQUESTED name under `branchName`, so neither that field nor
  # $WANT_BRANCH says where a commit would land. The only tooling branches
  # are the two names the arms above create; anything else, or a detached
  # HEAD (which prints nothing), is some other work's branch.
  if [ "$BRANCH" != "$WANT_BRANCH" ] && [ "$BRANCH" != "feature/$WANT_BRANCH" ]; then
    echo "ERROR: the worktree at '$WT' is on '${BRANCH:-a detached HEAD}', not a tooling branch — worktree.sh reused the existing issue-$ISSUE_NUMBER worktree instead of creating one. Re-run with no issue number in scope, so the plain arm creates a separate tooling worktree — stopping before any update." >&2
    exit 1
  fi
  LAND="$WT"
fi
base_ref=HEAD
if [ -n "$BRANCH" ]; then base_ref="refs/heads/$BRANCH"; fi
TOOL_BASE=$(git -C "$LAND" rev-parse --verify "$base_ref^{commit}") || exit 1
```

On the **default** or **feature** shape the destination is the current
checkout. On **tooling**, `$BRANCH` is the actual branch of the selected
tooling worktree. On **uncommitted** (`--no-commit` / `--stage-only`), the
destination receives the inspected patch as uncommitted files.

Before the first preview, reserve one private directory **outside the
checkouts** for this tool. By default it sits beside the landing checkout
on the same filesystem. To override the location, set `TMPDIR` to an absolute,
writable directory that permits executing the installer and Git hooks.
Run this once and save the path:

```bash
mktemp -d "${TMPDIR:-$(dirname "$LAND")}/repo-landing.XXXXXXXX"
```

Replace `<landing-dir>` with that literal absolute path in all steps.
Keep it through retries. Remove the private files after success, or after
a skipped preview. If it still contains a worktree, keep it for recovery.

```bash
APPLY="<landing-dir>/worktree"
TOOL_ROOT="<tool-root>"
RESYNC=("./$TOOL_ROOT/scripts/resync-installed.sh")
if [ "$TOOL_ROOT" = .loom ]; then
  # Loom resolves its target through the primary checkout. --output creates
  # the detached worktree itself; a dry run removes its own preview checkout.
  RESYNC+=("--output" "$APPLY" "--base" "$TOOL_BASE")
fi
```

Update the resolved source clone with `git -C <source> pull --ff-only`
first. For tools with a C7 resync, run the captured dry-run below from
`$LAND`, report its overwrite paths and obtain the operator's choice.
Installer-only tools use the same private destination after confirmation.

**After confirmation, prepare the installer worktree.** For a Loom resync,
leave `$APPLY` absent for `--output`. For other tools, create it now.
For an explicitly chosen full installer (including a separately confirmed
Loom reinstall), set `FULL_INSTALL=1` before this block.
If checkout hooks leave any staged or working files, stop before the installer
and report the private path. A concurrent edit in `$LAND` is never input
to the installer.

```bash
if [ "$TOOL_ROOT" != .loom ] || [ "${FULL_INSTALL:-0}" = 1 ]; then
  git -C "$LAND" worktree add --detach "$APPLY" "$TOOL_BASE" || exit 1
  dirty=$(git -C "$APPLY" status --porcelain --untracked-files=all) || exit 1
  if [ -n "$dirty" ]; then
    printf 'Checkout hook left local changes in %s:\n%s\n' "$APPLY" "$dirty" >&2
    exit 1
  fi
fi
```

**Run the tool's updater once.** For C7 resyncs, use the same source as
the preview. Repo Skills accepts `--source <source>` if the installed copy
needs an explicit path to that clone.

```bash
run_in="$APPLY"
if [ "$TOOL_ROOT" = .loom ]; then run_in="$LAND"; fi
rc=0
( cd "$run_in" && "${RESYNC[@]}" ) > "<landing-dir>/apply.log" 2>&1 || rc=$?
cat "<landing-dir>/apply.log"
if [ "$rc" != 0 ] && ! { [ "$TOOL_ROOT" = .loom ] && [ "$rc" = 75 ]; }; then
  echo "Resync exited $rc. Inspect $APPLY before landing." >&2
  exit 1
fi
# Loom reports checkout-hook paths outside its own output and can withhold
# its staging recipe. Leave these for the owner to inspect in the worktree.
if [ "$TOOL_ROOT" = .loom ] && grep -Eq 'path\(s\) OUTSIDE the resync-managed surfaces|Commit recipe withheld' "<landing-dir>/apply.log"; then
  echo "Loom found existing work in $APPLY. Inspect its staging instructions." >&2
  exit 1
fi
```

For a layout change or an installer-only tool, use the corresponding
installer **instead of** the resync block. Give it `"$APPLY"` as its
target and stop on a nonzero exit:

| Tool | Installer |
|---|---|
| Repo Skills | `<source>/install.sh "$APPLY"` with the installation's existing options |
| Anvil | `<source>/scripts/install-anvil.sh "$APPLY"` |
| kicad-tools | `<source>/scripts/install-kct.sh "$APPLY"` |
| squad | Build with `scripts/release-install.sh` in the source clone, then run `bash <SQUAD_HOME>/current/install.sh [--no-codex] [--no-link] "$APPLY"` |

Apply any confirmed repo-local patch in `$APPLY`, then follow the landing
guide. Only the installer's version-controlled output is delivered to
`$LAND`. Machine-local sidecars generated in the private checkout are
outside that tree.

**squad's update is two commands, and its source is a release install.** Run
`scripts/release-install.sh` in the squad source clone first (do not `git pull`
`<SQUAD_HOME>/current`, which is not a clone), then the installer from
`<SQUAD_HOME>/current`. If the installer exits `1` with `differs from its
installed copy`, report the tool as a **legacy (pre-receipt) install needing
manual adoption** — squad's installer cannot upgrade a pre-receipt install
(e.g. v0.1.0) until it is adopted — and point the operator at the upstream
migration issue in `2AMLogic/squad`. Do not report it as a generic failure,
and do not retry or force it.

A resync script lives in the **consumer** checkout. Repo Skills resolves
its target from its working directory. Loom runs from `$LAND` with
`--output "$APPLY" --base "$TOOL_BASE"` on every shape. A refusal or
partial resync (including exit 3 for blocked local modifications) stops
the update. Report the blocked paths and the saved worktree. An explicit
decision to retry with different options starts in a new private directory.
Loom exit 75 means the files were updated but a nonessential check did
not run; report the check in the landing summary.

#### A `layout_version` bump needs the installer re-run, not resync

**Resync only refreshes file contents at their existing destinations — it
cannot move a file to a new destination or rewire a new hook.** C5's tracked
metadata carries `layout_version` alongside `version`/`commit` for exactly
this reason: content and placement/wiring drift independently, and only the
former is resync's job. `resync-installed.sh` says so itself when it hits
this case: "only refreshes file contents. Re-run install.sh to pick up moved
destinations or changed wiring." So before trusting a `0`/`2` resync exit
code as sufficient, compare the installed `layout_version` against the
source's: if the source has bumped it, resync alone is not enough — the
installer has to run so it can move files, add new surfaces, and rewire
hooks. This is a separate trigger from "resync cannot resolve the drift"
below; check `layout_version` first.

**That installer re-run is not automatically the destructive path — its
safety differs per tool, and "fallback" should not be read as "destructive"
across the board:**

- **Repo Skills**: safe/idempotent. Verified going 0.10.0 → 0.11.2 across a
  `layout_version` bump (1 → 2) — the re-run added the new
  `.agents/skills/repo/` surface and respected existing hook wiring, with no
  uninstall step and no confirmation flag needed.
- **Anvil** and **kicad-tools**: already verified safe/idempotent (issue
  #135, below), independent of `layout_version` — a second installer run
  succeeds cleanly with no duplication.
- **Loom**: the one tool here where the installer re-run is *not* the plain
  path — its installer refuses a non-interactive reinstall over an existing
  `.loom/` and exits with an error instead, so a Loom `layout_version` bump
  falls back to resync (which will warn it cannot fully resolve the drift)
  rather than to a bare installer re-run. `--confirm-reinstall` (below) is
  Loom's genuinely destructive path — it is a different action from "the
  installer re-run" that Repo Skills, Anvil, and kicad-tools all perform
  safely, and the two must not be conflated under one "fallback" label.

#### Between the dry-run and the apply: flag repo-local modifications

A path the resync would overwrite is a repo-local modification if upstream
left that file unchanged since installation.
Compare the preview's overwrite paths against upstream before asking for
confirmation, so the operator can preserve an edit that the resync would
erase (repo#405, repo#1619).

1. **Capture the preview and extract its overwrite paths.** Each resync
   prints its own records:

   | Record | Loom | Repo Skills |
   |---|---|---|
   | Overwrite | `would update <rel>` | `would sync <path>` |
   | New file | `would create <rel>` | `would add <path>` |
   | Retired file | `would remove <rel>` | `would drop <path>` |

   Extract the path before any detail, such as `(execute bit missing)`.
   Repo Skills' root `CLAUDE.md` and `AGENTS.md` records only restamp the
   version token inside the managed block. They have no upstream file to
   compare and preserve the surrounding content.

   ```bash
   rc=0
   ( cd "$LAND" && "${RESYNC[@]}" --dry-run ) > "<landing-dir>/dry-run.txt" 2>&1 || rc=$?
   case "$rc" in
     0|2) ;;
     *)
       echo "ERROR: resync preview exited $rc. Stopping before apply." >&2
       cat "<landing-dir>/dry-run.txt" >&2
       exit 1 ;;
   esac
   sed -nE '
     /^[[:space:]]*would sync[[:space:]]+(CLAUDE|AGENTS)\.md$/d
     /^[[:space:]]*would (update|sync)[[:space:]]+/ {
       s/^[[:space:]]*would (update|sync)[[:space:]]+//
       s/[[:space:]]+\([^)]*\)$//
       p
     }
   ' "<landing-dir>/dry-run.txt" > "<landing-dir>/overwrites.txt" || exit 1
   ```

   Use the saved `dry-run.txt` for the preview report and `overwrites.txt`
   for the comparisons below. The capture preserves the resync's own status
   (0 for in sync and 2 for drift) and captures refusals on stderr. If Loom
   refuses a linked checkout, verify the preview used the bound `--output` and `--base`.

2. **Map each `<rel>` back to a path in the source clone.** The two trees
   mirror each other, but the prefix is per tool and is documented in that
   tool's own resync script header — do not guess it:
   - **Loom** — `<rel>` is relative to `defaults/`: installed `roles/guide.md`
     <- `defaults/roles/guide.md`, installed `scripts/x.sh` <-
     `defaults/scripts/x.sh`.
   - **Repo Skills** — the header comment table in
     `scripts/repo/resync-installed.sh` gives the mapping, e.g. installed
     `.claude/commands/repo/<cmd>.md` <- `commands/repo/<cmd>.md`.

3. **Ask whether upstream actually changed that file** across the
   installed→HEAD range. `<installed-commit>` is the metadata `commit` field
   from step 1 (`loom_commit` for Loom's legacy inline shape), and the source
   clone was already brought to `origin/HEAD` by the `git -C <source> pull
   --ff-only` at the top of this step:

   ```bash
   git -C <source> diff --name-only <installed-commit>..origin/HEAD -- <source-path>
   ```

4. **Empty output means LOCAL MODIFICATION.** Upstream has not touched that
   file since the installed commit, yet the resync still wants to rewrite it —
   the only way both can be true is that the *installed* copy diverged
   locally. **Non-empty output is an ordinary upstream update**: leave it in
   the normal overwrite list and do not flag it. This is the distinction
   the whole check turns on; a genuine upstream change must never be reported
   as a local modification, or the flag becomes noise the operator learns to
   click through.

**A large `blocked` count right after an update-tools commit is usually a
subject mismatch, not real local edits.** If the dry-run reports most Loom files
as blocked (local-divergence guard, needs `--force`) and the last Loom update in
this repo was committed as `chore(tooling): update loom …` (the subject earlier
versions of this command prescribed), the guard failed to recognize that commit
as a resync, so it read every file in it as a local fix. The upstream-diff check
above tells the two apart: a genuinely modified file has no upstream change.
Future Loom updates use the recognized subject (step 5); see
rjwalters/loom#12618 for the content-based guard.

Report the flagged set as its own block **before** the confirmation prompt,
naming what would be lost:

```
LOCAL MODIFICATIONS — will be overwritten by resync
===================================================
  roles/guide.md   (upstream unchanged since <installed-commit>)
```

```bash
# Per flagged file, show exactly what the resync would destroy — the source
# copy that would be written vs the installed copy that would go away. The
# installed path is the resync's own destination for that <rel> (for Loom,
# $LAND/.loom/<rel>; for Repo Skills, the header table's destination):
git diff --no-index -- <source>/<source-path> "$LAND/<installed-path>"
```

**The confirmation prompt must list these files by name and offer three
choices for the affected tool**, not a bare yes/no:

- **apply and re-patch** — run the resync, then re-apply the local
  modification immediately (recipe below) and confirm in step 5 that it
  survived;
- **skip this tool** — leave it stale for this run and keep the local patch;
- **abort** — stop the whole update run.

Never fold a flagged tool into a blanket "update all?" confirmation: the
operator cannot consent to losing a patch they were never shown.

**Former recurring case in this repo — `.loom/roles/guide.md` (resolved).**
Through Loom 0.18.121 this file carried a repo-local
`preflight_refresh_docs_pr_exclude()` block (repo#280, restored by repo#391 and
again at the 0.18.121 resync) that upstream's `defaults/roles/guide.md` lacked,
and every resync stripped it. loom#6627 landed in Loom 0.18.130: upstream now
ships the equivalent `refresh_docs_pr_exclude_from_origin()` (same behavior,
different contract — it reads and rewrites `GUIDE_DOCS_PR_EXCLUDE` in place
instead of taking a positional argument), and
`commands/repo/tests/test-work-log-docs-pr-self-loop.sh` targets that name.
**Do not re-apply the old patch from history** — it would duplicate upstream's
logic. A flagged `roles/guide.md` from this point on means a *new* local
divergence and should be investigated, not re-patched. The recipe it replaces
is kept here only as the shape to use for any future genuine local patch:

```bash
git -C "$APPLY" log --oneline -- .loom/roles/guide.md          # find <last-restoring-commit>
git -C "$APPLY" show <last-restoring-commit> -- .loom/roles/guide.md | git -C "$APPLY" apply
bash commands/repo/tests/test-work-log-docs-pr-self-loop.sh   # must pass again
```

**Two blind spots, so an empty flagged set is not proof nothing will be lost:**

- A file that upstream changed **and** carries a repo-local patch has a
  non-empty diff, so it is reported as an ordinary update. Step 5's
  net-negative-lines cross-check is the backstop for that case.
- Retirement records (`would remove` or `would drop`) delete the installed
  copy outright rather than rewriting it. If such a file holds repo-local
  content, save it before applying — the diff check above says nothing about
  it.

For **Loom specifically**, `--confirm-reinstall` is the **destructive
fallback**, used only when resync cannot resolve the drift (including a
`layout_version` bump — see above, since Loom's plain installer re-run is not
available as a middle option the way it is for the other three tools):

```bash
# Destructive — uninstalls the existing Loom payload before writing the new version.
# Inventory and back up project-owned Loom hooks, scripts, and agent configuration first.
<source>/install.sh --quick -y --confirm-reinstall "$APPLY"
```

Confirm that separately with the user; do not escalate to it just because a
resync pass exited non-zero — see the re-run caveat first. This flag, and the
uninstall-then-reinstall it performs, is what "destructive" refers to
throughout this doc — it is **not** a description of the plain installer
re-run that Repo Skills, Anvil, and kicad-tools perform for a `layout_version`
bump (above), which is a normal, non-destructive, idempotent update for those
three.

**Anvil and kicad-tools rows verified correct as written (issue #135) — do not
re-investigate.** Unlike Loom, neither installer refuses a non-interactive
reinstall over an existing install, so `<source>/scripts/install-anvil.sh
<this-repo>` and `<source>/scripts/install-kct.sh <this-repo>` both succeed on
a second run and need no resync-equivalent or destructive-fallback split:

- **Anvil** (`2AMLogic/anvil` `scripts/install-anvil.sh`, checked at `8302890`):
  Stage 3's "active-install guard" only sets `UPGRADE=true` when `.anvil/`
  already exists and proceeds — no exit, no confirmation gate bypassed by
  `-y`. The installer's own `--help` text tells consumers to "re-run
  `install-anvil.sh .` from the anvil checkout" to upgrade.
- **kicad-tools** (`2AMLogic/kicad-tools` `scripts/install-kct.sh`, checked at
  `87561cf`): the header comment states outright "Re-running the installer is
  the upgrade/idempotency path: a second run with the same args adds no
  duplicate CLAUDE.md block and no duplicate dependency" — Stage 5 explicitly
  no-ops when the dependency is already present and up to date.

**Re-run caveat: `resync-installed.sh` syncs itself.** The script is part of the
`.loom/scripts/` payload it updates, so the copy that starts the run is the
*old* one. A stale copy carrying a bug can die partway through (observed going
0.16.0 → 0.18.0: `line 509: verb_past: unbound variable`) after it has already
written the newer script to disk. Re-running it once is expected to pick up the
freshly-synced copy and complete cleanly (in that case, 70 further files
updated). Treat a single failed pass as "retry once", not as a broken update or
a reason to reach for `--confirm-reinstall`.

If the source clone has local modifications or `--ff-only` fails, report it
and skip that tool rather than resolving on your own.

After updating, verify the new receipts in `$APPLY` and show
`git -C "$APPLY" status --short --untracked-files=all` before landing.

[contract]: https://github.com/2AMLogic/repo/blob/main/INSTALLER-CONTRACT.md
