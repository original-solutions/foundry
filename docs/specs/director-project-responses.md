# Director project responses

Product: Foundry. A change to [director.md](director.md) D1, D8, D12 and D16. Each project can have its own response to each kind of stop the Director takes, and a project can let the Director send an answer to missing information with no person reading it first. Today the responses are one setting for the whole fleet, and `send` for missing information is refused.

Status: approved by Tom on 2027-01-01 in chat. Drafted by Claude on 2026-12-31 for #2827, against `main` at `0ef2bb0af`. Not read by the council. [The screens](#the-screens) were changed on 2027-01-01 to follow the Director frames he drew that day. See [docs/specs/README.md](README.md) for build status.

## What Tom decided

Tom, 2026-12-31. This spec records these and does not ask them again:

- The Director may answer a run's missing information and send the answer with no person reading it first.
- It does so only in a project where a person chose `Send`. The default stays `Off`.

Tom's drawing `director-council` in [council-decisions/](council-decisions/) shows a list of projects that follow a default or override it, each with `Off`, `Draft` or `Send`, and gives most of the copy below. On 2027-01-01 he redrew the Director's pages, and the frames `director`, `responses-off`, `director-off`, `missing-information` and `missing-information-off` in [settings-design/](settings-design/) replace that drawing for the screens.

Everything else is this spec's own choice. The Decisions table marks each row **Tom**, **Drawn** or **Own**. An **Own** row is what the approval of this spec approved, and the one to change if it is wrong.

## Why

- Projects differ. A run that asks which of two labels to use can go on by itself in a small tool, and must not in a product with customers. One fleet setting makes both the same.
- A `needs_info` stop waits until a person looks. Overnight, that is the rest of the night, even when the answer is written in the issue or in a spec.
- [director.md](director.md) put `needs_info: send` in a later spec, "after the trial, with its numbers". Tom has decided it without waiting for them. The page still shows the numbers beside the choice.

## Goal

Done when, with the default at `Off` and one project at `Send`:

- a run of that project that stops with a question the issue or a spec answers is answered, readied and built with no person acting, and the comment on the issue says no person sent it;
- a run of any other project that stops the same way waits for a person, with no draft;
- a second question on the first issue waits for a person;
- turning the Director off stops all of it, and turning it on again finds the project still at `Send`.

## Scope

**In:** a project's own value for the three kinds, `needs_info`, `stuck_retry` and `disputed_finding`; `send` for `needs_info`; the page that shows and changes them, at 1440 and 390 wide.

**Out:**

