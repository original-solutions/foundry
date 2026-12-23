import { describe, expect, it } from "vitest";
import type { Changes, FileChange, Project, PullRequest, Shipping } from "../api";
import type { MachineView, WorkspaceView } from "../fleet";
import { liveRun, waitingIssue } from "../test-fixtures";
import { buildAt, type Facts, factsOf, filesOf, overlapsOf, unlockedBy, verdictOf } from "./mergeFacts";
import type { FlowCard } from "./place";

const projects: Project[] = [
  { id: "p1", name: "demo", repo: "https://github.com/o/r" },
  { id: "p2", name: "tools", repo: "https://github.com/o/t" },
];

const machine: MachineView = { id: "m1", name: "rack-1", listed: true, status: "online", sample: null, workspaces: [] };
const place = (id: string, name: string, on: MachineView = machine) => ({ workspace: { id, name, branch: name, base: "main", project: "demo", projectId: "p1", sessions: [], shells: [] } satisfies WorkspaceView, machine: on });

const base = (extra: Partial<FlowCard>): FlowCard => ({ key: "k", kind: "run", column: "merge", project: "p1", issue: 1, title: "", run: { item: liveRun({ step: "pr-open" }) }, workspaces: [place("w1", "fac/1-1")], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });
const queued = (issue: number, by: { repo?: string; number: number }[], extra: Partial<FlowCard> = {}, postponed = false): FlowCard =>
  base({ key: `p1#${issue}`, kind: "ready", column: "next", issue, run: undefined, workspaces: [], blocked: by.length > 0, ready: waitingIssue({ issue, blocked_by: by, ...(postponed && { postponed }) }), ...extra });

const file = (path: string, added: number | null = 1, removed: number | null = 0, extra: Partial<FileChange> = {}): FileChange => ({ path, from: null, status: "modified", added, removed, uncommitted: false, patch: null, ...extra });
const changes = (files: FileChange[]): Changes => ({ base: "main", commits: [], files });
const pr = (extra: Partial<PullRequest> = {}): PullRequest => ({ number: 7, title: "", url: "https://github.com/o/r/pull/7", state: "open", draft: false, checks: "passing", review: "none", ...extra });
const shipping = (extra: Partial<Shipping> = {}): Shipping => ({ branch: "fac/1-1", pushed: true, unpushed: 0, pr: pr(), unreachable: false, ...extra });

const facts = (extra: Partial<Facts> = {}) => factsOf({ card: base({}), shipping: shipping(), changes: changes([file("src/a.ts"), file("src/a.test.ts")]), overlaps: [], ...extra });
const said = (extra: Partial<Facts> = {}) => facts(extra).map((f) => [f.tone, f.text]);

