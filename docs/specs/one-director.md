# One Director

Product: Foundry. A change to [director.md](director.md) and [arbiter.md](arbiter.md). The arbiter becomes a kind of work the Director does. The Director's thread, where a person reads what it did and writes to it, is its own spec, [director-thread.md](director-thread.md).

Status: approved 2026-12-19 by Tom, version 6. Drafted by Claude from Tom's decisions in chat, against `main` at `9e2b8bf63`. The council (claude, gemini, grok, astra and glmu) settled its shape over five rounds on 2026-12-19 and then read version 1 as written: version 2 had the text fixes that reading found and moved the thread to its own spec, as every seat asked, and version 3 has the corrections their reading of version 2 found (see "Where the council stands"). Version 4 adds six points from a review by the session that wrote the settings-clarity spec, made after the council's last round: where the wait's clock is recorded, what a long wait costs, when the mode may be turned on, the wire rule for the mode, issue #1848, and a note for an ignored key. Version 5 is aligned with the settings-clarity spec (PR #1851), point by point with its author: see "Fits with". Version 6 answers three review findings on M6 and M7, each checked against the code: how a stop is acknowledged before a post, which marker a replacement ruling searches for, and a resend to a machine paused since. Cut into issues the same day: see "Cut". See [docs/specs/README.md](README.md) for build status.

## Why

A person meets two agents that do one job. Both act when a run stops. The arbiter's ruling and the Director's `needs_info` draft are each a fresh read-only session on the `fable` model with no token, started by the same code ([director.md](director.md), D3); the Director's `stuck_retry` draft starts no session. They are switched on in two places, under two logins, and shown in two voices.

Three things went wrong on 2026-12-19, the day the arbiter was turned on for foundry.

- `factory.arbiter: true` reached `main` before the project named an arbiter login. The project's config stopped loading and its factory was idle until the login was saved ([arbiter.md](arbiter.md), A23).
- The first ruling ever asked for ended `arbiter-could-not-rule: the arbiter's token is missing`. The token had been set on a machine that was not the acting coordinator. Secrets do not sync, the coordinator moves when machines come and go, and a failed ruling is never tried again, so the run went stuck. Two of the fleet's seven machines held the token.
- Nothing in the web app shows a ruling. A person learns of one from the pull request or from a stuck comment.

The Director's own account, `foundry-director`, was hidden by GitHub on the day it was made and could not be invited. A second login is a second secret to set on every machine that can coordinate.

## Goal

One Director. A person turns its kinds on in one page, under one login, with one Pause. A dispute over a review finding is its third kind. A move of the coordinator to a machine without the token holds a ruling and loses none.

Exit criterion, on Tom's fleet:

- Settings → Director shows three kinds, and the foundry repo's `.dw/config.yml` has no `factory.arbiter` key;
- a dispute that arrives while the acting coordinator holds no token waits, says so on its card, and is ruled on once the token is set, with no person re-readying it;
- the first five rulings each appear on their run's card, with each finding's ruling and reason;
- no ruling's post is started after its worker has answered the stop that Pause sends.

## Scope

In:

- The third kind, its mode, the one login, the token's coverage line, the waiting rule, Pause over rulings, and the words a person reads.

Out:

- Renaming the ruling code, its ledger steps, the workspace suffix, the stop codes or `ARBITER_SINCE`.
- A ruling as a draft a person sends. It is added only if rulings prove wrong often.
- Moving the settle post to the coordinator. It is the fix if the token must stop travelling, and it is not built.
- A text answer to a run stuck on review findings (`stuck_answer`). [director.md](director.md) still decides it after rulings have run for two weeks.
- The Director's thread, messages to it and its compaction: [director-thread.md](director-thread.md).
- Choosing the coordinator by the secrets a machine holds, or syncing secrets.

## Decisions

