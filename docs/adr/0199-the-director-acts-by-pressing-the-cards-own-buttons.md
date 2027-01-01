# 199. The Director acts by pressing the card's own buttons

Status: accepted, 2026-12-31.

## Context

A message in the Director thread can ask for work ([director-acts.md](../specs/director-acts.md), DA1 to DA10). The conversation session has no token and no tool that can act, so code does each action. An action must go through the checks a person's press meets, and an action that a stopped coordinator began must not be done a second time.

The checks behind Retry, Resume, Send answer and Stop are in the API's route handlers, which also carry the call to the machine that holds the project's lease.

## Decision

- The acting coordinator posts to its own API over loopback, at the route the card's button uses. No check is copied, and a refusal is shown in the route's words.
- `label` had no route that set a state label, so it gets one: `POST /api/projects/{id}/issues/{issue}/state-label`. It takes `factory:ready` and `factory:proposed`, and refuses while a run of the issue is live and when the issue is closed or not on GitHub.
- `factory:ready` set by the project's own login counts as an approval of the issue's text, and a message to the Director does not show that anyone read that text. So the route sets `factory:ready` only when a recorded approval covers the text as it is now, and refuses when that cannot be told.
- Each action is a record keyed by its reply and its place in the list. It is written as `asked` before the press, and replaced by its result.
- An action found as `asked` was begun by a coordinator that stopped. It is looked at, not pressed: `done` when its effect is there, pressed when the effect is certainly not there, and `unknown` when neither can be shown. The same look follows an answer that was lost, a 500, 502 or 504, and a post GitHub did not answer. There an effect that is not found is `unknown`: it may still arrive, so nothing is pressed again. Answers that were posted before the run failed to resume are `unknown` too, never `refused`: they are public, and the reason says so. The Director's answer to a run's questions names itself in its body, and is carried only to a machine at `DIRECTOR_ACTS_SINCE`: an older one reports a post GitHub did not answer as a failed one. A person's answer still goes to a machine at `RUN_ANSWER_SINCE`.
- A `label` record keeps the issue's label from before the press, so a takeover can tell its own change from a person's.
- The Director never settles a finding. The routes accept a settle line in a message or an answer, because a person may write one, so the check is on the Director's side: an answer of the kind `settle`, or text with a line that would settle a finding, is refused before any press.
- A reply holds its list as parsed. The hand-off, a draft and a person's message are never parsed for one, which is what keeps them from acting.

## Consequences

- A new check on a card's button applies to the Director with no further change.
- One action is done at a time, and the next message waits until the last reply's actions have ended. Two actions are exceptions. A message to a session holds back no other action and, once begun, no other message ([ADR 0211](0211-the-director-s-message-is-typed-once-by-the-session-s-own-machine.md)). While a note to a merge queue waits for its reply, other actions go on ([ADR 0203](0203-a-note-to-the-merge-queue-is-held-on-its-record.md)).
- `unknown` can be shown for an action that was in fact done. A person looks at the run. This is chosen over doing it twice.
- The Director cannot approve an issue. One that no instructor has approved, or whose text changed since, needs a person to add `factory:ready` on GitHub.

## Code

- `crates/foundryd/src/factory/director_thread/acts.rs`: `listed`, `settles`, `Results`, `Acting`, `Cards`
- `crates/foundryd/src/factory/director_thread/press.rs`: `Presses`
- `crates/foundryd/src/api/factory/queue.rs`: `issue_state_label`
- `crates/foundry-proto/src/director_thread.rs`: `DirectorAction`, `DirectorActionState`
