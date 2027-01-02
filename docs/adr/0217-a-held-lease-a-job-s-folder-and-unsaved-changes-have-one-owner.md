# 217. A held lease, a job's folder and unsaved changes have one owner

Status: accepted, 2027-01-02

## Context

Decision [161](0161-a-rule-two-modules-share-has-one-owner.md) and those that follow it, up to [201](0201-a-sign-ins-terminal-is-held-in-its-own-module.md), gave shared rules one owner each. More were still written out in several places:

- Twelve places looked up a repo's lease and then asked whether this machine holds it now.
- Five places found the project whose factory works a repo by comparing repo names.
- An answer to a run and a decision on a Director's draft each worded why nothing was changed: no factory works the repo, this machine does not hold its lease, or it holds no login of it.
- The arbiter's, the Director's and the Release Manager's jobs each made `.factory` ready, kept a result they already had, and removed the files an older job left.
- Eight settings forms each decided which unsaved changes are stale, and each asked before the page is left.
- Two lists each built the handle that reorders them, and two keys that work anywhere on the page each kept their own listener.

## Decision

- `Leases::held_on` gives the project and the lease this machine holds of a repo, or nothing. A caller that names a project compares it with the one returned.
- `watched_on` finds the project whose factory works a repo. A retry in `attention.rs` keeps its own search, because it also finds a project that `watched` leaves out, and words its refusal with `no_project`.
- `acting_on` in `factory/acting.rs` gives the project and the held lease an act on a run needs, or the words that refuse it. `no_login` words the third refusal. The caller asks for the login itself, because an answer checks first that the run still waits for one.
- `cleared_unless_held` readies a job's folder. A council review looks for links before it clears, so it calls `clear_result` itself.
- `useUnsaved` in `web/src/ReviewBar.tsx` lists the stale changes and guards the page. The form says which keys moved. The Council Review Gate page compares its whole list of seats and has no keys, so it calls the same guard, `useLeaveGuard`, itself.
- `ReorderGrip` is the handle, and `usePageKey` in `web/src/shortcut.ts` hears a key that does nothing while a person types.
- `crates/foundryd/tests/module_graph.rs` and the `one-rule-owners` lint fail when one of these copies, as it was spelled before, comes back.

## Code

- `crates/foundryd/src/factory/mod.rs`: `held_on`, `watched_on`, `Holding`
- `crates/foundryd/src/factory/acting.rs`: `acting_on`, `no_project`, `not_worked`, `no_login`
- `crates/foundryd/src/api/session_job.rs`: `cleared_unless_held`, `clear_result`
- `web/src/ReviewBar.tsx`: `useUnsaved`, `useLeaveGuard`
- `web/src/ReorderGrip.tsx`: `ReorderGrip`
- `web/src/shortcut.ts`: `usePageKey`
- `crates/foundryd/tests/module_graph.rs`: `rules_still_copied_after_201`
- `web/eslint/one-rule-owners.js`: `picksStale`
