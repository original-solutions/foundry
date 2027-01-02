# 221. The council becomes the only gate by a request of its own

Status: accepted, 2027-01-02

Amends [ADR 0195](0195-the-council-s-members-lenses-and-gate-are-stored-before-they-work.md) and [ADR 0209](0209-the-factory-follows-the-council-s-gate.md), which refused `decides` for a project until a page could choose it.

## Context

[council-decisions.md](../specs/council-decisions.md) (CD6) lets a person make the council the only gate of a project it has advised on. They must first see which pull requests stay with review-gate. That list needs the project's file and its runs, which the settings routes do not read. And a choice for every project at once is not a default: it changes some projects and leaves the rest.

## Decision

- `GET /api/council/decides` says what would change before anything is saved: each project the council can decide for, with the pull requests review-gate passed, those with an open finding and those it is gating or reviewing. With `?project=` it answers for one, and says why when it cannot be chosen. Without it, a project the council does not advise on is left out with no reason. A machine that does not coordinate asks the coordinator through `POST /api/council/decides/read`, because a call carried between machines is always a `POST`.
- `POST /api/council/decides` names the projects and sets `decides` on each as its own value. It makes every check again and saves nothing when one fails. The saves are one edit per project, so a fault between two leaves the first saved, and the error names the projects that changed.
- The default never takes `decides`. A save of one project's settings takes it under the same checks, and a save that sends back a `decides` already stored is not checked.
- What the person confirms is the list of projects, not the list of pull requests. A pull request that moves between the two requests still stays with the reviewer [ADR 0209](0209-the-factory-follows-the-council-s-gate.md) gives it. `with_its_reviewer` decides who reviews it, and `kept_by_review_gate` builds the list from the same ledger. The two must agree, and the test `every_pull_request_listed_is_one_that_stays_and_no_other` checks that they do.
- A run that stopped and left review-gate a finding still counts while its pull request is open on GitHub, until a later attempt opens its own. A run that cannot be read, or a pull request GitHub does not answer for, fails the whole question, so the list is never short without saying so.
- Repeating a `POST` is safe: a project that already decides is left as it is.
- A project whose file cannot be read is refused, because its `review` key could be there.
- No new protocol constant. A machine at `COUNCIL_GATE_SINCE` already obeys all three values. An older coordinator does not serve these routes, so the machine that asks answers 503 and says to update it.

## Consequences

- `decides` gives no right to merge. `autonomy: merge` still needs `review: council` in the file. A merge queue on `auto` merges on a council pass, and the page names a built-in lens with no seat.
- The list costs one read of each project's file on GitHub, each time the dialog opens. It also costs one pull request read for each stopped run, or new attempt without a pull request, that still has an open review-gate finding.

## Code

- `crates/foundryd/src/api/factory/decides.rs`: `what_would_change`, `decide_for`, `out_of_reach`
- `crates/foundryd/src/factory/runs/gating/staying.rs`: `kept_by_review_gate`, `with_its_reviewer`
- `web/src/DecidesDialog.tsx`: `DecidesDialog`
- `web/src/gateParts.tsx`: `GatePicker`
