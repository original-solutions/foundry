# The council decides

Product: Foundry. The council's first job is to help make decisions. Reviewing pull requests becomes its second job, off until a person turns it on. This turns [council.md](council.md) round: that spec was written for a council that only reviews.

Status: approved by Tom 2026-12-31 (by merging #2780), version 4, and being built: issue 1 of the [Cut](#cut) is #2784, issue 2 is #2785, issue 3 is #2786, issue 4 is #2787 and issue 6 is #2789, and all five are built. Drafted by Claude on 2026-12-31 from Tom's direction in chat, against `main` at `1cad3d0b7`. Not read by the council. Version 2 called the council a built-in plugin, which Foundry no longer has ([ADR 0213](../adr/0213-foundry-has-no-plugins-in-v1.md)). Version 3 answers a review-gate round on the text of version 2. Version 4 builds the parts that had no frame from frames the board already has. Tom decided on 2027-01-02 (#3032) that the council runs with the members or seats that are available, and says how many ran (CD2, CD6, CD10). [ADR 0220](../adr/0220-the-council-runs-with-the-members-that-are-available.md) says why. See [docs/specs/README.md](README.md) for build status.

## Why

Before this spec Foundry could not ask its council a question. Its seats only reviewed pull requests, and Settings → Council was a list of review seats. [director-acts.md](director-acts.md) DA18 to DA21 describe how a question is asked and decided, and issue 6 of the [Cut](#cut) builds it.

Tom, 2026-12-31: "The council is there to help make decisions. The council's secondary function can be to enable it as a review gate." And of that gate: "The initial role of the shadow council or the council review gate is to advise. Once we switch it on and replace the review gate skill that we currently use, then it becomes the only gate, the primary gate."

## Goal

- A person sets who sits on the council, and the council answers questions with no review gate turned on.
- Council Review Gate has its own page and goes through three states: off, advising beside review-gate, and the only gate.
- The pages match the designs.

## Out

- How a question is asked, voted on and shown. That is DA18 to DA21 in director-acts.md. This spec changes only who answers it (CD1) and one place it is asked from (CD3).
- Anyone but the Director asking: a person, a build session or the Release Manager.
- Removing review-gate's code, the Release Manager, or the merge rule (council.md, CN8). Each keeps what it does.
- Turning `decides` on for any project. That is Tom's step, after council.md's first exit criterion (CN11).

## Decisions

| # | Question | Decision |
|---|---|---|
| CD1 | Who votes | **Members**, a new fleet list, apart from the review seats. A member has an agent, an account, a model and an effort, and no lens: every member gets the same question. The list starts empty. Where [director-acts.md](director-acts.md) says a question goes to the council's seats ("When it is not sure", DA18 to DA21), it means the members. A member's model and effort follow the rules of a seat's (CN1), so a Codex or Grok member needs both of its own: "Choose a Codex model and an effort for this member." A member's session is started and confined as a seat's is (CN2) |
| CD2 | When it can answer | With at least two members on different models in Settings (DA21), while at least one member is available (CD10). Otherwise the page says what is missing, and a question goes to the person with that reason. The members that are available answer, and the result says how many ran: "3 of 4 members ran. Grok: not signed in." An answer from members on fewer than two different models decides nothing (DA19) |
| CD3 | Asking before a draft | A project setting, **Ask Council before answering**, off by default, in Settings → Projects with the project's other settings. While it is on, the Director asks the council about a run's missing information before it writes the answer. If the council does not decide, the run waits for the person. While it is off, an unsure Director still asks as DA18 says |
| CD4 | The gate's states | Three: `off`, `advises` and `decides`. It starts `off`. `advises` is today's shadow review (CN11): it runs beside review-gate and never blocks. `decides` is today's `review: council` (CN4 to CN6): it is the only gate, review-gate does not run, and its findings send a pull request back. A project never has two reviewers that decide |
| CD5 | Which projects it covers | Council Review Gate sets a default for all projects, `off` or `advises`, and a project can override it. An empty project value follows the default, as model and effort do ([project-defaults.md](project-defaults.md), PD1), so a value a person set never starts to follow because it equals the default. `decides` is never a default: it is always a project's own value, so no project comes to it by following one. It reaches only projects with `review_gate: true`, and a project with a `review` key alone shows what its file sets. The page says a project has no review when it has neither key. For a project with `review_gate: true`, `off` reads as `review: review-gate`, `advises` as `review: shadow` and `decides` as `review: council`. While a project's `.dw/config.yml` has a `review` key, that key wins and the page says the value is set in the file. A project with neither key has no review, as today. A project's own value is set in Settings → Projects, with the project's other settings, and the note about the file shows there. The gate's page sets the default and names each project whose value differs from it. A change never ends a review that is running. A pull request stays with the reviewer that decided before the change while a gate session placed for that reviewer has not ended, its review included, while that reviewer's pass is on its head, or while a finding it raised is still open. So a waiting pull request keeps its place in the merge queue, and no open finding is lost. Any other pull request gets its next review from the new one. A person who settles the open findings moves it at once. With `review: off` a press is still needed, and CN8 still asks for a council pass. `autonomy: merge` still needs `review: council` in the file, so nothing on this page can turn on merging without a person. A saved list of reviewers, which would take the choice out of the file, is not planned. Any save after which the factory can merge a project's pull requests without a person, where it could not before, first asks the person to confirm that |
| CD6 | Turning it on | `off` can always be chosen. `advises` and `decides` can be chosen only while the council can answer (CD2) and at least one seat is available (CD10). That is checked when a person changes the setting, never while a review runs, so removing a member stops no review and turns no gate off. A gate that is on keeps its normal page, with a notice while either fails: "Council cannot answer questions. This gate stays on until you turn it off." or "No machine can run these seats, so no review can start.", with the account or agent that is missing. When some entries are available and others are not, nothing is refused and nothing reads as broken: the Council page and the Council Review Gate page show a notice with the count and what is missing, such as "3 of 4 members can run now. Grok: no machine is signed in." `decides` can be chosen only for a project the gate reaches (CD5), whose value in effect is `advises` beside a reviewer that decides, and whose file has no `review` key that is still read (CD5). It asks the person to confirm, naming the project, that review-gate stops running there, except on the pull requests that stay with it (CD5), which it lists: those it has passed can still merge on that pass, those with an open finding go back to it, and those it is gating or reviewing now finish with it. Choosing it for all projects names every project it can be chosen for, sets it on each of those as its own value, and leaves the default and every other project as they are |
| CD7 | What `decides` changes | The gate's own page says it is the only gate. Settings → Review Gate ([review-gate.md](review-gate.md)) names the projects where the council replaced review-gate. A disputed finding goes to the person, because the Director does not rule on council findings yet (CN5; [stuck-runs.md](stuck-runs.md), B5), and Settings → Director says so |
| CD8 | Review seats | The stored list of today becomes the gate's list, unchanged. Each seat gains an optional account. "The council needs at least one seat" stays |
| CD9 | Lenses | A person can add a lens with a name and a question, edit its question and remove it while no seat uses it. A name another lens has is refused: "A lens with this name exists." A seat refers to a lens by an id that never changes, and a review keeps each lens's id, name and question as they were when it started, in its `council-seats` step, so an edit or a removal counts from the next review. Correctness, Shipping risk and Intent are there from the start, cannot be removed, and their questions cannot be edited, because the merge rule rests on them. A lens with no seat is not used. Under `autonomy: merge` the factory still merges on its own only when each of those three had a seat (CN8, condition 2). A merge queue on `auto` does not ask that: a council pass is enough, whichever lenses its seats had ([merge-queue.md](merge-queue.md), "What each merge needs"). So while the council decides for a project whose queue is on `auto` and one of the three has no seat, the page says "No seat checks <lens>. <project> can merge without it." in place of CN1's line. This replaces "the three lenses stay" in council.md's amendment of 2026-12-30 |
| CD10 | Accounts | A member or seat with an account runs only on a machine where that account is signed in. With no account, the machine picks one as it does today. The seats of a review run on one machine (CN4), and so do the members of a question. An entry is **available** on a machine when that machine can run its agent and has the account it names, or an account or gateway when it names none, and that account is not At limit. Of the listed machines that are online, not paused and otherwise allowed to take the work, the ones with the most available entries are the candidates, and the usual placing rules choose among them. When all of those are busy the work waits, and does not settle for a machine with fewer entries. The entries available when it starts are the ones that run. The others are kept with the result, each with its reason, so the count does not change when Settings or a sign-in changes later. A list is **ready** while one listed machine has the agent and account of at least one entry. An account At limit, and a machine that is busy, paused or offline, still count for that. A list that is not ready can be saved, and the page says what is missing. A review or question whose list is not ready is a could-not-run at once, never a wait, with the reason for each agent: a review's follows CN6, and a question goes to the person with the reason (DA19). When no entry is available and an account At limit is what one of them lacks, it waits. The gate session is placed for the reviewer that will decide on that pull request, which CD5 can make another than the project's setting names: for the council, only on a machine where a seat is available, chosen as above, and for review-gate, only on one that can run review-gate. When a machine placed for the council has no seat's agent and account by the time the review is due, that is a could-not-run too. While a list is ready, a machine that is busy or paused, or an account At limit when no entry is available, is waited for as CN6 says, and an offline machine is what CN6 makes of it. A question whose turn it is waits 60 minutes at most for a machine or an account, and is then a could-not-run, because one council runs at a time (DA21) and the next question is behind it. Time behind another question does not count. A question a machine gives back is asked again 5 minutes after it was given out. Once a machine has the question its members have 50 minutes, and one with no result 60 minutes after it was given out is a could-not-run |

## Bringing it in

Foundry's own `.dw/config.yml` has `review: shadow`. It keeps running after this ships, because its file wins (CD5). To hand it to the page, Tom turns the gate to `advises` and then takes the `review` line out.

## Wire

Each constant is raised by the issue that makes the thing work, and a setting it gates is refused while a listed machine is below it, as `COUNCIL_LIST_SINCE` does for the list. A machine below it is not listed while what it gates is stored, so an older machine added later cannot take the lease and ignore it:

| Constant | Raised by | Gates |
|---|---|---|
| `COUNCIL_MEMBERS_SINCE` | issue 1 | saving the members and the added lenses, and storing an account on a seat or a member, the council's gate and a project's gate. A machine at it holds these and passes them on, but does not obey them |
| `COUNCIL_GATE_SINCE` | issue 2 | turning the gate on, a seat on an added lens, and an account on a seat or a member. Issue 2 obeys all three states, so `decides` needs no constant of its own |
| `COUNCIL_ASK_SINCE` | issue 6 | no setting, only asking a question. While a listed machine is below it, the question goes to the person |
| `COUNCIL_FIRST_SINCE` | issue 7 | CD3's project setting |

The council's settings hold the members, the added lenses and the gate's default. `ProjectFactory` holds the project's own gate value, empty to follow the default, and CD3's switch, which has no default to follow.

Every new field is `#[serde(default)]` and skipped when empty, so today's council parses to the same seats with no members and the gate `off`. A save that leaves out the members, the gate setting, the added lenses or CD3's switch keeps what is stored, and only an explicit empty value, or `false` for the switch, clears one. Seats have no id to match an account by, so a save whose seats leave the account field out is refused while a stored seat has one: "These seats changed in a newer version of this page. Reload it." An explicit empty account means none. Changing a seat's or a member's agent clears its account.

## A list of reviewers

A project's reviewers are Review Gate and Council, read from its file and the gate's page as CD5 has it. A saved list of reviewers for each project, kept in Settings in place of the file, is not planned.

- `advises` and `decides` stay the words for what a reviewer does.
- The council ships in Foundry's binary. Settings → Council is in the menu's Intelligence group, after Director, at the same address, and Council Review Gate is under Review Gates. [P3-settings.md](P3-settings.md) gives the whole menu.
- A new reviewer starts by advising. CD6 is that rule for the council.
- Answering questions (CD1 to CD3) belongs to no stage of a build. The Director asks when a build needs an answer, and the council gives it no power to act.

## The screens

Designed in `~/Documents/foundry-board.pen`, page **Page 1** and page **Director**. Each is exported to [council-decisions/](council-decisions/) as a PNG and as pen.dev's `html-css`, named `<name>-dark` and `<name>-light`. The HTML holds the layer names as `data-pencil-name`. It is prepared as [settings-design.md](settings-design.md) says, so a box with a border has the size it has on the board.

| Name | Frame | Shows |
|---|---|---|
| `council` | `Settings · Council` | the members |
| `add-member` | `Council · Add member` | the dialog |
| `four-members` | `Council · Four voting members` | after a member is saved |
| `gate-setup` | `Council Review Gate · Setup required` | CD2 does not hold, and the gate is `off` for every project |
| `gate-off` | `Council Review Gate · Off` | `off` |
| `gate-on` | `Settings · Council Review Gate` | `advises` |
| `add-lens` | `Council Review Gate · Add lens` | the dialog |
| `unassigned-lens` | `Council Review Gate · Unassigned lens` | a lens with no seat |
| `add-seat` | `Review Gate · Add review seat` | the dialog |
| `accounts-menu` | `Review Gate · Connected accounts` | its account menu |
| `models-menu` | `Review Gate · Available models` | its model menu |
| `seat-chosen` | `Review Gate · Account selected` | an account and model chosen |
| `pending-seat` | `Review Gate · Pending seat` | the save bar |
| `four-seats` | `Review Gate · Four seats saved` | after the save |
| `director-council` | `Director · Council override` (dark), `Settings · Council override` (light) | CD3's switch |
| `project` | `02 · mypick settings` | the rows a project's own value copies |
| `workflow` | `Settings · os-people-hub · Workflow` | the picker, and the `Decides` label |
| `review-gate` | `Settings · Review Gate` | not built: the page has frames of its own ([review-gate.md](review-gate.md), "Settings → Review Gate") |

The desktop frames are 1440 wide and are compared by a pixel test, in both themes, as [ai-accounts.md](ai-accounts.md) does: `Settings Main` for a page, the dialog itself for a dialog, and only the switch's panel in `director-council`. The test sizes its window so that the settings pane is 1180px wide, as `Settings Main` is on the board, whatever width the app's menu has. `project`, `workflow` and `review-gate` are looks only. The phone frames, `mobile-council`, `mobile-add-member`, `mobile-gate-setup`, `mobile-gate-off`, `mobile-gate-on`, `mobile-add-lens` and `mobile-director-council`, are 390 wide and are looks only.

Where this spec and a frame disagree on looks, the frame wins. Where they disagree on behaviour, this spec wins.

**Built from frames the board already has.** The designs draw the gate as a switch that never blocks. The rest needs no frame of its own, because the board draws its parts:

- **A project's own value** (CD5) is one more row, **Council review**, under Effort on the project page (`project`). It has the parts of the rows there: the value for all projects, then `Inherited` with **Override**, or a menu of `Off` and `Advises` with **Use default**. From issue 5 the menu has `Decides` too. While the file sets the value, the row shows it with "Set in .dw/config.yml" and no button. When the project also has a value saved here, the row names it, "The Off saved here is not used. Use default clears it.", and has **Use default**, which clears that value and no other setting. That value still counts as an override.
- **The three states** (CD4) use the picker that `workflow` draws for `Me`, `People` and `Everyone`, with `Off`, `Advises` and `Decides`, in place of the switch in `gate-on`. It comes with issue 5. Until then the page has the drawn switch, which moves between `off` and `advises`. `Decides` there means every project it can be chosen for (CD6). While the council decides for a project, the page has a panel titled "Council is the only gate", with the text "Review Gate does not run. A Council finding sends the pull request back." and the projects named.
- **The Review Gate page** (CD7) is [review-gate.md](review-gate.md)'s. Its panel **Replaced by Council** names the projects where the council decides, and is not there with none.
- CD6's notice and CD9's line about a merge queue use the look of the notices the page has today.

A pixel test cannot compare these parts, so the pull request that builds them shows a picture of each beside the frame it uses.

More differences from the frames:

- The example vote is an example, and shows only while no question has been asked. After that the newest decision takes its place. Right after a member is saved, the notice in `four-members` stands there instead, until a member is removed or the page is opened again.
- No frame draws **Past votes**. The section stands below the newest decision and above Council Review Gate, and lists every question at least one member voted on, the newest first: the date and time it was asked in the viewer's time zone, the question, and for each member its agent, its model as it was at the vote, and the text of its choice, or `The person`. It shows no reasons, leaning, project, issue, status or result, and has no search, filter, export or delete. With no votes it does not show. When the read fails it says `Foundry could not read the past votes.` It reads `GET /api/council/votes`, apart from the `GET /api/council/members` the page polls, so that read stays small. The polled answer counts the votes given (`voted`), and the page reads the past votes again when that count or the newest decision changes. The votes are the ones each council action already keeps ([ADR 0219](../adr/0219-the-council-answers-a-question-in-one-gate-slot.md)): nothing new is stored.
- `director-council` also draws a response per project, and **Send** for missing information. Neither exists: the response is one fleet setting, and Foundry refuses `send` for it. This spec builds only the **Ask Council before answering** panel, in an open project in Settings → Projects (CD3), and the rest needs a spec of its own.
- The Codex rows are drawn with the effort `Factory (high)`. A Codex member or seat has no Factory effort to follow (CN1), so its row shows the effort chosen for it, and the pixel test leaves that label out.
- "Select a lens to edit its question or manage its seats." and "You can add or remove lenses and seats." hold for added lenses. A built-in lens opens with its question to read, and its seats to manage (CD9).
- `gate-off` and `gate-setup` draw no seats. The page shows the seats, **Add seat** and what is missing in every state, below what those frames draw, because a gate that needs its seats ready (CD6) must let a person fix them. The pixel test of those two frames leaves that part out.
- The menu entry Council Review Gate comes with issue 4. Its group, Review Gates, came with the Review Gate page ([review-gate.md](review-gate.md)). The rest of the drawn menu belongs to [P3-settings.md](P3-settings.md).

## Risks

- **Replacing review-gate loses a check.** The council may miss what review-gate catches. CD6 puts `advises` before `decides`, and CN11's first exit criterion compares the two on 20 pull requests.
- **One press moves many projects.** Choosing `decides` for all projects changes every one CD6 allows at once. CD6 names them before it saves, and each can be put back on its own. Start with one project.
- **A merge with a lens nobody checked.** Under a merge queue on `auto`, a council with no Intent seat can pass a pull request that then merges with no person. CD9 makes the page say so. Making the queue ask for the three lenses would be a change to merge-queue.md, which leaves that condition out on purpose.
- **More disputes reach the person under `decides`**, until B5 is built.
- **Cost.** CD3 spends two rounds of every member on each question. It is off by default and is set per project.

## Changes to other documents

Each issue changes what it makes untrue, in the same pull request. At least: the read-only session invariant in `AGENTS.md` (a member's session), a new ADR that amends [0148](../adr/0148-the-factory-merges-only-under-the-councils-merge-rule.md) (where the council as the reviewer that decides can come from) and [0180](../adr/0180-a-council-review-keeps-the-seats-it-started-with.md) (added lenses), Why, Goal, Out, CN1, CN2 (which account a seat starts on), CN4 and Slots (placement by account), the Terms row for a lens, CN6 (an account signed out on every machine), CN8 (where `review` is read from), CN11 and "Wire, settings and config" (the new constants and fields) in council.md, [project-defaults.md](project-defaults.md) (the gate as a default a project can override), "When it is not sure", DA18 and DA21 in director-acts.md (its Cut already points here), "What each merge needs" in [merge-queue.md](merge-queue.md) (the configured review becomes the reviewer the pull request stays with, CD5, and `review` can come from Settings), D6 in [director.md](director.md), `docs/guide/settings.md`, `docs/guide/factory.md`, and the feature map's `settings-council.md`, `settings-projects.md` and `settings-director.md`.

## Tests

Besides the pixel tests:

- Each refusal of CD6 at the route: `advises` and `decides` without CD2 or with seats that are not ready, `decides` from `off`, `decides` for a project whose file has a `review` key that is still read, and `decides` for a project with no review. `off` is taken in every state.
- `decides` is never stored as the default. Choosing it for all projects sets it on the projects named and on no other.
- The file's `review` key wins over the page, and `review_gate: true` alone takes the page's value (CD5).
- With the gate `off` and members that differ from the seats, a question starts one session for each member, with no lens, and none for a seat. With one member, or two on one model, no session starts and the question goes to the person with that reason.
- A member's session on each agent starts with the read-only arguments of a seat, and a write, or a read outside its allowed paths, a symlink's included, is refused (CD1).
- After a change to `decides`, a head review-gate passed stays in the queue, one with an open review-gate finding is reviewed by review-gate again, one whose gate session was already placed for review-gate finishes with it, and any other is reviewed by the council. The same holds for the council's after a change back. Settling the last open finding moves the pull request to the new reviewer.
- Choosing `decides` saves nothing until it is confirmed. The confirmation names each project it changes, and lists the pull requests review-gate has passed, the ones with an open finding and the ones it is gating or reviewing.
- `review_gate: true` with `autonomy: merge` and no `review` key, at a stored `decides`: the council reviews, autonomy stays `pr` with its note, and a pass sends no merge. With `review: council` in the file it reads as `merge`. Once a list is saved for it, or when `decides` is chosen after one is, the save asks first, and saves nothing without the confirmation.
- A list is not ready only when no listed machine has the agent and account of any entry. With accounts on different machines, or one agent signed in nowhere, it is ready, and the page shows the count and what is missing. The machine with the most available entries is chosen: 4 of 4 before 3 of 4, 3 of 4 when no machine has 4, an offline or paused machine with 4 of 4 does not hold back an online one with 3, and a busy one with 4 is waited for. A review or question whose list is not ready is a could-not-run at once, and the page names what is missing. A question that has waited 60 minutes for a machine goes to the person, as does one with no result 60 minutes after a machine was given it, and one that waited behind another question starts its 60 minutes when its turn comes (CD10).
- A list stays ready while an account is At limit or a machine is busy or paused, and the review waits. When the council decides on a pull request, its gate session goes only to a machine where a seat is available, and when review-gate does, only to one that can run review-gate. Both hold for a pull request that stays with the reviewer from before a change. A machine that stops doing so before the review is a could-not-run (CD10).
- Changing the gate or removing a member while a review runs ends no review, and removing a member turns no gate off.
- At `decides` with the queue on `auto` and no Intent seat, the page shows CD9's line and not CN1's.
- A seat and a member start on the account they name, and changing the agent clears it.
- A built-in lens is neither edited nor removed, an added one in use is not removed, and a name in use is refused. A review started before a lens was edited or removed, and sent again after, keeps its question (CD9).
- With CD3 on, the council is asked before any draft, and when it does not decide the run waits with no answer sent. With it off, only an unsure Director asks.
- A project's own value that equals a new default stays its own when the default changes again.
- For each constant that gates a setting, the edit is refused while a listed machine is below it, and such a machine is not listed while the setting is stored. While a listed machine is below `COUNCIL_ASK_SINCE`, a question goes to the person.
- A settings copy from before this spec has no members and the gate `off`, and a save that leaves the members, gate, lenses or CD3's switch out keeps them. One whose seats leave the account field out is refused while a stored seat has an account.

## Cut

1. **The settings.** Members, the gate setting, lenses and seat accounts on the wire, with their routes and refusals (CD1, CD2, CD5, CD6, CD8 to CD10). The gate and accounts are refused until issue 2, and `decides` until issue 5.
2. **The factory obeys the settings.** The effective review read from the gate setting and which pull requests stay with the reviewer they had (CD5), placement and starts by account with their could-not-runs (CD10), and an added lens's question in its seats' brief (CD9). After 1.
3. **The Council page.** Members, Add member and the pixel test, which here compares the header, the members table and the dialog, with `council-decisions` added to the e2e rule in `.github/workflows/check.yml`, so a change to a picture alone runs it. Today's seats stay on this page, under the members, until issue 4 moves them, and **Shadow review settings** comes with that issue. After 2, which makes a member's account work.
4. **The Council Review Gate page.** `off` and `advises`, seats, lenses, the menu entry, a project's own value in Settings → Projects, and the pixel test, now of the whole Council page too. After 3.
5. **The only gate.** `decides`, its confirmation, and what the Director page says (CD6, CD7). After 4. The Review Gate page and its panel of replaced projects are built by [review-gate.md](review-gate.md)'s Cut, item 7.
6. **Asking a question.** Issue 6 of director-acts.md's Cut, with members in place of seats, the 60-minute limit (CD10), and the drawn words that say the council is ready and that a member will vote next. After 2, whose placement it uses, after 3, whose page it changes, and after issue 2 of that Cut, which builds the action list it uses.
7. **Ask Council before answering.** CD3's setting, its switch in Settings → Projects and a pixel test of that panel. Issue 7 of director-acts.md's Cut has the rulings only, and this one asks about a draft in both states of the switch (CD3, DA18). After 6.

A saved list of reviewers is not planned, so no issue here builds or waits for one.
