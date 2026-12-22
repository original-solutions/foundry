# 141. Unattended work is owned by the reader of the digest

Status: accepted, 2026-12-23

## Context

The factory builds issues and schedules start sessions while nobody watches. Work that wedges, waits or finishes at night has to reach a person, and somebody has to own it until it does. [unattended-work.md](../specs/unattended-work.md) settles who that is, what a scheduled session may do past its time limit, and what the factory never does unasked. This record keeps its rows U1, U4, B1 and B6.

## Decision

- **The owner is the reader of the digest (U1).** Foundry raises each item. Nobody is paged, and nothing is acknowledged. A person who opens Foundry after a night away sees the digest first. `digest::since` builds it from the synced records, the machine's attention list and the factory statuses it holds, and writes nothing.
- **A schedule says what its time limit does (U4).** `Schedule.on_limit` is `stop` or `notify`, and `stop` is the default. `stop` ends the session, whether it is working, waiting for a person or stuck, and raises "Scheduled session over its limit". `notify` raises the same item and lets the session run. A session a person has prompted is theirs, and the limit no longer applies to it.
- **The factory never merges a pull request unasked (B1).** `factory.autonomy` is `pr` or `merge`. `merge` loads only with `review: council`; without it, `merge` loads as `pr` with a note. [council.md](../specs/council.md) CN8 is the one path on which the factory merges. The config tests `merge_without_council_reads_pr_with_the_autonomy_note` and `project_autonomy_merge_without_council_loads_as_pr_with_the_note` in `crates/foundryd/src/factory/config.rs` hold that today. The other merge call, `POST /api/factory/runs/{id}/merge`, is sent by the Flow board when a person presses Merge and confirms, and is pinned to the commit the gate passed on. No size or confidence threshold changes this.
- **The default branch is held by the repo's own ruleset (B6).** A build session holds `GH_TOKEN` for the project's login, and Foundry cannot stop a session from using it. So [install.md](../install.md), "Set up the factory", requires a ruleset on the default branch before the project's factory is turned on. It blocks force pushes and requires every change to come through a pull request with the gate's checks passed, with no bypass for the factory's login.

## Not built yet

These parts are decided here and built by other issues. Until each lands, Foundry does not do what the rows above say of it.

- #2006 puts a schedule's origin on the sessions it starts. The pass that ends or raises a session past its limit runs on every machine and acts only on a session with that origin, so until #2006 lands no session is stopped or raised.
- #2011 shows the digest on a page. Today only `GET /api/digest` serves it.
- #2011 also hands `digest::since` to the webhook poster in `daemon.rs`. Until then the poster sends attention items only, and no digest.
- #1980 builds the merge the factory makes under `factory.autonomy: merge` and council.md CN8, and the `merge-recorded` step that records it. Until then the factory merges nothing itself, whatever `autonomy` says, and the list of merges the factory made is empty.
- #2006 writes a schedule's trail when a slot fires, is placed, starts, takes its first prompt (`first_prompt`), is prompted by a person (`prompted`), changes state and ends. The limit pass leaves alone a session whose trail holds `prompted`, so the origin and that event have to land together. The limit pass writes when a session goes over its limit and when its workspace is archived, but only for a session with a schedule's origin. Until #2006 lands nothing writes a trail, so the digest's `scheduled` and `wedged_slots`, and `GET /api/schedules/{id}/runs`, are empty.

## Consequences

- An item nobody reads stays unread. Foundry does not escalate it, and no record says who saw it.
- The digest lists what the machine that serves it holds. A machine that has not synced lately answers with less.
- Reading the digest's runs costs what changed since `from`, not what the fleet has ever run. One query, on an index over a run event's name and time, names the runs with a stuck, state-change or finished event after `from`, and only those are read. A run event whose time cannot be read counts as changed whatever `from` is, so its run is read, and left out with a warning, each time. The index is written with each run event stored or synced. The time selects runs and never orders them.
- A merge the factory made is listed apart from a person's, by the `merge-recorded` step CN8's path writes.
- A ruleset can require the gate only where the gate runs as GitHub Actions checks. A gate Foundry runs itself posts no check, so there the ruleset blocks force pushes and direct pushes, not the merge of a pull request whose gate failed.
- Branches other than the default one are not held: a build session could push to any of them with its token.

## Code

- `crates/foundryd/src/digest.rs`: `since`
- `crates/foundryd/src/store/factory.rs`: `runs_changed`
- `crates/foundryd/src/schedule.rs`: `fire_due`