- **Ask Council before answering.** The setting, its panel and what the council does are [council-decisions.md](council-decisions.md) CD3 and #2790. This spec says only what `send` does with it on and off.
- **A project's own `answers_per_issue`, Pause, Director login or limits.** They stay fleet settings.
- **Tickets of a tracker other than GitHub.** The Director drafts no answer and no retry for one ([plugins.md](plugins.md)), so `Send` does nothing there.
- **New powers.** What the Director may answer (D5, D6) and the stops it never takes (D2) do not change.
- **Flow.** See [What this leaves out of the drawing](#what-this-leaves-out-of-the-drawing).

## Decisions

"D" rows are [director.md](director.md)'s, "DA" rows [director-acts.md](director-acts.md)'s, "CD" rows [council-decisions.md](council-decisions.md)'s and "PD" rows [project-defaults.md](project-defaults.md)'s.

### A project's own value

| # | Question | Decision | From |
|---|----------|----------|------|
| DP1 | What a project can set | Its own response for each kind: `needs_info` is `off`, `draft` or `send`; `stuck_retry` is `off`, `draft` or `send`; `disputed_finding` is `off` or `rule`. Each is set by itself | Drawn for `needs_info`; Own for the other two |
| DP2 | Where it is stored | `ProjectFactory` gains `director_responses`, an object with the three optional words. An absent word follows the fleet's, which stays in `DirectorSettings`. It is not in `.dw/config.yml`, for D16's reason: no pull request can change it. The existing field `director` on the same record is a login and is not touched | Own, as PD1 |
| DP3 | An override equal to the default | Stays an override. It does not follow when the default changes later. Only **Use default** clears it | Own, as PD6 |
| DP4 | The fleet default | `needs_info` keeps `off` or `draft`, `stuck_retry` keeps `off`, `draft` or `send`, and `disputed_finding` keeps `off` or `rule`. **The fleet's `needs_info` cannot be `send`**, and the daemon goes on refusing it. Tom said a project gets `Send` only when a person chooses it. A fleet `send` would give it to every project that inherits, and to each project linked later, with nobody choosing it there | Own reading of Tom's words |
| DP5 | Which value is used | One function gives a project's effective value for a kind: its own word, else the fleet's. Everything that reads a mode today reads that: making a draft or a retry, sending one, a person's **Send answer**, asking a ruling, and ending a ruling already running. It is read again on each pass and just before a post, so a change counts from the next pass | Own |
| DP6 | A word this build does not know | In a project's own value it reads as `off`, never as "follow the default": a person chose something other than the default there. A later word waits behind a constant of its own, so no listed machine should meet one | Own |

### Sending an answer with no person

| # | Question | Decision | From |
|---|----------|----------|------|
| DP7 | What is sent | Only a finished answer. It has passed D5, so it cites a source that exists, and D6 did not leave it for a person. `send` widens neither. An answer that would change a criterion, add a file, waive a finding or contradict the issue still goes to a person | Tom that it is sent; Own that the limits stay |
| DP8 | When it is sent | When the project's effective `needs_info` was `send` at the stop, has been `send` with the Director on at every pass since, and is `send` at the post. The director record keeps this, as [The mode a stop keeps](#the-mode-a-stop-keeps) says. So setting `Send` never sends an answer to a stop that is already waiting, drafted or not (D8). There is no waiting time before the post | Own, as D8 |
| DP9 | What is checked first | All of D9b, read from GitHub just before the post. The answer is dead when the label moved, a newer run exists, someone other than the factory commented after the stop, or the title or body changed. While the Director is off, or the project has no connection that can post, nothing is posted | Own, as D9b |
| DP10 | Ask Council before answering is **on** | The council is asked first. When it decides, the Director writes the answer from the decision and sends it. When it does not decide, says `person`, cannot run, or runs out of time (CD10), nothing is sent and the run waits for the person. A council that cannot run is never skipped. An answer written while the setting was off, and not yet posted when it is turned on, is kept as a draft for the person | Drawn: "If Council cannot answer, the run waits for you."; Own for the rest |
| DP11 | Ask Council before answering is **off** | The Director answers alone and sends. When the only thing in the way is a choice the issue does not rank (D6), it asks the council as DA18 says. A council that decides makes the answer, and it is sent. One that does not decide leaves the run to the person | Own, as CD3 |
| DP12 | A second answer | **The Director sends at most one answer to missing information per issue with no person, over the issue's life.** It sends none when a director record of the issue already holds a posted answer, whoever sent that one. `answers_per_issue` still applies on top, and it counts posted retries as well as answers (D2). At 1, the default, an issue with a posted answer or a posted retry gets no further draft, so nothing is sent either. At 2 to 5, a stop after a posted answer gets a draft, and a person sends it. A posted retry is not an answer: at 2 to 5 the first answer after one is still sent | Drawn: "The Director can answer once per issue."; Own for how it is counted |
| DP13 | Two coordinators | A record is `sending` before its comment is posted, and a coordinator that takes over finds the comment by its marker before it posts (D9c). This is the path a retry on `send` already takes, so a takeover posts no second answer. What comes after the post is new. Today the claim does not accept `factory:ready` from an answer no person sent, and the next run is given no answer. Issue 2 makes both accept a record that is an answer the Director sent, and reverses the test `an_answer_no_person_sent_authorises_nothing` on purpose | Own, as D9c |
| DP14 | The trust count (D12) | An answer no person decided is in neither number of D12: nobody judged it. The count for a project on `send` therefore stands still, and still shows what people did with the drafts before. The page adds a second line with the number sent without a person. No number locks `Send` | Own |
| DP15 | How a person sees it | In five places: the comment on the issue, which holds the answer, what it cites and `No person sent this.`; the launch message of the next run (D9d); the card in Up next, which says `Director answered`; a "sent" entry in the Director's thread that says no person sent it; and the count of DP14. The comment changes in two ways. Today it names only the learnings an answer used, and a citation of a file or of the issue is not printed. It gains the line `Sources:` above `Learnings used:`. The line names each file the answer cites, and says `the issue` once when the answer cites the issue's body or an instructor's comment. A citation does not record which of the two it was, and D5's citation lines do not change. A person's **Send answer** prints it too. After `No person sent this.` it gains the line `To change this answer, comment on this issue.` The marker stays the last line of the comment (D9c) | Own |
| DP16 | How a person undoes it | A posted answer cannot be unsent, and deleting the comment changes nothing, because the run has the text from the record. **To correct it,** an instructor comments on the issue. The comment goes into the live session, or is read by a run that has not started, and it wins over the Director's answer. **To take it back,** the person stops the run and presses Retry, which starts a fresh session: no later attempt is given the Director's answer again (D9d). The Director's comment is still on the issue, as context only. A comment on the stuck issue instead resumes the same session, which has read the answer, with the instructor's comment winning over it. **To stop the next one,** the person sets the project to `Draft` or `Off`. There is no Undo button | Own |
| DP17 | Work that merges before anyone looks | Under a merge queue on `auto`, a sent answer holds nothing, and the pull request can merge before a person has read it ([ADR 0181](../adr/0181-a-merge-queue-on-automatic-asks-nobody.md)). To look first, a person sets the project's queue to `press`, or puts `queue:out` on the pull request. After a merge, the undo is a revert | Own: `Send` does not change the queue |

### The mode a stop keeps

A run's record does not say what the setting was when it stopped, and nothing here compares clocks. The director record therefore keeps the mode, by these rules. All are **Own**.

- **Every `needs_info` stop gets a director record on the first pass that can write one**, in every project, also while the project's value is `off` or the Director is off. Today only a stop at `off` gets none, and one is written with the later mode when the setting changes. While the Director is off and the mode is not `off`, a stop already gets a `waiting` record, with the current mode and the reason `The Director is paused.` Such a record from before the build holds `draft`, so it is drafted and never sent. A record at `off` starts no session, and shows on neither the card nor the Director's thread. The first pass that finds the project's value at `draft` or `send` changes such a record to `draft`, never to `send`. From then on it is any other draft: the card and the thread show it, and a person sends it.
- **A first record holds `send` only when this coordinator saw the stop come while the project was on `send`.** Three things must be true. One of its passes read `send` with the Director on, and found the run unfinished with no questions posted or being posted. Every pass since then, this one included, read `send` with the Director on. And this is the first pass to find the run finished: when an earlier one did and wrote no record, because the write failed or the issue could not be read, `send` is lost. In every other case the record holds `draft`, or `off` when the project's value is `off`. So it holds `draft` for a stop found on the first pass after a start or a takeover, for one whose questions were posted before the pass where `Send` is first seen, and on a pass after one that could not write the record.
- **An unfinished run can already be waiting for a person.** The questions are posted first, and the run finishes only when its session has ended and its workspace is archived, which each pass tries again after a failure. That is why the rule looks at the questions and not only at whether the run is finished.
- **The ledger says when a run stopped, and GitHub's labels do not.** A stop that a pass did not list before is not always a new stop: its issue can have been `postponed`, or GitHub's search can lag behind the label. When a finished run's record would hold `send` and the listing does not show the issue yet, the pass reads the issue itself, once. When the issue is open with `factory:needs-info`, `postponed` or not, the pass writes the record then. When that read fails, the record is written once the listing shows the issue, and holds `draft`. Drafting still waits for the listing.
- **A `waiting` record is not ended because the listing does not show its issue.** Today it is, and the stop is then never drafted. Instead, the pass reads the issues of all such records together, with the read it already makes when a listing is cut. It ends a record only when that read succeeds and says the issue is closed or no longer has `factory:needs-info`, or leaves the issue out, as it does for one that was deleted or moved to another repo. An issue that is `postponed`, one the search has not caught up with, and one whose read failed all leave the record `waiting`, with its mode. A newer run of the issue still ends it. This needs no memory of earlier passes, so it holds after a takeover too. It is the same for every mode.
- **Four tests of today change on purpose, in issue 2.** They assert what these rules replace:
  - `with_the_mode_off_no_record_is_written`: a stop at `off` now has a record at `off`. It still shows no draft.
  - `turning_the_mode_off_leaves_a_waiting_record_as_it_is`: with the value at `off`, a `waiting` record now ends when its issue loses the label.
  - `a_waiting_record_left_while_the_mode_was_off_dies_once_a_newer_run_stops`: the older record now ends on the pass at `off` that finds the newer run, not only once the value is `draft` again.
  - `a_waiting_director_record_dies_once_its_issue_is_postponed`: the record now stays `waiting`.
- **`send` can be lost and never gained.** A pass that finds the Director off, or the project's value not `send`, changes every record at `send` whose answer is not posted to `draft`: `waiting`, `drafting` or ready to send. It stays `draft` when the value or the switch goes back.
- **A record that is already `sending`** is looked up by its marker, as D9c says. When its comment is on the issue, the answer is posted and D15 covers its label. When it is not, the record becomes a draft.
- The value and the switch are read once more just before the post.

A switch turned off and on again between two passes is not seen, and neither is a value changed and changed back. The cost of these rules is that a stop found on the first pass after a restart waits for a person, and so does one whose issue could not be read, or whose record could not be written, on the pass that saw the run end.

### While the Director is off

"Off" here is the Director's fleet switch being off (D15's Pause). Every override is kept as it is, can still be changed, and counts again when the switch is on.

