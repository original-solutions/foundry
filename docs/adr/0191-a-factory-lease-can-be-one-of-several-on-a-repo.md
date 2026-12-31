# 191. A factory lease can be one of several on a repo, and one ref says where its issues come from

Status: accepted, 2026-12-31

## Context

[ADR 0113](0113-the-factory-lease.md) gives a repo one lease, `refs/factory/lease`, so a second Foundry on the repo sees it held and never acts. `docs/specs/plugins.md` § More than one Foundry gives a project on a tracker its own lease, `refs/factory/leases/<connection id>`, and keeps one kind of issue for a repo (PL14) with one more ref, `refs/factory/issues`.

The spec says what each side waits for. It leaves open how a machine knows that a ref has had no renewal for 180 seconds after a restart, why the wait is long enough, what `refs/factory/issues` holds, and what a machine says while it waits. No project uses a tracker's lease yet. Only a GitHub project's look at `refs/factory/issues` and at the leases under `refs/factory/leases/` can be reached.

## Decision

- The ref is a value, `LeaseRef`: `GitHub` or `Tracker(<connection id>)`. Everything ADR 0113 decides holds for both, and one set of tests runs on both.
- A tick lists every ref it needs in its one `ls-remote`. A GitHub project lists its lease, `refs/factory/issues` and `refs/factory/leases/*`. A tracker's project lists its lease, `refs/factory/issues` and `refs/factory/lease`. A repo with no other factory ref therefore costs the calls it did before. Only exact names count, as in ADR 0113.
- `refs/factory/issues` points at a commit with no parent and the empty tree. Its message holds the tracker's address, its scope and a random `made:` line, so a ref that was removed and made again never has the sha it had. An address that carries a login is refused before it is written, since every reader of the repo can read the ref. A message foundryd did not write names no tracker, and nobody joins it.
- A GitHub project that lists `refs/factory/issues` drops its hold and pushes nothing. It does not fetch the commit, since the ref being there is enough. A tracker's project drops its hold when the ref is gone, when it says something else, or when it cannot be read. It reads each sha once.
- Each side watches the other side's refs, and starts only when each has kept one sha for `TAKE_OVER_AFTER`. A GitHub project watches every lease under `refs/factory/leases/`. A tracker's project watches `refs/factory/lease`, and `refs/factory/issues` itself, so it waits a full take-over time even when `refs/factory/lease` is not there. A GitHub project that read the repo just before the ref was made may still land its push, and this wait covers it.
- A push gives a GitHub project a hold only when it landed within `TAKE_OVER_AFTER` of the read that did not list `refs/factory/issues`. A push that lands later is dropped, and the next tick reads again. Every push that gives a hold has therefore landed by the time a tracker's project has watched the ref for a full take-over time, and that project sees the lease it moved.
- A tracker's project reads the refs again after its push, and holds the lease only when `refs/factory/issues` is still there with the sha it read. One that was joining while a person removed the ref finds it gone and does not act.
- A lease commit pushed while other refs were watched and settled has a `settled:` line, a digest of their names and shas. A machine that reads its own ref with that digest, and finds the same refs, does not wait again. A restart then renews at once, and a standby says who holds the lease. A commit pushed with no other ref there has no such line and is the commit ADR 0113 describes.
- Ages are counted from when the machine first listed a sha, on its own clock, and compared with the time the listing began. No commit's date is read, so two machines' clocks are never compared.
- Joining and removing `refs/factory/issues` are `IssuesRef`. A join pushes only when the ref is not there. When the remote refuses the push, the ref is read again and compared, so two machines that join the same tracker at once both succeed. A removal expects the sha it listed.
- A removal is refused while a lease under `refs/factory/leases/` is fresh, and names each. An `IssuesRef` that has not seen a lease before counts it as fresh, so its first call on a repo with any lease is refused, and the caller keeps the `IssuesRef` between calls for the wait to run out. A lease that is renewed between the listing and the delete does not stop the removal. No two sides act then either: the tracker's project finds the ref gone after its push, and the GitHub project waits for that lease.
- What stops a project is an `Unknown` state, which a pass shows as its idle reason, and each reason names the ref it is about. A tracker's lease adds its ref to the reasons ADR 0113 fixes, and the reasons for `refs/factory/lease` are unchanged. A push a repo's rules refuse is reported as a push of that ref that could not be made, as before.
- A Foundry from before this change reads neither ref. Moving a repo to a tracker means turning its factory off in every such Foundry.

## Code

- `crates/foundryd/src/factory/lease.rs`: `REF`, `LEASES`, `ISSUES_REF`, `TAKE_OVER_AFTER`, `LeaseRef`, `Others`, `Bar`, `fn on_tracker`, `fn observe`, `fn may_hold`
- `crates/foundryd/src/factory/lease/issues.rs`: `TrackerIssues`, `IssuesRef`, `Joined`, `Removed`, `fn join`, `fn remove`
- `crates/foundryd/src/factory/lease/repo.rs`: `Repo`, `Listing`, `Pushed`