describe("what to know before a merge", () => {
  it("reads as nothing in the way when the gate passed, the checks pass and a test changed", () => {
    expect(said()).toEqual([
      ["ok", "The gate passed"],
      ["ok", "GitHub's checks pass"],
    ]);
    expect(verdictOf(facts())).toEqual({ tone: "ok", text: "Nothing here stands in the way" });
  });

  it("puts what speaks against it first, the worst before the rest, and counts it", () => {
    const card = base({ run: { item: liveRun({ step: "pr-open", conflict: true, gate_retries_used: 1 }) }, feedbackWaiting: true });
    const all = facts({ card, shipping: shipping({ unpushed: 2, pr: pr({ checks: "failing", review: "changes_requested" }) }) });
    expect(all.map((f) => [f.tone, f.text])).toEqual([
      ["err", "It conflicts with main"],
      ["err", "GitHub's checks are failing"],
      ["warn", "Comments on the pull request still wait for a feedback round"],
      ["warn", "A reviewer asked for changes"],
      ["warn", "2 commits in the workspace are not pushed, so the merge leaves them out"],
      ["ok", "The gate passed on attempt 2"],
    ]);
    expect(verdictOf(all)).toEqual({ tone: "err", text: "5 things to look at first" });
  });

  it("counts an attempt the review sent back, which spends no gate retry", () => {
    expect(said({ card: base({ run: { item: liveRun({ step: "pr-open", gate_attempt: 2 }) } }) })).toContainEqual(["ok", "The gate passed on attempt 2"]);
    expect(said({ card: base({ run: { item: liveRun({ step: "pr-open", gate_attempt: 1 }) } }) })).toContainEqual(["ok", "The gate passed"]);
  });

  it.each([
    [{ checks: "pending" }, "warn", "GitHub's checks are still running"],
    [{ checks: "none" }, "quiet", "The pull request has no GitHub checks"],
    [{ review: "required" }, "warn", "GitHub asks for a review first"],
    [{ review: "approved" }, "ok", "A reviewer approved it"],
  ] as [Partial<PullRequest>, string, string][])("says what GitHub reports: %o", (extra, tone, text) => {
    expect(said({ shipping: shipping({ pr: pr(extra) }) })).toContainEqual([tone, text]);
  });

  it.each([
    [{ state: "closed" }, "err", "The pull request is closed"],
    [{ state: "merged" }, "warn", "The pull request is merged already"],
    [{ draft: true }, "warn", "The pull request is a draft"],
  ] as [Partial<PullRequest>, "err" | "warn", string][])("never calls a pull request that is not open for review clear to merge: %o", (extra, tone, text) => {
    const all = facts({ shipping: shipping({ pr: pr(extra) }) });
    expect(all[0]).toEqual({ tone, text });
    expect(verdictOf(all)).toEqual({ tone, text: "1 thing to look at first" });
  });

  it("says which files the merge leaves out because they are not committed", () => {
    expect(said({ changes: changes([file("a.test.ts", 1, 0, { uncommitted: true })]) })).toContainEqual(["warn", "1 file in the workspace has changes that are not committed, so the merge leaves them out"]);
  });

  it("names the pull requests that change the same files", () => {
    expect(said({ overlaps: [{ path: "src/a.ts", cards: [base({ key: "b", prUrl: "https://github.com/o/r/pull/9" })] }] })).toContainEqual(["warn", "PR #9 changes a.ts too, so the one that merges second may conflict"]);
    const two = [base({ key: "b", prUrl: "https://github.com/o/r/pull/9" }), base({ key: "c", prUrl: "https://github.com/o/r/pull/8" })];
    expect(said({ overlaps: [{ path: "a.ts", cards: two }, { path: "b.ts", cards: [two[0]] }] })).toContainEqual(["warn", "PR #9 and PR #8 change 2 of the same files, so the one that merges second may conflict"]);
  });

  it("says so when no test file changed, without counting it against the merge", () => {
    const all = facts({ changes: changes([file("src/a.ts"), file("docs/latest.md")]) });
    expect(all.map((f) => [f.tone, f.text])).toContainEqual(["quiet", "No file named as a test changed"]);
    expect(verdictOf(all).tone).toBe("ok");
    for (const path of ["tests/a.rs", "src/a.spec.ts", "src/__tests__/a.ts", "a_test.go"]) expect(said({ changes: changes([file(path)]) }).flat()).not.toContain("No file named as a test changed");
  });

  it("never calls a merge clear while a read is out, or after one failed", () => {
    expect(verdictOf(facts({ shipping: "reading" }))).toEqual({ tone: "wait", text: "Reading the pull request…" });
    expect(said({ shipping: "reading" })).toContainEqual(["wait", "Reading GitHub's checks…"]);
    const failed = facts({ changes: { failed: "Could not read the changes: git is locked" } });
    expect(failed.map((f) => [f.tone, f.text])).toContainEqual(["unknown", "Could not read the changes: git is locked"]);
    expect(verdictOf(failed)).toEqual({ tone: "unknown", text: "Not everything could be checked" });
    expect(said({ shipping: shipping({ pr: null, unreachable: true }) })).toContainEqual(["unknown", "GitHub could not be reached for the checks"]);
    expect(verdictOf(facts({ shipping: shipping({ pr: null }) })).tone).toBe("unknown");
  });

  it("never calls a merge clear while other pull requests are not compared", () => {
    expect(verdictOf(facts({ comparing: true })).tone).toBe("wait");
    const all = facts({ unread: [base({ key: "b", prUrl: "https://github.com/o/r/pull/9" }), base({ key: "c", prUrl: "https://github.com/o/r/pull/8" })] });
    expect(all[0]).toEqual({ tone: "unknown", text: "The files of PR #9 and PR #8 could not be read, so they are not compared" });
    expect(verdictOf(all).tone).toBe("unknown");
  });

  it("says once why nothing could be read when the workspace is out of reach", () => {
    const all = facts({ shipping: undefined, changes: undefined, away: "rack-1 is offline, so its checks and files cannot be read here" });
    expect(all.map((f) => [f.tone, f.text])).toEqual([
      ["unknown", "rack-1 is offline, so its checks and files cannot be read here"],
      ["ok", "The gate passed"],
    ]);
  });
});

