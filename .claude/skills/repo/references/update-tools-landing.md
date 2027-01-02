# `/repo:update-tools` Reference — Landing (step 5)

Step 4 selected the destination checkout `$LAND`, its branch `$BRANCH`
and original tip `$TOOL_BASE`. The confirmed updater ran in its own
worktree at `<landing-dir>/worktree` (`$APPLY`). Use the same absolute
`<landing-dir>` for staging, inspection and publication.

1. **Stage the installer's output in its private worktree.** Complete any
   confirmed re-patch in `$APPLY` first. The repository helper refuses an
   existing staged change (including a checkout hook's version of an update
   file). It collects tracked changes and nonignored new files in this
   worktree with NUL-delimited pathnames. The operator's checkout and index
   are never scanned for installer output.

   ```bash
   "<this-repo>/scripts/update-tools-landing.sh" stage "<landing-dir>" "$TOOL_BASE" || exit 1
   ```

2. **Inspect the recorded tree.** The stage command prints its per-file
   diffstat and added/deleted counts. Check these against step 4's flagged
   set. Name any flagged file with a net loss of lines in the summary.
   If a requested patch is missing, stop. Restore the patch in the private
   worktree and repeat staging and inspection from a clean index. Inspect
   a particular file or the complete diff with:

   ```bash
   tree=$(cat "<landing-dir>/inspected-tree") || exit 1
   git -C "$APPLY" diff "$TOOL_BASE" "$tree" --
   ```

   Report an empty flagged set explicitly. An unexpected path or incomplete
   update stops the landing. The saved tree identifies the exact contents
   and modes under inspection, including additions and deletions.

3. **Deliver the inspected update.** Choose the commit subject before
   running the landing block:

   ```bash
   MSG="chore(tooling): update <tool> <old>→<new>"
   # For a same-version update, include the old and new short commits.
   # For Loom, use MSG="chore(loom): resync installed Loom to v<new>".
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

   ```bash
   "<this-repo>/scripts/update-tools-landing.sh" land "<landing-dir>" "$TOOL_BASE" \
     "$LAND" "$BRANCH" "$LAND_SHAPE" "$PRIVATE_LAND" "$MSG" || exit 1
   ```

   For **default**, **feature**, and **tooling**, the helper commits in the
   detached installer worktree. Its Git transaction hook checks the commit
   tree against the one inspected in item 2. A hook that adds, removes or
   rewrites a staged file causes a refusal before the commit is published.

   Default and feature landings fast-forward the selected branch through its
   owning checkout. The transaction locks the selected branch and its
   worktree's HEAD at the original tip. After repository hooks approve,
   `git apply --index` transfers the installer delta while both locks are
   held. An overlapping tracked, untracked or ignored file stops the
   transfer. The resulting index must match the inspected tree. The helper verifies the branch contains the commit before removing
   the worktree. A refusal keeps the update there for inspection and retry.

   On **tooling**, a checkout created by this invocation follows the same
   path. For a reused Loom-managed checkout, report the saved commit and
   worktree to the owner and stop before the push prompt. With the original
   tip selected and its index clean, the owner can use
   `scripts/update-tools-land-ref.sh "$LAND" "refs/heads/$BRANCH" "$TOOL_BASE" merge "$update_commit"`,
   verify containment, and remove the clean installer worktree.

   On **uncommitted** (`--no-commit` / `--stage-only`), the helper applies
   the inspected binary-capable patch in the selected checkout for review.
   Its index and branch tip stay intact. An overlapping file that prevents
   the patch applying leaves the installer output in `$APPLY`.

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
   through `--output`), and — for
   the two shapes that
   stop at a local commit (`default`, `feature`) — a reminder that it has
   **not** been pushed (run `git push` explicitly to share it). The `tooling`
   shape's PR, once opened, is already shared; report its URL instead of a
   push reminder.
