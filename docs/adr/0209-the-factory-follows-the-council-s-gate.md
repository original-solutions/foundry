# 209. The factory follows the council's gate

Status: accepted, 2027-01-01. Amended by [ADR 0220](0220-a-council-entry-names-an-agent-and-the-machine-picks-the-account.md): a seat and a member name no account, so no entry narrows where a review runs to one account, and no new session goes past its machine's gateway.

Amends [ADR 0148](0148-the-factory-merges-only-under-the-councils-merge-rule.md), [ADR 0180](0180-a-council-review-keeps-the-seats-it-started-with.md) and [ADR 0195](0195-the-council-s-members-lenses-and-gate-are-stored-before-they-work.md).

## Context

[ADR 0195](0195-the-council-s-members-lenses-and-gate-are-stored-before-they-work.md) stores the council's gate, its added lenses and the accounts its seats name. Until now the factory read none of them: a project's review came from its file alone, a seat ran on whichever account came first, and no seat could use an added lens. [council-decisions.md](../specs/council-decisions.md) (CD4, CD5, CD9, CD10) says what they do.

A review that can change from Settings raises questions a file change never did. A pull request may already be passed, or have open findings, from the reviewer that decided before. And a seat bound to one account cannot run on just any machine.

## Decision

- The review in effect is the file's `review` key when it has one. Without it, `review_gate: true` reads the project's gate, or the council's default when the project has none: `off` is review-gate, `advises` is a shadow, `decides` is the council. A project with neither key has no review.
- Only the file gives the right to merge. `autonomy: merge` needs `review: council` in the file. A stored `decides` makes the council the reviewer and sends no merge.
- After a gate change, a pull request stays with its reviewer while that reviewer has a gate session or a review at work for it, while its pass is on the head, or while a finding it raised is open. Any other pull request gets its next review from the new one. This holds only for a project that follows the gate. A change to the `review` key moves every pull request at once, as it did.
- The run says who a gate session was placed for in a `gate-session-reviewer` step, written before the session is asked for. A session with no such step was placed for review-gate, or for whatever the file's key says. No other step is needed: passes and findings already say whose they are.
- A gate change, or the removal of a member, ends no running review.
- A seat that names an account starts on that account or not at all. A Claude seat that names one does not go through its machine's gateway, because the gateway would choose the account. Its record says so (`past_gateway`), so a person who resumes it stays on that account too. Any other resumed Claude session goes through the gateway, as it did. A Codex account on a ChatGPT plan runs a seat as a key does ([ADR 0216](0216-a-chatgpt-plan-pays-for-factory-work.md)).
- All seats of a review run on one machine. The gate session goes only to a machine that can run the reviewer that will decide on that pull request.
- Seats that no listed machine makes ready are a could-not-run at once, with what is missing in the reason. So are seats whose placed machine stops making them ready before the review starts. This replaces waiting for that machine: a sign-in may never come back, and nobody saw the wait. An account At limit, and a machine that is busy or paused, pass on their own and are waited for. A shadow's comment is public and has no reader who can act on the reason, so it names no account, nor the machine that lacks one: a worker's reason that names either is replaced by a general sentence, and the whole reason is kept in the run's `council-shadow-why` step and logged as a warning with the run's id. Only the text the worker quotes is checked for those names, not the worker's own sentence around it, so an account labelled `seat` hides nothing in that sentence. A session's refusal that the worker quotes is checked whole, and some of its words are Foundry's own, so such a label can still hide one. A reason from an older worker, and one from preparing the review, does not say which part is quoted and is checked whole. An offline machine still counts when the seats are checked, but a review placed on it is a could-not-run ([council.md](../specs/council.md), CN6).
- An entry that names no account counts wherever a session would start without one: through a gateway, with a stored key or with keys the gateway issues, on a signed-in account, or on a default Claude login that reports no account. A machine's record says the last in `claude_unnamed`, because no account record can. A sign-in check that gives no answer leaves the last answer in place, also after a restart: one slow check must not end a review. So does a secret store that cannot be read before the daemon has read its gateway URL once, because it does not say whether the machine has a gateway.
- The `council-seats` step keeps the id, name and question of each added lens. A start sent again, and a review that waited, ask that first question even when the lens was edited or removed since.
- `COUNCIL_GATE_SINCE` gates turning a gate on, a seat on an added lens, and an account on a seat or a member. The edit is refused while a listed machine is below it, and a machine below it is not listed while one is stored.
- `advises` is refused at the route while the council cannot answer or its seats are not ready. It is checked when a person changes the gate to it, not when a page sends back the value already stored. `off` is always taken. `decides` is still refused at the route.
- The question ADR 0195 left open needs no change. A coordinator can miss that an edit dropped a project's gate only when the sender is too old to say so. Such a machine is below `COUNCIL_GATE_SINCE`, so it is not listed while a gate is on.

## Consequences

- A person who turns the gate down does not empty the merge queue or lose an open finding. For a while, two pull requests of one project can have different reviewers.
- A seat with an account narrows where a review can run. Signing that account out makes its reviews could-not-runs until it is signed in again or the seat is changed.
- On a machine with a gateway, a Claude seat that names an account is the one Claude session that does not use it.
- A person turns the gate on in Settings → Council Review Gate, and for one project in Settings → Projects. When this was decided, only the routes could.

## Code

- `crates/foundry-proto/src/messages.rs`: `COUNCIL_GATE_SINCE`
- `crates/foundry-proto/src/settings.rs`: `CouncilGate`, `council_gate`
- `crates/foundry-proto/src/factory.rs`: `claude_unnamed`
- `crates/foundry-proto/src/record.rs`: `past_gateway`
- `crates/foundryd/src/factory/config.rs`: `with_gate`, `follows_the_gate`
- `crates/foundryd/src/factory/runs/gating/staying.rs`: `with_its_reviewer`
- `crates/foundryd/src/factory/ledger/steps.rs`: `GateSessionReviewer`, `CouncilShadowWhy`
- `crates/foundryd/src/factory/council/ready.rs`: `not_ready`, `cannot_advise`
- `crates/foundryd/src/factory/placing.rs`: `ready_for`
- `crates/foundryd/src/factory/runs/gating/reviewing.rs`: `seats_not_ready`, `seats_missing_on`
- `crates/foundryd/src/sessions/account_choice.rs`: `signed_in_unnamed`
- `crates/foundryd/src/sessions/mod.rs`: `past_the_gateway`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `turns_the_council_on`
- `crates/foundryd/src/api/council_settings.rs`: `refuse_until_ready`