| # | Question | Decision |
|---|---|---|
| M1 | The kinds | Three. `disputed_finding` joins `needs_info` and `stuck_retry` ([director.md](director.md), D1). It is the stop [arbiter.md](arbiter.md) A1 names, with A24's limit on a stop after a ruling's own send-back: a build session answers a review send-back with `FACTORY-STOP: stuck` and names open finding ids. Its mode is `off` or `rule`, default `off`. In `rule` the ruling runs with no person, as built: `wrong`, `stands` or `unsure`, one ruling per finding per run, 30 minutes. D2's line that the Director never takes a stop that answers a review send-back now means its two drafting kinds |
| M2 | The switch | The project's effective mode: its own where it has one, else the fleet's in Settings → Director ([director-project-responses.md](director-project-responses.md), DP5). `factory.arbiter` in `.dw/config.yml` is read and ignored: `true`, `false`, any other value and absent mean the same, and the loader's "must be true or false" refusal goes. It is never a config error, so a project's runs no longer stop on it. A project whose file still sets it gets a note, not an error, where its config is shown: "`factory.arbiter` is ignored. Turn rulings on in Settings → Director." The loader's `ProjectConfig` gains `arbiter_set`, true whenever the key is present, as `owner_set` is, and the answer of `GET /api/projects/{id}/factory-config` (`FactoryConfig`) carries it, left out when false. The browser parses no YAML. The effective `review` ([council.md](council.md), CN11) must be `review-gate` or `shadow` for a ruling to be asked. Under `council` none is asked until a later spec adds the council's ruling. |
| M3 | The login | For rulings only, and optional: while it is blank, rulings post through the project's own GitHub connection ([arbiter.md](arbiter.md), A12). One per project: its **Director** field in Settings → Projects. A named login posts the settle comment on the pull request, so it needs write access to the repo ([arbiter.md](arbiter.md), A12). An answer or a retry posts through the project's own GitHub connection and needs no Director login ([director.md](director.md), D10). The **Arbiter** field is retired, and the rule that the arbiter is not the Director goes with it. The Director login is still never a factory login, because review-gate ignores a settle by the factory's own logins, and never an instructor ([director.md](director.md), D10). A stored arbiter login still parses and is not read |
| M4 | The token | `github:<login>`, read from the acting coordinator's secret store, for a ruling or for a person's decision on one: no answer to a build session's question and no retry reads it. For a ruling it travels in the worker's call body and lives in that worker's memory for its post step, as the arbiter's did ([arbiter.md](arbiter.md), A12). For a person's decision the coordinator reads it and posts the kept rulings itself ([arbiter.md](arbiter.md), A28). D10's "never leaves the coordinator" becomes: it is held on every machine that can coordinate, and travels to a worker only for a ruling's post. A person sets it on each such machine |
| M5 | Who holds it | Beside the Director login, Settings shows the line the factory logins already get ([P3-settings.md](P3-settings.md)): `held on N/M machines`, each machine named when not all hold it. It is amber when the acting coordinator does not hold it, even if another machine does |
| M6 | No token on the acting coordinator | For a ruling. There are two waits. **A first ask:** nothing starts and nothing is spent: no session, no gate slot, no `ruling-requested` step, and the run's one ruling for those findings is still to come. The run keeps `factory:building`, and its card says the Director's token is not set on the named machine. The wait is not counted in `limits.minutes`. That is new work: today the clock is held only from `ruling-requested` (A19), which this wait does not write, so the pass holds the clock for the wait itself. The start of the wait is a fact in the run's ledger, which is what lets the hold survive a restart and a move of the coordinator, and the `ruling-requested` step written later adds none of the waited time. The plan names the step. The run keeps its run slot while it waits, as any building run does, so a token missing on every machine holds one slot for each waiting run. After 30 minutes, a ruling's own limit, a waiting run is listed as needing a person wherever the app lists such work, and Foundry notifies as it does for a stuck run. A later pass asks for the ruling once the acting coordinator holds the token, whether it was set or the role moved. **A resend:** a ruling already running whose start must be sent again (A25) after the role moved to a machine without the token also waits, and is not a failed ruling. It keeps its `ruling-requested` step, its workspace and its gate slot while it waits, and that step already holds its clock. A resend goes to the machine the ruling was placed on, not through placement. If that machine has been paused since (settings-clarity, SC10), the resend is still sent: the ruling was placed there before the pause, its workspace and slot are there, and a pause stops new work, not work a machine already has. Pause, or the kind set to `off`, ends either wait: the run is stuck as an ordinary stop, with that reason. The two drafting kinds already wait under D13, with their run already stopped, and are unchanged. A project that names no Director login does not wait for one: its rulings post through the project's own GitHub connection, and its `wrong` settles reach `review-round` through `REVIEW_SETTLES_SINCE`, as D10 says. When no machine that can take its reviews speaks `REVIEW_SETTLES_SINCE`, no ruling is asked: a dispute there is stuck as it was before the arbiter, and its reason names `REVIEW_SETTLES_SINCE`. It waits instead while every such machine is offline and one of them has been for less than `MACHINE_GONE_AFTER`. A ruling there that would post as a login a build session can hold also needs a machine that speaks `RULING_UNNAMED_SINCE` for its session ([arbiter.md](arbiter.md), A1 and A12). It waits in the same way, for less than `MACHINE_GONE_AFTER`, while every such machine is offline, and with none its dispute is stuck with a reason that names `RULING_UNNAMED_SINCE`. When its connection cannot post, the run is stuck `arbiter-could-not-rule` with the connection's reason. A dispute in a project whose Director login fails D10's test is stuck as it was before the arbiter too: no ruling is asked. Its answers and retries carry on through the project's own connection, as D10 says |
| M7 | Pause and `off` | [director.md](director.md) D15 stands as written and now covers rulings. While Pause is on, or the project's effective value for the kind is `off` ([director-project-responses.md](director-project-responses.md), DP5), no ruling is asked. A ruling session already running is ended, as a moved head ends one ([arbiter.md](arbiter.md), A19), and nothing more is posted. Two things differ from a moved head, which today records a failed ruling at once. First, the stop is acknowledged. Today the worker reads its stop flag and then posts, so a stop can arrive between the two (`Job::post` in `api/arbiter.rs`). The worker now decides both under one guard, and its stop route answers one of three things: stopped before any post, a post already begun, or finished. "Stopped before any post" is the promise that no post starts afterwards. On "a post already begun" the factory writes no stop: it reads the ruling's state as it does today and records the ruling that landed, since that post was started before the stop reached the worker. A worker that does not answer waits as A25 has it, and nothing is concluded until it answers or its machine is gone. Then, before the stop is written, the factory makes A26's search for a comment that already landed; one that is found is recorded as the ruling it is. Second, with none found, the run is stuck as an ordinary stop, not `arbiter-could-not-rule`, whose reason names what ended it, Pause or the kind set to `off`. No `ruling-saved` is written, and the next run starts with no rulings, so a person's `factory:ready` gets a fresh ruling. A post already on its way can land after the search, so the stuck reason carries A26's line that a comment may still have reached the pull request, with its link, and a search runs again before a replacement ruling is asked: one found then is recorded and no second ruling is made. That search cannot be A26's as built. The marker names the attempt, `<N>-<attempt>-a<k> <head>`, and a person's `factory:ready` starts a new attempt, so a run searching under its own attempt never finds the earlier one's comment. Before a run's first ruling on a head, the factory searches for a comment by the Director login or, when that is blank, by the project's GitHub App ([arbiter.md](arbiter.md), A12 and A26), whose marker names this issue and this head under any earlier attempt, and takes from it the rulings for the finding ids now disputed. A comment for another head is not used: review-gate reviewed that head, not this one |
| M8 | What rulings stay out of | Learnings, `answers_per_issue` and the count of drafts sent unchanged. A ruling reads no learning and counts toward none of them |
| M9 | Who posts | The worker, as built. The coordinator posts only the rulings kept for a person's decision ([arbiter.md](arbiter.md), A28) |
| M10 | Words | Every place a person reads "arbiter" says Director: the card and peek, Settings, stuck reasons shown in the app, the guides and the feature map. Text a program reads keeps its wording: the hidden marker `<!-- foundry-arbiter … -->`, the send-back line `The factory arbiter ruled`, which the `factory-build` skill matches, the ledger steps, the workspace name `fac/<N>-<attempt>-a<k>`, the stop codes and `ARBITER_SINCE` |