describe("where a run's pull request is read", () => {
  it("reads the build workspace, not its gate's", () => {
    expect(buildAt(base({ workspaces: [place("g", "fac/1-1-g1"), place("w", "fac/1-1")] }))).toEqual({ workspace: "w" });
  });

  it("says why when there is none, or its machine is offline, or Vims has it", () => {
    expect(buildAt(base({ workspaces: [] }))).toEqual({ away: "Its workspace is gone, so its checks and files show only on GitHub" });
    expect(buildAt(base({ workspaces: [place("w", "fac/1-1", { ...machine, status: "offline" })] }))).toEqual({ away: "rack-1 is offline, so its checks and files cannot be read here" });
    expect(buildAt(base({ workspaces: [place("w", "fac/1-1", { ...machine, status: "unknown" })] }))).toEqual({ away: "Waiting to hear from rack-1 again, so its checks and files cannot be read yet" });
    const relay = base({ terminals: [{ kind: "session", terminal: "t", session: "s", state: "idle", workspace: "w1", relay: true }] });
    expect(buildAt(relay)).toEqual({ away: "Its workspace is on Vims, so its checks and files show only on GitHub" });
  });
});

describe("the files a merge brings", () => {
  it("lists the largest first and says how many are left", () => {
    const { shown, more } = filesOf([file("a", 1), file("b", 5, 4), file("bin", null, null), file("c", 2), file("d", 3), file("e", 4), file("f", 6)]);
    expect(shown.map((f) => f.path)).toEqual(["b", "f", "e", "d", "c"]);
    expect(more).toBe(2);
  });

  it("does not fold away a single file", () => {
    expect(filesOf(["a", "b", "c", "d", "e", "f"].map((p) => file(p)))).toMatchObject({ more: 0 });
  });

  it("finds the files another pull request changes too, a renamed one by its old name", () => {
    const [b, c] = [base({ key: "b" }), base({ key: "c" })];
    const mine = [file("src/a.ts"), file("src/new.ts", 1, 0, { from: "src/old.ts", status: "renamed" }), file("src/own.ts")];
    const found = overlapsOf(mine, [
      { card: b, files: [file("src/a.ts"), file("src/old.ts")] },
      { card: c, files: [file("src/a.ts")] },
    ]);
    expect(found.map((o) => [o.path, o.cards.map((one) => one.key)])).toEqual([
      ["src/a.ts", ["b", "c"]],
      ["src/new.ts", ["b"]],
    ]);
  });
});

describe("what a merge unlocks", () => {
  it("lists the queued issues that wait on it, the ones that can start first, and names what else the others wait on", () => {
    const next = [queued(5, [{ number: 1 }, { number: 9 }]), queued(6, [{ number: 1 }]), queued(7, [{ number: 8 }]), queued(8, [{ repo: "o/r", number: 1 }]), queued(9, [{ number: 1 }], {}, true)];
    expect(unlockedBy(base({}), next, projects).map((u) => [u.card.issue, u.also])).toEqual([
      [6, []],
      [8, []],
      [5, ["#9"]],
    ]);
  });

  it("finds an issue in another project that waits on it", () => {
    expect(unlockedBy(base({}), [queued(3, [{ repo: "o/r", number: 1 }], { project: "p2" })], projects)).toHaveLength(1);
  });
});
