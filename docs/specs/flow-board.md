# Flow board

Status: approved 2026-12-10 after five review rounds by three persona reviewers (pixel-parity QA, foundryd engineer, fleet operator), with final scores of 95, 96 and 95 and no blocking items; the rounds are in [flow-board/review-log.md](flow-board/review-log.md). Merged as a spec in #1252. See [docs/specs/README.md](README.md) for build status.

The home page becomes a pipeline of work. It has five columns that follow an issue from the moment it needs you to the moment its pull request waits for merge. It replaces the Board, the Factory page, the Sessions dock and the Shipping and Timeline lenses.

## Targets

The design lives in `~/Documents/foundry-board.pen` (pen.dev). Two frames are the targets. They are exported into this folder so a factory machine can read them:

| View | Frame in the .pen | Look (PNG, Chrome render of the HTML) | Reference for the test (HTML) |
|------|-------------------|----------------------------|-------------------------------|
| Pipeline, run message | `Flow · Pipeline v5 (dark)` | `flow-board/pipeline-v6.png` | `flow-board/pipeline-v6.html` |
| Card peek, run message | `Flow · Card peek v6 (dark)` | `flow-board/peek-v8.png` | `flow-board/peek-v8.html` |

Both are 1440 × 1420. They draw the two selects at the right end of the `Fleet Strip`, after the last machine group, with no `Filter Row`. They draw Up next as `## Up next queue` states, and each stuck or needs-info run's reason as the `## Run message` block. The HTML files are pen.dev's `html-css` export of the same frames, plus the `Director` link, and in the peek the header's stage pill, which the .pen frames do not have yet (see the exceptions below). Every box, colour, padding, gap, radius, font size, weight and line height is in them, with the layer name on each element as `data-pencil-name`. The PNGs are for people. The pixel test compares against a Chrome render of the HTML (see Pixel test), so both sides go through the same rasteriser.

Five more frames show the board on a phone. They are 390 wide and are looks only: no test compares the app against them, and their build is tracked in the issues that name them.

| View | Frame in the .pen | Look (PNG, pen.dev render) | Export (HTML) |
|------|-------------------|----------------------------|---------------|
| Phone, nothing needs you | `Flow · Mobile, nothing needs you (dark)` | `flow-board/mobile-quiet-v1.png` | `flow-board/mobile-quiet-v1.html` |
| Phone, needs you | `Flow · Mobile, needs you (dark)` | `flow-board/mobile-needs-you-v1.png` | `flow-board/mobile-needs-you-v1.html` |
| Phone, blocked issues | `Flow · Mobile, blocked issues (dark)` | `flow-board/mobile-blocked-v1.png` | `flow-board/mobile-blocked-v1.html` |
| Phone, filter | `Flow · Mobile, filter (dark)` | `flow-board/mobile-filter-v1.png` | `flow-board/mobile-filter-v1.html` |
| Phone, filter on | `Flow · Mobile, filter on (dark)` | `flow-board/mobile-filter-on-v1.png` | `flow-board/mobile-filter-on-v1.html` |

The two phone filter frames draw the filter row on a phone, with the filter off and on. One more desktop frame is a look only, like them: it draws the selects at the right end of the `Fleet Strip` with both halves on, the chosen names and `Clear`. It is 1440 × 1420. No test compares the app against it.

| View | Frame in the .pen | Look (PNG, pen.dev render) | Export (HTML) |
|------|-------------------|----------------------------|---------------|
| Pipeline, filter on | `Flow · Pipeline v3, filter on (dark)` | `flow-board/pipeline-filter-on-v3.png` | `flow-board/pipeline-filter-on-v3.html` |

Strokes and sizes in the .pen. A stroke on some sides of a box only (the `Top Bar`'s and `Fleet Strip`'s bottom lines, the column headers' rules, the cards' session rules) is set to inside. pen.dev exports a centred one as `box-sizing: content-box` without taking off the box's padding, which made the `Top Bar` 1488 px wide and the `Fleet Strip` 76 px tall. An inside one exports as a `border-box` border, which still adds its width to a box whose height fits its content. So the `Fleet Strip` has a fixed height of 48 px, and the HTML, and the PNG Chrome renders from it, draw the column headers and card session blocks 1 px taller than the .pen frame does. A stroke on every side stays centred, since the export draws it as an outline that takes no room. The `Needs you Column` has a fixed width of 267.2 px: the export gives each column `flex: 1 1 0`, and Chrome adds that column's padding on top of its share. Keep these settings when a frame changes, so a re-export keeps the sizes the frames show.

Where this spec and a reference disagree on looks, the reference wins. Where they disagree on behaviour, this spec wins. A reference that is wrong is fixed in the .pen, re-exported, and lands in its own pull request before the build that needs it. There are two exceptions, each for one element. #1998 is the first: `pipeline-v6` and `peek-v7` were made from the exports `pipeline-v5.html` and `peek-v6.html`, by adding the top bar's `Director` link after `Machines`, and landed with the build that draws it. The two .pen frames in the table above still need the same `Director` text before their next export. #2491 is the second: `peek-v8` was made from the `peek-v7` export, by adding the peek header's stage pill after `PR #2443`, and landed with the build that draws it. The peek's .pen frame needs the same pill, and the `Director` link, before its next export.

Other frames in the .pen are out of scope: Machines view, issue and task workspaces, the light-theme frames (the light values are the ones `## Constraints` names), motion, Settings and Fleet.

## Done when

1. `/` renders the pipeline. Under the pixel test's fixture, a 1440 × 1420 viewport screenshot of `/` matches the Chrome render of `pipeline-v6.html`. The same page with the `#2406` card's peek open matches the render of `peek-v8.html`. "Matches" is defined under Pixel test.
2. Each card lands in the column the rules below give it. Unit tests on the placement function prove this, and they cover every boundary named under Columns.
3. Every card that has terminals shows one row per terminal.
4. Selecting a card opens its peek, and the peek shows that workspace's live terminal.
5. `/factory`, the Sessions dock, the phone Sessions page, `/shipping` and `/timeline` no longer exist. Their routes, components, tests and feature-map sections are deleted or moved as Rollout says.
6. The new wire fields round-trip. A record or broadcast written before this change, which lacks them, still parses.
7. The widened auto-archive (Daemon changes) has tests for each refusal it keeps.

## Constraints

- Web copy matches the references exactly, as AGENTS.md requires.
- The board follows the page theme. The table below gives the dark values, on `:root`. In the light theme every `--flow-*` colour takes its light value from the `[data-look="light"], :root[data-theme="light"]` block in `web/src/flow/flow.css`, which also colours the light theme preview. The four terminal tokens (`flow-term`, `flow-term-text`, `flow-term-dim`, `flow-term-ok`) have no light value, so the terminal well stays dark in both themes. Motion is out of scope: the progress sweep, typing reveal, pulsing dots, spinner and transitions. The references are static for this reason, so progress fills, stage lines and dots are solid. Nothing on the page animates, except the activity row's spinner, which turns once per second, and the changes bar, a card's change flag (`## Changes since you looked`) and the `## One by one` and `## What holds work back` views, which each animate once when they appear. All of them stop under `prefers-reduced-motion: reduce`.
- Fonts are Inter (400, 500, 600, and 700 for the Settings menu) and JetBrains Mono (400, 600). They ship as woff2 files checked in under `web/src/fonts/`, at pinned versions recorded in `web/src/fonts/VERSIONS`. No font CDN: a browser on the tailnet may have no internet. The app and the test's reference render load the same files.
- Icons are the lucide icons the export names (`factory`, `search`, `plus`, `maximize-2`, `square`, `x`, `terminal`, `square-terminal`, `loader`, `file-diff`, `archive`, `list`, `pencil`, `circle-stop`, `external-link`, `copy`), drawn with the inline SVG paths the export contains, at its size and stroke width, plus Primer's 16 px `mark-github` octicon (MIT) for the activity row, inlined from its path. No icon package is added.
- New dev dependencies: none. The test uses Playwright's `toHaveScreenshot`.
- Colours come from the frames' tokens, which become CSS custom properties named as in the .pen:

  | Token | Value | Token | Value |
  |-------|-------|-------|-------|
  | `flow-bg` | `#0E0F11` | `flow-ok` | `#6FD39B` |
  | `flow-card` | `#15171A` | `flow-warn` | `#F2B44B` |
  | `flow-raised` | `#1C1F23` | `flow-err` | `#F0605A` |
  | `flow-border` | `#26292E` | `flow-err-line` | `#F0605A55` |
  | `flow-text` | `#ECEDEE` | `flow-accent` | `#C8F060` |
  | `flow-muted` | `#8B9099` | `flow-on-accent` | `#0E0F11` |
  | `flow-dim` | `#5D626B` | `flow-accent-wash` | `#C8F06008` |
  | `flow-term` | `#08090A` | `flow-accent-line` | `#C8F06033` |
  | `flow-term-text` | `#C9CDD3` | `flow-shadow` | `#00000099` |
  | `flow-term-dim` | `#6B717B` | `flow-term-ok` | `#6FD39B` |
  | `flow-accent-text` | `#C8F060` | | |

- A project's chip shows its two-letter face (today's project face). Its colour is one of five pairs, picked by the project's position in Settings · Projects and cycling in this order: `#E8618C`/`#E8618C26`, `#3CC6B4`/`#3CC6B426`, `#9BD35A`/`#9BD35A26`, `#B49CFF`/`#B49CFF26`, `#5B8DEF`/`#5B8DEF26`. A position never changes on its own, so a project keeps its colour. Adding a setting for this is out of scope.
- Below the `md` breakpoint the board takes its phone layout, which `## Phone` states.
- AGENTS.md's invariants hold:
  - wire fields are `#[serde(default)]`, skipped when empty, and optional in TypeScript;
  - nothing orders records by wall-clock time;
  - no code comments;
  - tests first.

## Layout

From top to bottom, as in `pipeline-v6.png`:

1. **Top bar** (56 px).
   - Left: the `Foundry` mark, then the links `Flow` (`/`), `Machines` (`/machines`), `Director` (`/director`) and `Settings` (`/settings`). On the Flow page, `Flow` draws no badge and is named `Flow, N need you` (`Flow, 1 needs you` for one) through `aria-label` when something needs you, where N is the Need you column's card count. Off the Flow page it carries today's attention badge. The reference shows the state with nothing extra, since its count is drawn on the board.
   - Right: `Jump to anything ⌘K`, which opens today's jump palette, and the `New task` button, which opens today's New task dialog.
   - The jump palette loses its `Factory`, `Shipping` and `Timeline` entries and keeps finding sessions and shells. Its row for a session or shell gains `Archive`, which archives that workspace with today's archive rules. It also finds any project's issues and pull requests on GitHub, open, closed or merged, under `On GitHub` after the Flow cards; one the Flow board works on is listed as its card, whose row shows the state of the terminal leading its work and whose preview lists the terminals under way on it. When the work's terminals are listed too, the card is not listed again on its own: it sits last under them as an indented `Flow card` row, so the work reads once. A `Show` group of `All`, `Sessions`, `Ended`, `Issues` and `Actions`, each but `All` with how many rows of that part match, lists only the part picked; under `Issues` the Flow cards and GitHub rows are filtered by a `Project` select (`All projects`) and a `State` group (`Any`, `Open`, `Closed`, `Merged`). Tab on a Flow card or a GitHub row lists the card menu's `New Claude session for`, `New shell for`, `Open … on GitHub` and `Copy link to` items for it (a merged or closed pull request has only its link items, a ready card has only its two `New` items, as its card menu does, and a card keeps `Stop` on the board), and the palette's preview of it lists them too. Tab on an ended session lists `Resume`, `Open its page` and its live workspace's menu items. It names each project it could not search in `Not searched: <project name>.`, with `Searching GitHub…` while it asks and `No issue or pull request #<n> in any project.` for a number found nowhere.
   - The jump palette also lists settled sessions, after the live ones, for 7 days after they ended ([settled sessions](settled-sessions.md)).
2. **Slots strip** (48 px).
   - `SLOTS`, then `{held}/{max}`: runs holding a run slot against the fleet's `max_runs`, amber when they are equal.
   - Then the qualifier. It joins with ` · ` those parts that are not zero:
     - `{n} held on {machine}, offline`, or `{n} held on {m} offline machines`: the run slots held by runs whose machine is offline;
     - `{n} start as slots free`: Up next entries that are not blocked and whose `reason` is `no run slot is free`, the only thing they wait for;
     - `{n} held back`: the other Up next entries that are not blocked, such as those the model pool, a missing machine, a pause, `postponed` or their stuck rounds hold;
     - `{n} wait on other issues`: blocked Up next entries;
     - `claims paused` when the fleet's claims are paused, or else `claims paused in {projects}`, naming each project whose claims are paused: by its factory setting while that is on, and otherwise by its host's pause while its Vims host is on. A project with both switches on builds on the machines and overflows to Vims (`docs/specs/P2f-overflow.md`), and reads its factory setting, as Settings · Factory does. Both screens use one rule, `claimsPaused` in `web/src/factoryReadout.ts`;
     - `model pool {words}{suffix}` when a project reports its pool `spent` (or else `no_accounts`), in the words and suffix of Settings · Factory's model pool line. The suffix is left out until the factory's pool mode is known.
   - On the right, one group per machine in the fleet's machine order. A group shows the machine's short name (the first part of the name before `-`, leaving out `foundry`, or the whole name when two machines would read the same) and one bar for each run on that machine that holds a run slot, filled `flow-accent`.
   - A machine with no such runs shows its name and nothing else. A machine with a run limit of 0 shows `paused`, and so does one that holds no GitHub login (`MachineHeld`) once any project's factory or its Overflow to Vims is on. Before that the factory uses no machine, so a new fleet's machine shows its name alone. `paused` is in `flow-dim`. An offline machine shows `offline` in `flow-dim`, and its bars are outlines (`## Out of reach`). A project on Vims adds a `vims` group counted the same way.
   - After the last machine group, region `Filter`: the project select, the machine select and, while a filter is on, `Clear` (`## Filter`, rule 9). When the line is too narrow for all of it, the strip wraps onto a second line.
3. **Board**. Five columns of equal width, 14 px apart.
   - Each column has a header: a dot and a label in spaced capitals, then a large count and one qualifier, then a rule.
   - Cards stack under the header, 8 px apart.
   - A column shows at most its list limit: Need you all, Building 6, Gate all, Ready for merge all. After that comes a dashed `More` row (`{n} more building`) that expands the column in place. Up next's limit and its `More` row are `## Up next queue`'s, rule 4.

**Empty and error states.**
- With no workspace, no run and no ready entry anywhere, the board shows today's launchpad (`What should Claude work on?`) in place of the columns. The top bar and slots strip stay.
- A column with no cards shows its header and nothing under it, except that Ready for merge still shows each merge queue line, with its `Try again`.
- While the event stream is not connected, today's disconnected notice shows, as on every page. After it returns, `## Out of reach` says what the board shows until the fleet has answered.
- When `/api/factory` cannot be read, Up next shows `Could not read the factory` in `flow-err`.
- When `/api/attention` cannot be read, Need you shows `Could not read what needs you` in `flow-err` under its header. Cards that come from sessions alone still show. The `Flow` link is named `Flow, could not read what needs you`, never a lower count. The visible `!` badge shows only off the Flow page.

## Cards

In this spec `#{issue}` is an issue as a person sees it: `#123` for a GitHub issue, and `ISS-123`, with no `#`, for a key with a prefix ([P2-factory.md](P2-factory.md), "Issue keys"). Such a key has no GitHub page. On a card and in the peek's head, the key shows as plain text where `#{issue}` would link to that page. The peek's `Issue` row, the copy buttons for the issue's link and the `Answer on #{issue}` or `Open #{issue}` button are left out.

### Card identity

The board builds one card per:

