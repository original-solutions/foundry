# Flow board: review log

Spec: `docs/specs/flow-board.md`

Panel:
- **Pixel-parity QA**: the pixel test must prove the build can't be told apart from the design, deterministically.
- **foundryd engineer**: the column rules and wire fields must map to real daemon state and the invariants.
- **Fleet operator**: nothing that needs the operator gets hidden when the old pages go.

## Round 1

Scores: Pixel-parity QA 62, foundryd engineer 68, Fleet operator 79. Gate failed.

### Taken (spec patched)

Pixel-parity QA:
- **B1, B2.** The reference is now a Chrome render of the committed HTML export in the same browser and context, so the result doesn't depend on the platform. CI Linux is the judge. The PNGs are for people only.
- **B3.** `timezoneId` and `locale` are pinned, and the fixture's times are chosen for Brisbane.
- **B4.** The fixture also answers the terminal socket. The DOM renderer is used, the cursor is hidden, and the test waits for the last line.
- **B5.** Catch-all routes fail the test on any request the fixture doesn't answer.
- **B6.** "Blocked" is defined once (`blocked_by` not empty), unblocked entries come first, and the .pen frame was corrected:
  - the 5 visible Up next cards are unblocked (`normal`);
  - Gate reads `gates 2 of 5`;
  - the fixture composition is now exact.
- **B7.** Screenshots are viewport-only, scrollbars are hidden, and the size is asserted.
- **B8.** Pinned woff2 files are checked in. The reference render rewrites its font link to them, and the test checks `document.fonts.check` for each face.
- **N1, N2, N3, N4, N5, N6.**
  - `setFixedTime`, `animations` and `caret` are set.
  - The peek is opened by keyboard and the mouse is parked.
  - Playwright's `toHaveScreenshot` is used, so no new dependency is needed.
  - Negative controls were added.
  - Artefacts go under `web/test-results`.
  - The font link is rewritten.

foundryd engineer:
- **B1.** Card identity is keyed by run id and merges every workspace the run lists. A run with no workspace still gets a card.
- **B2.** A ready entry whose issue has a live or held run is dropped. `feedback_waiting` goes to Up next. A pr-open run that is gating goes to Gate, and one with a working session goes to Building.
- **B3.** The predicates are written over `step`, `gating`, `holds_gate` and `pr_url`, and the unit-test boundaries are listed.
- **B4.** The full AttentionKind table was added.
- **B5.** Ordering uses urgency, run id and the record version.
- **B6.** The timestamps come from ledger events (`Claimed`, first `PrOpened`, latest `GateCheckout`, and the hold event).
- **B7.** `typical_minutes` comes from `Finished.total_ms`, counting the last 20 in ledger generation order across every machine.
- **B8.** The slots strip is built from existing data: runs holding a slot per machine, the fleet-wide `max_runs`, and `paused` or `offline` from `MachineHeld` or a run limit of 0.
- **B9.** `Waiting.high_priority` and `Waiting.blocked_by` were added, with the format for several blockers and for a blocker in another repo.
- **B10.** Shell rows were reduced to `Open`, `Ended` and `Unreachable` with no age. The .pen frames were updated to match.
- **B11.** The project colour comes from the project's position in Settings · Projects, so there's no new setting. A manual card's pull request comes from `/api/workspaces/{id}/pr`, which stays.
- **N1, N2, N4, N5.**
  - No protocol constant changes.
  - `oldest` counts runs only.
  - Always showing held runs is stated as intended.
  - A held run's machine comes from `HeldUp.machine`.

Fleet operator:
- **B1.** The AttentionKind table was added.
- **B2.** Each item keeps exactly today's AttentionList actions, including Dismiss and Close terminal.
- **B3.** Card identity covers Vims runs, PR-open runs with no workspace and relays.
- **B4.** A "Where the removed pages go" table was added, and the Settings · Factory `Status` section was added as its own issue.
- **B5.** The issue and PR numbers are links on cards and in the peek.
- **B6.** Tom decided to widen the auto-archive (24 h quiet, no running terminal, no PR, no run, same refusals). The jump palette gains Archive.
- **N1, N2, N3, N4, N5, N6, N7.**
  - The idle-manual rule is defined, and that card gets `Open`.
  - Clicking a ready entry or an alert has a defined result.
  - There is a `Flow` badge.
  - The strip shows offline and paused machines.
  - The empty, disconnected and read-error states are defined.
  - The phone Sessions page is dropped.

### Decisions by Tom this round

- **Cleanup.** The widened auto-archive replaces the tidy buttons.

### Rejected

- None.

### Frame changes (re-exported)

