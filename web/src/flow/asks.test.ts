import { describe, expect, it } from "vitest";
import type { HeldUp, Project, SessionState } from "../api";
import type { AttentionItem } from "../attention/attention";
import { heldUp, waitingIssue } from "../test-fixtures";
import { answerAt, askWord, heldBackBy, stepFrom, todosOf } from "./asks";
import { type FlowCard, type FlowTerminal, waitedSince } from "./place";

const projects: Project[] = [
  { id: "p1", name: "shop", repo: "https://github.com/o/r" },
  { id: "p2", name: "docs", repo: "https://github.com/o/docs" },
];

const item = (extra: Partial<AttentionItem> = {}): AttentionItem => ({ id: "i1", kind: "run_stuck", project: null, machine: "m1", machine_name: "studio", what: "stuck: why", todo: "Fix the cause", terminal: null, issue_url: null, pr_url: null, retryable: false, ...extra });

const session = (state: SessionState, since?: number): FlowTerminal => ({ kind: "session", terminal: "t1", session: "s1", state, workspace: "w1", ...(since !== undefined && { since }) });

const card = (extra: Partial<FlowCard> = {}): FlowCard => ({ key: "k", kind: "run", column: "need", title: "", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });

const held = (extra: Partial<HeldUp> = {}, more: Partial<FlowCard> = {}) => {
  const run = heldUp({ run: "o__r__7__1", ...extra });
  return card({ project: "p1", issue: 7, run: { item: run, held: run.kind }, ...more });
};

const next = (issue: number, blockers: { number: number; repo?: string }[], project = "p1") => card({ key: `${project}#${issue}`, kind: "ready", column: "next", project, issue, blocked: true, ready: waitingIssue({ issue, blocked_by: blockers }) });

describe("the issues a card holds back", () => {
  it("are the Up next entries that name its issue, by number alone, by its own repo or by its repo from another project", () => {
    const list = [next(8, [{ number: 7 }]), next(9, [{ number: 7, repo: "O/R" }]), next(10, [{ number: 70 }]), next(3, [{ number: 7, repo: "o/r" }], "p2"), next(4, [{ number: 7 }], "p2")];
    expect(heldBackBy(held(), list, projects).map((c) => c.key)).toEqual(["p1#8", "p1#9", "p2#3"]);
  });

  it("are none for a card with no issue", () => {
    expect(heldBackBy(card({ project: "p1" }), [next(8, [{ number: 7 }])], projects)).toEqual([]);
  });
});

describe("how long a card has waited", () => {
  it("is from when the run was held, or from the oldest session that waits, whichever is older", () => {
    expect(waitedSince(held({ held_since: 500 }))).toBe(500);
    expect(waitedSince(held({ held_since: 500 }, { terminals: [session("waiting_for_you", 300)] }))).toBe(300);
    expect(waitedSince(card({ terminals: [session("idle", 100)] }))).toBeUndefined();
  });
});

describe("the word for what a card is", () => {
  it("is the held run's kind, then its lead session's state, then what an alert is about", () => {
    expect(askWord(held({ kind: "stuck" }, { lead: session("idle") }))).toEqual({ text: "Stuck", tone: "err" });
    expect(askWord(held({ kind: "needs_info" }))).toEqual({ text: "Needs info", tone: "warn" });
    expect(askWord(card({ kind: "manual", lead: session("waiting_for_you") }))).toEqual({ text: "Waiting for you", tone: "warn" });
    expect(askWord(card({ kind: "manual", lead: session("failed") }))).toEqual({ text: "Failed", tone: "err" });
    expect(askWord(card({ kind: "manual", lead: session("idle") }))).toEqual({ text: "Idle", tone: undefined });
    expect(askWord(card({ kind: "alert", items: [item({ kind: "machine_offline" })] }))).toEqual({ text: "Machine", tone: "err" });
  });
});

describe("what to do", () => {
  it("is each item's own words, once each", () => {
    expect(todosOf(card({ items: [item(), item({ id: "i2", todo: "Hand it back" }), item({ id: "i3" })] }))).toEqual(["Fix the cause", "Hand it back"]);
  });

  it("says why a stopped workspace is here, which no item does", () => {
    expect(todosOf(card({ kind: "manual", lead: session("idle") }))).toEqual(["Nothing runs here, and no pull request is ready for review."]);
    expect(todosOf(card({ kind: "manual", lead: session("waiting_for_you") }))).toEqual([]);
  });

  it("says a stopped factory workspace's pull request is still open", () => {
    expect(todosOf(card({ kind: "manual", lead: session("idle"), unlistedPrOpen: true }))).toEqual(["No run lists this factory workspace; its pull request is still open."]);
    expect(todosOf(card({ kind: "manual", lead: session("waiting_for_you"), unlistedPrOpen: true }))).toEqual([]);
  });
});

describe("where a held run is answered", () => {
  it("is its issue, which a run Retry can send on does not need", () => {
    const url = "https://github.com/o/r/issues/7";
    expect(answerAt(held({ kind: "needs_info" }, { issueUrl: url }))).toEqual({ issue: 7, url, words: "Answer on #7" });
    expect(answerAt(held({ kind: "stuck" }, { issueUrl: url }))).toEqual({ issue: 7, url, words: "Open #7" });
    expect(answerAt(held({ kind: "stuck" }, { issueUrl: url, items: [item({ retryable: true })] }))).toBeUndefined();
    expect(answerAt(card({ issue: 7, issueUrl: url }))).toBeUndefined();
  });
});

describe("stepping", () => {
  const need = ["a", "b", "c"].map((key) => card({ key }));

  it("goes one card along and stops at both ends", () => {
    expect(stepFrom(need, "a", 0, 1)?.key).toBe("b");
    expect(stepFrom(need, "b", 1, -1)?.key).toBe("a");
    expect(stepFrom(need, "c", 2, 1)).toBeUndefined();
    expect(stepFrom(need, "a", 0, -1)).toBeUndefined();
  });

  it("goes on from the place of a card that has left, and back to the last when that was the end", () => {
    expect(stepFrom(need, "gone", 1, 1)?.key).toBe("b");
    expect(stepFrom(need, "gone", 1, -1)?.key).toBe("a");
    expect(stepFrom(need, "gone", 3, 1)?.key).toBe("c");
    expect(stepFrom([], "gone", 0, 1)).toBeUndefined();
  });
});
