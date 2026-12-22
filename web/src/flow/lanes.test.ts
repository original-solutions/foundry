import { describe, expect, it } from "vitest";
import type { FactoryStatus, LiveRun } from "../api";
import { factoryStatus, liveRun } from "../test-fixtures";
import { closestToLimit, lanesOf, pastUsual, slow } from "./lanes";
import { type Column, type FlowBoard, type FlowCard } from "./place";

const run = (issue: number, extra: Partial<LiveRun> = {}): LiveRun => liveRun({ run: `o__r__${issue}__1`, title: `issue ${issue}`, holds_slot: true, ...extra });

const status = (project: string, runs: LiveRun[], typical?: number): FactoryStatus => ({ ...factoryStatus(project, {})[project], runs, ...(typical !== undefined && { typical_minutes: typical }) });

const card = (item: LiveRun, column: Column, extra: Partial<FlowCard> = {}): FlowCard => ({ key: item.run, kind: "run", column, title: item.title, run: { item }, workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });

const board = (cards: FlowCard[]): FlowBoard => {
  const columns: FlowBoard["columns"] = { need: [], next: [], building: [], gate: [], merge: [] };
  for (const one of cards) columns[one.column].push(one);
  return { columns, offBoard: [] };
};

describe("slot lanes", () => {
  it("holds one lane per run that holds a slot, in the board's order", () => {
    const [a, b, c, idle] = [run(1), run(2), run(3), run(4, { holds_slot: false })];
    const lanes = lanesOf(board([card(b, "building"), card(a, "building"), card(c, "need"), card(idle, "merge")]), { p1: status("p1", [a, b, c, idle]) });
    expect(lanes.map((lane) => lane.issue)).toEqual([3, 2, 1]);
  });

  it("keeps a run the board has no card for, last", () => {
    const [a, b] = [run(1), run(2)];
    const lanes = lanesOf(board([card(b, "building")]), { p1: status("p1", [a, b]) });
    expect(lanes.map((lane) => [lane.issue, lane.card?.key])).toEqual([[2, b.run], [1, undefined]]);
  });

  it("measures a run against its limit, with its project's usual time marked on the way", () => {
    const [lane] = lanesOf(board([]), { p1: status("p1", [run(1, { minutes_used: 45, limits_minutes: 180 })], 60) });
    expect(lane).toMatchObject({ used: 45, usual: 60, share: 0.25, mark: 1 / 3 });
    expect(lane.past).toBeUndefined();
  });

  it("measures a run with no limit against twice the usual time, or its own time when that is longer", () => {
    const [short, long] = lanesOf(board([]), { p1: status("p1", [run(1, { minutes_used: 30 }), run(2, { minutes_used: 240 })], 60) });
    expect(short).toMatchObject({ share: 0.25, mark: 0.5 });
    expect(long).toMatchObject({ share: 1, mark: 0.25 });
  });

  it("draws no mark for a project with no usual time, and no line when there is no limit either", () => {
    const [limited, bare] = lanesOf(board([]), { p1: status("p1", [run(1, { minutes_used: 90, limits_minutes: 180 }), run(2, { minutes_used: 90 })]) });
    expect(limited).toMatchObject({ share: 0.5 });
    expect(limited.mark).toBeUndefined();
    expect(bare.share).toBeUndefined();
  });

  it("says how far a run is past its usual time, and not for one that is just at it", () => {
    expect(pastUsual(60, 60)).toBeUndefined();
    expect(pastUsual(83, 60)).toBe(23);
    expect(pastUsual(83, undefined)).toBeUndefined();
    expect(pastUsual(83, 0)).toBeUndefined();
  });

  it("says how long a building run has to its limit, and not for one at the gate, whose clock stands still", () => {
    const [a, b] = [run(1, { minutes_used: 171, limits_minutes: 180 }), run(2, { minutes_used: 171, limits_minutes: 180 })];
    const lanes = lanesOf(board([card(a, "building"), card(b, "gate")]), { p1: status("p1", [a, b], 75) });
    expect(lanes.map((lane) => lane.left)).toEqual([9, undefined]);
  });

  it("names the slow run closest to its limit, and none while every run is within its usual time", () => {
    const [a, b, c] = [run(1, { minutes_used: 83, limits_minutes: 180 }), run(2, { minutes_used: 171, limits_minutes: 180 }), run(3, { minutes_used: 12, limits_minutes: 20 })];
    const lanes = lanesOf(board([a, b, c].map((one) => card(one, "building"))), { p1: status("p1", [a, b, c], 75) });
    expect(closestToLimit(lanes)?.issue).toBe(2);
    expect(closestToLimit(lanes.filter((lane) => lane.issue === 3))).toBeUndefined();
  });

  it("counts the cards whose run is past its project's usual time", () => {
    const [a, b, c] = [run(1, { minutes_used: 83 }), run(2, { minutes_used: 40 }), run(3, { minutes_used: 200 })];
    const cards = [card(a, "building", { project: "p1" }), card(b, "building", { project: "p1" }), card(c, "building", { project: "p2" })];
    expect(slow(cards, { p1: status("p1", [a, b], 60), p2: status("p2", [c]) })).toBe(1);
  });
});