| Source | Key | Notes |
|--------|-----|-------|
| factory run: a `LiveRun` or `HeldUp` in any project's status | run id | Merges every workspace the run lists, wherever it is: build, gate and feedback workspaces. A live run also merges its shadow council workspaces: the ones named `fac/{issue}-{attempt}-s{k}` in the same project with its issue and attempt, which no run lists. A held-up run merges none. A shadow never changes the card's column, title, activity line, `gate` chip, `Gate` marking or lead (see Terminal rows). A run with no workspace on the fleet still gets a card from the run's own fields: Vims host runs, PR-open runs whose workspace was removed, and held-up runs whose workspace is gone. |
| manual workspace: a fleet workspace no run lists | workspace id | Includes manual Vims workspaces (today's relays), and a shadow council workspace whose run is not live. A shadow council workspace of a live run has no card of its own. |
| alert: an attention item that joins no other card | attention item id | See Need you. |
| ready entry: a `Waiting` in `ready` | project + issue | Dropped when the same issue has a live or held-up run, which removes `GATE_RUNNING` duplicates. |

A `feedback_waiting` entry is not a card. It marks its run's card wherever that card sits, Ready for merge or Building, and the card's meta reads `waiting for a feedback slot` on the left, after the run's machine or Vims workspace and what it waits on.

### Placement

Rules run in order and the first match wins. `run` is the card's run, if it has one. A reason for Need you that was dismissed does not count for rule 1 (see Dismiss, under Need you).

| # | Column | Predicate |
|---|--------|-----------|
| 1 | Need you | the card's run is a `HeldUp` (a run whose issue is labelled `postponed`, in any case, is not held up) and no session a person started in its workspace is `starting` or `working` (see below), **or** an attention item joins the card (see Need you), other than the run's own `run_stuck` or `run_needs_info` item while such a session is `starting` or `working`, **or** it is a manual card or a held run and any of its sessions is `waiting_for_you`, `stuck` or `failed`, where only the sessions a person started count for a held run while one of them is `starting` or `working` (as `needsYouIn` does today: a run the factory still tends stays in its step column, and a dead one shows `dead` there), **or** it is a manual card whose sessions are all `idle`, `finished` or `unreachable` (at least one session, none working; shells ignored) and which has no open pull request (until `/api/workspaces/{id}/pr` has answered, or when it fails, the card counts as having none; a draft pull request counts as none, and so does the open pull request of a factory workspace, named `fac/{issue}-…`, that no run lists); a manual card whose pull request merged with nothing unpushed and whose worktree is still on the merged pull request's head commit (the read says `pushed`, no `unpushed` commit and `at_head` is `true`) is not placed here by its quiet sessions, **or** it is an alert card. |
| 2 | Gate | `run.gating` (building with its pull request reported), **or** today's `gateUnsaid` case (`fleet.ts`: building, not gating, no `pr_url`, and the run's gate workspace is reachable). A run's gate workspace (`fac/{issue}-{k}-g{m}`) joins the run's card, which these rules place by the run's step like any other; its sessions are named `gate`, or by their seat for a council review (Terminal rows) and the card's head names it (Head). A run whose `activity` is `gate_slot` waits for a gate slot, in whichever column it is. |
| 3 | Building | `run.step` is `claimed` or `triage`, **or** `run.step == "building"` and not gating (this includes a feedback round and a gate send-back, which move the run back to building with `pr_url` still set), **or** it is a manual card with any session `starting` or `working`, **or** the card's run is a `HeldUp` and a session a person started in its workspace is `starting` or `working`. |
| 4 | Ready for merge | `run.step == "pr-open"`, **or** it is a manual card whose workspace has an open pull request that is not a draft (`GET /api/workspaces/{id}/pr`, which stays). A factory workspace that no run lists is never here: its open pull request counts as none. |
| 5 | Up next | it is a ready-entry card. |
| — | off the board | anything else: workspaces with no session (empty, only ended terminals, or shells only). The widened auto-archive removes those with no running terminal after 24 hours. One with a running shell stays until it is archived from the jump palette. Also a manual card whose sessions are all `idle`, `finished` or `unreachable` and whose pull request merged with nothing unpushed, with its worktree still on the merged pull request's head commit (`pushed`, no `unpushed` commit and `at_head` is `true`); the jump palette still finds it. The read does not count uncommitted files, so such a card with uncommitted files leaves too, and the machine keeps the workspace because the archive refuses it. |

While a session a person started in a held run's workspace is `starting` or `working`, the run's own reason, its `HeldUp` and its `run_stuck` or `run_needs_info` item, does not count for rule 1, so the card is in Building with no stuck reason, `Retry` or `Resume`, led by that session. It goes back to Need you with its reason when the session stops working. Only a session with no `run` counts: not one the factory marked with a run, not one in the run's gate workspace, and not a shell. Any other reason that was not dismissed, such as a `keyboard_held` item or another session a person started that is `waiting_for_you`, `stuck` or `failed`, keeps the card in Need you, with the held run's reason beside it. The state alone of a session the factory started, such as the run's build session that ended `failed`, does not keep it there. An attention item the daemon raised for that session does: a joined `session_waiting`, `session_stuck` or `session_failed` item is another reason, whoever started its session, until it is dismissed or cleared. The run itself does not change: its issue keeps its label.

A merged or closed pull request ends the run, so the card leaves. A manual card leaves when `/api/workspaces/{id}/pr` stops reporting an open pull request, and leaves Ready for merge when its pull request becomes a draft. A factory workspace that no run lists is never in Ready for merge, and its open pull request counts as none. A quiet manual card whose pull request merged with nothing unpushed, and whose worktree is still on the merged pull request's head commit, leaves the board.

To place cards, the web reads `/api/workspaces/{id}/pr` only for manual cards. For a factory run it reads none: `Before you merge` asks GitHub for the run's pull request (`## Before you merge`, rule 7). For placement it reads once when the card first appears and again when one of that workspace's records changes version. A read that fails with any error except 404 or 400 is read again every 60 s while it keeps failing. A 404 or 400 is not retried on that timer, under the shared poll rule (`pollEvery` in `web/src/poll.ts`). Until a read answers, a failed read makes the card say `PR read failed`, whatever the error. After a read has answered, a later failure leaves the card on that answer, with no message. Otherwise placement never reads on a timer or on render.

The unit tests cover every `SessionState`, both `HeldUpKind`s, every `step`, `gating` on and off, a run whose `activity` is `gate_slot` and a gating run with another `activity`, a feedback round in building with `pr_url` set (Building), a gate send-back, also with its gate workspace still on the fleet (Building), the `gateUnsaid` case and the same run with its gate machine offline (Building), a run with zero, one and two workspaces, a Vims run, a ready entry that duplicates a live run, a manual card in each column, a tended run whose session failed (Building, `dead`), a manual card whose only session finished with unpushed work (Need you), a manual card whose session is `unreachable` (Need you), a manual card whose PR read has not answered (Need you), a manual card with a draft pull request (in Need you or Building by its sessions, and off the board with no session), a factory workspace no run lists with an open pull request that is not a draft (the same), a run resumed in place that is stuck with its pull request open (one card, in Need you), a manual card whose pull request merged with nothing unpushed (off the board when its sessions are quiet) and with unpushed work or an unpushed branch (Need you), a manual card whose branch moved on from its merged pull request (Need you), a stuck and a needs-info run with a session a person started in its workspace in every `SessionState` (Building while it is `starting` or `working`, otherwise Need you) and with that session gone (Need you), the same run whose only working session is marked with a run or is in its gate workspace, or whose only running terminal is a shell (Need you), the same run with a `keyboard_held` item or a second session that waits (Need you), the same run dismissed (Building while the session works, otherwise off the board), and a Vims relay item joining its relay card once.

### Order

Nothing uses wall-clock time.
- Need you: today's urgency order (`labels.urgency`), then the lead session's record version.
- Building, Gate and Ready for merge: by run id (project, issue, attempt) for runs, then manual cards by the lead session's record version.
- Ready for merge, while a project's merge queue is on: that project's run cards sort by `LiveRun.queue` before the attempt order. `testing` comes first by `place`, then `waiting` by `place`, then `person`, then `out`, then `unknown`, a state a newer Foundry set. A run of the project with no `queue` comes after those. Projects keep their order among each other, and a project with no queue and a card with no run keep the order above.
- Up next: unblocked entries first, then blocked ones. Each group follows the order the factory would claim in. Within a project, that is the order its status lists them (`priority:high` first, then oldest). Across projects, the lists merge with the same comparison the pass uses to share a free slot (`stronger_waiting`, from `ProjectFactory.priority`), with ties broken by the project's position in Settings · Projects. The first card is the next to start.

### Header counts

| Column | Count | Qualifier |
|--------|-------|-----------|
| Need you | cards | `oldest {age}`: the oldest wait among `held_since` of held runs and the `since` of waiting sessions. Left out when neither exists. |
| Up next | as `## Up next queue` rule 2 states | as `## Up next queue` rule 2 states |
| Building | cards | `avg {n} min`: mean `minutes_used` of the column's runs. Left out when there are none. `## Slot by slot`, rule 8, adds the slow ones, and `## Out of reach`, rule 3, those on an offline machine. |
| Gate | cards | `gates {held} of {max}`: runs with `holds_gate` against the fleet's `max_gates`. `## Out of reach`, rule 3, adds those on an offline machine. |
| Ready for merge | cards | `oldest {age}`: the oldest `built_at` among the column's runs. Left out when none has one. |

Under Ready for merge's header, above its cards, is one line for each project whose `FactoryStatus.queue` (`docs/specs/merge-queue.md`, "The screens") has a `line` or `try_again`. The line is the daemon's `line` as it came, in `flow-warn`. With two or more projects on the board it is `{project}: {line}`, also when only one has a line. A project the filter hides has none and does not count; a machine filter hides no line. With `try_again` set, button `Try again` is under the line. Only a coordinator on a build before [ADR 0177](../adr/0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md) sends it. The button posts `/api/projects/{id}/merge-queue/try-again` with no body. It reads `Trying again…` and is disabled while the post is sent, and after a 200 until the project's next pass or the next change to its `queue`. A refusal shows the server's words in `flow-err` under it until the next press, or until `try_again` is gone. With two or more projects its accessible name ends in the project's name. The lines are `QueueLines` in `web/src/flow/QueueLines.tsx`.

An Up next entry is blocked when its `blocked_by` is not empty. Ages are measured from the browser's clock. They read `{n}m` under an hour and `{h}h {mm}m` after that. Only the Need you qualifier reads `{h} h` after an hour; Ready for merge's qualifier uses the card form. They are display only.

### Card anatomy

A card has 12 px padding, radius 8, a `flow-card` fill and a `flow-border` stroke. From the top:

1. **Head**. The project chip, then `#{issue}` in `flow-muted` linked to the issue, then `PR #{n}` in `flow-ok` linked to the pull request. Links keep these colours and underline on hover only. A copy button follows each link: `Copy link to #{issue}` after the issue link and `Copy link to PR #{n}` after the pull request link, as its accessible name and title. An issue number shown as plain text gets none, and an alert card's head has none. Pressing it copies the link's URL, through the clipboard API or, when that is missing or refused, `document.execCommand("copy")`, and does not open the link or select the card. With a fine pointer it takes no space until the pointer is over the card or the head row, or focus is inside the head row; then it is a 12 px glyph in `flow-muted`, `flow-text` on hover. Under a coarse pointer it always shows (see `## Phone`). For 1.5 seconds after a copy it is a check mark in `flow-ok` named `Copied link to …`, or, when the copy fails, a glyph in `flow-err` named `Could not copy link to …`.
   - A run card whose run's gate workspace is on the fleet ends its head with `gate · {workspace name}` in JetBrains Mono 10 `flow-muted` on a `flow-raised` chip, right-aligned and titled `Gate workspace {workspace name}`. It shows whether or not that workspace still has sessions. When more than one of the run's gate workspaces is on the fleet, it names the one with the highest gate number.
   - A manual card shows its chip and no number, unless its branch names an issue the way factory branches do (`t3/{issue}`, `fac/{issue}-…`), when it shows that `#{issue}` as a link. It also shows `PR #{n}`, as a run card does, when its workspace has a pull request.
   - An alert card shows the project chip when the item names a project. Otherwise it shows the machine's short name in a `flow-raised` chip with `flow-muted` text. In both cases the chip is followed by `project`, `machine` or `fleet` in `flow-muted`. When the item's `issue_url` is a GitHub issue page, `#{issue}` follows in `flow-muted`, linked to it in a new tab, underlined on hover only, with no copy button.
2. **Title**. A factory run shows the issue title, a manual card its task, and an alert its title (below). A shadow council's own card is titled `Shadow council {k} · #{issue}`, on the board and in the peek, never a seat's name or the raw workspace name. Inter 13, wraps, with the line height the export gives it (18 px).
3. **Reason** (Need you and Up next). On Need you, text and colour come from the Need you table. On a run or manual card the Need you reason shows at most 6 lines and ends in an ellipsis when it is cut. Only a cut reason is followed by button `Whole reason` in `flow-muted`, which selects the card and opens its peek, where the reason shows whole. Unlike a click on the card, it never closes a peek that is open. A reason that fits in 6 lines shows no button, however long it is in characters. An alert card's reason is never cut. An Up next card shows its entry's `reason` in `flow-muted`, unless that is `no run slot is free`.
4. **Terminal rows**. One row per terminal of every workspace the card merges, with sessions first and shells after, each group in record-version order. Ready-entry cards and alert cards have none.
   - A **session** row shows a 6 px dot in the state colour, its name in Inter 12, and the model in JetBrains Mono 10 `flow-dim`. The name is `gate` for a session in the run's gate workspace, except that a seat of a council review reads its own label, as its session is named: `correctness`, or `correctness 1` and `correctness 2` when the council has more than one seat on the lens ([council.md](council.md), CN7). For any other session it is the session's own `provider`: `claude`, `codex` or `antigravity`. It is `claude` when the session has no `provider` or the row has no session record, and a provider this build does not know shows its own name. It is never worked out from the model. The model is hidden when the card is narrower than 200 px. Right-aligned come the state label and how long the session has held that state (`since`).
   - A **shell** row shows a `flow-dim` dot and `shell` in `flow-muted`. Right-aligned it shows `Open` in `flow-muted` while the terminal runs, `Ended` once it exits and `Unreachable` when unreachable. It shows no age.
   - An **ended gate session** row. The factory ends a gate session by closing its terminal, which drops the session from the workspace's sessions and leaves it as the workspace's `ended` (`fleet.ts`). A run card shows one more session row, after its other session rows and before its shells, when the run's newest gate workspace on the fleet (the one the head names) has no session and has `ended`. It reads `gate`, or the seat's label when the session that ended last was a seat of a council review, then the model from `ended.model`, the label and colours the table below gives `ended.state` (`finished` reads `Ended`, `failed` reads `Failed`), and the age since `ended.since`, with no age when `since` is absent. The model is hidden under 200 px, as on any session row. While that gate workspace has a session (the review session is open), the card shows no row from `ended`. No other workspace adds one: not the build workspace, not an older gate workspace, and not a manual card's workspace.
   - That ended row is display only. It has no terminal to open, so it is not one of the card's terminals: it does not change the card's column, its lead terminal, its `dead` mark or its order, an attention item never joins the card through it, and the peek neither lists it nor counts it in `{n} sessions`, except that a row open in the peek when its session ends stays there (The peek, item 4).
   - A **shadow council** row. A card shows one row per shadow council workspace that has a session, after its other session rows (an ended gate row included) and before its shells, lowest `k` first. It reads `shadow council {k}` in Inter 12 and shows no model. Its dot, label and age are those of its most urgent seat, in the order that picks a card's lead. Its seats have no rows of their own on the card. A shadow council's own card shows the same single row.
   - On a run's card the seats are not among the card's terminals: none of them is its lead or changes its column, its `dead` mark or its order.

   | Session state | Label | Colour |
   |---------------|-------|--------|
   | `working`, `starting` | `Working`, `Starting` | `flow-accent-text` |
   | `waiting_for_you` | `Waiting for you` | `flow-warn` |
   | `failed`, `stuck` | `Failed`, `Stuck` | `flow-err` |
   | its run is in Ready for merge and the session is idle | `Done` | `flow-ok` |
   | `idle`, `finished`, `unreachable` | `Idle`, `Ended`, `Unreachable` | dot `flow-dim`, label `flow-muted` |