| # | Kind | While it is off | When it is on again |
|---|------|-----------------|---------------------|
| DP18 | `needs_info` | No session starts and nothing is posted. A draft already made stays on its card. The run waits for the person at `factory:needs-info` | A stop from that time, and an earlier one whose answer was not posted yet, may be drafted as its project says. It is **never sent without a person**: the page told the person it was theirs. Its record holds `draft`, or `off`, by the rules above |
| DP19 | `stuck_retry` | No retry is made or posted. The run stays at `factory:stuck` | As D8 and D15 today. This spec does not change it |
| DP20 | `disputed_finding` | No ruling is asked, and one already running is ended (D15). The run is stuck with its findings disputed, for the person | As D15 today |

DP18 to DP20 are **Own**. The sentence the page shows is **Drawn**.

## What it changes in other decisions

The issue named makes each edit together with its code.

| Document | Today | After | Issue |
|----------|-------|-------|-------|
| [director.md](director.md) D1 | `needs_info` is `off` or `draft` | A project's own value may also be `send`. Every mode is the project's effective value (DP5). A `needs_info` stop at `off` still gets no draft, and gets a record that says so | 1, 2 |
| director.md D2 | Counts posted comments against `answers_per_issue` | The count is unchanged, retries included. DP12 is a second limit beside it | 2 |
| director.md D8 | `send` is "For `stuck_retry` only" | Also for `needs_info`, in a project a person set to `send`, within DP7 to DP13 and the rules of [The mode a stop keeps](#the-mode-a-stop-keeps) | 2 |
| director.md D9c | The comment is the answer, the learnings used and who sent it. An answer readies the issue only when a person sent it | The comment also names its sources, and has DP15's last line when no person sent it. An answer the Director sent readies the issue and reaches the next run (DP13) | 2 |
| director.md D12 | Shows drafts sent unchanged | Adds how many were sent without a person (DP14) | 2 |
| director.md D15 | The switch reads `Running` or `Paused` | It reads `On` or `Off` | 3 |
| director.md D15 | What the switch stops | Adds DP18's rule for a stop that came while it was off, and for an answer not posted when it was turned off | 2 |
| director.md D16 | The modes "are fleet settings" | The fleet holds the defaults and a project may hold its own. The rest of the row stands | 1 |
| director.md Goal, Scope Out and Risks | "no answer is posted that a person did not send"; "`needs_info: send`. A later spec"; a kind under 20 drafts keeps `send` off; "every text answer is sent by a person" | Each names this spec as the exception. The 20 drafts were the trial's rule, and no number locks `Send` in a project | 2 |
| director.md "Where the council stands" | Items 7 and 9 | A note that Tom decided otherwise on 2026-12-31, for a project that chooses it. The council's words stay | 2 |
| [director-acts.md](director-acts.md) "The Director's other work" | The council's choice becomes a draft, "which a person still sends" | Except in a project on `send` (DP11) | 2 |
| [one-director.md](one-director.md) M2, M7 | The ruling mode is a fleet setting, and `off` ends a running ruling | The project's effective value | 1 |
| [arbiter.md](arbiter.md) A1 and each other place that names the fleet's **Disputed finding** mode, and [P2b-review-stage.md](P2b-review-stage.md) R2 | A ruling is asked when the fleet's mode is `rule` | The project's effective value | 1 |
| [project-defaults.md](project-defaults.md) PD9 | What it is not | A pointer here for the Director's responses | 1 |
| [council-decisions.md](council-decisions.md) "The screens" | The response per project and `Send` need "a spec of its own" | Names this spec | 3 |
| [The settings guide](../guide/settings.md), "Director" | **Run needs info** has no **Send**, and a save that asks for it is refused | A project can have it and the fleet cannot; then the three pages and their labels | 2, 3 |
| [The factory guide](../guide/factory.md), "The Director", and [the board guide](../guide/board.md) | A person sends every answer, and the label **Run needs info** | Except in a project on `Send`; then the label **Missing information** | 2, 3 |
| [P2-factory.md](P2-factory.md), the build step's `FACTORY-STOP: needs-info` | A person sends the Director's answer with **Send answer**, and the launch message names the machine it was sent from | In a project on `Send` the Director can send it, and the launch message says no person sent it | 2 |
| The onboarding runbooks [J1](../runbooks/onboarding/j1-claude-subscription-mac-web.md), [J2](../runbooks/onboarding/j2-claude-console-linux-cli.md) and [J3](../runbooks/onboarding/j3-claude-console-mac-and-linux-web.md) | Set or leave **Run needs info** on the Director page | The label **Missing information**, and the page it is on | 3 |

## Wire

| Constant | Raised by | Gates |
|----------|-----------|-------|
| `DIRECTOR_RESPONSES_SINCE` | issue 1 | storing any word in a project's `director_responses` |
| `DIRECTOR_ANSWERS_SINCE` | issue 2 | storing `send` as a project's `needs_info` |

Each is `PROTOCOL + 1` as `main` has it on the day it is built. There are two because a build with issue 1 and not issue 2 would read a stored `send` as `off`.

- `director_responses` and each word in it are `#[serde(default)]`, skipped when empty, and optional in TypeScript. A settings copy written before the change still parses, and every project in it follows the default.
- **A save is refused while any listed machine is below the constant**, and the refusal names the machine and the project. This is the rule of council-decisions.md, "Wire", and is stricter than PD7, which looks only at the acting coordinator. The reason is the lease. A machine that does not know the field would follow the fleet's default if it took the lease, and with the default at `Draft` or `Send` it would act in a project a person set to `Off`.
- **A machine below the constant is not listed** while a value it gates is stored.
- Clearing a value is never refused for a listed machine that is too old, so an override can always be removed. An acting coordinator below the constant cannot take the edit, and the page is locked as it is today: `A Director setting can be edited once the acting coordinator speaks protocol <n>`.
- **A listed machine put back to an older build** can still get past both rules. If it acts, it does not see the overrides and each project follows the fleet's default. It cannot send an answer to missing information, because it does not know that word: it reads the mode in a record as `off`, and keeps an answer that was about to be sent as a draft. It can do in an overridden project whatever the default allows. The page of a newer machine is then locked, which shows it.
- **The overrides survive that.** `SharedSettings` gains `director_stamps`, a stamp per project of the last change to its `director_responses`, clearing included. When two copies meet, the project's words come from the copy with the higher stamp, and a copy from a machine below the constant never removes them. The existing `own_stamps` cannot carry this: a machine that knows `own_stamps` and not the new field would write a newer stamp over words it had dropped.
- A save that leaves `director_responses` or a word out keeps what is stored. Only an explicit empty value clears a word.
- The daemon refuses with 422 a word a kind does not have, and `send` as the fleet's `needs_info` (DP4). Today that refusal holds only because `NeedsInfoMode` has no such word. The project's value and the mode a director record keeps therefore get a type of their own, and `NeedsInfoMode` stays as it is for the fleet.

## The screens

The frames win on looks and this section on behaviour, by the rules of [settings-design.md](settings-design.md). Copy a frame draws is the frame's. Quoted copy that no frame draws is exact here. `<n>` is a number and `<project>` a project's name.

### Director settings

`/settings/director` follows `director`, `responses-off` and `director-off`.

- **The switch** at the top right is today's **Run the Director**. It reads `On` or `Off` and saves at once.
- **The card** has one row per kind of stop: `Missing information`, `External failure` (today `Stuck on a fault that is not the run's`) and `Disputed review finding` (today `Disputed finding`). Each row edits the fleet's default in its segments, and **What happens next** says what the chosen default does. A default is edited here and nowhere else.
- **`Send` for missing information** is drawn and cannot be chosen (DP4). Its title and accessible description are `Send is chosen in each project.`
- **The card's head** says how many defaults are on and how many projects differ. The count, `1 override` or `<n> overrides`, counts projects and not words. It is absent when there are none. While the switch is off its second line is `Project overrides are saved. All stops go to you while the Director is off.`, or `All stops go to you while the Director is off.` with no overrides.
- **`Project overrides`** in the Council strip opens `/settings/director/missing-information`. The other two rows end their help with a link of the same name, to `/settings/director/stuck-retry` and `/settings/director/disputed-finding`. The frame does not draw those two links.
- **Limits** and **Who has the final say?** are as drawn. **Learnings**, with its project picker, stays under them. The trust line of D12 moves to each kind's page.
- On a phone the page follows `mobile-director` without **Last 7 days**, since Foundry keeps no such count.

The caption under **Director** in the Settings menu is `running` or `off`, then ` · <n> project overrides` when there are any (`1 project override` for one).

### A kind's page at 1440 wide

The three pages share one layout. `missing-information` and `missing-information-off` draw the first. From the top of the content column:

1. **Header.** Title `Director`. Under it, for missing information, `Choose how the Director handles missing information in each project.` For the others, `Choose how the Director handles an external failure in each project.` and `Choose how the Director handles a disputed review finding in each project.` While the switch is off, all three read `Project settings apply when you turn the Director back on.` At the right, the same switch as on `/settings/director`.
2. **Crumb.** At the left, `← Director settings`, a link, then `/ Missing information`. At the right, `<n> inherit the default · <n> overrides`, `1 override` for one.
3. **One card in two columns**, with a line between them.
   - **Left.** A first row `All projects`, with `Default response` under it and the default's value at the right. Then one row per project, in the order of Settings → Projects: its two-letter tile, its name, and its effective value at the right. The selected row is marked as drawn. The column scrolls by itself when it is taller than the card.
   - **Right, the rest.** The selected row's response.
4. **Under the card**, for missing information only, `The Director can answer once per issue. If the run asks again, the question comes back to you.`, and at the right the link `Council settings`.

The right column for a **project**:

- its name as the heading. Under it, `Project override`, with the button `Use default` at the right, or `Inherits the default` with no button;
- `Missing information`, with `Applies to this project only.` under it, and at the right the segments `Off`, `Draft` and `Send`. The chosen segment is the effective value. Choosing any segment stores an override, the one already shown included (DP3);
- for missing information, the panel **Ask Council before answering** with its switch. #2790 puts that switch in an open project in Settings → Projects, before this page exists. It moves here, so that it is in one place;
- with `Send` chosen: `Director sends without approval`;
- the trust line of D12, `<n> of last <n> sent unchanged` or `no drafts decided yet`, and under it `<n> sent without you` when there are any.

The right column for **All projects**:

- the heading `All projects`, with `Default response` under it;
- `Missing information`, with `Applies to each project with no override.` under it, and the default's value as text;
- the link `Change the default`, to `/settings/director`, where a default is edited.

For the other two kinds a project's segments are `Off`, `Draft` and `Send`, and `Off` and `Rule`. The Council panel and the once-per-issue text do not appear. A disputed finding has no trust line, as today.

A choice saves through the review bar, as the Director's modes do today ([P3-settings.md](P3-settings.md), "Saving"). Each choice, and each `Use default`, adds one change to the bar, and the bar names the project and the kind. Until it is saved the pane shows the new value, and after `Use default` that is the inherited one. A refused save stays in the bar with its reason. Only the Director's switch and **Ask Council before answering** save at once.

The page opens on **All projects**. `?project=<id>` selects a project, so a selection can be linked and survives a reload. With no projects, the left column holds only `All projects`.

### A kind's page at 390 wide

One column, with 16px at each side, in this order:

1. the back link `‹ Director`, then the title `Missing information`, and the Director's switch at the right of the back link's row;
2. `Project`, a select with `All projects` first and then each project;
3. `Project response`, and the segments across the full width, each at least 44px high, or `Default response` with its value and the link `Change the default` for all projects;
4. for missing information, `Ask Council first` with its switch, and with `Send` chosen: `Director sends without approval`, and `A second question always comes back to you.`;
5. the trust lines;
6. `Use default` across the full width, only when the project has an override;
7. `Other projects`, a list of every project but the selected one, with the value at the right: `Inherited`, or the override's word in the accent colour. A row selects that project and moves to the top of the page.

Nothing scrolls sideways. A long project name is cut with an ellipsis, and its value is never cut.

### While the Director is off

At both widths the switch reads `Off`. The values stay shown and stay editable, and a `Send` is not shown in the accent colour in the list of projects, so that it does not look active. At 390 the header's line stands above `Project`.

### Search

Settings search finds the three pages by their names, by `project override` and by `send without approval` ([settings-clarity.md](settings-clarity.md), SC15).

## What this leaves out of the drawing

| Drawn | Here |
|-------|------|
| `Example from issue #2384`, `Preview only` and its three steps | Left out. It is a sample, not a setting. Its line `Director sends without approval` is kept, beside `Send` |
| `Posted as foundry-director` | Left out, because it is wrong: an answer is posted through the project's own GitHub connection (D10) |
| `Send` as the default for missing information | Drawn, and cannot be chosen (DP4) |
| On the phone, **Last 7 days** and its counts | Left out. Foundry keeps no such count |
| No save bar on either page | The review bar, as on every settings page that holds shared settings |
| The filter icon at the top right of the phone | Left out. The select already picks a project |
| On Flow, the chip `Director On · 2 drafts · sent 9 this week` | Does not belong to this spec. Flow's top bar is [flow-board.md](flow-board.md)'s. The counts it needs are a project's here and would have to be added up over the fleet and by week. No issue owns it, and Tom can ask for one |
| On an Up next card, `Director answered 2 questions` | Does not belong to this spec. The card already says `Director answered`. The number of questions is not recorded in the director record |

## Risks

- **A wrong answer is built.** Nobody reads it first. It must cite something that exists (D5), D6 keeps the large choices for a person, and one is sent per issue. A citation can still be misread. The gate and the review check the code against the issue, not the answer against what the person wanted.
- **It merges before anyone sees it.** DP17. `Send` with a queue on `auto` is a project that can go from question to `main` with nobody looking. Both are a person's choice, made in two places, and neither page names the other.
- **The trust count stops.** A project on `Send` gives no new evidence (DP14). Setting it to `Draft` for a while is the way to get some.
- **Cost.** With Ask Council on, each question costs two rounds of every member, as council-decisions.md says of CD3. `Send` adds none of its own.
- **A listed machine is put back to an older build.** The last points under [Wire](#wire).
- **A public issue can steer an answer.** The Director reads the issue as it reads it today. Only the first person to read the result changes. DP9 makes any comment by someone else after the stop end the answer.

## Tests

- **Effective value:** for each kind, a project's own word wins, an absent one follows the fleet, one equal to the default stays when the default changes, and an unknown word reads as `off`.
- **Every reader uses it:** two projects with opposite values under one fleet default, for a draft, a retry on `send`, a person's Send, a ruling asked and a running ruling ended.
- **Wire:** a settings copy without the field parses. A save is refused while a listed machine is below the constant, for each of the two, and names it. Such a machine is not listed while a value is stored. Clearing is taken. An older machine's copy keeps the words, and the higher `director_stamps` wins, a clearing included.
- **The fleet's `needs_info: send`** is refused with 422, as the existing test asserts.
- **Send:** an answer is posted and the issue readied with no person, and the comment ends as DP15 says. Nothing is posted for each reason of D6, a citation that does not exist, each dead case of D9b, the Director off and a missing connection.
- **After the post:** the next run is claimed on the label the Director moved, and its launch message holds the answer. `an_answer_no_person_sent_authorises_nothing` is reversed. An answer in a record that is not posted still authorises nothing.
- **The comment:** a cited file is named on `Sources:`, and two citations of the issue give `the issue` once, for an answer a person sends too, and the marker is the last line.
- **The mode a stop keeps:** a stop at `off`, or at `draft`, with `send` chosen later is drafted and not sent, also when no draft had been started. So is a stop on the first pass after a takeover, one from before the build, one whose issue was `postponed` until after `Send` was set, and one from before `Send` whose label the listing shows only later. A record at `send` that is `waiting`, `drafting` or ready to send becomes a draft when the value leaves `send`, and stays one when it returns. A run whose questions were posted before `Send` was set, and whose workspace could be archived only after, is drafted and not sent. A run that a pass at `send` finds with no questions posted, and that stops later, is sent, also when its archive takes more than one pass. It is sent too when passes come between the write of its record and the listing that shows its issue, because the search lags or because the issue is `postponed`, and when a takeover comes in that time. When the issue could not be read on the pass that would write the record, or the write failed, it is drafted, also when the next pass writes the record. A `waiting` record ends, at `off` too, when a read of its issue shows it closed or without the label, when a read that succeeds leaves the issue out, or when a newer run exists. It stays when the read fails, and when the issue is `postponed`. The four tests named in [The mode a stop keeps](#the-mode-a-stop-keeps) change as that section says. A record at `off` shows on neither the card nor the thread. When the project is then set to `Draft`, or to `Send`, it is drafted, and shows on both with **Send answer**.
- **Once:** after an answer sent by the Director or by a person, a second stop is not sent, at `answers_per_issue` 1 (no draft) and 2 (a draft). After a posted retry, a first question gets no draft at 1, and is answered and sent at 2.
- **Council:** on and decided is sent. On and undecided, `person`, timed out or unable to run is not. Off and unsure is asked. An answer written with it off is kept as a draft once it is on.
- **Takeover:** a coordinator that takes over at `sending` posts no second comment. With the Director off by then, a record with no comment on the issue becomes a draft.
- **Count:** answers sent without a person change neither number of D12 and are in `<n> sent without you`.
- **Off and on again:** a stop that came while the Director was off, and one whose answer was `waiting` or `drafting` when it was turned off, are drafted and not sent afterwards, and the overrides are unchanged.
- **Undo:** after a stop by hand and a Retry, the launch message holds no Director paragraph.
- **Page:** each kind at 1440 and 390, on a project that inherits, one that overrides and `All projects`, with the switch on and off, no projects, a locked page, a choice and a `Use default` waiting in the review bar, and a save that is refused. At 390 nothing scrolls sideways. The pixel test compares the five frames, in both themes.

No test spends model calls.

## Cut

Three issues. Each edits the documents that [What it changes](#what-it-changes-in-other-decisions) gives it, and is one pull request.

1. **A project's own response.** `director_responses` and `director_stamps`, `DIRECTOR_RESPONSES_SINCE` with its refusals and its merge, the effective value and every reader of a mode, and the save through the API (DP1 to DP6, DP19, DP20, Wire). `needs_info` takes `off` and `draft` only. No page. Code: `crates/foundry-proto/src/factory.rs`, `settings.rs` and `messages.rs`; `crates/foundryd/src/coordinator/merge.rs` and `edit_rules.rs`; `crates/foundryd/src/factory/pass.rs`, `runs/directing.rs`, `runs/directing/desk.rs` and `runs/ruling.rs`; `crates/foundryd/src/attention.rs`, whose Director line names the modes; `crates/foundryd/src/api/`. Depends on nothing.
2. **Send for missing information.** The word `send`, `DIRECTOR_ANSWERS_SINCE`, the post with no person, once per issue, the council on and off, the count, the comment's sources and last line, the thread entry, the mode a stop keeps, and the claim and the launch message that accept an answer no person sent (DP7 to DP18). Code: `crates/foundry-proto/src/settings.rs`, and `crates/foundry-proto/src/factory.rs` for the mode a record holds; `crates/foundry-proto/src/messages.rs` and `crates/foundryd/src/coordinator/edit_rules.rs`, for `DIRECTOR_ANSWERS_SINCE`, `PROTOCOL`, and the refusals of a save and of a machine that is too old; `crates/foundryd/src/factory/pass.rs`, which today sends a held comment only for a stuck stop, and counts a `waiting` record's issue as gone when the listing does not show it; `crates/foundryd/src/factory/runs/start.rs`, for `readied_for` and `director_paragraph`; `crates/foundryd/src/factory/runs/directing.rs`, whose `sweep` ends that record, `runs/directing/desk.rs` and `director.rs`; `crates/foundryd/src/factory/runs/directing/drafter.rs`, which today makes every finished answer a draft for a person and would show an `off` record on the card; `crates/foundryd/src/factory/director_thread/conversation.rs`, for the "sent" entry and for leaving `off` records out of the thread; `crates/foundryd/src/factory/director_records.rs`; `crates/foundryd/src/api/director_settings.rs`, for the count and for taking the word. After 1, and after #2790, so that a project with Ask Council on is never answered without it.
3. **The pages.** The Director page and the three kinds' pages as [settings-design.md](settings-design.md) says, with their pixel test, the switch of #2790 moved to its page, the menu's caption, search, and the feature map's `settings-director.md`. Code: `web/src/SettingsDirector.tsx`, `web/src/SettingsPage.tsx`, `web/src/directorApi.ts`, `web/src/settingsNav.ts`, `web/src/settingSpots.ts`, `web/src/SettingsProjects.tsx`. After 2, and after the shared page frame of settings-design.md.

Until 3 is built, a project's value can be changed only through the API. Nothing is `Send` until a person sets it.
