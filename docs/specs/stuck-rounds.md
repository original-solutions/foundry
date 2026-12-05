# Stuck rounds

Product: Foundry. A change to P2's claim step, counting an issue's stuck endings and holding the issue back when they pile up.

Status: draft 2026-12-05. Drafted by GLM (a Hermes agent) from Tom's brief, against `main` at `d970650`. Not reviewed. See [docs/specs/README.md](README.md) for build status.

## Why

A run that ends `stuck` waits for a person while its issue keeps `factory:stuck` (P2). In practice the person is often not a person. Tom runs two outer loops as skills, "unblock factory issues" and "babysit PRs", which read wedged issues and pull them back into the queue. The factory cannot tell a loop from a person, and does not try (this spec keeps that).

Nothing bounds the cycle the loops enable: a run wedges, the issue is re-labelled `factory:ready`, the factory claims it, a new run wedges the same way. Each lap costs a run slot, a workspace, a machine's afternoon, and the loop's own tokens. The recent queue shows the wedges repeating by class: a journal that carries a `StopFailure` into the next result (#1004), an API error parking a build session in the next pass (#979), a cut-short claimed run holding its slot (#950). While one of those stands, every unlapped issue behind it queues.

`unattended-work.md` bounds what unattended work may do. Nobody bounds what may be done to it, over and over, from outside. The factory's own answer should be the same move its limits already make elsewhere: `gate_retries` bounds a gate's flakiness inside a run; `interruption_resumes` bounds a fleet's flakiness around a run. Nothing bounds an issue's tendency to come back stuck.

## Goal

With the switch on, an issue whose runs keep ending `stuck` stops being claimed, and the factory says so on the issue, once. The conveyor stops; a person decides. A loop's re-labelling of a wedged issue always ends in one of two things: real progress, or a question only a person can answer.

Exit criterion: on foundry, with the loops running and `stuck_rounds` on for 7 days:

- no issue accumulates more stuck endings than `stuck_rounds` within `stuck_window_hours` and is claimed again while the count stands;
- each holding is announced on the issue once, naming each wedge's code and first reason line;
- after a holding, the issue leaves the queue only through a person's decision or the window's ageing, and no re-labelling by a loop re-opens it before then;
- with `stuck_rounds: 0`, nothing changes from today's behaviour.

## Scope

In:

- Two `limits` keys in `.dw/config.yml`: `stuck_rounds` and `stuck_window_hours`.
- The count, derived from the ledger, of an issue's runs that ended `stuck`, kept against a sliding window.
- The check in the claim step, and the hold it makes: the issue's label moves to `factory:needs-info`, with one comment naming the wedges.
- The once-per-wedge guard on that comment.

Out:

- Telling a person from a program. Both act through labels and comments, both are counted the same, and a loop that re-labels against a standing hold loses the race it starts. The factory bounds only its own side: at most one conversion and one comment per stuck ending.
- Counting `needs-info` endings. A session's questions are already the polite form of stopping: `factory:needs-info` with numbered questions is what P2 makes of a session that waits for a person. Only `stuck` endings count.
- Exempting infra codes (`checks-timed-out`, `gate-could-not-run`, `turn-unreadable`). Each run's inner retries (`gate_retries`, the interruption resumes) absorb transients before a run is allowed to end stuck; a run that ends stuck anyway is a wedge however it reads. The comment lists the codes, so a person can pardon what deserves pardoning.
- Any change to how a run gates, gets stuck or retries. Those are P2's, `ci-gate.md`'s and `gate-session.md`'s.
- Automatic recovery in `pass.rs` for the wedges themselves (killing a stuck run's sessions, archiving its workspaces). Graduating the loops' mechanical tricks into the factory is later specs' work. This spec only stops the carousel.
- Reading GitHub's label timeline to attribute a re-labelling. The issue cache (P2d) stays as it is.
- The outer loops themselves. They are outside Foundry, and this spec's behaviour is what they should key off: a loop works `factory:stuck` issues; a `factory:needs-info` issue that carries the wedge comment is a person's, and the loop stands down from it.

## Decisions

| # | Question | Decision |
|---|---|---|
| SR1 | What counts as a wedge | A run of the issue whose outcome is `Stuck`, from the same finished-run record the held-up pass already reads (`pass.rs`, `RunOutcome::Stuck`). Its time is the `at` of the event that put the run stuck, as unattended-work's `raised_at` takes a run item's |
| SR2 | The window | `stuck_window_hours`, 1 to 168, default 24. A count is the issue's stuck endings whose `at` is within the window of now. The window is not measured from anything a person or loop did, so no action can stretch it. Durations ride on event timestamps, as `limits.minutes` reads them; nothing is ordered by wall-clock time (records keep their versions) |
| SR3 | The cap | `stuck_rounds`, 0 to 10, default 3. `0` disables the whole check, and a project that names no value gets the default |
| SR4 | Where the check sits | `Pass::claims` in `crates/foundryd/src/factory/pass.rs`, right after the `postponed` check, before [pool-pressure.md](pool-pressure.md)'s hold. The two holds compose, and their order does not matter to correctness; the wedge count is read from records the lease holder already holds in memory, so a held issue costs no read of anything |
| SR5 | Which issues the check sees | Every claimable issue (P2's claim step already sorts `factory:ready`, `factory:triage` and the answer that brings a `needs-info` issue back). An issue still wearing `factory:stuck` is not claimable today and is not seen here; the check bites the moment its label comes back, whoever bites first |
| SR6 | What the hold does | Instead of claiming, the factory moves the issue's label to `factory:needs-info` and posts the wedge comment. The held-up rules P2 already gives a `needs-info` issue do the rest: the issue waits, nudged by nothing new, and leaves only as any `needs-info` issue leaves |
| SR7 | The comment | Exact text under "The wedge comment" below, followed by one line per wedge: the attempt number, the ending's local time, the stuck code, and the stuck comment's first line. The stuck comments are already on the issue; this comment is an index of them, and holds nothing they do not |
| SR8 | Posted once | The comment is posted once per stuck ending. The guard is derived, never remembered: the coordinator posts only when no comment naming that ending's attempt is among the issue's comments it has already read, and a comment it has not read it may write once more. A restart re-derives from the same read |
| SR9 | The config keys | `limits.stuck_rounds` and `limits.stuck_window_hours`, read with the rest of `.dw/config.yml` from the default branch, re-read when its head moves. Values outside their ranges clamp. Older builds ignore both keys, as `project_ignores_the_needs_info_limits_an_older_version_read` shows they already tolerate |
| SR10 | No new records, no wire change | The count is derived from the ledger and the finished-run memo, both already synced; the label move and comment use the GitHub write path claims already use. No `*_SINCE` constant, no `PROTOCOL` bump, no new table |
| SR11 | Multiple issues, one cause | Each issue is counted alone. A fleet wedge that strikes ten issues posts ten wedge comments and buys ten stops; deduping by cause is a reader's work (the digest's), not the claim step's |

## The wedge comment

> The factory has held this issue back: its runs have ended stuck `N` times in the last `W` hours, one more than `stuck_rounds` allows. The factory will not claim it again while the count stands. A person owes it a decision: fix what keeps going wrong, close it, or take the newest run over. Each wedge's own comment is above.

`N` is the count including the ending that triggered the hold; `W` is the window in hours, elided when it is 24.

## How it works

The claim step, at its post-`postponed` checkpoint, takes the issue's finished runs from the memo, keeps those whose stuck event is within the window, and compares the count with `stuck_rounds`. Under the cap, the claim proceeds as today. At the cap, the step does not claim: it writes `factory:needs-info` over the issue's present label and posts the wedge comment, whose once-guard is SR8.

Because the hold lives in the claim step and nowhere else, everything around it keeps its shape:

- A run slot is spent on nothing. `stronger_waiting` is not disturbed, as no machine is held back for an issue that cannot be claimed (pool-pressure gives the same reasoning for its hold).
- The label move is one GitHub write of the kind the stuck and needs-info paths already make, and lands whatever label the issue wore: a loop that had just set `factory:ready` sees it taken. It may set `factory:ready` again; the count has not moved, so the claim step converts again, silently once SR8's comment stands, and the factory's side of the exchange costs two label writes per loop lap and no run.
- The count only rises when runs run. A conversion starts no run, so a cycle of pure re-labelling converges: the loop runs out of interest or of patience before the window runs out of wedges.
- The window ages out wedge by wedge. An issue pardoned by silence resumes claiming when its oldest wedges have drifted past `stuck_window_hours`, with nothing to unset and nothing to remember.
- A person who closes the issue, or answers it into `factory:ready` after genuinely fixing the cause, spends nothing: the next run is ordinary, and only its own wedges count.

Feedback rounds, gates, resumes and schedules are untouched: none of them consult the count, and a run claimed before its issue reached the cap finishes its life as P2 runs it.

## Changes to other documents

- `docs/specs/P2-factory.md`, the paragraph that names the limits: `limits` with `minutes`, `gate_retries`, `checks_minutes` and `interruption_resumes` gains "and, when `stuck_rounds` is set ([docs/specs/stuck-rounds.md](stuck-rounds.md)), the issue's claim stops after its window of wedges".
- `docs/guide/`: the factory section gains a short paragraph, "An issue whose runs keep coming back stuck is held after `stuck_rounds` wedges and marked `factory:needs-info` with a comment indexing them. It is a person's until the window ages or the issue closes."
- `docs/specs/README.md`: a row for this spec.

## Testing

- **Count:** with a `FakeClock`, runs of one issue ending stuck at growing times: the count keeps exactly the endings within the window, an ending drops out as it ages past it, and endings of other issues never count. A `needs-info` ending is never counted, and a run at `factory:pr-open` on any of its lanes is not either.
- **The hold:** at the cap, the claim step claims nothing, moves the label to `factory:needs-info` and posts the comment with one line per wedge, in attempt order, each with its code and first reason line; a run slot, a workspace and a machine are spent on nothing, and no machine is held back for the issue. Below the cap, claiming is byte-for-byte today's.
- **Once per wedge:** a second pass against the same issue, with the comment among the read ones, writes the label but not the comment; a comment arriving from the loop's own side satisfies the guard only when it names the ending's attempt. A coordinator that takes over mid-window derives the same guard from its own reads, and adds no second comment for an ending already indexed.
- **Convergence:** a loop-shaped actor re-sets `factory:ready` on a held issue each pass: the factory re-converts, the label exchanges settle, no run starts, and the ledger shows no new wedge. When the window's oldest wedge ages out below the cap, the next claim proceeds.
- **Config:** clamping at both ends of both keys; `stuck_rounds: 0` skips the check entirely; an older `.dw/config.yml` without the keys takes the defaults; a broken file leaves the project idle as today's rules already make it.
- **Restart:** a coordinator that takes over mid-window reconstructs the same count and the same comment guard from synced records alone.

## Acceptance criteria

1. An issue whose runs wedge `stuck_rounds` times inside the window is never claimed a `stuck_rounds + 1`st time while the count stands; it wears `factory:needs-info` with the wedge comment, once.
2. A loop re-labelling the held issue `factory:ready` produces no new run and no second comment, and the issue is claimable again only when wedges have aged out.
3. With `stuck_rounds: 0`, a seven-day run of the loops changes nothing against today's labels, runs or comments.
4. Every wedge line in a wedge comment names a stuck comment that exists on the issue, and the person reading the comment alone can answer what went wrong each time.

## Risks

- **Flaky infrastructure eats the cap.** A project whose gate or network wedges runs for real reasons will see holdings that feel like false arrests. The mitigation is visibility, not exemption: the codes are on the comment, the window is short by default, and `stuck_rounds: 0` turns the check off for a project that would rather pay in laps than in stops.
- **A loop that ignores `needs-info` can dance with the factory.** The label exchanges are bounded (two writes per loop lap, no runs, one comment per wedge), so the factory's cost is capped; the loop's is its own affair. Making the loops obey is documentation (the guide paragraph), not code, and this spec does not pretend otherwise.
- **A genuinely hard issue stalls behind its own wedges.** That is the intended product: three wedges means three runs could not crack it, and the fourth lap buys nothing the first three did not. A person can always close the issue or take the run over.
- **`unattended-work.md` is not yet built.** The digest's "Needs you now" would list these holdings; until then the comment and the label carry all the weight, as they do for every `needs-info` issue today.