5. **Activity** (Building and Gate runs). What the run is doing now, from `LiveRun.activity`, and for how long, from `LiveRun.activity_since`. A run whose `activity` is absent, `building` (its session rows already say so) or `unknown` has no row, and Ready for merge, Need you, Up next, manual and alert cards never show it.
   - A 12 px loader in `flow-accent-text` turns once per second before the text. For `checks`, a 12 px GitHub mark (Primer's `mark-github` octicon) in `flow-muted` comes before the loader, and the row links to `{pr_url}/checks` in a new tab, underlined on hover only. It is plain text when the run has no `pr_url`.
   - The text is Inter 12 in `flow-muted`. Right-aligned comes the age of `activity_since` in `flow-dim`, left out when `activity_since` is absent.
   - The row is a `status`, named by its text and its age, such as `Waiting for GitHub checks, 4m`.
   - Under a `waiting_on_machine` row the card shows `LiveRun.note`, which names each machine the run waits for and why, such as `builder: has not heard from the coordinator for over 5 minutes`. It is Inter 12 in `flow-muted`, wraps, and is left out when the run has no note.

   | `activity` | Text |
   |------------|------|
   | `setting_up` | `Setting up the build` |
   | `gate_running` | `Running the test suite` |
   | `gate_slot` | `Waiting for a gate machine` |
   | `gate_session` | `Checking the acceptance criteria` |
   | `checks` | `Waiting for GitHub checks` |
   | `reviewing` | `Reviewing the pull request` |
   | `sending_back` | `Sending findings back to the build` |
   | `finishing` | `Marking the pull request ready` |
   | `waiting_on_machine` | `Waiting for machine` |
   | `building`, `unknown` | no row |

   `setting_up` begins at a setup step, one that `activity_of` maps to it. The start of a session does not end it. It ends at whichever of these comes first:
   - The run's state moves to `building` after its session was launched, with no interruption and no other change of state between the two. A first build ends its setup this way: the factory writes the launch, then the move. The run is `building` since that move, and its card has no activity row.
   - The run's next step that is not a setup step. The run is then doing what that step says. The steps `aside` names do not count.

   A feedback round moves the state before its session is launched. The resume of an interrupted build moves it before that launch, or not at all. So both still say `setting_up` once their session has started, until their next step that is not a setup step.

   After the move, a new setup step puts the run back to `setting_up`, such as when the launch message is sent again. So does an interruption, when neither a step that counts nor another change of state has followed the move.

6. **Meta** (left out on Need you cards).
   - Left: the machine's full name. A Vims run uses its host workspace name and, while it waits, `waits on {…}`. While gating this adds ` · attempt {n}`, and in Ready for merge ` · gate passed`. All in `flow-dim`. A run card in the Ready for merge column whose live run has `conflict: true` shows ` · conflicts` in `flow-err` after ` · gate passed`. A card without `conflict` keeps its meta as it is.
   - When the gate runs on another machine than the build, the left names the gate's machine first and the build's last: `{gate machine} · attempt {n} · built on {machine}`.
   - While the run's activity is `gate_slot`, the left reads the machine, or the Vims text, then ` · waiting for a gate slot`. While a feedback round waits for a slot it reads the same, then ` · waiting for a feedback slot`.
   - Right: `minutes_used` as an age. A dead run, one whose sessions have all failed or finished while it holds a slot, adds `dead` in `flow-err` before the time.
   - Ready entries are drawn as `## Up next queue` states: the Next card's meta is its rule 3.
7. **Progress** (Building and Gate runs). A 3 px bar on `flow-raised`, filled to `minutes_used / typical_minutes` and capped at full. It is `flow-accent` while at or under the project's typical time and `flow-warn` past it. Gate cards always use `flow-warn`. There is no bar when the project has no typical time. A run whose activity is `gate_slot` has no bar.
8. **Actions** (Need you and Ready for merge). Styled as the reference's buttons: primary is `flow-accent` on `flow-on-accent`, secondary is `flow-raised`. They are 26 px tall at `md` and wider, and 40 px below `md`, where the primary grows to fill the row.
   - Need you: per the Need you table.
   - Ready for merge: a factory run card whose live run is at step `pr-open` shows button `Merge`, with a `flow-ok` fill, `flow-on-accent` text and the `git-merge` icon, and link `Open PR` in the secondary look, which opens the run's `pr_url` in a new tab. A manual card shows neither. Pressing `Merge` opens dialog `Merge PR #{n}?` with the run's title, what to know first (`## Before you merge`, rule 6) and buttons `Merge` and `Cancel`. Nothing is sent until the dialog's `Merge` is pressed, which posts `/api/factory/runs/{run}/merge`. While it is sent the button reads `Merging…` and is disabled. The project's lease holder squash-merges the pull request pinned to the commit the gate passed on, and refuses a run that is not at `pr-open` or has no gate pass. A refusal shows in a `role="alert"` line in `flow-err` on the card, and `Merge` can be pressed again. After a merge the button reads `Merged` and is disabled until the card leaves the column. A page loaded again before the card leaves shows `Merge`; pressing it again asks the holder, which answers a pull request GitHub reports merged as merged, and the button reads `Merged`. This is a person merging. The factory never merges unasked, except under [council.md](council.md) CN8, where the coordinator merges a council-passed run itself (CN9) and the card leaves the board as it does after a person's merge (`unattended-work.md` B1).

     A Ready for merge card of a project with `autonomy: merge` also shows why the factory has not merged it: `LiveRun.merge_note` (`crates/foundry-proto/src/factory.rs`, left out when empty), a whole sentence the daemon builds (`merge_note` in `crates/foundryd/src/factory/runs/activity.rs`). It shows as one line above the buttons in `MergeActions` (`web/src/flow/FlowCard.tsx`), so the card and the peek both show it. When a condition fails it reads `Not merged by the factory: <sentence>`, and `Merge` stays for a person. While a merge waits on one of CN8's three waiting states it reads `The factory will merge this once <wait> clears.` The words are the constants in `crates/foundryd/src/factory/council.rs`:

     | CN8 | `<sentence>` |
     |-----|--------------|
     | 1 | `the council passed on its second turn, not its first.` |
     | 2 | `a seat rated the risk high.` |
     | 2 | `a seat rated the risk medium.` |
     | 2 | `a seat rated the win low.` |
     | 2 | `a seat rated the win medium.` |
     | 3 | `the run was not gated in CI.` |
     | 3 | `the run was built on Vims.` |
     | 3 | `no required check is set for the default branch.` |
     | 3 | `the required check <name> is not from a workflow run of this pull request.` |
     | 3 | `the pull request's branch was deleted, so GitHub can no longer show that the required check <name> ran on it.` |
     | 3 | `the required check <name> did not finish in time.` |
     | 3 | `the required check <name> failed.` |
     | 4 | `a finding on this pull request was settled by a person or a ruling.` |
     | 5 | `the change touches the protected path <path>.` |
     | 5 | `the change touches a symlink or submodule at <path>.` |
     | 6 | `the change is <n> lines, over the limit of <max>.` |
     | 6 | `the change includes the binary file <path>.` |
     | 7 | `the pull request is not the factory's own.` |
     | 7 | `the pull request is closed.` |
     | 7 | `the pull request is a draft.` |
     | 7 | `the pull request comes from another repository.` |
     | 7 | `the pull request does not target the default branch.` |
     | 8 | `the default branch moved after the review.` |
     | 8 | `the default branch has no ruleset requiring checks and up-to-date branches.` |
     | 8 | `the ruleset <name> can be bypassed by the merging login.` |
     | 8 | `the ruleset <name> does not say whether the merging login can bypass it.` |
     | 9 | `GitHub reports a merge conflict.` |
     | 9 | `GitHub did not say the pull request is mergeable after three reads.` |
     | 10 | `the pull request has an unresolved review thread.` |
     | 10 | `a review requests changes.` |
     | 10 | `an instructor has written on this pull request, or on its issue since it was first set to factory:ready.` |
     | 10 | `GitHub does not show when the issue was first set to factory:ready, so the factory cannot tell what an instructor wrote since.` |
     | 12 | `1 acceptance criterion needs a person.` |
     | 12 | `<n> acceptance criteria need a person.` |
     | Any, when its evidence cannot be read | `<what> could not be read.` |
     | The merge GitHub refused (CN9) | `GitHub refused the merge: <message>.` |
     | The merge whose answer was lost (CN9) | `the answer to its merge was lost, so it will not send it again.` |

     | CN8 | `<what>` |
     |-----|----------|
     | 1 | `the council's pass` |
     | 2 | `the seats' verdicts` |
     | 3 | `the run's gate`, `the run's machine`, `the required checks`, `the required check <name>` |
     | 4 | `the pull request's findings` |
     | 5 and 6 | `the change's file list` |
     | 7 | `the pull request` |
     | 8 | `the default branch's tip`, `the default branch's rules`, `the rulesets` |
     | 9 | `GitHub's mergeability` |
     | 10 | `the pull request's review threads`, `the pull request's reviews` |
     | 11 | `the factory pause`, `the project's Factory switch`, `the pause on this machine` |
     | 12 | `the criteria that need a person` |

     | CN8 | `<wait>` |
     |-----|----------|
     | 3 | `the required check <name>` |
     | 9 | `GitHub's mergeability check` |
     | 11 | `the factory pause`, `the project's Factory switch`, `the pause on this machine` |

     On a card whose live run has `conflict: true`, `MergeActions` shows button `Resolve conflicts` in place of `Merge`, with the `flow-accent` fill, `flow-on-accent` text and Lucide's `GitPullRequestArrow` icon. `Open PR` stays. Pressing it posts `/api/factory/runs/{run}/resolve-conflicts` with no confirm dialog. While the post is sent the button reads `Resolving…` and is disabled. After a 200 it reads `Session asked` and stays disabled until the card leaves the column. A refusal shows its message in the card's existing `role="alert"` line in `flow-err`, and the button can be pressed again. A card with `conflict` false or absent and no `merge_blocked` shows `Merge` and its dialog as above. After the round starts the run's label moves to `building`, and the card moves to Building by the placement rules. The factory starts that round itself, in the pass that reads the conflict and with no press, when the project's `merge_queue` is `Off`, neither the project nor the fleet is paused, and the pull request is not a draft and still holds the commit the gate passed. `Resolve conflicts` stays on the card, and works as above, while that round waits for a free slot or machine, while the project or the fleet is paused, on a draft, and on a pull request with new commits since the gate passed. A round that waited is checked against the same conditions, on a new read of the pull request, before it starts, and is held while one of them does not hold. A round a person pressed for is not held. With `merge_queue` at `Press` or `Auto`, the factory starts the round itself when the queue's card for the gated head is `out` or `person`. The other conditions above still apply. Otherwise it starts no round this way. In both modes a card without `queue` keeps `Resolve conflicts`, and a card with `queue` shows it only in the states the table below names.
     On a card whose live run has `queue`, `MergeActions` draws `QueueActions` (`web/src/flow/QueueActions.tsx`) in place of `Merge`, the `merge_blocked` sentence and the `merge_note`. It shows `Resolve conflicts` only in the states the table names, and the button works as above. A card without `queue` is as the rest of this item says. It has one line, in `flow-warn` for `person` and `flow-muted` for the others, then its buttons:

     | `queue.state` | Line | Buttons |
     |---|---|---|
     | `testing`, sent only by a coordinator on a build before [ADR 0177](../adr/0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md) | `Testing · {place} in the queue` | `Take out of the queue` (peek only), `Open PR` |
     | `waiting` | `{place} in the queue`, then ` · {why}` when there is one | `Merge next`, `Take out of the queue` (peek only), `Open PR` |
     | `person`, and only a press is missing | `Ready. Add it to the queue to merge it.` | `Add to queue`, `Resolve conflicts` when `conflict` is true, `Open PR` |
     | `person`, for any other reason | `Waits for you: ` and the text of every hold but the missing press | `Add to queue`, `Resolve conflicts` when `conflict` is true, `Open PR` |
     | `out` | `Not in the queue: {why}` | `Resolve conflicts` when `conflict` is true, otherwise `Re-run checks` and `Fix checks` when `queue.checks_failed` is true, `Open PR` |
     | `unknown` | `A newer Foundry set this card's place in the queue, and this one cannot read it.` | `Open PR` |

     `Re-run checks` posts `/api/factory/runs/{run}/rerun-checks`. While the post is sent it reads `Re-running…`, and after a 200 `Re-run asked`. `Fix checks` posts `/api/factory/runs/{run}/fix-checks` and has the states of `Resolve conflicts`: `Resolving…`, then `Session asked`. Neither has a confirm dialog. Each is disabled while its post is sent and after a 200. A refusal shows the server's words in `flow-err` under the buttons, and the button can be pressed again. They show on the card and in the peek, whether the project's `merge_queue` is `Press` or `Auto`. What they do, and what the factory does by itself under `Auto`, is in [merge-queue.md](merge-queue.md), "A failed check".
     `Add to queue` has `Merge`'s look and opens dialog `Add PR #{n} to the queue?`, with what `Merge PR #{n}?` holds and, when something other than the press is missing, a list, `What this lets through`, of each such hold. Its confirm posts `/api/factory/runs/{run}/queue` with `{"do":"add"}`, the `head` and the `key` of each hold in `waives`. Both are the card's queue state as it was when the dialog opened: a head or a hold that arrives while it is open is neither shown nor sent. The dialog closes and posts nothing when the card stops waiting for a person. `Merge next` posts `{"do":"next"}` and `Take out of the queue` posts `{"do":"take-out"}`, with no dialog. A run with `next` set reads `Marked to merge next`, disabled. While a post is sent its button reads `Adding…`, `Marking…` or `Taking out…`, and after a 200 `Added`, `Marked to merge next` or `Taken out`, disabled until the run's `queue` changes. The card's other queue buttons are disabled while a post is sent. A refusal shows the server's words in `flow-err` under the buttons, on the card and in the peek, until the next press or until the card no longer offers what was refused.
     On a card whose live run has `merge_blocked` and no `conflict: true`, `MergeActions` shows no `Merge` button. In its place is the `merge_blocked` sentence in `flow-muted` text, and `Open PR` stays. A `merge_note` still shows above them. A merge already sent from this page still reads `Merging…` or `Merged`. If `merge_blocked` arrives while the `Merge PR #{n}?` dialog is open, the dialog closes and nothing is posted. A run without the field, as a holder on an older build sends, shows `Merge`. The project's lease holder sets the field on a run at `pr-open` from GitHub's own answer under the branch's rules (`mergeStateStatus`), and the first of these that matches the open pull request decides:

     | The pull request | `merge_blocked` |
     |---|---|
     | It conflicts with its base | none: `conflict` covers it |
     | Its head is not the commit the gate passed on | `New commits since the gate passed` |
     | It is a draft | `The pull request is a draft` |
     | `BEHIND` | `Behind its base branch` |
     | `BLOCKED`, a check still running, whether or not another has failed | `Checks still running` |
     | `BLOCKED`, checks failing | `Checks failing` |
     | `BLOCKED`, changes requested | `A reviewer asked for changes` |
     | `BLOCKED`, review required | `Needs a review` |
     | `BLOCKED`, anything else, or its checks and review could not be read | `Blocked by the branch's rules on GitHub` |
     | GitHub's state is unknown | the last answer, `conflict` included while GitHub does not say whether it conflicts; with no earlier answer, or one the same read shows is over (a conflict, new commits, a draft), `GitHub is working out whether it can merge` |
     | Any other state, `CLEAN` and `UNSTABLE` included | none |

     A pull request not read yet has `Reading the pull request…`, and a later read that fails leaves the last answer. The pull request is due to be read again at once when the tip of the default branch moves or another `pr-open` run's pull request ends, and its last answer stays until that read answers. Otherwise what the last read found decides when it is read again, not the answer shown: a pull request that conflicts, a draft or one holding new commits after five minutes, one that is `BLOCKED` with a check still running after 60 seconds, any other whose state or mergeability GitHub has not worked out after 10 seconds, even when the card keeps an earlier `Checks still running`, and the rest after five minutes. A refused merge's message wraps inside the card.

The Need you column has the `flow-accent-wash` fill and a `flow-accent-line` stroke. A card in it whose reason is `flow-err` takes a `flow-err-line` stroke. An alert card keeps the `flow-border` stroke.

The right-click card menu stays as today: Changes in, New session in, New shell in, Archive, plus `Stop` for a live, unheld factory run at its building step, gating or not, which is today's stop with its confirm. A run at any other step has no `Stop`, as the daemon refuses to stop it. A `run` or `manual` card whose head links its issue also lists `Open #<n> on GitHub`, which opens the issue in a new tab, and `Copy link to #<n>`, which copies its URL. One whose head shows `PR #<n>` also lists `Open PR #<n> on GitHub` and `Copy link to PR #<n>`. These items are their own group, with a separator above and below, after `Changes in`, `New session in` and `New shell in` and before `Clear <n> ended in`, `Archive` and `Stop`: the issue before the pull request, each Open before its Copy. A copy uses the same clipboard-then-`execCommand` fallback as the head's copy buttons, closes the menu and says nothing. A card with an issue or pull request link and no workspace on the fleet, such as a run held at `needs_info` or `stuck`, has a menu and a `Card actions` button holding those items, with the `New Claude session for` and `New shell for` items before them. An `alert` card still has no menu.

A card whose head shows a linked issue, or whose pull request link holds a number, in any column, also lists `New Claude session for <ref>` and `New shell for <ref>`, where `<ref>` is `#<issue>` when the card has an issue, else `PR #<n>`. They are a group of their own, with a separator above and below, directly before the issue and pull request link items: after `Changes in`, `New session in` and `New shell in`. A card with neither an issue nor a pull request has neither item. A `ready` card (`Up next`) gets the menu with these two items only, by right-click and long-press. They start from the card's issue and pull request, not from any session on the card, and `New session in <workspace>` and `New shell in <workspace>` stay as they are.

`New Claude session for <ref>` opens dialog `New task` with the card's project chosen; the task box holding `Issue #<n>: <issue url>` and `PR #<n>: <pr url>`, one per line, only the lines the card has, then one empty line, with the caret at the end; `Workspace name` holding `pr-<n>` when the card has a pull request, else `issue-<n>`; and, when the card has a pull request, that pull request carried in the draft. While the draft carries it, the dialog shows `On PR #<n>'s branch` with button `Remove PR #<n>` in place of `Base` and the branch line, offers this machine and named machines only, offers no split and no `Repeat`, and `Start` sends `pr` and no `base`, trying one name only. Picking another project drops the pull request from the draft. Nothing starts until `Start` is pressed.

`New shell for <ref>` asks nothing. It makes a workspace of the card's project on this machine, with `pr` when the card has a pull request and else from the default branch, named as above, starts a shell in it and opens that terminal, as `New shell in <workspace>` opens its shell. When this machine already has a workspace of the card's project under that name, such as one made by an earlier pick whose shell did not start, it makes none and starts the shell in that one; a shell that does not start there shows as a failed `New shell in <workspace>` does. For a pull request it does this only when the daemon's pull request read for that workspace names the card's pull request; otherwise it asks to make the workspace as if there were none, and the daemon's refusal of the name shows. With no pull request, a `409` on the name tries `issue-<n>-2` up to `issue-<n>-5`. Picking it again for the same card while its create is running does nothing; once that create has ended, in success or failure, picking it again works as the first pick did. A refusal shows where a failed `New shell in <workspace>` shows. When the workspace is made but its shell does not start, that line names the workspace: `The workspace <name> was made, but its shell did not start: …`. When the daemon makes the workspace and also reports a problem with it, such as a setup that did not start, the shell still opens and the daemon's words show on that line.

## Need you

Every attention item shows in Need you. An item joins an existing card when it can:
- through `terminal`, to the card that holds that terminal. An item whose terminal is a shadow council seat on a run's card joins no card and gets no alert card: the seat's state shows in its shadow council row;
- through the run its id names, to that run's card: a `run_stuck`, `run_needs_info` or `gate_infra` item's id is `<kind>:<run id>`, and an unreadable run's adds `:unreadable`. An item of another run of the same issue does not join.

- An item with no `terminal` that is about a Vims session (raised by `relay_items`) joins through its session. A session with `task: Factory { run }` joins its run's card. Any other session joins the card of that `HostSession`'s workspace. This covers `session_*`, `setup_failed` and `keyboard_held`.
- A `scheduled_over_limit` item, whose id is `scheduled_over_limit:<session id>`, joins through its session when its `terminal` is null or is not on the board. It joins the card that holds that settled session's workspace.

Otherwise it gets its own alert card. On a joined Vims relay card, `Open` opens what today's relay card opens. When there is nothing to open, the card shows only the actions today's `AttentionList` row gives the item, and no `Open`. Every card keeps exactly the actions today's `AttentionList` row gives that item, with two exceptions: a `scheduled_over_limit` item also offers `Resume`, on a joined card and on its alert card, and every card has `Dismiss` (below).

`Resume` runs the act the jump palette's settled sessions offer. It shows when the session is settled, its machine is reachable, it is not a factory run's session, it ended less than 7 days ago and it is not already being resumed. It reads `Resume <session name>` when its card holds more than one item, and two such sessions with one name are numbered.

| Kind | Joins | Title (alert card) | Reason | Colour | Actions |
|------|-------|--------------------|--------|--------|---------|
| `session_waiting` | terminal | — | the session's question: the first paragraph of what Claude said last, or else what Claude Code asks (`Claude needs your permission to use Bash`), or else the item's `what` | warn | `Open` (primary) |
| `session_stuck`, `session_failed` | terminal | — | item detail | err | `Open` (primary), `Close terminal` when `closable` |
| `run_stuck` | run | — | the held run's reason | err | `Retry` (primary) when `retryable` and no question of the Director's is open (`## The Director's question`); `Resume` when the run's build session can be resumed ([P2-factory.md](P2-factory.md)); `Changes` |
| `run_needs_info` | run | — | the held run's reason | warn | `Changes` (primary); the `#{issue}` link is where it is answered |
| `setup_failed` | terminal | — | item detail | err | `Open` (primary), `Close terminal` when `closable` |
| `keyboard_held` | terminal | — | item detail | warn | `Open` (primary) |
| `factory_idle`, `foreign_claim` | own (project) | item title | item detail | err | `Open Settings` (primary) to Settings · Factory |
| `gate_infra` | run, else own (project) | item title | item detail | err | `Open` (primary) when the card has a terminal |
| `machine_offline`, `disk_low`, `update_refused`, `gateway_unhealthy`, `skill_missing` | own (machine) | item title | item detail | err (`disk_low`, `update_refused`: warn) | today's Settings link as `Open Settings` (primary) |
| `claude_logged_out` | own (machine) | item title | item detail | err | `Open Settings` (primary) to Settings · AI accounts |
| `placement_waiting` | own (fleet) | item title | item detail | warn | today's `/machines` link as `Open Machines` (primary) |
| `setting_overwritten` | own (fleet) | item title | item detail | warn | today's link as `Open Settings` (primary) |
| `scheduled_over_limit` | terminal, else the settled session's workspace, else own | item title | item detail | warn | `Resume` (primary) when offered; `Open` when there is a terminal to open |

An item's title is its `title` and its detail its `detail`, which the daemon sends apart. An alert card whose item has a title and no detail shows no reason, and a joined card shows the item's `what` as its reason. An item from an older daemon, with neither field, is split at the first ": " of its `what`, the whole `what` being both title and detail when it has none.

Two kinds of card land in Need you without an attention item:
- a card with a waiting, stuck or failed session the daemon raised no item for yet: reason is the session's question, else the held run's reason in its kind's colour when the card has a held run, else the session's state; action `Open`;
- an idle or finished manual card, unless its pull request merged with nothing unpushed and its worktree is still on the merged pull request's head commit: no reason, action `Open`, which opens its lead session's terminal.

`Changes` is hidden on a card with no workspace on this fleet.

`Open` opens the terminal. `Retry` posts `/api/attention/{id}/retry`. Once it answers, line `Retry sent. The factory takes the issue up on its next pass.` in `flow-muted` shows under the card's buttons, and in its peek, until another button on the card is pressed or the card leaves. `Close terminal` is today's call. The reference's `foundry factory is idle` card is a `factory_idle` item.

### Dismiss

Every card in Need you has `Dismiss`, the last of its buttons. It opens a dialog titled `Dismiss this permanently?`, with `It won't come back for this project.` (`It won't come back.` on a card with no project), `Cancel` and `Dismiss`. Under it the dialog says what the dismissal covers: `This covers only what the card shows now. If it needs you again later, that is a new card, and it shows.` when every key it covers is of one occurrence, and `It stays hidden until you restore it, even if it clears and comes back or gives another reason.` otherwise. Nothing is hidden before that second `Dismiss`. A dismissal that fails shows its error in the dialog, which stays open, and `Dismiss` tries again.

A dismissal covers each reason the card shows, by its key: an attention item's `card`, or its id when it has none; `run_needs_info:<run id>` and `run_stuck:<run id>` for a held run, `session_waiting:<session id>`, `session_stuck:<session id>` and `session_failed:<session id>` for a session, each followed by `@` and the time it began, in milliseconds; and `workspace_idle:<workspace id>` for an idle or finished manual card. So a session that waits again, or a run held again, is another card. The keys are in the shared settings, so every machine of the fleet hides the same cards, after a restart too ([ADR 168](../adr/0168-a-dismissed-card-is-a-shared-setting-named-by-kind-and-subject.md)).

A card with a reason that was not dismissed stays in Need you with that reason alone. With every reason dismissed, an alert card leaves the board, a held run goes to Building while a session a person started in its workspace is `starting` or `working` and otherwise leaves the board, and a manual card goes to Building, to Ready for merge or off the board, by its own state. The counts, the tab's title and the jump to the next terminal that needs you leave dismissed cards out. A dismissal hides a card and takes no action away: a dismissed stuck run keeps `Retry` on its terminal's page.

The reference draws the cards with no `Dismiss`. So at `md` and wider with a fine pointer, a card's `Dismiss` keeps its place but shows only while the pointer is on the card, while the card or a control in it has focus, and while its dialog is open. It always shows below `md`, on a coarse pointer, in the peek and in the one-by-one view.

Under the column's cards, `Dismissed (<n>)` counts the dismissed cards whose reason still holds, and is left out at 0. It opens a list with the title and reason of each and `Restore`, which brings the card back.

Unlike today's lanes, a held run always shows unless it was dismissed, whether or not one of its sessions needs you. It shows in Building, dismissed or not, while a session a person started in its workspace is working, and in Need you otherwise. That change is intended. So is the next one: a factory run whose keyboard you hold moves to Need you through `keyboard_held` while you work in it, and returns once you hand it back.

## One by one

The Need you column says how much waits. This view takes the person through it, one card at a time, with all it takes to deal with each on one screen.

1. **Opening it.** The A key opens dialog `NEED YOU` over the page, on the selected card when that card needs you and otherwise on the first. So does a press on the Need you header, a button named `Go through what needs you, one by one`. At `md` and wider the button's label, `One by one`, shows while the pointer or the keyboard is in the column, and always on a coarse pointer. On a phone it is a row of its own under the header, `Go through them one by one`. There is no button while nothing needs you, and no view on the launchpad.
2. **Order.** The column's (`### Order`), and the filter applies. The dialog's head says `{n} of {m}`. J, the right arrow and `Next` go one on; K, the left arrow and `Previous` go one back; both stop at the ends. A terminal or a text box that has the keyboard keeps its keys.
3. **The list.** At `md` and wider every card is listed at the left: its chip and issue, `Stuck`, `Needs info`, its session's state or what an alert is about, how long it has waited, its title, and `holds back {n}`. Pressing one goes to it. A phone has no list.
4. **A card.** Its head and title; how long it has waited, from the same times as the column's `oldest`; its reason whole; `WHAT TO DO`, the `todo` the daemon sends with each of its attention items; the buttons it has on the board, which do the same here; `HOLDS BACK {n}`, the whole chain of Up next issues behind its issue, the same number as in `## What holds work back`, the first three by title; and its lead session's live terminal, which takes typing as the peek's does. The terminal and the reply box stay on that session while the card is shown, also when another session of the card becomes its lead: `Go to its other session: {state}` then goes to that one. It has the card menu too.
5. **Where a held run is answered.** A run that needs information, and a stuck run `Retry` cannot send on, has `Answer on #{issue}` or `Open #{issue}` as its primary button, a link to the issue in a new tab, and its other buttons are secondary. A Director's draft that can be sent keeps its own button primary. A run stopped on a question the Director asks is answered here, in the control `## The Director's question` describes, and `Continue` is primary.
6. **A workspace that stopped.** A hand-made workspace whose sessions are all quiet has no attention item, so it reads `WHY IT IS HERE`, `Nothing runs here, and no pull request is ready for review.` A factory workspace that no run lists reads the same, unless its pull request is open and not a draft: then it reads `No run lists this factory workspace; its pull request is still open.` When its lead session is idle and on this machine, a box sends it a reply. The keyboard stays in the view while the reply goes: in the box after Enter, on the view after `Send`. Enter sends, Shift and Enter starts a new line. The tab keeps an unsent reply for its session, through a move to another card and a close of the view, until it is sent, the session ends or the page reloads.
7. **A card that is dealt with.** The view never changes the card under the person's hands. When the card shown stops needing them it stays, its reason and buttons give way to `It no longer needs you. It is in {column} now.` or `It no longer needs you, and it has left the board.`, the head reads `{n} left`, and `Next` turns primary and goes to the card now in its place. An issue the factory took up again under a new run counts as the same card, and when that new run needs you too the view shows it. A card the filter hides is found all the same, and going back to the board lifts the filter to show it.
8. **Leaving it.** Esc and the close button go back to the board with that card selected and focused, its peek closed. A card behind a More row or in a hidden group is brought into view first. Esc never reaches the session in the terminal, and in a box with an unsent reply it first only leaves the box. A card shown here counts as looked at (`## Changes since you looked`, rule 6).

## Run message

A `run_stuck` or `run_needs_info` card shows its reason as a `RUN` block, which copies `DirectorBlock` (`web/src/flow/NeedYou.tsx`). It takes the place of the reason line in `## Cards` item 3 and of the tone colour the Need you table gives it.

- The box has the `flow-raised` fill, a 1 px `flow-border` border, radius 6, padding 8 px × 10 px and a 4 px gap.
- The head line is in the mono face, 10 px, semibold, letter spacing 0.12em: `RUN · STUCK` in `flow-err` for a stuck run, `RUN · NEEDS INFO` in `flow-warn` for a needs-info run. It has no icon.
- The reason is under it in Inter 12/17 in `flow-text`, not in the tone colour, with its first letter capitalised.
- The session's own words after the first paragraph show with `**bold**`, `` `code` ``, `- ` and `1. ` list lines and links rendered, never as raw markdown or HTML. A numbered list that a blank line, a `- ` line or a line of text splits goes on from the number its next item was written with.
- On a card the text under the head is cut at 6 lines and ends in an ellipsis when it is cut. The head line does not count toward the 6. In place of the button rule in `## Cards` item 3, a held run's `Whole reason` shows for every reason over 160 characters, cut or not, and never for a shorter one. It does what item 3 says it does. A reason of 160 characters or fewer whose lines take more than 6 rows, each line counting one row per 32 characters, runs on as one text, each list item after its `- ` or number, so the 6 lines hold all of it.
- The peek shows the whole text in the same block. It leaves the block out whenever the Director part shows `THE RUN ASKED`. If the reason is then neither the run's own (`card.run.item.reason`) nor the draft's questions, it is a waiting session's message, and it shows above the Director part as other cards' reasons do: plain text in the tone colour, with no block.

## The Director's question

A run that stopped because the Director is unsure about a disputed finding asks a person ([stuck-runs.md](stuck-runs.md), B2b; [arbiter.md](arbiter.md), A28). While a question of it is open, one control, `DecisionPart` in `web/src/flow/DecisionPart.tsx`, answers it. It is on the card in Need you, in the peek and in One by one, under the reason and above the buttons, and it is the same in all three: what a person picked or typed in one is there in the others, until the page reloads.

- **What it shows.** The heading `The Director asks` and a link `Pull request #{n}`. Then, for each open question: the finding's id, its file and line, and its title; `The Director's reasoning`; `The build session's objection`; and the question. Under them `Already decided` lists the rulings the Director was sure about, each `needs no fix` or `is to be fixed` with its reason, and has no control. `Show the session's report` opens the build session's last message, which starts closed. A run whose question was stored before the reasoning and the objection were kept shows the question and its choices without them.
- **The choices** are buttons with the Director's own sentences, then `Other`. A choice that sends the finding back and names no instruction of its own opens a field for one. `Other` opens a field and asks `What does this answer do?`: `It settles the finding` or `It sends the finding back to be fixed`. Neither is picked for the person.
- **`Continue`** is one button for the run. It is disabled until every open question has an answer. It stores the answers, posts them on the pull request under the project's Director login or, when that is blank, through the project's own GitHub connection ([arbiter.md](arbiter.md), A12), and moves the issue from `factory:stuck` to `factory:ready`, in that order. A `settle` answer is posted as `settle <id>: <reason>`. A `fix` answer is posted as `fix <id>: <instruction>` and reaches the next build session as its instruction. The control then reads `The question is answered, and the run goes on.` and links `The posted answer`.
- **A failure part way.** The control lists the answers given and says which part failed: `Your answer is stored, but it could not be posted on the pull request: {reason}` or `Your answer is posted on the pull request, but the run could not be resumed: {reason}`. `Retry` goes on from the part that failed. It asks nothing again and posts nothing twice.
- **Two people at once.** The first `Continue` is the answer. The second is told `The question of run {run} is already answered, so nothing more was posted`, and the control then shows the answer that was given.
- **No way to post.** When the named Director login is refused or has no token, or none is named and the project's own connection cannot post or no machine that can take its reviews speaks `REVIEW_SETTLES_SINCE`, the control says `Foundry cannot post the answer: {reason}` in place of the choices. It gives the lines an instructor pastes on the pull request, each with a button that copies it, and says to set `factory:ready` after.
- **The question cannot be read.** The control says `The question could not be read: {reason}`, shows each open question from the card, and says `The factory's comment on the issue gives the lines to paste on the pull request.` with a link to both. `Read it again` reads it once more. An acting coordinator on an older Foundry reads this way. When the daemon refuses the read because of the run or the fleet, the control says only the daemon's reason and offers `Read it again`, with no question and no links. That is so when the factory is off, when no machine is known to coordinate, and when the run no longer waits for an answer.
- **The keyboard.** When a press takes away the button that had the focus, the focus goes to what the control says next, never to the page.
- **The issue is never edited.** The control says so and links the issue, for a person who wants to change what it asks for.
- The card's own `Retry` is not drawn while a question is open, since `factory:ready` starts no run until it is answered. `Resume` and `Changes` stay. The session's terminal page draws no `Retry` then either: it says `The Director asks a question. Answer it on the run's card on the Flow board, or on the pull request.` with a link to each, and keeps `Resume`.

## Selecting a card and the peek

- Clicking a card selects it and opens its peek. Clicking the card whose peek is open closes the peek: the card stays selected and takes keyboard focus. Clicking another card that has a peek shows that one in its place. The second click of a double-click does not count, so a double-click leaves the peek as its first click did. Neither does a click that dismisses an open card menu: it closes the menu and leaves the peek as it was. While focus is on the board (not in the palette, a dialog or the phone's Blocked view, `## Phone` rule 10) and a card is selected, Space toggles the peek, Enter opens the card's lead terminal, and J and K move the selection down and up through the cards in column order and move keyboard focus to the card they select. While the peek is open, J and K show the peek of each card they select. It is hidden on a card that has none and comes back on the next card that has one.
- The selection and the peek follow a card when its key changes, for example when a new run takes it over. When the selected card itself loses its peek, as a run that returns to Up next does, the peek closes and the selection stays. The next claim does not open it again.
- ⌘-click opens the lead terminal directly. Esc, the close button or a click on the peek's own card closes the peek, and the selection stays.
- Text typed in the peek and not sent is kept when the peek closes, and is there when it opens on that card again, until the page reloads: an edited answer, the council findings ticked and the reason for settling them, a learning, and the message for a resumed session in its open box. Sending it, `Cancel` or `Skip` drops it. Text that is on its way takes no change until the answer comes. A send that fails keeps the text and says why, also when the peek was closed in between. A box that opens with kept text because the peek opened again takes no keyboard focus; one opened with `Edit` or `Resume` does.
- While the experiment "Click away to close" ([P3-settings.md](P3-settings.md), Labs) is on, a click that starts and ends on empty board space also closes the peek: the page background, or the space in, between and under the columns. The selection stays. Keyboard focus leaves the card, as on any click on empty space, and Space opens the peek again. A click on a card, a link, a field or any other control only does its own job. These leave the peek open: a click while a dialog, menu or list is open, a press that moves, a right-click, a click with a modifier key, a press of a scrollbar and a touch scroll. So does a peek that holds an edited Director's draft, text in one of its fields that was not sent, or a ticked council finding.
- The selected card takes a 1.5 px `flow-accent` stroke and carries `aria-current="true"`.
- A ready-entry card and an alert card have no peek. Clicking a ready entry opens its issue in a new tab, and clicking an alert does what its primary action does.

The peek is a 540 px drawer on the right, over the page, with a `flow-border` left edge and the `flow-shadow` shadow. The board does not move.

1. **Header**. The chip, `#{issue}` (link), `PR #{n}` (link), the stage pill, `esc` and close. The stage pill has the column's dot and name, and follows the card. When the card has moved since it was last viewed, the pill also says `moved from {column}`, with the column it was viewed in. The header has no copy button; a card keeps its own. Then the title in Inter 20 semibold, then the stage track.
2. **Stage track** (factory runs only). It reads `Claimed {HH:MM}` → `Built {HH:MM}` → `Gate {HH:MM | now}` → `Merge`. The current Gate stage reads `now` in place of its time. A stage still ahead carries when it is likely, and a line under the track says what that rests on (`### Likely next`, rule 6).
   - A reached stage has a filled dot: `flow-ok`, or `flow-warn` for the current one. It shows its time in the browser's local time zone.
   - A stage not yet reached has a hollow dot and no clock time, only when it is likely, where there is an estimate.
   - The line out of the current stage, toward the next one, is dashed `flow-warn` and 2 px. Every other line is 1 px `flow-border`.
   - Times come from `claimed_at`, `built_at` and `gate_at`. A missing value shows the dot with no time.
3. **Need and merge**. First in the body, above `Workspace`:
   - The peek of a card whose column is `need` shows the card's reason: the same text `needOf(card)` gives the card, in the same tone colour (`flow-warn` or `flow-err`), wrapping, with no clamp. A held run shows it instead as the `## Run message` block in `flow-text`, whole, and shows no block when the Director part shows `THE RUN ASKED`, as `## Run message` says.
   - Under the reason it shows the buttons `NeedActions` draws on that card (`Retry`, `Resume`, `Changes`, `Open`, `Close terminal`, `Dismiss`, `Open Settings`, as its kind allows). Each does what it does on the card, including the error line under them when a retry fails, and the dialog of `Dismiss`. A card with no such button shows the reason alone. A run the Director asks a question about has its control between the reason and these buttons (`## The Director's question`).
   - The peek of a `run` card in the `merge` column that draws `Merge` on its card shows `Merge` and `Open PR`, from the card's own `MergeActions`, with the same `Merge PR #<n>?` confirm, the same disabled and `Merged` states and the same error line. A card that draws `Resolve conflicts` in place of `Merge` shows it in the peek too, with the same `Resolving…` and `Session asked` states and the same error line. A card that shows its `merge_blocked` sentence in place of `Merge` shows it in the peek too. A card whose run has `queue` shows its line and its buttons in the peek, and the peek of a `testing` or `waiting` one adds `Take out of the queue`.
   - Under those buttons it shows `Before you merge` (`## Before you merge`).
   - A held-up run with no workspace on the fleet still reads `No workspace on this fleet` under `Workspace`, below its reason.
   - The peek of a card in any other column shows neither.
4. **Workspace**. `Workspace`, then `{n} sessions · {machine} · {branch}` (`1 session` for one), where `{n}` counts every terminal row, shells included, but not a row kept on its last screen once its terminal is gone, then `live` with a `flow-ok` dot while the event stream is connected. On a run's card the machine, the branch, the count and the workspace actions never refer to a shadow council workspace.
   - **Workspace actions**. When the card's first workspace is on the fleet, a row of buttons sits under that head: `Changes`, `New session`, `New shell`, then at the right `Clear {n} ended` and `Archive`. Each runs the workspace act of the same name, as the card menu does: `Archive` archives at once when the fleet view is current, nothing runs in the workspace and the factory has let it go, and otherwise asks first in today's archive confirm. `New session` and `New shell` are absent when the workspace's acts leave them out, and `Clear {n} ended` shows only while the workspace has ended terminals. A workspace not on the fleet has no row.

   Then one row per terminal, as on the card but larger. Every row's name is `flow-text`, a shell's included, as the export's peek draws it, and a row has no state dot. A session row's icon is the export's `loader` in `flow-warn`, whatever the session's state. It does not turn.
   - The most urgent row starts expanded, and a session or factory setup terminal stays expanded while another row becomes the most urgent. It shows today's peek terminal and an `Attach` button that opens it. In the peek only, the terminal:
     - uses the bundled JetBrains Mono at 11 px on `flow-term`, with 10 px × 12 px padding;
     - takes its box size from the export's `Live Tail`, with as many rows as the session's visible lines, capped at 12;
     - sets xterm's `lineHeight` to 18.001 divided by xterm's measured character height, rounded up (the 0.001 keeps float rounding from landing on 17), so each row is 18 px (the export's `Tail Line` line height);
     - uses `flow-term-text` as the theme foreground.

     Terminals everywhere else keep today's font and size.
   - After `Attach` come the terminal's controls: `Steps` and `Rename` for a session (a shell has neither), then `End` in `flow-err` for a live terminal, which opens the end confirm, or a plain `Clear` for an ended one. Each runs the terminal act of the same name. While its run gates, the buttons stay and `read-only while the gate runs` sits on its own line below them.
   - Clicking another row expands that row instead.
   - The expanded row of a session that ends or is cleared stays, with its last screen, until the person opens another row, closes the peek or goes to another card. It stays when its terminal and its workspace are both deleted, when the card moves to another column and when the card's other sessions change, and no other row expands by itself in its place. When the card leaves the board, as a manual card does once its only session ends, the peek stays open on that row without the card's stage and actions, and follows the card again if it comes back. Archiving the workspace from this page lets the row of a session with no conversation, or of a factory setup terminal, go. Under the screen is the bar the terminal page shows ([settled-sessions.md](settled-sessions.md), The web): `Ended. You can resume it until <date>.`, without its `Resume`, which is on the row, or `Ended.` alone for a session with no conversation and for a factory setup terminal. Once its terminal is gone the row has no terminal controls. A person's own shell leaves the list as it closes.
   - The row of an ended session that can be resumed has the outlined button `Resume` beside its age, whether or not the row is expanded. It is a sibling of the button that expands the row, so pressing it leaves the row as it is. It shows by the rule the terminal page uses: the session has a conversation, ended less than 7 days ago and is not a factory build session. It reads `Resuming…` and is disabled until the call answers, then the new terminal opens. A refusal shows its reason under the row, and stays there when the session can no longer be resumed. Closing the peek while the call runs loses neither: opened again, the row reads `Resuming…` or shows the reason. It is disabled while the connection is lost, and while the session's machine is offline, with the title `Its machine is unreachable`. The expanded terminal shows no second `Resume`, in its status line or in place of its screen.
   - A run with no workspace on the fleet shows `No workspace on this fleet` and no rows. A workspace with no terminal shows `No terminals in this workspace` and no rows.
   - **Shadow councils**. Below those rows, or below `No workspace on this fleet`, comes one group per shadow council the card shows, lowest `k` first. Its head reads `Shadow council {k}` with `decides nothing` beside it in `flow-dim`. Its rows are the seats, named by lens, `correctness`, `shipping risk` and `intent` in that order, and seats that share a lens are numbered, `correctness 1` then `correctness 2`, in number order ([council.md](council.md), CN7), each with its model, state and age, and each opens its terminal as any row does. A seat whose session has no name, from a machine on an earlier build, reads `seat` and comes last. On a run's card the peek opens expanded on a row above the groups, never on a seat. A shadow council's own card shows the group in place of the session rows, with any shell in its row above the group, opens expanded on its most urgent seat, and keeps its workspace actions.
5. **Links and changes**. Above `Changes`, the row `Issue` shows `#{issue}` in `flow-text` and the row `Pull request` shows `PR #{n}` in `flow-ok`, each when the card has one, whether or not `Changes` shows. Each is a link with the `external-link` icon that opens in a new tab, and a `Copy link` button with the `copy` icon at the right of the row, named `Copy link to #{issue}` or `Copy link to PR #{n}`. The button copies the link the way a card's does, then reads `Copied` in `flow-ok` or `Could not copy` in `flow-err` for 1.5 s. `Changes` reads `+{added} −{removed} · {files} files` (`1 file` for one), from today's changes read.
6. **Phone**. Below `md`, the workspace actions and the terminal controls wrap onto more lines, and their buttons are 40 px tall.
7. **Footer**. It stays at the bottom of the drawer while the body scrolls. `Open workspace` (primary), `Stop` (only for a live, unheld factory run at its building step, gating or not; today's stop with its confirm), and the hint `space peek · ↵ open · J/K next card`.

### Recently viewed

1. A row headed `RECENT` sits between the slots strip and the columns, once a card was viewed. It shows the last eight cards viewed on this browser, newest first, each once. The launchpad and the phone's Blocked view do not show it. It is also hidden while its only entry is a live card that is the one open now, in the peek or in One by one, since it would only repeat that card. An ended entry, or a second entry, shows it.
2. A live card's pill shows its stage dot, its name, its title, its column and, when it moved since it was viewed, `from {column}`. A card that left the board is dimmed, says `Merged`, `Closed` or `Gone`, and has a dismiss button. `Clear` empties the row.
3. A click selects the card and opens its peek, and the order stays until the peek is closed. ⌘-click opens the lead terminal.
4. A card counts as viewed when it is picked on the board, shown by One by one, named by `card=`, when its peek is opened or closed, and when its terminal is open. J and K alone record nothing.

### At the gate in the peek

The peek of a run in Gate says where the run is in the gate, what has passed, what is left, and what a wait is for. Region `At the gate` sits after Need and merge and above `Workspace`.

1. **Where it comes from.** The run's own record, `GET /api/factory/runs/{run}`: the steps the factory wrote, in the order the daemon gives them. Only the open peek reads it, and it reads again when the run's activity changes, or when the window regains focus or the network returns, never on a timer (ADR 0049). A step the page does not know is passed over. A record with no gate step shows no region, unless the run waits for a gate machine.
2. **Head.** `At the gate`, then `attempt {n} · {machine} · {commit}`, the machine the gate runs on and the first 7 characters of the commit it judges. A machine that cannot be reached reads `{machine} (offline)`, and the line under the head starts with `Last known:`.
3. **The answer in one line.** `Waiting for a gate machine`, `The gate could not run, so the factory tries it again` with the reason and how many times it failed to run, `Attempt {n} failed at {part}`, or the card's activity words. When the record could not be read and the activity says nothing of the gate, there is no answer, only that it could not be read. While a part is in progress its own row says so, and `Waiting for {parts}`, such as `Waiting for GitHub checks and the review`, is there for a screen reader only, unless the machine cannot be reached.
4. **The parts.** One row for each part the attempt has come to: `Test suite`, `GitHub checks`, `Acceptance criteria`, `Review`, `Council review` and `Director's ruling`. Each has a mark for passed, failed, in progress, to be tried again or stopped, what it found (`3 criteria`, `3/5 · 2 blockers, 1 action`, the check that failed), how long it took or has taken so far, and a link to the checks or the review's comment.
5. **What is left.** The parts in progress, then any part an earlier attempt of this run had and this one has not come to. The page does not know which parts a project's gate has before the factory asks for them, so it names no others.
6. **A wait for a machine.** While the run waits for one, it says how many of the fleet's gate slots are taken and lists the runs that hold them, each with the gate's machine and how long it has been at the gate. Pressing one goes to its card. With a slot free, it says that the run waits for a machine with room. It says how many other runs wait too.
7. **Earlier attempts.** The newest three, each with what ended it, what that part found and its link, then how many came before them.
8. **Back in Building.** The peek of a run in Building that has been at the gate has the same region as `Last time at the gate`: what the last attempt failed on, and its parts.

## Slot by slot

The Slots strip says how many slots are taken. This view says by what, and which of those runs are slow.

1. **Opening it.** `SLOTS`, the count and the qualifier are one button that opens and closes region `Slot by slot`, right under the strip, which moves the columns down. The S key does the same, with or without a card selected. The choice is kept in the browser (`foundry.flow.slots`). At `md` and wider the button's chevron shows on hover, on focus and while the view is open. There is no such button, and no view, on the launchpad.
2. **What it holds.** One row for each run that holds a run slot, under the machine it runs on, in the strip's machine order, then `vims`. Inside a machine the order is the board's. After the machines, `No run` names each machine without one, and says why when it is offline, not heard from yet or paused. Like the strip, it does not read the filter.
3. **A row.** The project chip, the issue, the title, then `{used} of a usual {typical}`, or `{over} past usual` in `flow-warn`, or `{used}, no usual time yet` for a project with no `typical_minutes`. Under it a line and what the run is doing, in the Building and Gate cards' activity words, or its column's name, `Needs you` or `dead`. On an offline machine that starts with `Last known:`. A run past its usual time in Building adds `{left} to its limit`; one with an estimate (`### Likely next`) adds `frees in ~{time}` in Building and `ready in ~{time}` at the gate. Either stands alone when all there is to say of the run is `Building`.
4. **The line.** It ends at the run's `limits_minutes`, where the factory stops it, and is filled to `minutes_used`, both the daemon's numbers on one clock. A mark stands at `typical_minutes`, and the part past it is `flow-warn`. A run with no limit has a line of twice the usual time, or of its own time when that is longer. With neither number the line is empty and dashed.
5. **Two different clocks.** `typical_minutes` runs from the claim to the end of the pull request, while `minutes_used` leaves out gates and checks, so their difference is not the time left and is never shown as one. For the same reason `past usual` never overstates how slow a run is. What is likely next comes from other numbers (`### Likely next`).
6. **Above the rows.** `{n} runs past usual`, or `{n} runs with no usual time yet` when none is past but some have no `typical_minutes`, or `Every run is within its usual time`, and none of these when no run holds a slot; then, of the Building runs past it, the one closest to its limit, as `#{issue} has {left} of work before the factory stops it`; then the next slot to free and the next run to be ready (`### Likely next`, rule 4); then `{n} of {max} slots free` when some are. On a phone the strip's qualifier shows here, since the strip hides it.
7. **Going to a run.** Pressing a row, or a run named above the rows, selects its card and opens its peek, and lifts a filter that hides it.
8. **Building's header.** While runs in the column are past their project's typical time, the qualifier adds `· {n} past usual` in `flow-warn`, a button that opens the view.

### Likely next

The board says when a slot is likely to free, what is likely to start in it and when a run is likely to reach the person. Every time is an estimate and is written as one (`~10m`, `about 10m`, `likely`).

1. **What it goes by.** A run's age is the time since `claimed_at`. Its build is likely to end when that age reaches the project's `typical_build_minutes`, and it is likely to be ready for merge at `typical_ready_minutes`. All three count from the claim on the same clock, waits included. Under 10 minutes a time is rounded up to the minute, and from there to the nearest 5.
2. **No estimate.** A run past the usual time on this clock, or past usual as `## Slot by slot` counts it, gets no time, and no ready time either while its pull request is late. Nor does a dead run, one on a machine that is offline or not heard from yet, one past its first gate attempt, or one whose project has no usual time yet.
3. **What starts.** A run in Building that holds a run slot frees it when it opens its pull request. The first claimable Up next entry that waits only for a run slot is paired with the first slot to free, the second with the second, and so on; entries past the last slot with a time have none. It is the order of `## Up next queue` and no more: the daemon decides at the claim, and a feedback round may take the slot first.
4. **In Slot by slot.** Above the rows, two buttons name what comes first: `#{issue} frees its slot in ~{time}, then #{issue} starts` and `#{issue} is ready for merge in ~{time}`. Pressing one goes to the run. Each row has its own time (`## Slot by slot`, rule 3). The view reads the whole board, not the filter.
5. **In Up next.** The Next card's meta adds `starts in ~{time}` and a Then row's head `~{time}`, in `flow-accent-text`. They show while the pointer or the keyboard is in the column, and always on a phone and on a touch screen. Under 1280 px a row's place and `high` give way to the time while it shows, except on a touch screen, where the head wraps. A screen reader always has them.
6. **In the peek.** The stage track carries the times: `in ~{time}` beside `Gate` for when the pull request is likely to open, and beside `Merge` for when the run is likely to be ready. On a phone they read `~{time}`. One line under the track says `{project} usually takes {time} to a pull request and {time} to ready for merge`, or `Taking longer than {project} usually does, so there is no estimate` in `flow-warn`. A run with no usual time to go by has neither.

## What holds work back

Up next says that an issue waits on another. This view turns that round: it lists the issues others wait on, where each is now, and everything behind it.

1. **Opening it.** The W key opens dialog `WHAT HOLDS WORK BACK` over the page, and so does a press on the Up next header, a button named `What holds work back`. The button's label, `What's blocking`, shows while the pointer or the keyboard is in the column, and always on a coarse pointer. Both are there while an Up next entry is blocked, or while the daemon gives one that is not blocked a `reason` other than `no run slot is free`. On a phone there is no button, and W opens the Blocked view (`## Phone`, rule 8), which holds the same list.
2. **Which issues.** The Waiting group's entries (`## Up next queue`, rule 1), so the filter applies to them. A blocker is found on the whole board, filtered or not, by project and issue; a hand-made workspace counts for the issue its branch names.
3. **A blocker.** One row for each blocker that is not itself a waiting entry. It has the number of issues behind it, its chip, issue and title, and where it is: how long it has needed you and as what, what its run is doing (`Last known:` on an offline machine) and how far past usual, `Its session died`, `Ready for merge`, its place in the queue, `Postponed, so the factory skips it`, or that the board has no card for it. Pressing it selects its card, focuses it and opens its peek, and lifts a filter that hides it.
4. **What is behind it.** The whole chain, not only the entries that name it: an entry that waits on a waiting entry is indented under it, once, under the last link it waits on. The number is that of the chain, so it can be larger than `unlocks {n}`, which counts direct blockers only. When not all of them would be free at once, the row says how many can start as soon as the blocker lands. An entry that also waits on something outside the chain is listed under both and says `also after #{n}`. A list of more than 8 ends in `{n} more`, which opens it in place. Pressing an entry opens its issue.
5. **Order.** `YOU CAN MOVE THESE` (Need you, Ready for merge and postponed), `UNDER WAY` (Building and Gate), `IN THE QUEUE`, `NOT ON THE BOARD`. Inside each, the most held back first, then the board's order.
6. **Doing something about it.** A queued blocker that is neither next nor high has `High priority`, and a postponed one has `Release`; both are the label changes of `## Up next queue`, rule 11. A blocker with no card links to its issue.
7. **A circle.** Entries that wait on each other, and those behind them, are under `WAIT ON EACH OTHER`, since none can start until a link between them is removed.
8. **Above the rows.** How many issues wait on how many others; the one that holds back the most, a button that goes to its row; how many are behind something a person can move; and how many entries are not blocked, with the daemon's `reason` for each kind of wait.
9. **Keys.** J and K move through the blockers, Enter goes to one, and W or Esc goes back to the board, to the selected card, or with none selected to what had the keyboard before.

## Before you merge

The peek of a factory run in Ready for merge says what a person should know before they press `Merge`, and what the merge does next. Region `Before you merge` sits right under the card's `Merge`, `Resolve conflicts` or queue buttons. Its head has the size of the change: `+{added} −{removed} · {n} files`. The region does not decide whether `Merge` can be pressed; the card's `merge_blocked` does.

1. **The answer in one line.** `Nothing here stands in the way` in `flow-ok`; `{n} things to look at first` in the colour of the worst; `Reading the pull request…` while the read is out; or `Not everything could be checked` when the read failed. It never reads as clear in the last two. Opening the peek or the confirm reads an answer more than 30 s old again, and does not show the old one as current: while it is read again the read is out, and when that fails it failed. The one exception is an answer whose checks were still running, or whose conflict GitHub had not worked out: it stays on screen while it is read again, and never reads as clear. One left open reads such an answer again every minute, until GitHub knows. When the window regains focus or the network returns, it also reads an answer more than 30 s old again, and does not show the old one as current. Otherwise it keeps the answer it has.
2. **What it rests on.** One line each, the worst first, each with its own mark so colour is not the only sign: a conflict, from this read or from the factory's last one; that GitHub is still working out whether there is one, which leaves the answer at `Not everything could be checked`; a pull request that is closed, merged already or a draft; GitHub's checks (failing, still running, passing, none); a review that asks for changes, is still asked for, or approved; comments that wait for a feedback round; that the gate passed, and on which attempt, or `The gate has not passed on the newest commit` in `flow-err` when someone pushed after the pass, in which case `Merge` is refused; and that no file named as a test changed, which counts neither for nor against, and is not said when GitHub listed only some of the files.
3. **What it changes.** The five largest files, or all six when there are six, with a bar and their lines (`no lines` for one with none, such as an image), then link `{n} more files on GitHub`, or `The changes on GitHub` when all are shown, which opens the pull request's files there. GitHub lists the first 100 files. For a larger pull request the size still counts them all, and `The largest of the first 100` says what the list covers.
4. **What it unlocks.** `Merging unlocks {n} issues` counts the Up next issues that wait on nothing but this one. The list also names those that wait on more, with `still after #{m}`. A postponed issue is left out.
5. **On the card.** A card in the column has the line `Merging unlocks {n} issues` above its buttons when the number is not 0. It comes from the board's own data.
6. **In the confirm.** The answer, its lines and the size show between the title and the buttons, in a box of fixed height, so the buttons never move while a read comes in. The `Add PR #{n} to the queue?` dialog shows the same box, under its list of holds. Nothing in it takes the keyboard, which starts on `Cancel`.
7. **What it reads.** The run's pull request on GitHub, `POST /api/factory/runs/{run}/pull`, once when the peek or the confirm opens. The project's lease holder answers with one `gh pr view`, and another machine passes the request to it, as it does for a merge. It needs no workspace: the factory archives the build's as soon as the run is ready. It answers only for a run at `pr-open`, and says whether the pull request's head is the commit the gate passed. A holder on a build from before `PULL_READ_SINCE` is not asked, and the read fails with a line that names it. It is read again on the return to the window or the network that rule 1 describes, and every minute only while its checks run or GitHub works out a conflict. A card on the board reads nothing.

## Out of reach

The board never shows work it cannot see as work that goes on, and never takes a daemon that has just started for an empty fleet. It uses what the page already reads, so no daemon read is added.

1. **Which machine counts.** For a factory run it is the machine that does the work now: the gate's machine at the gate when the run names one, and otherwise the run's own. For a held run and a card a person made it is their workspace's machine. Up next, Ready for merge and alert cards and runs on Vims have none.
2. **On the card.** While that machine is offline the card has a dashed stroke and the line `{machine} is offline` in `flow-warn`. At its right is how long ago the page saw the machine go; a page opened after that leaves it out. The activity reads `Last known: {activity}`, with no loader and no age, and the progress bar is `flow-dim`. A run whose build machine is offline while its gate goes on elsewhere, or that waits for a merge, keeps its look, and its meta names the build machine as `{machine} (offline)`.
3. **In the headers.** Building and Gate add `{n} offline` in `flow-warn`. Pressing it goes to the next of those cards, also one behind the `More` row.
4. **On the machine's alert.** The Need you card for an offline machine says how long it has been offline, when the page saw it go, and `{n} runs are out of reach on it`, with each run's number, which goes to its card.
5. **After the daemon was away.** When the event stream returns, a machine that was online before may not have been heard from again, and a project's status may still be missing or come from a machine that does not hold its lease. Until each has answered, the board keeps what they said before the stream was lost, and the list of what needs you as it was. Such a machine's bars are outlines, its activities stand still and its progress bars are `flow-dim`; it does not read `offline`.
6. **What the notice says meanwhile.** `Back after {time}.`, then who it waits for: `Waiting to hear from {machines} again.`, or, once all the machines are back, `Waiting to hear from the factory of {projects}.` It says `Everything is live again.` only when that is so. This lasts as long as the page itself waits on a silent stream (20 s). A machine still missing then reads `offline`, and the notice says `{machines} did not come back.` A factory still missing is named too: `The factory of {projects} did not report.`, or, with a machine, `{machines} did not come back, and the factory of {projects} did not report.` `Everything else is live again.` follows.
7. **No false change.** A card out of reach that stays in its column is not a change (`## Changes since you looked`): a dead run on a machine that goes offline does not read `running again`. A project whose status comes from a machine that does not hold its lease keeps the factory's cards it was last looked at with, until the holder answers: its runs are out of sight, and have not left the board. Its hand-made workspaces are compared as always, since their own machines report them. On a first visit those cards are not remembered until then, and are not flagged when they come. The other projects are not held up, so a project no machine can ever act for does not stop the bar.

## Changes since you looked

The page remembers the board as the person last looked at it, and says what is different now. It holds this in the browser (`foundry.flow.look`) from what the page already reads, so no daemon read is added. A first visit has nothing to compare with and shows nothing.

1. **What counts.** One entry per issue, or per card when the card has no issue, so an issue is followed from Up next to its run and to a later attempt. An entry changes when its card is new, is in another column, or has left the board, and also when it stays in its column but is freed from or put behind another issue, its run dies or runs again, or its pull request starts or stops conflicting. The comparison is between two boards, not a log: a move that is undone before the person looks is not a change.
2. **What became of a card that left.** `Merged` or `Pull request closed` when the project's `finished` runs say how that issue's pull request ended, and otherwise `Left the board`.
3. **When it is read.** The board is compared once its cards have kept their places for 2 seconds, and only while the event stream is connected, every factory status is in and what needs you has been read. A daemon restart is not taken for a change, and nothing is compared until the fleet has answered again (`## Out of reach`, rule 5).
4. **Bar.** While something changed, region `Changes since you looked` floats at the board's bottom left and moves nothing. It reads `{n} changes`, then how long ago the board was last as the person left it (`in 26m`, or `just now` under a minute), then up to three outcomes with their counts and `+{n} more`. It has `Next` and `Mark all seen`. Pressing the text opens the list, grouped by outcome in this order: Need you, In conflict, Session died, Ready for merge, At the gate, Merged, Pull request closed, Building, Up next, Waiting on another issue, Left the board. Inside a group the order is the board's. Pressing a line whose card is on the board goes to that card. A line for an issue that left the board, under Merged, Pull request closed or Left the board, is a link that opens the issue on GitHub in a new tab. A line that left with no issue, or whose project is gone or has no GitHub repo, is plain text.
5. **Flag.** A changed card carries a flag on its top edge, and an Up next row carries it in its line: `from {column}`, `new`, `unblocked`, `now blocked`, `session died`, `running again`, `now conflicts` or `conflict cleared`. The one card just looked at keeps its flag in `flow-muted` until the next look.
6. **Looking.** A card is looked at when its peek is open, when it is shown in `## One by one`, its terminal or issue is opened from the board, or it is picked from the list or with `Next`. An issue that left the board is looked at when its line in the list is opened: that marks it seen, leaves the list open while any change is left, and changes neither the selection nor the peek. `Next`, and the N key, go to the first change in the list whose card is on the board: they select it, move keyboard focus to it and open its peek. The C key opens and closes the list, and Esc closes it before it closes a peek. `Mark all seen` clears every change shown. While a filter is on, the bar counts, and clears, only what the filter shows.
7. **Phone.** The bar is as wide as the board, and `Mark all seen` shows once the list is open.

## Filter

The board can be narrowed to one project, one machine, or both. Two selects are always there to set it, at the right end of the Slots strip at `md` and wider and in a row of their own on a phone, and the things already on screen that name a project or a machine are other ways in.

1. **State**. The filter is at most one project id and at most one machine id. It is kept in `localStorage` under the key `foundry.flow.filter`, through the helpers in `web/src/storage.ts`, and survives a reload and a visit to another page. It is not in the URL, because the `Flow` link is a plain link to `/`. Every part of the page that shows or sets the filter (the board, the Slots strip, the chips, region `Filter` and the palette) changes at once when it changes, with no reload.
2. **Unknown ids**. Once the fleet state is synced, a stored project id that is not in `settings.projects`, or a stored machine id that is not among the fleet's machines, is removed from storage and that half of the filter is off. The board never shows an empty filtered view for an id that no longer exists.
3. **Matching**. With both halves off, every card shows. A card shows only when it passes each half that is on.
   - Project half: a card whose `project` is another project is hidden. A card with no `project` (a machine or fleet alert) stays, so a filter does not hide a machine or fleet alert.
   - Machine half: a card shows only when the chosen machine is the machine of one of its workspaces, of one of its terminals, of a seat of a shadow council it shows, or the `machine` of one of its attention items, or, for a factory run not on a Vims host, the `machine` its run is claimed or held on, as the Slots strip counts it. A card with no machine is hidden, so every ready issue in `Up next` is hidden while a machine is chosen.
4. **What reads the filtered cards**. The five columns, their header counts and qualifiers (`headers()` is given the filtered columns), the `more` rows, the J and K order, and on a phone everything the phone layout derives from the columns (stage counts, the blocked row and the blocked view). A selected card the filter hides is no longer selected and its peek closes.
5. **What does not read it**. The `Flow, <n> need you` name and badge of the `Flow` link, region `Slots` (its count, bars and qualifier), region `Slot by slot`, the choice between the launchpad and the columns, the jump palette's session and card rows, and toasts.
6. **Project chip**. On a card in a column, the project chip is a button named `Filter by <project name>` with `aria-pressed`. Pressing it sets the project half to that project, and pressing it while that project is chosen turns the project half off. Pressing it does not select the card, open its peek or open its issue. In the peek the chip is not a button.
7. **Machine in the Slots strip**. Each machine's listitem in list `Machines` holds a button named `Filter by <machine name>` (the machine's full name) with `aria-pressed`, wrapping what the item shows. Pressing it sets the machine half to that machine, and pressing it while that machine is chosen turns the machine half off. The `vims` item is not a button. A paused or offline machine is a button like any other. On a phone the strip's machine list is hidden, so region `Filter`'s `Filter by machine` select (rule 9, `## Phone` rule 12) is the phone's way to choose a machine, with the palette as a second way.
8. **Looks**. With the filter off, the chip button and the machine button render exactly as the plain chip and listitem would: same size, font, colour, padding and position, with no border, underline or background change. A pressed machine button shows its name in `flow-text` instead of `flow-dim`. A pressed chip looks as it does unpressed. Both show `cursor: pointer` on hover and the board's usual focus ring on keyboard focus only.
9. **The region**. Region `Filter` is rendered whenever the columns are rendered, with the filter on or off, and it stays when the filter hides every card. It is not rendered on the launchpad, where the Slots strip stays and shows no selects, or in the phone's Blocked view. The document holds exactly one region `Filter` at every width.
   - **Where, desktop.** At `md` and wider it is rendered inside region `Slots`, after list `Machines`, and no filter row is rendered above the columns grid. When the strip's contents do not fit on one line, the strip wraps onto a second line, and nothing is clipped or overlaps. With a card's peek open, the drawer covers the right end of the strip, the selects included, as it covers the machine groups; the filter can still be changed from a card's chip and the jump palette.
   - **Where, phone.** Below `md` it is a row directly under navigation `Stages` (`## Phone`, rule 12).
   - **What it holds.** It holds two native `<select>`s and, while either half is on, button `Clear`, directly after the second select, which turns both halves off. No `Showing …` text is rendered.
   - **The selects.** `Filter by project` offers `All projects`, then every project in Settings order by name. `Filter by machine` offers `All machines`, then every machine in the Slots strip's order by full name, with no `vims` option. Choosing an option sets that half through the helpers in `web/src/flow/filter.ts`, and choosing `All …` turns that half off. Each select shows the stored choice, so a change made from a chip, the Slots strip, the palette or another tab shows in it at once, and a choice made in it shows in those at once.
   - **Looks, desktop.** At `md` and wider the Slots strip and its closed selects match `pipeline-v6.html`: the strip stays 48 px tall, and the selects have the frame's position and gap from the machine groups. Each select is 160 px wide whatever its options, with the frame's fill, border, radius, font and colour and lucide `chevron-down` at its right. A select has `appearance: none` and takes the page theme's `color-scheme`. `All …` is `flow-muted`; a chosen name is `flow-text` and truncates with an ellipsis, as `pipeline-filter-on-v3.html` draws it. `Clear` is 12 px `flow-muted` text with an underline on hover, as drawn there. Keyboard focus shows the board's usual focus ring.
   - **Looks, phone.** Below `md` the row follows `## Phone`, rule 12.
10. **Palette**. `useCommands` adds, in group `Do`, one command `Filter Flow: <project name>` per project in Settings order and one `Filter Flow: <machine name>` per machine in the Slots strip's order. Running one sets that half and navigates to `/`. Running the one that is already chosen turns that half off. While either half is on there is also `Clear Flow filter`, which turns both off. The command for the chosen project or machine shows the hint `On`.
11. **A card opened from the palette**. A `card` search param naming a card the filter hides turns both halves off and then selects that card.

## Daemon changes

Every field is additive: `#[serde(default)]` on the Rust side, skipped when empty, optional in `web/src/generated/wire.ts` (regenerated). No protocol constant changes. An older peer omits the fields and the web treats them as absent.

| Type | Field | Source |
|------|-------|--------|
| `LiveRun` | `claimed_at: Option<u64>` | `ms` of the run's `Claimed` event |
| `LiveRun` | `built_at: Option<u64>` | `ms` of the run's first `PrOpened` event, or of its `PrAdopted` event when it adopted its pull request |
| `LiveRun` | `gate_at: Option<u64>` | `ms` of the run's latest `GateCheckout` event |
| `LiveRun` | `activity: Option<RunActivity>` | `live_activity` in `crates/foundryd/src/factory/runs/activity.rs`. While the run has an open `machine-waiting` step it is `waiting_on_machine`, with `activity_since` at the start of that wait, unless its newest step is a gate queue step, which keeps `gate_slot`. A gate that waits for a slot after its machine hears again has no such step, so it stays `waiting_on_machine`. Otherwise it is `activity_of` in the same file, applied to the run's newest `step_changed` event in ledger order, or, when no step is newer, `building` from a `state_changed` to `building` that followed a `session_launched` with no `session_interrupted` or other `state_changed` between them, and `setting_up` again from a `session_interrupted` that followed that move with no other `state_changed` between them: one of `setting_up`, `building`, `gate_running`, `gate_slot`, `gate_session`, `checks`, `reviewing`, `sending_back`, `finishing`; a reader from an earlier build reads an activity name a later build adds as `unknown`. `None` when the newest step maps to none, a step this build does not know included (an older step is never used), or the run has no step event |
| `LiveRun` | `activity_since: Option<u64>` | `ms` of the oldest event in the unbroken trail of the run's newest `step_changed` events that map to that same activity, read by `activity_now` in `crates/foundryd/src/factory/runs/activity.rs`. The `state_changed` that made the run `building`, and the `session_interrupted` that put it back to `setting_up`, are events of that trail too. `None` when `activity` is |
| `LiveRun` | `gate_attempt: Option<u32>` | `gate_attempt` in `crates/foundryd/src/factory/runs/gating.rs`: the attempt the gate is on or opens next, and the latest attempt once the run is at `pr-open`. For a build that does not send it, the web shows `gate_retries_used + 1` |
| `HeldUp` | `held_since: Option<u64>` | `ms` of the latest `Stuck` event for a stuck run, or of the latest `QuestionsPosted` event for a needs-info run, as `ledger/list.rs` already reads the reason |
| `HeldUp` | `title: Option<String>` | the issue's title, as `LiveRun.title` reads it for a live run, or the finished run's recorded title; `None` when it is empty |
| `Waiting` | `high_priority: bool` | the issue has `priority:high`, as `high_priority()` in `pass.rs` reads it |
| `Waiting` | `blocked_by: Vec<IssueRef>` | the blockers from the last read of this issue's blockers, fresh or not, on every wait, including `NO_SLOT` and the pause, host, stale-snapshot and no-machine waits. Display may be stale; claiming still reads live, as today. An entry stays blocked until the issue leaves the ready list or a later read finds it clear. Each is `{ repo: Option<String>, number: IssueKey }`, with `repo` set only when it is not the project's own; `number` is a JSON number for a key without a prefix, and a string such as `"ISS-123"` for one with a prefix. The memo keeps `Vec<Blocker>`, not the formatted text, and `blocked_by()` formats from it. Its text for the runner, including the `FROM_TEXT` suffix for `## Depends on` blockers, is unchanged. `IssueRef` drops that distinction, which display does not need. |
| `Waiting` | `postponed: bool` | true when the entry waits because its issue is labelled `postponed` (`POSTPONED`). Serialised only when true. The `reason` text stays as it is. |
| `Waiting` | `blockers_read: bool` | true once the pass has read this issue's blockers at least once. The memo keeps every read, including a read that found the issue clear (stored with no blockers), so this has a source. An entry with `false` counts as unblocked and shows its priority. |
| `FactoryStatus` | `typical_minutes: Option<u32>` | median of `total_ms / 60000` (rounded) over the project's last 20 finished runs whose outcome reads `pr-open`, which `read_finished` gives every run whose last state is neither `stuck` nor `needs-info`, and whose `total_ms` is set. "Last" means newest by where each run's `finished` event stands in the ledger (lease generation, then record version, then writer), the order the finished list uses, so the issue number plays no part. It counts runs from every machine in the synced ledger. `None` with fewer than 3. |
| `FactoryStatus` | `typical_build_minutes: Option<u32>` | the same median, over the same runs, of the time from the run's `claimed` event to its first `pr_opened` event, which is when a run gives up its run slot. A run without both events takes no place among the 20. `None` with fewer than 3. |
| `FactoryStatus` | `typical_ready_minutes: Option<u32>` | the same, to the run's first `state_changed` event to `pr-open`, which is when the gate has passed. |

A pass test advances the clock past `BLOCKERS_EVERY` with no free run slot and checks that a blocked entry still carries its `blocked_by`.

**Setting labels from the board.** `POST /api/projects/{project}/issues/{issue}/labels` takes `{ "priority"?: "high" | "normal", "postponed"?: bool }` with at least one field. The project's lease holder answers it, and another machine forwards it there, as `POST /api/factory/runs/{run}/merge` is forwarded. `"priority": "high"` adds `priority:high` and `"normal"` removes it; `"postponed": true` adds `postponed` and `false` removes it; each goes through the project's tracker. Adding a label the issue already has, or removing one it lacks, succeeds and changes nothing. It answers 200 on success, as the merge does, 400 for a body with neither field or another value, and 404 for a project that is not in Settings. A tracker refusal is answered as the merge's refusal is, with the tracker's reason in the body. The next status the holder writes carries the change (`high_priority`, `postponed`).

The holder computes each value from the run's ledger events, which every holder reads in generation order. A coordinator handover or a restart therefore gives the same value. That holds for the ledger fields only. The blocker memo is dropped on handover, so after a coordinator change the entries read unblocked until the new coordinator reads them again, which is accepted. A record or broadcast from before this change reads as `None` or empty, and the qualifier, time or label it feeds is left out.

`total_ms` includes time the run was excused, which `minutes_used` leaves out. The bar compares the two anyway: it is an estimate, and it is labelled only by its colour.

### Widened auto-archive

Today a machine archives a quiet workspace after an hour once its pull request has merged (P1-core). This adds a second case.

- **What qualifies.** A workspace with no session of any state and no running terminal (only ended terminals, or none), no open pull request and no factory run, quiet for 24 hours on the same sleep-counting clock. A running shell keeps the workspace, as `quiet_workspaces` counts it busy today. That workspace stays off the board, and the jump palette finds and archives it.
- **How it is archived.** The same unforced way, and every P1-core refusal still applies: uncommitted work, a running factory session, and ignored files not known to be rebuilt.
- **The pull request read.** A failed or pending pull request read refuses the archive, as `archive_if_merged` does today.
- **The guard.** There is no merged head to compare, so the archive's check that the worktree is still on the merged pull request's head commit gives way to this: the worktree is on the workspace's branch, and that branch holds no commit that is not on its upstream.
  - A branch that was never pushed but holds no commits of its own (its head is its base) is archived.
  - A never-pushed branch with commits is refused.
- The branch is kept. A refusal is logged and retried at the next tidy.

A workspace with a finished or idle session is never archived by this rule. It sits in Need you instead, unless its pull request merged with nothing unpushed and its worktree is still on the merged pull request's head commit: then it leaves the board, and the merged rule archives it an hour after the merge when its checks pass.

## Where the removed pages go

| Today | After |
|-------|-------|
| Factory: the line counts | column counts |
| Factory: slot counts, `claims paused` | slots strip |
| Factory: line note (`across n projects`) | dropped |
| Factory: empty line | the launchpad when the board is empty |
| Factory: Slots list, Live run | Building and Gate cards |
| Factory: Stop a run | peek footer and card menu |
| Factory: dead mark | card meta (`dead`) |
| Factory: `Stop <n> dead runs` | dropped; each dead run is stopped from its card |
| Factory: fleet settings line | dropped; the values are in Settings · Factory |
| Factory: project sections, `Factory off`, project stations | dropped; columns cover every project, and a project that is off contributes nothing |
| Factory: Ready queue | Up next |
| Factory: Feedback waiting | the run's card (`waiting for a feedback slot`) |
| Factory: Held up | Need you |
| Factory: Finished (last 20) | dropped |
| Factory: runs on Vims | cards (Meta) |
| Factory: workspaces still to be removed, GitHub credential line, lease and `owner_ignored` lines, model pool line, foreign claims | Settings · Factory, as read-only lines in a `Status` section (own issue); a spent or no-accounts model pool also in the Slots strip |
| (new) workspaces the widened auto-archive refuses | the same `Status` section: each with its machine and the refusal |
| Factory: `Could not read the factory` | Up next error state |
| Board: Shipping, Timeline, Cards/List, Sessions dock, phone Sessions page, Quiet lane and tidy buttons | dropped. The Machines page's workspace link opens `/` instead of the filtered board. |
| Top bar: `Factory` badge, `Board` alert dot | the `Flow` badge |

## Rollout

1. The new page grows at `/flow`, linked from nowhere, while `/` keeps today's Board. Every pull request ships working.
2. The pieces are separate issues, in this order:
   1. daemon fields;
   2. widened auto-archive;
   3. tokens and fonts;
   4. top bar, slots strip and empty states;
   5. card identity and placement, with their tests;
   6. cards and Need you;
   7. peek and keyboard;
   8. the fixture and the pixel test;
   9. Settings · Factory `Status` section.
3. The page now lives at `/`, and the `Board` link is renamed `Flow` (#1268). #1269 and #1270 finish the step. #1269 renames `docs/feature-map/board.md` to `flow.md` and rewrites it from its own drive, removes `factory.md`'s page sections and moves the `Status` lines to `settings-factory.md`. #1270 deletes everything the table above drops, with its tests.

## Up next queue

Up next answers "what goes next?" instead of listing whatever waits. `pipeline-v6` and `peek-v8` draw it under the pixel test's fixture. `## Layout` (Up next's limit and its More row), `### Header counts` (Up next's count and qualifier) and `### Card anatomy` (Up next card meta) point here. At `md` and wider all of it applies; below `md`, rule 9 says what changes.

1. **Three groups.** The Up next entries split into three groups. *Claimable*: not blocked and not postponed. *Postponed*: `Waiting.postponed` is true (`## Daemon changes`). *Waiting*: blocked, as `### Header counts` defines it, and not postponed. A postponed entry that is also blocked counts as postponed. Within each group the order is `### Order`'s, so the first claimable entry is the next to start.
2. **Header.** The count is the claimable entries. The qualifier is `+` then the non-empty parts of `{p} postponed` and `{b} blocked`, joined by ` · `: `+34 blocked`, `+2 postponed · 34 blocked`, `+2 postponed`. No part is shown for 0, and a column with neither shows no qualifier.
3. **Next card.** The first claimable entry is an article like any card, with a 1 px `flow-accent` border. Its head reads `NEXT` (JetBrains Mono 10, weight 600, 1.5 letter spacing, `flow-accent-text`), then, at the right, the project chip and `#{issue}`. Its title is 14 px, weight 600, line height 1.35. Its meta is `high priority` or `normal`, as ready cards show it today. Between the title and the meta it shows the entry's `reason` in `flow-muted`, as the Reason rule in `## Cards` says, so nothing for `no run slot is free`.
4. **Then list.** Under the Next card, label `THEN` (JetBrains Mono 10, 1.5 letter spacing, `flow-muted`) and a list of the other claimable entries in one bordered box, each row an article that selects, peeks and has the card menu as a ready card does. A row's head is its place in the queue counted from 2 (`flow-dim`, JetBrains Mono 11), the project chip and `#{issue}`; a `priority:high` row adds `high` in `flow-dim` at the right. Its title is 12 px with line height 1.35 and wraps; it is never cut short. The entry's `reason` follows under the title by the Next card's rule. The list shows places 2 to 15. Beyond that comes the dashed `More` row, reading `{n} more ready`, which expands the list in place.
5. **Unlocks.** An entry whose issue is named in the `blocked_by` of at least one other Up next entry of the same project shows `unlocks {n}` at the right of its head (the Next card, a Then row): 11 px, weight 500, `flow-accent-text`, in a pill with a 1 px `flow-accent-line` border, radius 10, padding 1 × 7. `{n}` counts the entries that name it: an `IssueRef` with no `repo`, or with the project's own repo. Only direct blockers count. While the Labs experiment "What this unlocks" is on in this browser ([P3-settings.md](P3-settings.md), Labs), the Next card and each Then row also list those entries under the title, from `unlockedBy`: the number, a link to the issue on GitHub, and the title, those that wait on nothing else first and the others ending `still after #{n}`. Postponed entries are left out, and `{n}` in the pill is then the number listed. Five show, then `{n} more` shows the rest in place. A press on the list neither selects the entry nor opens its peek. While it is on, a card in Need you, Building, Gate or Ready for merge whose issue holds Up next entries of its project back does the same: the pill at the right of its head, and the list directly under its title. A card that holds nothing back has neither. The entries come from the whole board, whatever the filter hides. `Merging unlocks {n} issues` on a Ready for merge card stays as it is. The link "Labs settings" ends the column, after the blocked row on a phone, where it also keeps an empty Up next on the board (`## Phone`, rule 5). Nothing else in the column changes.
6. **Postponed group.** With at least one postponed entry, a dashed button row follows the Then list: `Postponed` and its count, `Show` at the right, and under them `Labelled postponed, so the factory skips them` in `flow-dim`. `Show` lists the postponed entries as Then rows without a place number, and then reads `Hide`.
7. **Waiting group.** With at least one waiting entry, a dashed button row follows: `Waiting on another issue` and its count, `Show` at the right, and under them `{blocker} holds back {k}` in `flow-dim`, where `{blocker}` is the blocker most waiting entries name (the lower number on a tie), written as the meta writes blockers (`#73`, `owner/repo#73`). `Show` lists the waiting entries grouped by first blocker, in the order of each group's first entry, and then reads `Hide`. Waiting entries are not drawn as cards otherwise.
8. **Shown or hidden.** Each group remembers `Show` and `Hide` in this browser across reloads. Both start hidden.
9. **Phone.** Below `md` the Next card, the Then list and the Postponed group show, and the Then list stops at place 5 before its More row. The Waiting group is not drawn: the blocked row and the Blocked view (`## Phone`, rules 7 and 8) stay as they are.
10. **Keys.** J and K move through the Next card, the Then rows and any listed rows of a shown group, in that order, and skip what a hidden group holds.
11. **Priority and postponing.** A ready entry's card menu (right-click or long-press on the Next card or a row) adds a group with `High priority` and `Normal priority`, the current one checked, and `Postpone`, or `Release` for a postponed entry. On the Next card, clicking its meta (`high priority`, `normal`) opens the same group. Each item posts `/api/projects/{project}/issues/{issue}/labels` (`## Daemon changes`). The entry moves at once to where the change puts it, and stays there until a factory status shows the change or 60 s pass. A refusal moves it back and shows the daemon's reason in a `role="alert"` line in `flow-err` under the column header, as a refused merge shows on its card; the line goes with the column's next label change.
12. **Several at once.** The same menu has `Select…`. It turns on select mode for the column: a checkbox before the Next card and each row, and a bar at the top of the column with the selected count and buttons `High`, `Normal`, `Postpone`, `Release` and `Done`. A button sends one request per selected entry for which the change applies (`High` to those without `priority:high`, `Release` to postponed ones, and so on) and leaves select mode when all are answered. When any is refused, the alert line reads `{k} of {n} were refused: {first reason}`. Esc and `Done` leave select mode without sending. Nothing of select mode shows until `Select…` is chosen.

## Phone

A phone is a viewport narrower than Tailwind's `md` breakpoint (768 px). At `md` and wider nothing here applies: the layout, the copy and the pixel test stay as the sections above state them. The looks are in `mobile-quiet-v1.png`, `mobile-needs-you-v1.png` and `mobile-blocked-v1.png` in `docs/specs/flow-board/`, each with an `.html` export beside it that holds every size, colour, gap and radius. Where this section and a reference disagree on looks, the reference wins; on behaviour, this section wins. The references' status bar, bottom bar icons, simplified card insides, action names and sample content are not built (the `Merge` and `Open PR` buttons are, per Actions in `## Cards`): the bottom bar stays as `PhoneNav` draws it and reads `Flow`, `Machines`, `Settings`, cards keep the anatomy `## Cards` states apart from the Need you actions below, the columns sit side by side (rule 4) where the references stack them, and the top bar stays above the blocked view. Only 1440 wide is pixel-checked; no test compares the app with the phone references.

1. **Top bar.** The top bar shows link `Foundry`, button `Jump to` and button `New task`; links `Flow`, `Machines`, `Director` and `Settings` are not visible. The bottom bar holds `Flow`, `Machines` and `Settings`, and has no `Director`. A terminal page draws no bottom bar, so there the top bar keeps those four links, and their marks hang off the links' top right corners, taking no width, so the row fits a 360 px phone. `Jump to` and `New task` are 38 × 38 px. `New task` shows only its plus icon and keeps the accessible name `New task`.
2. **Slots.** Region `Slots` shows `SLOTS`, then `{taken}/{max}`, then one bar per slot up to `max`: the first `taken` bars in `flow-accent`, the rest in `flow-raised`, then a chevron: the count and the bars are the button of `## Slot by slot`. The `Machines` list and the qualifier text are not visible. When `max` is not known it shows the number alone and no bars. The value keeps `flow-warn` when `taken` equals `max`.
3. **Stage strip.** Navigation `Stages` sits directly under region `Slots`. It holds five buttons in this order: `Need you`, `Merge`, `Up next`, `Building`, `Gate`. Each shows its column's header count above its label in capitals (`NEED YOU`, `MERGE`, `UP NEXT`, `BUILDING`, `GATE`), and its accessible name is `{label in sentence case}, {count}`, for example `Merge, 3`. The count is `flow-accent-text` for Need you, `flow-ok` for Merge and `flow-text` for the others. A button whose count is 0 has its count and label in `flow-dim`, and a button whose column is left out (rule 5) is disabled. A button whose column shows a notice (rule 5) is enabled whatever its count: its count reads `!` in `flow-err`, and its accessible name is `{label in sentence case}, could not read`. `Merge`'s button is also enabled while its column shows a merge queue line, and `Up next`'s while the Labs experiment "What this unlocks" is on, and each keeps its count. The buttons are the tabs of the columns (rule 4): pressing one slides to its column, and the one whose column is in view has `aria-current="true"`, a 2 px `flow-text` line under it and its label in `flow-text`. The strip stays in view while a column scrolls. It is not rendered at `md` and wider.
4. **Columns.** The columns sit side by side, one to a screen, in this order: `Need you`, `Ready for merge`, `Up next`, `Building`, `Gate`. A flick left or right moves one column across, with the browser's own scrolling and snapping, and an edge of each neighbour shows. The order of `COLUMNS` in `web/src/flow/place.ts`, and so of the J and K keys, does not change.
   - **Opening.** A fresh load opens on `Ready for merge`. When that column is left out it opens on `Need you`, when that is too on `Building`, and otherwise on the first column shown. It opens there without sliding. The choice is made once the event stream is connected, every factory status is in and what needs you and the pull requests have been read, or after 2 seconds, or at the person's first touch. The 2 seconds do not run while the page shows the board it remembers from last time, so an untouched phone still moves to the column the live board opens on, however long that takes. After that a change of counts never moves the person.
   - **When the column in view goes.** The board lands on the nearest column still shown, the earlier one of two as near.
   - **Coming back.** The board keeps the column, and each column's own vertical place, while the tab stays loaded: through a peek, a terminal, another page and the Blocked view. A `card` search param wins over it and brings that card's column into view, and so do J and K, `Next` and a row of `## Slot by slot`.
   - **Scrolling.** Each column scrolls up and down by itself. The page never scrolls sideways, and a flick past the first or last column does nothing. When the screen is too short to give a column 256 px, as on a phone held sideways, the board opens with navigation `Stages` at the top, and the Slots strip and the filter row are a pull down away. While `Slot by slot` is open the columns follow it, and pressing a stage scrolls to them.
   - **Reduced motion.** Under `prefers-reduced-motion` a press jumps to the column instead of sliding.
5. **Empty columns.** A column with no card to show and no notice is left out. A column that shows a notice (`Could not read the factory`, `Could not read what needs you`) stays. Its stage button says so (rule 3). Ready for merge also stays while it shows a merge queue line, and its stage button then keeps its count instead of reading `!`. Up next also stays while the Labs experiment "What this unlocks" is on, for its "Labs settings" link, and its stage button keeps its count too.
6. **Up next.** `Up next` lists only cards that are not blocked. Its limit stays 5, and its More row reads `{n} more ready` with no blocked part. An `Up next` whose cards are all blocked stays, with its header and the blocked row.
7. **Blocked row.** When at least one Up next card is blocked, a dashed button ends the `Up next` column. It reads `{n} blocked` then `waiting on other issues`, and its accessible name is `{n} blocked, waiting on other issues`. It is not rendered at `md` and wider.
8. **Blocked view.** Pressing the blocked row replaces region `Slots`, navigation `Stages` and the columns with a view that has button `Back`, heading `Blocked` and the count. Opening the view adds one browser history entry, `/?blocked=1`. `Back`, the browser's Back and the phone's back gesture each return to the board, at `Up next` and with focus on the blocked row. A page loaded at `/?blocked=1` opens the view, and its `Back` returns to the board without leaving the page. The view lists every blocked Up next card as `## What holds work back`, rules 2 to 7, lists them, with no list cut short and nothing above the rows. Under each blocker a heading reads `AFTER` then the blocker (`#73`, or `owner/repo#73` for a repo the fleet does not have). Cards with no listed blocker go in a last group headed `OTHER`. Each row shows the project chip, `#{issue}` and the title, and opens the issue the way clicking the card does.
9. **Need you actions.** Each action button in a Need you card is 40 px tall, and the primary one (`data-primary`) grows to fill the row.
10. **Selection.** The J and K keys skip blocked Up next cards, which the phone board does not draw; their order is otherwise unchanged (rule 4). When the `card` search param asks for a blocked Up next card, the Blocked view opens and no card is selected; when it asks for any other card, the Blocked view closes if it is open and that card is selected. While the Blocked view is open, J, K, Space and Enter do nothing. At `md` and wider both behave as `## Selecting a card and the peek` states.
11. **Copy links.** The copy buttons after a card head's links (`## Cards`, Head) always show on a coarse pointer, at any width, and each is 40 × 40 px with its glyph at 14 px. A head whose items fit on one line stays as tall as on a fine pointer. One that does not fit wraps onto more lines rather than overflowing the card: each link keeps its copy button beside it unless the pair alone is wider than the head, the lines sit far enough apart that the 40 px boxes do not overlap, and the gate badge shrinks and truncates before it wraps.
12. **Filter row.** Region `Filter` (`## Filter`, rule 9) sits directly under navigation `Stages`, above the columns, and matches `mobile-filter-v1.html`: the two selects side by side, each half the row, 44 px tall, with 16 px text. While a filter is on it matches `mobile-filter-on-v1.html`: `Clear` sits at the right of the same row and the selects share the rest. No test compares the phone with these frames.

## Pixel test

`web/e2e/flow-visual.spec.ts` with `web/e2e/fixtures/flow-board.json`.

**Isolation.** The test serves the built app and owns every request.
- `page.route("**/api/**")` answers each read from the fixture.
- `page.routeWebSocket` answers `/api/events` with the fixture's snapshot, and `/api/terminals/{id}` for the peek with the fixture's terminal bytes.
- Any request or socket the fixture does not answer fails the test and names the URL. The fixture is the only data source even though the e2e global setup also starts a daemon.

**Determinism.**
- Viewport 1440 × 1420, `deviceScaleFactor: 1`, `timezoneId: "Australia/Brisbane"`, `locale: "en-AU"`.
- `page.clock.setFixedTime` at the fixture's `now`.
- Scrollbars are hidden by a test-only stylesheet.
- The terminal renders through xterm's DOM renderer. `--disable-webgl` is already set.
  - The fixture's terminal bytes are exactly the reference's 4 lines, joined with `\r\n` and with no trailing newline.
  - The bytes follow `peek-v8.html`'s `Live Tail`, line for line and colour for colour. A change to that tail changes the bytes in the same pull request, and a test in the spec reads the reference's `Tail Line` rows and fails when the bytes draw other text or another colour.
  - They start with `ESC[?25l` to hide the cursor, because xterm's inactive-cursor outline is not covered by `caret: "hide"`.
  - The dim and ok lines use 24-bit SGR for `#6B717B` and `#6FD39B`.
  - The test asserts that a `.xterm-rows > div` is 18 px tall.
  - The test stylesheet also hides `.xterm .scrollbar`.
- Before each shot the test waits for `document.fonts.ready`. It asserts that `document.fonts.check` passes for Inter 400/500/600 and JetBrains Mono 400/600, and that the peek's last terminal line has rendered. It moves the mouse to (0, 0).
- It opens the peek by clicking the `#2406` card, then moves the mouse to (0, 0) before the shot.
- Screenshots are viewport-only, `animations: "disabled"`, `caret: "hide"`.

**Fixture.** It holds exactly the reference's data. Its epoch-ms values render, in Brisbane time, as the reference shows.
- 3 Need you cards: a `run_stuck` with a retryable item, a `run_needs_info`, and a `factory_idle`.
- 12 unblocked and 34 blocked ready entries. The 5 shown are the first unblocked ones.
- 16 Building runs, 6 shown, averaging 52 minutes. These are the only runs with `holds_slot: true`, matching the daemon's rule (`confirmed && state != PrOpen && !pr_reported`): a run in Building, or the `gateUnsaid` case, holds a run slot, and a gating or pr-open run never does. The strip's held count equals the number of these runs.
- 3 Gate runs, all `gating` with `holds_slot: false` (none is the `gateUnsaid` case): 2 hold a gate slot with `max_gates` 5, and 1 waits for one (`holds_gate: false`, `activity: gate_slot`). The 12 unblocked ready entries give `no run slot is free` as their `reason`.
- 3 Ready for merge runs.
- `max_runs` 16, and the 16 Building runs split across the machines as the strip shows. `personal` is held.
- The references' bar fills and ages are drawn from the fixture by this spec's rules: each Progress fill is `minutes_used / typical_minutes` of its 243.2 px track, to the nearest 0.1 %, and each meta age is the run's `minutes_used`.
- The terminal bytes for `#2406`'s claude session, as Determinism sets them out.

**Reference render.** In the same browser and context, the test loads `pipeline-v6.html` and `peek-v8.html` from `docs/specs/flow-board/`. It removes their Google Fonts `link` and `preconnect` tags, adds `@font-face` rules for the bundled woff2 files, and screenshots each the same way. The reference page has the same catch-all as the app, so any request other than the bundled fonts fails the test. These renders are the baselines. Nothing is committed from them.

**References agree.** Before comparing the app, the test checks that the two reference renders draw the same board. Left of the drawer (x < 900), with the `#2406` card's box grown by 2 px on every side masked (its 1.5 px outline reaches outside the box), the peek render matches the pipeline render under the same thresholds. The `Peek Drawer`'s `box-shadow` is removed for these two shots only, since it darkens the board left of the drawer. At most N pixels may differ, the same N as Match below, so every comparison in the spec holds one bound. The two references agree with 0 differing pixels today.

**Match.** The test writes each reference render to the snapshot path (a `snapshotPathTemplate` under `web/test-results/flow-visual/`, never committed), then calls `expect(page).toHaveScreenshot(name, { threshold: 0.1, maxDiffPixels: N })` on the app. N is 8: half the diff pixel count of the smallest negative control below, which is 16, capped at 150. As a second check, the whitespace-normalised lines of `document.body.innerText` on the app equal those of the reference page. The text check treats an empty `input` or `textarea` as its `placeholder` text, and a `select` as the text of its chosen option, each at that element's place in the DOM, and normalises nothing else. The comparison also checks both images are exactly 1440 × 1420 and fails with the sizes when they are not. On a mismatch, the actual image, the reference and the diff are written under `web/test-results/`, which CI already uploads on failure.

**Negative controls.** The same spec has four more cases. Each changes one thing on the rendered app and asserts that the comparison fails:
- `--flow-border` set to the value of `--flow-accent`;
- the `#2403` card's padding raised from 12 px to 16 px;
- the Gate header count changed from `3` to `4`;
- the first `Done` session dot in Ready for merge changed from `flow-ok` to `flow-warn`. That proves the threshold catches a real difference.

**Narrow desktop.** One more case loads the board at 800 × 900 and asserts that the page has no horizontal scroll (`document.documentElement.scrollWidth` equals the viewport width), that region `Filter`'s box lies inside region `Slots`'s box, and that it does not intersect list `Machines`'s box.

**Platform.** CI's Linux Chrome is the judge. Both sides render in the same browser, so the result is the same on a factory Mac.

The spec sets `updateSnapshots: "none"` for itself, so `--update-snapshots` cannot overwrite a baseline with the app's own render. Playwright reads `updateSnapshots` only from the top of the config, so it is set there and the spec asserts it. The `snapshotPathTemplate` belongs to a `flow-visual` project that runs only this spec, and the other specs run in their own project without it.

A builder iterates until the test passes, and changes app code only, apart from the fixture's terminal bytes when the reference's tail changes. It never changes the thresholds, the HTML references, `updateSnapshots` or the negative controls.

## Out of scope

- Machines view and the Pipeline/Machines toggle.
- The issue and task workspace pages.
- Motion.
- The Settings and Fleet frames, apart from the `Status` section above.
- New Need you actions: Send to builder, Pause, Fix repo access. Answering a drafted Director answer (`Send answer`, `Edit`, `Leave`) and the `director_token_missing` card (warn, `Open Settings` to Settings · Machines) were added since, by [director.md](director.md) D7 and [one-director.md](one-director.md) M6; the Need you table above does not list them. The control that answers the Director's question was added since too, by [stuck-runs.md](stuck-runs.md) B2b: `## The Director's question` describes it.
- The factory merging a pull request on its own, at any size or confidence, except under [council.md](council.md) CN8. Otherwise the board sends a merge only on a person's confirmed press of `Merge` on a run card. The merge route itself checks the run, not who calls it: any caller that reaches the daemon's API can send it, and the confirm dialog guards only the board.
- `Merge` on a manual card.
- The order of the merge queue, and what holds a pull request out of it: [merge-queue.md](merge-queue.md). The board shows what the daemon says and sends what a person presses.
- Per-reviewer rows in the peek.
- The `no output` warning.
- A shell's command state or age.
- A project colour setting.
