# One Director

Product: Foundry. A change to [director.md](director.md) and [arbiter.md](arbiter.md). The arbiter becomes a kind of work the Director does. The Director gains a thread a person can read at any time and write to, and a setting for when its conversation is compacted.

Status: draft, 2026-12-19, version 1. Drafted by Claude from Tom's decisions in chat, against `main` at `df221c411`. Part 1 was reviewed by the council over five rounds on 2026-12-19 (claude, gemini, grok, astra and glmu): all five ended on the shape written here, with no dissent standing (see "Where the council stands"). Part 2 is from Tom's brief of the same day and no one has reviewed it. Neither part is approved. See [docs/specs/README.md](README.md) for build status.

## Why

A person meets two agents that do one job. Both act when a run stops. Both are a fresh read-only session on the `fable` model with no token, started by the same code ([director.md](director.md), D3). They are switched on in two places, under two logins, and shown in two voices.

Three things went wrong on 2026-12-19, the day the arbiter was turned on for foundry.

- `factory.arbiter: true` reached `main` before the project named an arbiter login. The project's config stopped loading and its factory was idle until the login was saved ([arbiter.md](arbiter.md), A23).
- The first ruling ever asked for ended `arbiter-could-not-rule: the arbiter's token is missing`. The token had been set on a machine that was not the acting coordinator. Secrets do not sync, the coordinator moves when machines come and go, and a failed ruling is never tried again, so the run went stuck. Two of the fleet's seven machines held the token.
- Nothing in the web app shows a ruling. A person learns of one from the pull request or from a stuck comment.

The Director's own account, `foundry-director`, was hidden by GitHub on the day it was made and could not be invited. A second login is a second secret to set on every machine that can coordinate.

A person also has no one place to see what the Director did and why, and no way to ask it.

## Goal

One Director. A person turns its kinds on in one page, under one login, with one Pause. A dispute over a review finding is its third kind. Everything it did is in one thread, oldest to newest, with what it read and wrote. A person can write to it there and get an answer. A move of the coordinator loses none of this.

Exit criterion, on Tom's fleet:

- Settings → Director shows three kinds, and the foundry repo's `.dw/config.yml` has no `factory.arbiter` key;
- a dispute that arrives while the acting coordinator holds no token waits, says so on its card, and is ruled on once the token is set, with no person re-readying it;
- the first five rulings each appear on their run's card and in the thread, with each finding's ruling and reason;
- a message Tom writes in the thread is answered there, and the answer after a coordinator move still knows the learnings and the open drafts;
- no ruling is posted while Pause is on.

## Scope

In:

- Part 1: the third kind, its mode, the one login, the token's coverage line, the waiting rule, Pause over rulings, and the words a person reads.
- Part 2: the thread, messages to the Director and its replies, and the compaction setting.

Out:

- Renaming the ruling code, its ledger steps, the workspace suffix, the stop codes or `ARBITER_SINCE`.
- A ruling as a draft a person sends. It is added only if rulings prove wrong often.
- Moving the settle post to the coordinator. It is the fix if the token must stop travelling, and it is not built.
- A text answer to a run stuck on review findings (`stuck_answer`). [director.md](director.md) still decides it after rulings have run for two weeks.
- A message that makes the Director post, settle, ready or retry.
- A thread per project, search, or more than one conversation.
- Choosing the coordinator by the secrets a machine holds, or syncing secrets.

## Part 1: the arbiter is a kind of Director work

