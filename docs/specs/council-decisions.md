# The council decides

Product: Foundry. The council's first job is to help make decisions. Reviewing pull requests becomes its second job, off until a person turns it on. This turns [council.md](council.md) round: that spec was written for a council that only reviews.

Status: awaiting approval, version 2. Drafted by Claude on 2026-12-31 from Tom's direction in chat, against `main` at `1cad3d0b7`. Not read by the council. Version 2 adds Tom's decision of the same day that the council is a plugin. See [docs/specs/README.md](README.md) for build status.

## Why

Foundry cannot ask its council a question today. Its seats only review pull requests, and Settings → Council is a list of review seats. [director-acts.md](director-acts.md) DA18 to DA21 describe how a question is asked and decided, and none of it is built.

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
| CD1 | Who votes | **Members**, a new fleet list, apart from the review seats. A member has an agent, an account, a model and an effort, and no lens: every member gets the same question. The list starts empty. DA18's "same seats" reads as the members. A member's session is started and confined as a seat's is (CN2) |
| CD2 | When it can answer | With at least two members on different models (DA21). Below that, the page says what is missing, and a question goes to the person |
| CD3 | Asking before a draft | A project setting, **Ask Council before answering**, off by default. While it is on, the Director asks the council about a run's missing information before it writes the answer. If the council does not decide, the run waits for the person. While it is off, an unsure Director still asks as DA18 says |
| CD4 | The gate's states | Three: `off`, `advises` and `decides`. It starts `off`. `advises` is today's shadow review (CN11): it runs beside review-gate and never blocks. `decides` is today's `review: council` (CN4 to CN6): it is the only gate, review-gate does not run, and its findings send a pull request back. A project never has two reviewers that decide |
| CD5 | Which projects it covers | Council Review Gate sets the value for all projects, and a project can override it, as it does the settings of [project-defaults.md](project-defaults.md). It reaches only projects with `review_gate: true`. For them `off` reads as `review: review-gate`, `advises` as `review: shadow` and `decides` as `review: council`. While a project's `.dw/config.yml` has a `review` key, that key wins and the page says the value is set in the file. A project with neither key has no review, as today. A change takes effect from the next review and never ends one that is running. `autonomy: merge` still needs `review: council` in the file, so nothing on this page can turn on merging without a person |
| CD6 | Turning it on | `advises` and `decides` can be chosen only while CD2 holds. This is checked when a person changes the setting, never while a review runs, so removing a member stops no review. `decides` can be chosen only from `advises`, and asks the person to confirm that review-gate stops running, naming the projects |
| CD7 | What `decides` changes | The gate's own page says it is the only gate. The Review Gate page says the council replaced it, and for which projects. A disputed finding goes to the person, because the Director does not rule on council findings yet (CN5; [stuck-runs.md](stuck-runs.md), B5), and Settings → Director says so |
| CD8 | Review seats | The stored list of today becomes the gate's list, unchanged. Each seat gains an optional account. "The council needs at least one seat" stays |
| CD9 | Lenses | A person can add a lens with a name and a question, edit its question and remove it while no seat uses it. Correctness, Shipping risk and Intent are there from the start and cannot be removed. A lens with no seat is not used. The factory still merges on its own only when each of those three has a seat (CN8, condition 2), so an added lens can only make a merge harder. This replaces "the three lenses stay" in council.md's amendment of 2026-12-30 |
| CD10 | Accounts | A member or seat with an account runs only on a machine where that account is signed in, and waits when there is none, as a seat that cannot be placed does (CN6). With no account, the machine picks one as it does today |

## Bringing it in

Foundry's own `.dw/config.yml` has `review: shadow`. It keeps running after this ships, because its file wins (CD5). To hand it to the page, Tom turns the gate to `advises` and then takes the `review` line out.

## Wire

`COUNCIL_MEMBERS_SINCE` gates the members, the gate setting, the added lenses, a seat's account and CD3's project setting. An edit that sets one of them is refused while a listed machine is below it, as `COUNCIL_LIST_SINCE` does for the list. Every new field is `#[serde(default)]` and skipped when empty, so today's council parses to the same seats with no members and the gate `off`.

## Fits with the plugins spec