- Shell rows read `Open` with no age.
- `gate 5/5` became `gate passed`, because there's no score on the wire.
- The visible Up next cards are unblocked.
- Gate reads `gates 2 of 5`.
- Shader fills were made static.

## Round 2

Scores: Pixel-parity QA 90, foundryd engineer 87, Fleet operator 89. Gate failed.

### Taken (spec patched)

Fleet operator:
- **B1.** Rule 1's session clause now applies only to manual cards and held runs, as `needsYouIn` does today. A tended run stays in its step column with `dead`, and this has a test.
- **B2.** A manual card whose sessions are all idle or finished, with no PR, goes to Need you with `Open`. A test covers unpushed work.
- **N1, N2, N3, N4.**
  - `Changes` is hidden when there's no workspace.
  - The badge's N is the Need you card count.
  - The keys work only when focus is on the board.
  - A manual card shows `#issue` when its branch names one.

Pixel-parity QA:
- **B1.** In the peek only, the terminal uses the bundled JetBrains Mono at 11 px, with `lineHeight` derived from the export's row pitch. Other terminals are unchanged.
- **N1, N2, N3, N4, N5.**
  - The colour control sets `--flow-border` to the accent, and the padding control raises padding from 12 to 16 px.
  - `updateSnapshots: "none"` is set.
  - Icons use the export's inline SVG.
  - The peek is opened by a click, then the mouse is parked.
  - Title line height is the export's 18 px.

foundryd engineer:
- **B1.** `blocked_by` comes from the kept verdict on every wait, including `NO_SLOT`, and the memo keeps `Vec<Blocker>`. A new `blockers_read` field marks entries never read, which count as unblocked. The fixture's 34 blocked entries have `blockers_read: true`.
- **B2.** `feedback_waiting` is not a card. It marks its run's Ready for merge card with `waiting for a feedback slot`, and the removed-pages table says so.
- **B3.** The widened archive now covers workspaces with no session: shells and ended terminals don't block it, and the archive closes them. A no-PR guard replaces `refuse_moved_on`, which means no commit off its upstream. A never-pushed branch with no commits is archived, and one with commits is refused.
- **N1, N2, N3, N4, N5, N6.**
  - `held_since` comes from `Stuck` or `QuestionsPosted`.
  - `built_at` falls back to `PrAdopted`.
  - "Last 20" is ordered by run id.
  - Rule 1 includes `HeldUp`.
  - The cross-project Up next merge uses `stronger_waiting`.
  - The PR read happens on first appearance and on a record-version change only.

### Rejected

- None.

## Round 3

Scores: Pixel-parity QA 84, foundryd engineer 84, Fleet operator 89. Gate failed. The round 3 reviewers were fresh agents, because the round 1 and 2 agents had ended. They read this log.

### Taken

Fleet operator:
- **B1.** Unreachable manual sessions count toward the idle/finished Need you clause.
- **B2.** Vims relay items join through the `HostSession`. `Open` appears only when there is something to open.
- **B3.** An attention read error shows in Need you, and the badge shows `!`.
- **N1, N2, N3.**
  - Refused archives are listed in the Settings · Factory Status section.
  - A manual card whose PR read is pending or failed counts as having no PR.
  - The `keyboard_held` move is stated as intended.

foundryd engineer:
- **B1.** Gate is `run.gating` plus `gateUnsaid`. A feedback round or a send-back in building, not gating, goes to Building. Tests were added.
- **B2.** `freeing up` was dropped from the spec, the frames and the fixture.
- **B3.** `blocked_by` comes from the last read, stale or not. The memo keeps clear reads. A test past `BLOCKERS_EVERY` was added.
- **B4.** Reverted my round 2 over-reach: a running shell blocks the widened archive again, as Tom chose. Shell-only workspaces stay reachable through the palette.
- **N1, N2, N3.**
  - The `feedback_waiting` mark goes on the run's card wherever it sits.
  - The `FROM_TEXT` runner text is unchanged.
  - Memo loss on handover is stated.

Pixel-parity QA:
- **B1.** The peek frame was rebuilt so the board behind the drawer is identical to the pipeline frame: 5 columns, model labels, and all 20 card sizes checked equal. The test checks that the two references agree left of the drawer.
- **B2.** The tail lines are re-exported at 18 px with a 0 gap. The peek terminal's box and rows, its `lineHeight` from xterm's measured cell, its foreground and SGR colours, the exact bytes with no trailing newline and `ESC[?25l`, and the 18 px row assertion are all specified.
- **B3.** `maxDiffPixels` N is half the smallest negative control's diff, capped at 150 and recorded by the pixel-test PR. Copy-character and dot-colour controls were added. The visible text must equal the reference's.
- **N1, N2.**
  - `.xterm .scrollbar` is hidden.
  - The reference page strips its font links and gets the catch-all.