| # | Question | Decision |
|---|---|---|
| M1 | The kinds | Three. `disputed_finding` joins `needs_info` and `stuck_retry` ([director.md](director.md), D1). It is the stop [arbiter.md](arbiter.md) A1 names: a build session answers a review send-back with `FACTORY-STOP: stuck` and names open finding ids. Its mode is `off` or `rule`, default `off`. In `rule` the ruling runs with no person, as built: `wrong`, `stands` or `unsure`, one ruling per finding per run, 30 minutes. D2's line that the Director never takes a stop that answers a review send-back now means its two drafting kinds |
| M2 | The switch | The mode, a fleet setting in Settings → Director. `factory.arbiter` in `.dw/config.yml` is read and ignored, with no warning: `true`, `false` and absent mean the same. It is never a config error, so a project's runs no longer stop on it. `review_gate` must still be on for a ruling to be asked |
| M3 | The login | One per project: its **Director** field in Settings → Projects. It posts the settle comment on the pull request as well as the answer on the issue. The **Arbiter** field is retired, and the rule that the arbiter is not the Director goes with it. The Director login is still never a factory login, because review-gate ignores a settle by the factory's own logins, and never an instructor, because an instructor's comment instructs a build ([director.md](director.md), D10). A stored arbiter login still parses and is not read |
| M4 | The token | `github:<login>`, read from the acting coordinator's secret store. For a ruling it travels in the worker's call body and lives in that worker's memory for its post step, as the arbiter's did ([arbiter.md](arbiter.md), A12). D10's "never leaves the coordinator" becomes: it is held on every machine that can coordinate, and travels to a worker only for a ruling's post. A person sets it on each such machine |
| M5 | Who holds it | Beside the Director login, Settings shows the line the factory logins already get ([P3-settings.md](P3-settings.md)): `held on N/M machines`, each machine named when not all hold it. It is amber when the acting coordinator does not hold it, even if another machine does |
| M6 | No token on the acting coordinator | Nothing starts and nothing is spent: no session, no gate slot, no ledger step, and the run's one ruling for those findings is still to come. The run keeps `factory:building`, and its card says the Director's token is not set on the named machine. A later pass asks for the ruling once the acting coordinator holds the token, whether it was set or the role moved. The same holds for the two drafting kinds (D13). Pause, or the kind set to `off`, ends the wait: the run is stuck as an ordinary stop, with that reason |
| M7 | Pause and `off` | [director.md](director.md) D15 stands as written and now covers rulings. While Pause is on, or the kind is `off`, no ruling is asked. A ruling session already running is ended as a moved head ends one ([arbiter.md](arbiter.md), A19): nothing is posted, the run is stuck as an ordinary stop whose reason names the pause, and the ruling is not spent. A person's `factory:ready` then gets a fresh ruling. A post already sent to GitHub may still land, and the marker search finds it (A26) |
| M8 | What rulings stay out of | Learnings, `answers_per_issue` and the count of drafts sent unchanged. A ruling reads no learning and counts toward none of them |
| M9 | Who posts | The worker, as built. No new post path |
| M10 | Words | Every place a person reads "arbiter" says Director: the card and peek, Settings, stuck reasons shown in the app, the guides and the feature map. Text a program reads keeps its wording: the hidden marker `<!-- foundry-arbiter … -->`, the send-back line `The factory arbiter ruled`, which the `factory-build` skill matches, the ledger steps, the workspace name `fac/<N>-<attempt>-a<k>`, the stop codes and `ARBITER_SINCE` |

### Bringing it in

In this order, because a build from before this change refuses a project whose arbiter and Director logins are equal, and fails a config whose key is on with no arbiter login.

1. Remove `factory.arbiter: true` from foundry's `.dw/config.yml`. No ruling has been posted, so nothing is lost.
2. Merge the code, and bring all seven machines to that build. Rulings stay off.
3. Name `foundry-arbiter` as foundry's Director login, and set its token on every machine. The coverage line (M5) shows when that is done.
4. Set **Disputed finding** to `Rule`.

Issue #1842, which shows a ruling on the card and in the peek, lands as it was written. M10's change of words follows it.

## Part 2: the Director thread

Not reviewed. Each row is the drafter's reading of Tom's brief: "a Director thread showing all their actions across time, including their thinking (whatever is available), that can be read by the user whenever they want, and they can send messages to the Director and get replies", and "the director needs a setting when they should compact and how it should work".

| # | Question | Decision |
|---|---|---|
| T1 | The thread | One for the fleet, at `/director`, linked from the top bar. Oldest at the top, newest at the bottom, and it opens at the bottom. A person can filter it by project |
| T2 | What is in it | An entry for each thing the Director did, and each message. A draft made, left for a person, dropped or held, with its reason. A Send, an Edit and send, a Leave. A retry draft and its outcome. A ruling asked, waiting for a token, ended by Pause, and saved, with each finding's ruling and reason and the comment's link. A person's message and the Director's reply. Each entry names the run, links to its card, and says which machine acted |
| T3 | Where entries come from | The thread is read from records that exist: the director records ([director.md](director.md), D7) and the ruling steps of the run ledger ([arbiter.md](arbiter.md), A19). Nothing is copied into a second store. Messages and replies are the one new record (T6). Entries are ordered by generation and version, never by a clock |
| T4 | Its thinking | "Whatever is available" is what Claude Code wrote for that session: its messages, and each tool call as one line, `read <path>` or `searched <pattern>`. An entry with a session offers **Show work**, which fetches that from the machine that ran it and shows it under the line `unverified text from the Director's session`, with every known secret hidden. Reasoning Claude Code does not write to its transcript is not shown. When the workspace has been archived the entry says the work is no longer kept. Whether the transcript holds thinking blocks is checked before the cut |
| T5 | Writing to it | A box at the foot of the thread. A message starts, or carries on, the Director's conversation: one P1 session a person can also open as a terminal, on `fable`, with the Read, Grep and Glob tools, `--setting-sources ""`, and no `GH_TOKEN`. It is placed as a director session is (D14). It is given the learnings, the open drafts, the rulings in flight and the newest thread entries (T8), then the message. Its reply is its last message, shown in the thread. One message is answered at a time; a second waits |
| T6 | Messages are records | Each message and each reply is a fleet record written by the machine that took it, so the thread reads the same from any machine. A message is at most 4,000 characters. A reply is cut to 20,000 |
| T7 | What a message can do | Ask. The reply is text. It never posts, settles a finding, moves a label, sends a draft or retries a run, and the session holds no token and no tool that could. Drafts and rulings still run in their own fresh sessions, which are given no message and no reply, so a conversation cannot steer a ruling. A reply may end with one line, `FACTORY-DIRECTOR: learning <text>`. The thread then offers **Save as learning** for that project, and only a person's press saves it (D11) |
| T8 | When it compacts | Two fleet settings in Settings → Director, under **Conversation**. `Compact at`, in thousands of tokens, 50 to 400, default 150, the value factory sessions use today. `Keep`, the number of newest thread entries a new conversation is given, 5 to 100, default 20 |
| T9 | How it compacts | The conversation is not summarised by the model. When it reaches `Compact at`, the session is ended and the next message starts a new one, built again from the records: the learnings, the open drafts, the rulings in flight and the newest `Keep` entries. The thread shows a line, `Conversation compacted`, where it happened. The same rebuild follows a move of the coordinator, a restart of the daemon and an hour with no message. How Foundry learns the session has reached the limit is checked before the cut: Claude Code's compaction hook, or the token count its Stop hook reports |
| T10 | Pause | While Pause is on, a message is kept and shown as waiting, and no reply is made. D15's "no session starts" covers the conversation |
| T11 | Text from elsewhere | Issue text, session text and pull request text given to the conversation are fenced and marked unverified, as D4 fences them. A message is the person's own and is not fenced |

