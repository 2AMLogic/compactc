# `/repo:update-tools` Reference — Landing (step 5)

Companion to `commands/repo/update-tools.md` (steps 4–5). Read item 1 in step 4, before applying the update, then finish the remaining landing procedure in step 5. The default landing behavior and explicit confirmation for pushing the `tooling/…` branch stay inline in the command.

1. **Isolate the installer's footprint.** Snapshot `$LAND` *before* running
   the installer so pre-existing local work is never folded into the update
   commit (a direct update's rule; Loom's staged form needs no snapshot — see
   below).

   A direct update needs every tracked file in `$LAND` to be clean. A local
   edit in a file the installer also writes (a note in `AGENTS.md` beside the
   version marker) cannot be separated from the update by filename: the commit
   would either take the edit or omit the installer's change. **If this block
   exits non-zero, do not run the installer.** Have the operator commit or set
   aside the listed changes, then start again. Untracked files may stay; their
   contents are recorded, and the landing stops if the installer changes one.

   Use the same `<landing-dir>` reserved in step 4 before previewing the
   update. Keep the literal path through staging, inspection, and landing. The
   file lists are NUL-delimited, so every pathname reaches the commit unquoted.

   ```bash
   if [ "$APPLY" = "$LAND" ]; then
     dirty=$(git -C "$LAND" status --porcelain --untracked-files=no) || exit 1
     if [ -n "$dirty" ]; then
       printf 'Local changes in %s; the update was not applied:\n%s\n' "$LAND" "$dirty" >&2
       exit 1
     fi
     git -C "$LAND" ls-files -z --others --exclude-standard > "<landing-dir>/pre.txt" || exit 1
     ( cd "$LAND" || exit 1
       while IFS= read -r -d '' path; do
         if [ -L "$path" ]; then readlink "$path"
         elif [ -f "$path" ]; then git hash-object -- "$path"
         else echo absent-or-directory; fi
       done < "<landing-dir>/pre.txt" ) > "<landing-dir>/pre-content.txt" || exit 1
   fi
   ```

   After the updater runs, continue in step 5 with the saved pre-update list.
   `$APPLY` is the checkout the updater **wrote into** — `$LAND` itself for
   every tool except Loom's on the `tooling` shape, where the resync was
   staged through `--output` into a disposable worktree (step 4's resync
   block). The footprint is read from that checkout and from nowhere else:

   - **A direct update in `$LAND`** takes every tracked change
     plus the untracked files that were not there before.
   - **Loom's staged update** needs no subtraction. `$APPLY` is a fresh
     detached checkout of `$LAND`'s HEAD, so everything dirty in it *is* this
     apply's output — its own status is the footprint, complete. A path that
     `$LAND` also has dirty is exactly where a local edit and the upstream
     change overlap: the old `post − pre` dropped it from the commit and
     discarded the upstream change while reporting success (repo#1614). The
     local edit stays in `$LAND`, untouched, and it is the fast-forward below
     that refuses the overlap.

   The lists come from `ls-files --others`, which names every untracked file.
   A bare `status
   --porcelain` obeys the operator's `status.showUntrackedFiles`, and set to
   `no` it hides every file the installer just created — the commit landed
   without it and the run reported success (repo#1616).

   ```bash
   if [ "$APPLY" = "$LAND" ]; then
     ( cd "$LAND" || exit 1
       while IFS= read -r -d '' path; do
         if [ -L "$path" ]; then readlink "$path"
         elif [ -f "$path" ]; then git hash-object -- "$path"
         else echo absent-or-directory; fi
       done < "<landing-dir>/pre.txt" ) > "<landing-dir>/post-content.txt" || exit 1
     if ! cmp -s "<landing-dir>/pre-content.txt" "<landing-dir>/post-content.txt"; then
       echo "The updater changed a file that was already untracked in $LAND. Nothing was staged or committed; inspect it." >&2
       exit 1
     fi
   fi
   # A direct update started with clean tracked files, and a staged Loom
   # checkout is fresh, so every tracked change belongs to the update.
   git -C "$APPLY" diff -z --name-only --no-renames HEAD -- > "<landing-dir>/changed.txt" || exit 1
   git -C "$APPLY" ls-files -z --others --exclude-standard > "<landing-dir>/post.txt" || exit 1
   while IFS= read -r -d '' path; do
     known=false
     if [ "$APPLY" = "$LAND" ]; then
       while IFS= read -r -d '' old; do
         if [ "$old" = "$path" ]; then known=true; fi
       done < "<landing-dir>/pre.txt"
     fi
     if [ "$known" = false ]; then printf '%s\0' "$path" >> "<landing-dir>/changed.txt"; fi
   done < "<landing-dir>/post.txt"
   ```

   Stage only the paths recorded for this invocation.

   ```bash
   # Every commit shape uses the index. Refuse existing staged content
   # before adding anything, including a hook's version of an updated file.
   if ! git -C "$APPLY" diff --cached --quiet --no-ext-diff --ignore-submodules=none HEAD --; then
     echo "Cannot verify a clean index in $APPLY. Inspect git diff --cached there before staging the update." >&2
     exit 1
   fi
   if [ ! -s "<landing-dir>/changed.txt" ]; then
     echo "No update paths to stage."
   else
     git -C "$APPLY" --literal-pathspecs add --pathspec-from-file="<landing-dir>/changed.txt" --pathspec-file-nul \
       || { echo "ERROR: could not stage the updater's footprint in $APPLY — nothing was committed; inspect it." >&2; exit 1; }
   fi
   ```

   If `<landing-dir>/changed.txt` is empty the installer was
   a no-op: report "already current" and skip the commit for that tool — the
   tooling block below does both itself, and on Loom's staged path also drops
   the now-idle staging worktree with a plain `worktree remove`, which
   refuses one that is not clean instead of discarding it.

   If the index already holds changes, stop and leave them intact. Inspect
   `git -C "$APPLY" diff --cached` and resolve them separately before retrying
   this block. This applies to local work in a direct checkout and to files
   staged by checkout hooks in a fresh worktree (repo#1622).

   **This recipe is the same for a direct update whether step 4 ran a resync
   or a full installer re-run for a `layout_version` bump** — it
   captures whatever the installer actually touched either way, moved/new/
   rewired files included; a real Repo Skills `layout_version` re-run staged
   39 files this way with no change to the recipe itself.

2. **Cross-check the flagged set before committing.** Staging is the last point
   at which a dropped repo-local patch is still cheap to recover, so show the
   per-file diffstat and the net line delta of everything the installer
   touched:

   ```bash
   git -C "$APPLY" diff --stat --cached --
   # Net line delta per changed file (added - removed), most-negative first —
   # a resync that dropped a local patch shows up as a large negative number:
   git -C "$APPLY" diff --numstat --cached -- \
     | awk '{printf "%+d\t%s\n", $(1) - $(2), $(3)}' | sort -n
   ```

   **Any file from step 4's `LOCAL MODIFICATIONS` set whose net delta is
   negative must be called out by name in the landing summary** — e.g.
   `roles/guide.md: -81 lines — flagged local modification was overwritten;
   re-apply before committing`. Never let it land silently. If the operator
   chose *apply and re-patch*, re-apply the patch **now**, before the commit,
   and re-run the two commands above until that file is no longer
   net-negative; if the patch will not re-apply cleanly, stop and report
   rather than committing the loss.

   A net-negative file that was **not** in the flagged set is normally a
   genuine upstream trim — mention it in the summary, but it needs no action.
   If step 4 flagged nothing, say so explicitly ("no repo-local modifications
   flagged") so the absence is a reported result rather than an unasked
   question.

   On Loom's staged path the staged set is the staging checkout's whole
   status, so this is also where a path that is *not* the update's would show
   — one a checkout hook left behind when the staging worktree was created
   (the resync warns when it sees such paths, and its own printed `git add`
   leaves them out). Unstage it before the commit (`git -C "$APPLY"
   restore --staged -- <path>`); never let it ride along in the update commit,
   and never widen the staging to `git add -A`.

3. **Commit + land on the checkout step 4 selected — without ever committing
   straight to the default branch.**

   A confirmed bump is safe to fast-forward-merge into *local* `$DEFAULT` on an
   unprotected repo (the `default` shape, unchanged below). But when
   `<this-repo>`'s default branch carries a PR-required ruleset or legacy
   branch protection, that local merge is a dead end: the resulting commit
   cannot be pushed straight to `$DEFAULT`, and the only way out by hand is to
   cherry-pick it onto a fresh branch off `origin/$DEFAULT`, open a PR, and
   reset local `$DEFAULT` afterwards (repo#530). That is why step 4 selected
   the checkout *before* the update ran: on the `tooling` shape the updater,
   the footprint snapshot and the commit all happen in the worktree — for
   Loom, in the `--output` staging worktree its resync wrote into, whose
   commit is kept for manual landing in a shared checkout — so neither
   local `$DEFAULT` nor the feature branch the run started on is ever written
   to, and for Loom nor is the primary checkout. Exactly one of the three
   blocks below fires, keyed on `$LAND_SHAPE`:

   ```bash
   MSG="chore(tooling): update <tool> <old>→<new>"
   # Commit-drift update (version identical on both sides): <old>→<new> would
   # read "0.9.0→0.9.0" and say nothing. Use the installed commits instead:
   #   chore(tooling): update <tool> 0.9.0 (abc1234→def5678)
   #
   # Loom is the exception — use its own recognized subject (see below):
   #   MSG="chore(loom): resync installed Loom to v<new>"
   ```

   **Loom's commit subject is not negotiable.** Loom's
   `resync-installed.sh` local-divergence guard trusts an installed file only
   when its last commit subject matches `RESYNC_COMMIT_SUBJECT_RE`, and the
   generic `chore(tooling): update …` subject does not match. Commit a Loom
   update with a subject that does, and every other tool keeps the generic one:

   | Tool | `$MSG` |
   |------|--------|
   | Loom | `chore(loom): resync installed Loom to v<new>` |
   | Repo Skills, Anvil, kicad-tools | `chore(tooling): update <tool> <old>→<new>` |

   `<new>` must be a plain `X.Y.Z` — the regex is end-anchored, so nothing but
   an optional ` (#N)` may follow it. This also covers the commit-drift case:
   if Loom's version is identical on both sides, still emit the `v<new>` form,
   because the regex has no sha form. (Companion issue proposing a
   content-based guard: rjwalters/loom#12618.)

   Each commit passes the absolute path of `changed.txt` to the helper. It checks the
   proposed commit during the ref transaction and refuses any extra paths,
   including files added by a pre-commit hook.

   **Shape `default` — unprotected, and on the default branch:**

   ```bash
   if [ "$LAND_SHAPE" = "default" ] && [ -s "<landing-dir>/changed.txt" ]; then
     helper="<this-repo>/scripts/update-tools-land-ref.sh"
     paths="<landing-dir>/changed.txt"
     # On the default branch, and it takes a plain push: commit on a
     # short-lived branch, then fast-forward merge it in — lands on the
     # default branch without a straight-to-main commit.
     tmp="tooling/update-<tool>-<new>"
     base=$(git -C "$LAND" rev-parse HEAD) || exit 1
     git -C "$LAND" checkout -b "$tmp" || exit 1
     UPDATE_TOOLS_PATHS="$paths" "$helper" "$LAND" "refs/heads/$tmp" "$base" commit -m "$MSG" || exit 1
     git -C "$LAND" checkout "$DEFAULT" || exit 1
     git -C "$LAND" merge --ff-only "$tmp" || exit 1
     git -C "$LAND" branch -d "$tmp"
   fi
   ```

   **Shape `feature` — on a feature branch, and no `--branch` was passed:**

   ```bash
   if [ "$LAND_SHAPE" = "feature" ] && [ -s "<landing-dir>/changed.txt" ]; then
     helper="<this-repo>/scripts/update-tools-land-ref.sh"
     paths="<landing-dir>/changed.txt"
     # Commit here and report where it landed — do NOT switch branches
     # mid-session and disturb the user's working state.
     base=$(git -C "$LAND" rev-parse HEAD) || exit 1
     UPDATE_TOOLS_PATHS="$paths" "$helper" "$LAND" "refs/heads/$CUR" "$base" commit -m "$MSG" || exit 1
     echo "Landed the update on '$CUR' (not '$DEFAULT') — you are on a feature branch."
   fi
   ```

   An explicit `--branch` never reaches this block: step 4 routed it to the
   `tooling` shape whatever the current branch is (repo#1404).

   **Shape `tooling` — the default branch is protected, or `--branch` forced
   it from either branch:**

   ```bash
   if [ "$LAND_SHAPE" = "tooling" ]; then
     helper="<this-repo>/scripts/update-tools-land-ref.sh"
     paths="<landing-dir>/changed.txt"
     # Refuse a checkout already off the branch selected in step 4.
     land_branch=$(git -C "$LAND" symbolic-ref --quiet --short HEAD 2>/dev/null) || land_branch=
     if [ -z "${BRANCH:-}" ] || [ "$land_branch" != "$BRANCH" ]; then
       if [ "$APPLY" != "$LAND" ]; then
         echo "ERROR: '$LAND' is on '${land_branch:-a detached HEAD}', not '${BRANCH:-no branch}' — the branch step 4 selected. Nothing was committed or landed; the update is intact in the staging worktree at $APPLY (working tree and index), and nothing was removed. Put '$LAND' back on '$BRANCH' and re-run step 5 from this block." >&2; exit 1
       fi
       echo "ERROR: '$LAND' is on '${land_branch:-a detached HEAD}', not '${BRANCH:-no branch}' — the branch step 4 selected. Nothing was committed or landed; the update is intact in $LAND's working tree and index. Put '$LAND' back on '$BRANCH' and re-run step 5 from this block." >&2; exit 1
     fi
     # An empty changed list = the updater was a no-op (repo#1614): land nothing,
     # and on Loom's staged path drop the idle staging worktree — a PLAIN remove,
     # which refuses one that still holds changes instead of discarding them.
     # `-c status.showUntrackedFiles=normal` keeps that refusal honest: the
     # remove's own clean check honours the operator's `no` setting, and would
     # delete an untracked file it no longer lists (repo#1616).
     if [ ! -s "<landing-dir>/changed.txt" ]; then
       if [ "$APPLY" != "$LAND" ]; then
         git -C "$LAND" -c status.showUntrackedFiles=normal worktree remove "$APPLY" \
           || { echo "ERROR: nothing to commit, but the staging worktree at $APPLY is not clean and was kept — inspect it (git -C $APPLY status --untracked-files=all) before removing it." >&2; exit 1; }
         rmdir "$(dirname "$APPLY")" 2>/dev/null || true
       fi
       echo "already current — the updater changed nothing in $APPLY; nothing to commit."
     else
       # $APPLY, not $LAND: Loom's update was written into its --output staging
       # worktree; every other tool's into $LAND itself ($APPLY = $LAND there).
       # A refused commit STOPS the run (repo#1614): the update is intact in
       # $APPLY's index, and nothing below may remove that checkout.
       land_ref="refs/heads/$BRANCH"
       commit_ref="$land_ref"
       if [ "$APPLY" != "$LAND" ]; then commit_ref=HEAD; fi
       update_commit=$(UPDATE_TOOLS_PATHS="$paths" "$helper" "$APPLY" "$commit_ref" "$TOOL_BASE" commit -m "$MSG") || {
         echo "Commit refused. Inspect the staged update in $APPLY." >&2
         exit 1
       }

       if [ "$APPLY" != "$LAND" ]; then
         # A managed worktree may belong to another session. Never switch
         # its branch or merge into it. Keep the commit reachable for its owner.
         if [ "${PRIVATE_LAND:-0}" != 1 ] ||
            [ "$(git -C "$LAND" symbolic-ref -q HEAD)" != "$land_ref" ] ||
            [ "$(git -C "$LAND" rev-parse HEAD)" != "$TOOL_BASE" ]; then
           echo "Manual landing required. Update $update_commit is kept in $APPLY. Inspect $LAND and '$BRANCH' before fast-forwarding." >&2
           exit 1
         fi
         "$helper" "$LAND" "$land_ref" "$TOOL_BASE" \
           merge --ff-only --no-autostash --no-overwrite-ignore "$update_commit" || {
           echo "Fast-forward refused. Inspect $LAND and the update $update_commit in $APPLY." >&2
           exit 1
         }
       fi

       if ! git -C "$LAND" merge-base --is-ancestor "$update_commit" "$land_ref"; then
         echo "ERROR: '$BRANCH' does not contain $update_commit. Inspect $LAND and $APPLY before retrying." >&2
         exit 1
       fi
       if [ "$APPLY" != "$LAND" ]; then
         # A PLAIN remove: the worktree is clean once its commit is on the branch.
         # Never --force here — that is what discarded a refused commit.
         # -c status.showUntrackedFiles=normal: the remove's clean check must
         # see a hook's untracked leftover that an operator's `no` setting hides.
         git -C "$LAND" -c status.showUntrackedFiles=normal worktree remove "$APPLY" \
           || { echo "ERROR: the update landed on '$BRANCH', but the staging worktree at $APPLY could not be removed — it holds uncommitted changes. Look at what it holds (git -C $APPLY status --untracked-files=all) before removing it by hand: a plain worktree remove succeeds once it is clean, and --force would discard whatever is there." >&2; exit 1; }
         rmdir "$(dirname "$APPLY")" 2>/dev/null || true
       fi
       echo "Landed on '$BRANCH' in $LAND instead of '$CUR' ($PROTECTION_SOURCE)."
     fi
   fi
   ```

   Direct commits and staged fast-forwards use the repository's
   `scripts/update-tools-land-ref.sh`. It checks the actual ref and old SHA
   while Git holds the transaction locks and forwards the repository's
   normal hooks.

   For staged Loom, only the private checkout created by this invocation
   fast-forwards automatically. For a managed checkout, stop before the push
   prompt and report the saved SHA and staging path. Once the owner has
   confirmed the selected branch and original tip in `$LAND`, they can run
   `git -C "$LAND" merge --ff-only --no-autostash --no-overwrite-ignore "$update_commit"`.
   Remove the clean staging checkout with plain `git worktree remove` after
   verifying the update is on the selected branch.

   **Pushing the `tooling/…` branch and opening the PR happens only on
   explicit operator confirmation — never automatically:**

   ```bash
   # $BRANCH here is the name re-derived from $WT in step 4 — the actual local
   # branch — so this pushes the right refspec on both worktree paths. Using
   # the requested `tooling/update-…` name on the worktree.sh path would fail
   # with `src refspec … does not match any`, since the branch there is
   # `feature/tooling/update-…`.
   git -C "$WT" push -u origin "$BRANCH"
   gh pr create --head "$BRANCH" --base "$DEFAULT" --title "$MSG" \
     --body "Automated tool bump via /repo:update-tools (Safety Rule 5 carve-out)."
   ```

   This is a **narrow carve-out of Safety Rule 5** ("never push"), scoped to
   the `tooling/…` branch alone, confirmed by the operator each time — not a
   repeal of the rule. Rule 5's prohibition on pushing `$DEFAULT` itself is
   unchanged: nothing in this path ever pushes `$DEFAULT`, protected or not.

4. **Report** the resulting commit (`git -C "$LAND" log --oneline -1`), the
   flagged-set outcome from item 2, which `$LAND_SHAPE` was taken and why
   (`default` / `feature` / `tooling` — on `tooling`, quote
   `$PROTECTION_SOURCE` as the detector set it, e.g. "ruleset rule(s):
   pull_request", and name `$BRANCH`, the branch actually landed on, which
   the `worktree.sh` path `feature/`-prefixes; for Loom, that it was staged
   through `--output` and the primary checkout was not written), and — for
   the two shapes that
   stop at a local commit (`default`, `feature`) — a reminder that it has
   **not** been pushed (run `git push` explicitly to share it). The `tooling`
   shape's PR, once opened, is already shared; report its URL instead of a
   push reminder.