### Frame changes (re-exported)

- `1 freeing up` was removed.
- The peek's board now matches the pipeline.
- The tail lines are 18 px with a 0 gap.
- The live dot is a centred 6 px circle.

### Rejected

- None.

## Round 4

Scores: Fleet operator 95 (no blocking items), foundryd engineer 92 (E4-B1), Pixel-parity QA pending.

### Taken

- **foundryd B1.** Building is now 16 in both frames, with `10 more building`, re-exported. The fixture says only Building runs (and `gateUnsaid`) hold run slots, and the strip's held count equals them.
- **foundryd N1, N2.**
  - A failed or pending PR read refuses the archive.
  - A unit test covers `gateUnsaid` with the gate machine offline.
- **Operator N1, N2.**
  - Only a workspace with no session of any state qualifies for the archive.
  - A Vims `task: Factory` session joins its run's card.

## Round 4

Scores: Fleet operator 95 (no blocking items), foundryd engineer 92 (E4-B1), Pixel-parity QA pending.

### Taken

- **foundryd B1.** Building is now 16 in both frames, with `10 more building`, re-exported. The fixture says only Building runs (and `gateUnsaid`) hold run slots, and the strip's held count equals them.
- **foundryd N1, N2.**
  - A failed or pending PR read refuses the archive.
  - A unit test covers `gateUnsaid` with the gate machine offline.
- **Operator N1, N2.**
  - Only a workspace with no session of any state qualifies for the archive.
  - A Vims `task: Factory` session joins its run's card.
- **Pixel N1, N2, N3, N4.**
  - The agreement mask is grown by 2 px.
  - Text equality uses `innerText` lines.
  - "Four more cases" is fixed.
  - The `lineHeight` formula uses 18.001.

Pixel-parity QA 95, no blocking items.

## Round 5 (foundryd engineer only, to verify E4-B1)

foundryd engineer 96, no blocking items. Its N1 was taken: all 3 Gate runs in the fixture are gating with `holds_slot: false`.

## Result

Accepted: Pixel-parity QA 95, foundryd engineer 96, Fleet operator 95. No blocking items left.

## Reference change, 2026-12-15 (#1469)

Issue #1469 puts `Merge` and `Open PR` on Ready for merge run cards at `md` and wider, and the desktop references did not draw them, so the pixel test failed on both frames (finding f8 on #1521).

The owner approved this on 2026-12-15, as a one-off exception to the rule that a reference change lands in its own pull request before the build that needs it: the two desktop frames were re-exported with the new row on #1521's branch. A references-only pull request would fail the pixel test against today's app, and the app change fails it against today's references, so the two can only pass together. The approval is recorded on the issue: the recommendation in [#1469 (comment)](https://github.com/original-solutions/foundry/issues/1469#issuecomment-7717279719) and the owner's yes in [#1469 (comment)](https://github.com/original-solutions/foundry/issues/1469#issuecomment-7718209353).

Before that, #1521 hand-edited `pipeline-v1.html`, `peek-v1.html` and both PNGs to match the app (`9563c214`). `404180ec` reverted the hand edit, and the files below replace it.

### Frame changes (re-exported)

- In `Flow · Pipeline v1 (dark)` and `Flow · Card peek v1 (dark)`, the three Ready for merge cards end with an `Actions` row: `Merge Button` (`flow-ok` fill, `flow-on-accent` text, a 14 px lucide `git-merge` icon) and `Open PR Button` (`flow-raised` fill, `flow-text`). Both are 26 px tall with 10 px side padding and radius 5, 6 px apart, with 4 px above the row, as the Need you actions are.
- Both frames stay 1440 × 1420, since the Ready for merge column has room for the taller cards.

### Files changed, against `main`

- `pipeline-v1.html` and `peek-v1.html`: each gains the three `Actions` rows and loses no line.
- `pipeline-v1.png`: re-rendered with the three rows.
- `peek-v1.png`: unchanged, because the drawer covers that column. The hand edit in `9563c214` had changed it; the revert put it back.
- The `git-merge` icon: pen.dev exports it as one filled path in a `0 0 14 14` viewBox, the icon's own size, not as lucide's stroked paths in `0 0 24 24`. Nobody rescaled it by hand. `web/src/flow/icons.test.tsx` lists `git-merge` among the desktop icons and, like the 12 px `loader`, under `RESIZED`, where `LucideGitMerge` stands in for the 14 px path the `git-merge icon` layer draws in `#0e0f11`.
