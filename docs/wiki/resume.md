# Resuming work in a new session

Entry point documented on 2026-12-07 so any fresh agent session can pick up unfinished work without re-discovering project state.

## 1. Orient yourself

Read these files first:

- [AGENTS.md](../../AGENTS.md): project scope, public-repo rules, commit/PR rules, gate commands and Resume notes rules.
- [docs/wiki/roadmap.md](roadmap.md): shipped releases, what is in flight, the active patch scope, `Later` areas and decisions in effect.
- [docs/wiki/index.md](index.md) and any area page linked from it ([firmware-pause.md](firmware-pause.md), [review-and-merge.md](review-and-merge.md), [m4-design.md](m4-design.md)).
- [CODING_STANDARDS.md](../../CODING_STANDARDS.md), [GLOSSARY.md](../../GLOSSARY.md) and relevant [ADRs](../adr/). If the task changes any UI, also read [docs/design.md](../design.md) (starting with "Rules from review") and [docs/copy.md](../copy.md).

Check the open GitHub milestones to see which target release is active:

```sh
gh api repos/Duresa7/OpenTouchDeck/milestones?state=open --jq '.[] | {number, title, open_issues}'
```

## 2. Check active issues, PRs and local notes

List agent-ready issues in the active patch milestone (recorded on 2026-12-07 as `2.0.4`; swap in the active milestone name as releases advance):

```sh
gh issue list --milestone 2.0.4 --label ready-for-agent
```

Check open pull requests so you do not duplicate or collide with in-flight work:

```sh
gh pr list
```

If you are resuming an existing branch, inspect its local git-ignored resume note along with git state before editing anything:

- Read `.verify/<branch>/NOTES.md` (git-ignored, local only; never commit or paste local paths or secrets from it into public issues or PRs).
- Run `git status` and `git log origin/main..HEAD`.

## 3. Pick and execute the next issue

1. Pick the top `ready-for-agent` issue in the active milestone that is not already covered by an open PR (or continue the branch described in `.verify/<branch>/NOTES.md`).
2. Fetch the full ticket and its discussion before designing or coding:
   ```sh
   gh issue view <number> --comments
   ```
3. Keep `.verify/<branch>/NOTES.md` updated at each finished step and commit with the goal, ticket or PR, what is done, what is next and any open question ([AGENTS.md](../../AGENTS.md#resume-notes)).

## 4. Verify with the gate commands

Before opening a PR or calling work ready, run the gate commands from [AGENTS.md](../../AGENTS.md#build-test-and-run):

- **App (from `app/`):**
  ```sh
  cargo fmt --check
  cargo clippy --workspace -- -D warnings
  cargo test --workspace
  ```
  - Interactive 2.0 smoke test with mock Devices: `cargo run -p td-app --features mock -- --mock-devices 2`.
  - Use the `verify-touchdeck-app` skill for headless UI/model tests, snapshots and `td-link` checks, and run `app/scripts/linux-check.sh` in Docker if chasing a Linux-only CI failure.
- **Firmware:** Follow [docs/firmware.md](../firmware.md) and the `verify-touchdeck` skill when modifying Firmware (checking [firmware-pause.md](firmware-pause.md) first).
- **Agent skills:** If you edit `.agents/skills/`, sync the mirror with `python .github/scripts/skills_mirror.py sync`.
- **Review and merge gates:** Target the review bar in [roadmap.md](roadmap.md#decisions-in-effect) (8/10 with no must-fix passes; log non-blocking should-fixes as follow-up issues) and wait for every scheduled CI check on the latest head per [review-and-merge.md](review-and-merge.md). Use Conventional Commits and omit any AI attribution footer or `Co-Authored-By` trailer.

Related: [roadmap](roadmap.md), [wiki index](index.md), [review and merge gates](review-and-merge.md), [AGENTS.md](../../AGENTS.md).
