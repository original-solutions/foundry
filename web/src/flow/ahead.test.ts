import { describe, expect, it } from "vitest";
import type { FactoryStatus, LiveRun } from "../api";
import { NO_RUN_SLOT } from "../generated/limits";
import { factoryStatus, liveRun, waitingIssue } from "../test-fixtures";
import { about, aheadOf } from "./ahead";
import type { Column, FlowBoard, FlowCard } from "./place";

const MIN = 60_000;
const NOW = 1_000 * MIN;

const card = (issue: number, column: Column, age: number | undefined, run: Partial<LiveRun> = {}, extra: Partial<FlowCard> = {}): FlowCard => {
  const item = liveRun({ run: `o__r__${issue}__1`, title: `issue ${issue}`, holds_slot: column === "building", ...(age !== undefined && { claimed_at: NOW - age * MIN }), ...run });
  return { key: item.run, kind: "run", column, project: "p1", issue, title: item.title, run: { item }, workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra };
};

const queued = (issue: number, reason: string = NO_RUN_SLOT, extra: Partial<FlowCard> = {}): FlowCard => ({
  key: `p1#${issue}`, kind: "ready", column: "next", project: "p1", issue, title: `issue ${issue}`, ready: waitingIssue({ issue, title: `issue ${issue}`, reason }), workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra,
});

const board = (...cards: FlowCard[]): FlowBoard => {
  const columns: FlowBoard["columns"] = { need: [], next: [], building: [], gate: [], merge: [] };
  for (const one of cards) columns[one.column].push(one);
  return { columns, offBoard: [] };
};

const statuses = (build?: number, ready?: number): Record<string, FactoryStatus> => ({
  p1: { ...factoryStatus("p1", {}).p1, ...(build !== undefined && { typical_build_minutes: build }), ...(ready !== undefined && { typical_ready_minutes: ready }) },
});

const look = (cards: FlowCard[], build?: number, ready?: number, offline: (one: FlowCard) => boolean = () => false) => aheadOf(board(...cards), statuses(build, ready), NOW, offline);

describe("what is likely next", () => {
  it("counts a build from its claim to the project's usual time to a pull request, and on to ready", () => {
    const ahead = look([card(1, "building", 20)], 30, 50);
    expect(ahead.runs.get("o__r__1__1")).toEqual({ build: { usual: 30, left: 10 }, ready: { usual: 50, left: 30 } });
  });

  it("gives a run at the gate only its time to ready", () => {
    const ahead = look([card(1, "gate", 40, { built_at: NOW - 10 * MIN })], 30, 50);
    expect(ahead.runs.get("o__r__1__1")).toEqual({ ready: { usual: 50, left: 10 } });
  });

  it("gives no time to a run past its usual one, and none to ready while the pull request is late", () => {
    const ahead = look([card(1, "building", 35), card(2, "gate", 60, { built_at: NOW - 30 * MIN })], 30, 50);
    expect(ahead.runs.get("o__r__1__1")).toEqual({ build: { usual: 30 } });
    expect(ahead.runs.get("o__r__2__1")).toEqual({ ready: { usual: 50 } });
    expect([...ahead.slots, ...ahead.ready]).toEqual([]);
  });

  it("gives no time to a run that has worked past its project's usual time, which every other surface calls slow", () => {
    const cards = [card(1, "building", 20, { minutes_used: 46 }), card(2, "gate", 40, { minutes_used: 46, built_at: NOW - MIN })];
    const ahead = aheadOf(board(...cards), { p1: { ...statuses(30, 50).p1, typical_minutes: 45 } }, NOW, () => false);
    expect(ahead.runs.get("o__r__1__1")).toEqual({ build: { usual: 30 } });
    expect(ahead.runs.get("o__r__2__1")).toEqual({ ready: { usual: 50 } });
    expect([...ahead.slots, ...ahead.ready]).toEqual([]);
  });

  it("says nothing of a run past its first gate attempt, also when a review sent it back, a dead one, one out of reach, or one with no claim time or no usual time", () => {
    const cards = [card(1, "building", 5, { built_at: NOW - MIN }), card(2, "building", 5, {}, { dead: true }), card(3, "building", 5), card(4, "building", undefined), card(6, "gate", 5, { gate_retries_used: 1, built_at: NOW - MIN }), card(7, "gate", 5, { gate_attempt: 2, built_at: NOW - MIN })];
    expect(look(cards, 30, 50, (one) => one.issue === 3).runs.size).toBe(0);
    expect(look([card(5, "building", 5)]).runs.size).toBe(0);
  });

  it("puts the queue's entries behind the slots in the order both come", () => {
    const ahead = look([card(1, "building", 5), card(2, "building", 20), queued(10), queued(11), queued(12)], 30);
    expect([...ahead.starts]).toEqual([["p1#10", 10], ["p1#11", 25]]);
    expect(ahead.slots.map(({ card: one, left, starts }) => [one.issue, left, starts?.issue])).toEqual([[2, 10, 10], [1, 25, 11]]);
  });

  it("starts nothing that waits for anything but a slot, nor a blocked or a postponed issue", () => {
    const ahead = look([card(1, "building", 20), queued(10, "claims are paused"), queued(11, NO_RUN_SLOT, { blocked: true }), queued(12)], 30);
    expect([...ahead.starts.keys()]).toEqual(["p1#12"]);
  });

  it("does not let a run that holds no slot free one", () => {
    const ahead = look([card(1, "building", 20, { holds_slot: false }), queued(10)], 30, 50);
    expect(ahead.starts.size).toBe(0);
    expect(ahead.slots).toEqual([]);
    expect(ahead.ready).toHaveLength(1);
  });

  it("orders the runs that come to the person, soonest first", () => {
    const ahead = look([card(1, "building", 10), card(2, "gate", 40, { built_at: NOW - MIN })], 30, 50);
    expect(ahead.ready.map(({ card: one, left }) => [one.issue, left])).toEqual([[2, 10], [1, 40]]);
  });
});

describe("a rough time", () => {
  it.each([[0.4, "1m"], [7.2, "8m"], [12, "10m"], [13, "15m"], [58, "1h 00m"], [97, "1h 35m"]])("reads %s minutes as %s", (minutes, text) => expect(about(minutes)).toBe(text));
});