The spec for plugins, events and process stages, `plugins.md` (#2767), is written at the same time. The two share the review stage. What they agree on:

- The review stage holds a list of reviewers for each project. Each one `advises` or `decides`. Review Gate and Council are the first two, and those are the words here too.
- The council is a plugin, and a built-in one, as the Director and Vims are (Tom, 2026-12-31; that spec's PL15). It ships in Foundry's binary, cannot be installed or removed, and sits under Plugins in Settings. Its seats are still Foundry sessions, and nothing in this spec changes because of it. That spec's limits on plugins a person adds, such as a check only advising, do not reach the council: it may be the reviewer that decides.
- The council returns the result every reviewer returns. That spec defines the result.
- That spec's issue N moves Settings → Council under Plugins, at the same address. Until it is built, the page stays where it is in the menu. Council Review Gate stays under Review Gates.
- That spec owns where a project picks its reviewers, and moves the choice from `.dw/config.yml` to Settings. When it lands, CD5's value becomes the council's entry in that list, and the file's `review` key goes. Until then CD5 stands as written.
- The rule that a new reviewer starts by advising is CD6 for the council.
- Answering questions (CD1 to CD3) belongs to no stage. The Director asks in the recover stage, and the council gives it no power to act.

## The screens

Designed in `~/Documents/foundry-board.pen`, page **Page 1** and page **Director**. Each is exported to [council-decisions/](council-decisions/) as a PNG and as pen.dev's `html-css`, named `<name>-dark` and `<name>-light`. The HTML holds the layer names as `data-pencil-name`.

| Name | Frame | Shows |
|---|---|---|
| `council` | `Settings · Council` | the members |
| `add-member` | `Council · Add member` | the dialog |
| `four-members` | `Council · Four voting members` | after a member is saved |
| `gate-setup` | `Council Review Gate · Setup required` | CD2 does not hold |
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

The desktop frames are 1440 wide and are compared by a pixel test, in both themes, as [ai-accounts.md](ai-accounts.md) does: `Settings Main` for a page, the dialog itself for a dialog, and only the switch's panel in `director-council`. The phone frames, `mobile-council`, `mobile-add-member`, `mobile-gate-setup`, `mobile-gate-off`, `mobile-gate-on`, `mobile-add-lens` and `mobile-director-council`, are 390 wide and are looks only.

Where this spec and a frame disagree on looks, the frame wins. Where they disagree on behaviour, this spec wins.

**Frames still owed.** The designs draw the gate as a switch that never blocks. `decides` needs its own frame, with a control for three states and words that say it is the only gate, and the Review Gate page needs one for "replaced". Issue 4 waits for both. Until then the page has the drawn switch, which moves between `off` and `advises`.

More differences from the frames:

- The example vote is an example, and shows only while no question has been asked. After that the newest decision takes its place.
- `director-council` also draws a response per project, and **Send** for missing information. Neither exists: the response is one fleet setting, and Foundry refuses `send` for it. This spec builds only the **Ask Council before answering** panel, and the rest needs a spec of its own.
- The menu entries Review Gate and Council Review Gate, and their group, come with this spec. The rest of the drawn menu does not.

## Risks

- **Replacing review-gate loses a check.** The council may miss what review-gate catches. CD6 puts `advises` before `decides`, and CN11's first exit criterion compares the two on 20 pull requests.
- **One setting moves many projects.** `decides` for all projects changes every one CD5 reaches at once. CD6 names them before it saves, and a project keeps review-gate with its own override. Start with one project's override.
- **More disputes reach the person under `decides`**, until B5 is built.
- **Cost.** CD3 spends two rounds of every member on each question. It is off by default and is set per project.

## Changes to other documents

With the build: Why, Goal, Out, CN1 and CN11 in council.md, DA18 in director-acts.md, D6 in [director.md](director.md), `docs/guide/settings.md`, `docs/guide/factory.md`, and the feature map's `settings-council.md` and `settings-director.md`.

## Cut

1. **The settings.** Members, the gate setting, lenses, seat accounts and CD3's setting on the wire, with their routes and refusals (CD1, CD2, CD5, CD6, CD8 to CD10).
2. **The Council page.** Members, Add member and the pixel test. After 1.
3. **The Council Review Gate page.** `off` and `advises`, seats, lenses, the menu entries and the pixel test. After 1.
4. **The only gate.** `decides`, its confirmation, and what the Review Gate and Director pages say (CD6, CD7). After 3 and the owed frames.
5. **Asking a question.** Issue 6 of director-acts.md's Cut, with members in place of seats. After 1.
6. **Ask Council before answering.** CD3, its switch and a pixel test of that panel. After 5.