### Bringing it in

In this order, because a build from before this change refuses a project whose arbiter and Director logins are equal, and fails a config whose key is on with no arbiter login.

1. Remove `factory.arbiter: true` from foundry's `.dw/config.yml`. No ruling has been posted, so nothing is lost.
2. Merge cut items 2 to 6, and bring all seven machines to a build that has all of them. The mode's default is `off`, so no ruling is asked between the login change and the waiting rule landing.
3. Name `foundry-arbiter` as foundry's Director login, and set its token on every machine. Settings → Credentials stores a token on every chosen machine from one form (#1848, given its own page by #2824). Setting it page by page is how the token was missed on 2026-12-19. The coverage line (M5) shows when that is done.
4. Set **Disputed finding** to `Rule`, and not before every machine has items 5 and 6. On a build without them a missing token is still a failed ruling and the run goes stuck.

The card and the peek already show a ruling (#1842, on `main`). M10's change of words follows it.

## Changes to other documents

- [director.md](director.md): D1 gains the third kind; D2, D10, D13 and D15 change as M1, M3, M4, M6 and M7 say; D3's "the director's token never leaves the coordinator" takes M4; D16's two modes become the modes of three kinds; "Out" loses "Settling a review finding" and "posting on a pull request", and keeps `stuck_answer`. Its council item 5 ("The director login is not the arbiter's account"), its Cut's "write access to the repo's issues" and its note that A23 refuses the Director login follow M3.
- [arbiter.md](arbiter.md): A1, A2 and A24 take M1 to M3; A11 loses "the arbiter's token is missing" as a failed ruling (M6); A12 names the Director login; A19 gains Pause and `off` beside a moved head, and A26's search before that stop (M7); A23 is retired in favour of [director.md](director.md) D10, with its save refusal and its config error (M2, M3); A25's resend waits for a token (M6); A26 names the Director login; the Goal, Config, the person's steps, steps 2 and 3 of "How it works" and the Stops list follow.
- [P2b-review-stage.md](P2b-review-stage.md): R2's trigger is the **Disputed finding** mode, not `factory.arbiter` (M2); R2 and R11 name the Director login where they name the arbiter's; its Goal, Scope "Out", Stops and acceptance line follow.
- [docs/specs/README.md](README.md): the steps that tell an operator to set up two accounts and turn on `factory.arbiter` take M2 and M3.
- `AGENTS.md`: the token bullet takes M4.
- `.dw/config.yml`: the `arbiter` key goes.
- `docs/guide/factory.md`, `docs/guide/board.md`, `docs/guide/settings.md` and the feature map's `settings-director.md` and `flow.md`.

## Fits with

`settings-clarity.md` (PR #1851) touches the same pages and has the matching section. Whichever spec lands second takes these.

- **Defaults (SC9).** Disputed finding is an offered mode, so it shows `Default: Off` and "Use default".
- **Search (SC15).** The Disputed finding mode gets an entry in `settingSpots.ts`.
- **Refused before Save (SC12).** Nothing to add: the mode has no gate of its own (Cut 2).
- **The note (SC7, SC8).** M2's sentence shows in SC7's "In effect" block, read from `FactoryConfig.arbiter_set`. `foundryd factory check` prints it as `note: factory.arbiter: …` and exits 0.
- **Model (SC4, SC5).** Every Director session runs on `ARBITER_MODEL` (`fable`) at Settings → Factory's effort, or for a ruling or a drafted answer the project's own effort when it sets one ([P2-factory.md](P2-factory.md)).
- **Machine pause (SC10).** A ruling placed on a machine before it was paused carries on there, a resent start included (M6). No new ruling is placed on a paused machine.
- **`docs/specs/README.md`.** Both pull requests add rows at the same place in the specs table, and the second to merge conflicts. All three rows are kept: One Director, The Director thread and Settings clarity.
- **Words.** Where settings-clarity's person-facing text says "arbiter" (SC4, SC10, its acceptance criterion 5 and its Pause test), it says Director.
- **Shared files.** Cut 2, 3 and 4 here and issue 6 there edit `web/src/SettingsProjects.tsx`. Cut 2 and 3 here and issue 6 there edit `crates/foundryd/src/factory/config.rs`. Cut 2 here and issues 2, 3, 4 and 10 there edit `web/src/SettingsDirector.tsx`. These are chained with blocked-by links, not built side by side.

## Risks

- **One token in more places.** The Director's token travels to a worker for a ruling's post, and every fleet machine can already become coordinator and hold it at rest. It is read for a ruling, or for a person's decision on one, only: no answer and no `factory:ready` is posted with it ([director.md](director.md), D10). Moving the settle post to the coordinator, which Scope leaves out, is the fix if this must change.
- **A wait that never ends.** A ruling waits while no coordinator holds the token (M6), and each waiting run holds a run slot. The card says so, the coverage line is amber, the run is listed as needing a person after 30 minutes, and Pause or `off` ends it. Setting the token machine by machine is the likely cause, and the one form in Settings → Credentials (#1848, #2824) removes it.

## Where the council stands, 2026-12-19

Five rounds on the shape. Every seat ended on one Director, one login, an automatic `disputed_finding` kind, the worker posting, a missing token waiting, and Pause ending a ruling in flight as an ordinary stuck stop that spends no ruling.

- Round 1: four seats chose this shape; astra added that the coordinator should post, and glmu agreed.
- Round 2, after Tom's note that the coordinator moves: glmu withdrew coordinator posting, since the token must be on every machine that can coordinate either way.
- Round 3: every seat moved a missing token from "stuck" to "waits", on the code's existing retry path.
- Rounds 4 and 5: the seats had split on whether a ruling in flight posts through Pause. All five ended on M7, which keeps D15 as approved by using the path that already ends a session when a head moves.

No dissent stands on the shape. Three seats' last blocking lines name the proposal that a ruling posts through Pause, which its authors withdrew.

The same seats then read version 1 as written. None reopened a decision. They found that M7 could not rest on the moved-head path alone, since that path records a failed ruling and makes no search for a landed post; that M6's wait is a ruling's and must cover a resent start; and five smaller errors of wording. Version 2 has each. All five asked for the thread to be its own spec.

They then read version 2 against the code. Every seat held M1 to M10 and the Cut, with no blocking item. Version 3 has what they found: M6's first wait writes no `ruling-requested` step, so A19 does not hold its clock and the pass must; M7 had a mark, "not spent", that a closed ledger cannot take, where the truth is that no `ruling-saved` is written; a post can start before a pass sees Pause; and the list of other documents was short.

## Cut

Cut on 2026-12-19. A review of the issue drafts against the code split items 2, 5 and 6 in two, so seven items became pull request #1854 and nine issues: #1856 and #1857 (item 2), #1858 (item 3), #1859 (item 4), #1860 and #1861 (item 5), #1862 and #1863 (item 6) and #1864 (item 7). The chain is #1856, #1857, #1858, then #1859 and #1860 side by side, then #1861 and #1862 behind #1860, #1863 behind #1862, and #1864 last. #1859 waits for #1858 only because both edit `web/src/SettingsProjects.tsx`; item 4 still needs nothing from items 2 or 3. Two issues also wait on work outside the cut: #1858 for #1732, and #1864 for #1735 and #1867 (#1730 is on `main`). The items as approved:

1. `.dw/config.yml` loses `factory.arbiter` (a person's change, before any code).
2. The `disputed_finding` mode in the Director's settings and page; the key ignored; the pass reads the mode. The mode is a field of `DirectorSettings` and travels as its fields do: a build that cannot read it keeps it unread, and an edit lands only the fields it names. That path came with the type, under `DIRECTOR_SETTINGS_SINCE`, so there is no new `*_SINCE`, no rise in `PROTOCOL` and no keep rule. A test beside the existing ones in `crates/foundry-proto/src/settings.rs` shows the mode survives an older machine saving the Director's settings again. An older acting coordinator stores `rule` and does not act on it, which "Bringing it in" prevents. This item also adds `arbiter_set` and renders M2's note: in `FactoryConfigBlock` (`web/src/SettingsProjects.tsx`) if it lands before settings-clarity, in that spec's "In effect" block if after.
3. One login: rulings post as the Director login; the Arbiter field and its refusals go.
4. The coverage line for the Director login. Not blocked by 2 or 3.
5. A missing token waits (M6), for rulings. After 2, since the pass must be reading the mode.
6. Pause and `off` end a ruling in flight (M7): the worker's stop answer in three forms, and the search by issue and head across attempts.
7. Words (M10), after #1730 and #1735.
