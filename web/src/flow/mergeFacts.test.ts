import { describe, expect, it } from "vitest";
import type { Project, PullFile, PullRequest, ReadyPull } from "../api";
import { liveRun, waitingIssue } from "../test-fixtures";
import { type Facts, factsOf, filesOf, unlockedBy, verdictOf } from "./mergeFacts";
import type { FlowCard } from "./place";

const projects: Project[] = [
  { id: "p1", name: "demo", repo: "https://github.com/o/r" },
  { id: "p2", name: "tools", repo: "https://github.com/o/t" },
];

const base = (extra: Partial<FlowCard>): FlowCard => ({ key: "k", kind: "run", column: "merge", project: "p1", issue: 1, title: "", run: { item: liveRun({ step: "pr-open" }) }, workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });
const queued = (issue: number, by: { repo?: string; number: number }[], extra: Partial<FlowCard> = {}, postponed = false): FlowCard =>
  base({ key: `p1#${issue}`, kind: "ready", column: "next", issue, run: undefined, workspaces: [], blocked: by.length > 0, ready: waitingIssue({ issue, blocked_by: by, ...(postponed && { postponed }) }), ...extra });

const file = (path: string, added = 1, removed = 0): PullFile => ({ path, added, removed });
const pr = (extra: Partial<PullRequest> = {}): PullRequest => ({ number: 7, title: "", url: "https://github.com/o/r/pull/7", state: "open", draft: false, checks: "passing", review: "none", ...extra });
const pull = (extra: Partial<ReadyPull> = {}): ReadyPull => {
  const files = extra.files ?? [file("src/a.ts"), file("src/a.test.ts")];
  return { gated: true, mergeable: "mergeable", pr: pr(), base: "main", added: 2, removed: 0, changed: files.length, files, ...extra };
};

const facts = (extra: Partial<Facts> = {}) => factsOf({ card: base({}), pull: pull(), ...extra });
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
    const all = facts({ card, pull: pull({ pr: pr({ checks: "failing", review: "changes_requested" }) }) });
    expect(all.map((f) => [f.tone, f.text])).toEqual([
      ["err", "It conflicts with main"],
      ["err", "GitHub's checks are failing"],
      ["warn", "Comments on the pull request still wait for a feedback round"],
      ["warn", "A reviewer asked for changes"],
      ["ok", "The gate passed on attempt 2"],
    ]);
    expect(verdictOf(all)).toEqual({ tone: "err", text: "4 things to look at first" });
  });

  it("takes a conflict from the read as well as from the board, and says it once", () => {
    const board = base({ run: { item: liveRun({ step: "pr-open", conflict: true }) } });
    for (const extra of [{ pull: pull({ mergeable: "conflicting" }) }, { card: board }, { card: board, pull: pull({ mergeable: "unknown" }) }, { card: board, pull: pull({ mergeable: "conflicting" }) }] as Partial<Facts>[]) {
      const all = facts(extra);
      expect(all.filter((f) => f.text.includes("conflicts")).map((f) => [f.tone, f.text])).toEqual([["err", "It conflicts with main"]]);
      expect(verdictOf(all)).toEqual({ tone: "err", text: "1 thing to look at first" });
    }
  });

  it("does not wait for GitHub to work out a conflict on a pull request that is merged or closed", () => {
    for (const state of ["merged", "closed"] as const) expect(said({ pull: pull({ mergeable: "unknown", pr: pr({ state }) }) }).flat().join()).not.toContain("working out");
  });

  it("puts a newest commit the gate did not pass first, in place of the pass", () => {
    const all = facts({ pull: pull({ gated: false }) });
    expect(all[0]).toEqual({ tone: "err", text: "The gate has not passed on the newest commit" });
    expect(all.map((f) => f.text)).not.toContain("The gate passed");
    expect(verdictOf(all)).toEqual({ tone: "err", text: "1 thing to look at first" });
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
    expect(said({ pull: pull({ pr: pr(extra) }) })).toContainEqual([tone, text]);
  });

  it.each([
    [{ state: "closed" }, "err", "The pull request is closed"],
    [{ state: "merged" }, "warn", "The pull request is merged already"],
    [{ draft: true }, "warn", "The pull request is a draft"],
  ] as [Partial<PullRequest>, "err" | "warn", string][])("never calls a pull request that is not open for review clear to merge: %o", (extra, tone, text) => {
    const all = facts({ pull: pull({ pr: pr(extra) }) });
    expect(all[0]).toEqual({ tone, text });
    expect(verdictOf(all)).toEqual({ tone, text: "1 thing to look at first" });
  });

  it("says so when no test file changed, without counting it against the merge", () => {
    const all = facts({ pull: pull({ files: [file("src/a.ts"), file("docs/latest.md")] }) });
    expect(all.map((f) => [f.tone, f.text])).toContainEqual(["quiet", "No file named as a test changed"]);
    expect(verdictOf(all).tone).toBe("ok");
    for (const path of ["tests/a.rs", "src/a.spec.ts", "src/__tests__/a.ts", "a_test.go"]) expect(said({ pull: pull({ files: [file(path)] }) }).flat()).not.toContain("No file named as a test changed");
  });

  it("claims nothing about tests when GitHub listed only some of the files", () => {
    expect(said({ pull: pull({ files: [file("src/a.ts")], changed: 122 }) }).flat()).not.toContain("No file named as a test changed");
    expect(said({ pull: pull({ files: [] }) }).flat()).not.toContain("No file named as a test changed");
  });

  it("never calls a merge clear while the read is out, or after it failed", () => {
    expect(verdictOf(facts({ pull: "reading" }))).toEqual({ tone: "wait", text: "Reading the pull request…" });
    expect(said({ pull: "reading" })).toEqual([
      ["wait", "Reading its checks and files…"],
      ["ok", "The gate passed"],
    ]);
    const failed = facts({ pull: { failed: "Could not read the pull request: gh got no answer." } });
    expect(failed[0]).toEqual({ tone: "unknown", text: "Could not read the pull request: gh got no answer." });
    expect(verdictOf(failed)).toEqual({ tone: "unknown", text: "Not everything could be checked" });
  });
});

describe("the files a merge brings", () => {
  it("lists the largest first and says how many are left", () => {
    const files = [file("a", 1), file("b", 5, 4), file("bin", 0), file("c", 2), file("d", 3), file("e", 4), file("f", 6)];
    const { shown, more } = filesOf({ files, changed: 7 });
    expect(shown.map((f) => f.path)).toEqual(["b", "f", "e", "d", "c"]);
    expect(more).toBe(2);
    expect(filesOf({ files, changed: 122 }).more).toBe(117);
  });

  it("does not fold away a single file", () => {
    expect(filesOf({ files: ["a", "b", "c", "d", "e", "f"].map((p) => file(p)), changed: 6 })).toMatchObject({ more: 0 });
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