## Changes to other documents

- [director.md](director.md): D1 gains the third kind; D2, D10, D13 and D15 change as M1, M3, M4, M6 and M7 say; "Out" loses "Settling a review finding" and keeps `stuck_answer`; D16 gains T8's two settings.
- [arbiter.md](arbiter.md): A1 and A2 take M2 and M3; A11 loses "the arbiter's token is missing" as a failed ruling (M6); A12 names the Director login; A19 gains Pause and `off` beside a moved head (M7); A23 loses the Director rule.
- `AGENTS.md`: the session bullet names the conversation session, and the token bullet takes M4.
- `.dw/config.yml`: the `arbiter` key goes.
- `docs/guide/factory.md`, `docs/guide/board.md`, `docs/guide/settings.md` and the feature map's `settings-director.md` and `flow.md`.

## Risks

- **One token in more places.** The token that readies an issue now also travels to a worker for a ruling's post. Every fleet machine can already become coordinator and hold it at rest, and the factory accepts the Director's `factory:ready` only against a director record ([director.md](director.md), D9c). M9 names coordinator posting as the fix if this must change.
- **A wait that never ends.** A ruling waits while no coordinator holds the token (M6). The card says so, the coverage line is amber, and Pause or `off` ends it.
- **A conversation that steers a judge.** T7 keeps every draft and ruling in a fresh session that is given no message. The conversation has no token and no write tool.
- **A reply read as a decision.** A reply is text in the thread. Nothing reads it but a person, and the one line it may end with only offers a button.
- **Lost work.** A session's transcript lives on the machine that ran it and goes when its workspace is archived (T4). The entry, its reason and its result stay, because they are records.

## Where the council stands, 2026-12-19

On Part 1 only. Five rounds. Every seat ended on one Director, one login, an automatic `disputed_finding` kind, the worker posting, a missing token waiting, and Pause ending a ruling in flight as an ordinary stuck stop.

- Round 1: four seats chose this shape; astra added that the coordinator should post, and glmu agreed.
- Round 2, after Tom's note that the coordinator moves: glmu withdrew coordinator posting, since the token must be on every machine that can coordinate either way.
- Round 3: every seat moved a missing token from "stuck" to "waits", on the code's existing retry path.
- Rounds 4 and 5: the seats had split on whether a ruling in flight posts through Pause. All five ended on M7, which keeps D15 as approved by using the path that already ends a session when a head moves.

No dissent stands. Three seats' last blocking lines name the proposal that a ruling posts through Pause, which its authors withdrew.

## Cut

Not cut. After approval, in this order, each blocked by the one before unless it says otherwise:

1. `.dw/config.yml` loses `factory.arbiter` (a person's change, before any code).
2. The `disputed_finding` mode in the Director's settings and page; the key ignored; the pass reads the mode.
3. One login: rulings post as the Director login; the Arbiter field and its refusals go.
4. The coverage line for the Director login. Not blocked by 2 or 3.
5. A missing token waits (M6), for rulings.
6. Pause and `off` end a ruling in flight (M7).
7. Words (M10), after #1842, #1730 and #1735.
8. The thread page, read from the records (T1 to T3).
9. **Show work** (T4), after the transcript check.
10. Messages and replies (T5 to T7, T10, T11).
11. Compaction (T8, T9), after the check of how the limit is seen.
