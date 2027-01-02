# 220. The council runs with the members that are available

Status: accepted, 2027-01-02. Amends [ADR 0180](0180-a-council-review-keeps-the-seats-it-started-with.md), [ADR 0209](0209-the-factory-follows-the-council-s-gate.md) and [ADR 0219](0219-the-council-answers-a-question-in-one-gate-slot.md)

## Context

A question or a review ran only on a machine that had every agent and account its list named. One agent signed out everywhere stopped the whole council: the question went to the person, and the review was a could-not-run, although the other agents could have answered. Tom decided on 2027-01-02: "The council should always run even if one of the agents is missing or one of the seats requested is missing, maybe with a notice that 2 out of the 4 ran or 3 out of the 4 ran because the other ones were not available."

## Decision

- An entry, a member or a seat, is available on a machine that can run its agent and has an account or gateway for it that is not At limit. The entries available when the work starts are the ones that run.
- One council still runs on one machine. Of the machines that are online, not paused and otherwise allowed to take it, the ones with the most available entries are the candidates. A busy one is waited for, as before, because a wait ends and a missing vote does not come back. A machine refused for another reason, such as a full disk, does not hold back one with fewer entries.
- The coordinator picks the entries and sends only those, so a worker needs no new field. The missing entries are stored as an agent and a reason: on the question for the members, and for the seats in a `council-missing` step of their own, written before `council-seats`. Both are left out when nothing is missing, so a record from before this reads as one where all ran. The `council-seats` step stays as it was, so an older build that becomes the coordinator skips the new step and still reads the seats that ran.
- A review's seats are settled when they start. A start sent again uses the recorded ones. A review the worker hands back as waiting has started no seat, so it reads Settings and looks at every seat again, as ADR 0180 says.
- When no entry is available and one lacks only an account that is At limit, the council waits, also when other entries lack more, because that one becomes available by itself.
- The rules for a result are the ones of today, on the entries that ran. Members on fewer than two different models are still asked, because their answers help the person, but they decide nothing.
- An entry that started and then failed is not a missing one. It stays a could-not-run.
- A comment on GitHub is public, so it names a missing agent as `not available` and never quotes the stored reason, which can hold an account or a machine.

## Consequences

- A review can pass on fewer seats than Settings lists. Under `autonomy: merge` such a pull request waits for a person, because the merge rule needs every seat that Settings lists to have run.
- A person who never reads the notice can run for weeks on fewer members. The count is on each result and in Settings, and nothing else reports it.
- A machine with every entry that stays busy holds the council back from a free one with fewer.

## Code

- `crates/foundry-proto/src/director_thread.rs`: `CouncilAbsent`, `CouncilMember`, `CouncilAsked`
- `crates/foundryd/src/factory/council/ready.rs`: `Split`, `split_on`, `can_run_now`, `ran_line`, `ran_line_for_github`
- `crates/foundryd/src/factory/placing.rs`: `runs_seats`, `with_every_seat`
- `crates/foundryd/src/factory/council/merge_rule.rs`: `every_seat_ran`
- `crates/foundryd/src/factory/ledger/steps.rs`: `CouncilMissing`
- `crates/foundryd/src/factory/director_thread/asking.rs`: `too_few_models`
- `web/src/councilVote.ts`: `ranLine`
