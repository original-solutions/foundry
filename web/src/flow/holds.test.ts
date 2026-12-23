import { describe, expect, it } from "vitest";
import type { Project } from "../api";
import { heldUp, liveRun, waitingIssue } from "../test-fixtures";
import { type Hold, holdsOf, waitsFor } from "./holds";
import type { Column, FlowBoard, FlowCard } from "./place";

const projects: Project[] = [
  { id: "p1", name: "demo", repo: "https://github.com/o/r" },
  { id: "p2", name: "tools", repo: "https://github.com/o/t" },
];

const base = (extra: Partial<FlowCard>): FlowCard => ({ key: "k", kind: "ready", column: "next", project: "p1", title: "", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });

type By = number | { repo: string; number: number };

function ready(issue: number, by: By[] = [], extra: Partial<FlowCard> = {}, entry: Parameters<typeof waitingIssue>[0] = {}): FlowCard {
  const project = extra.project ?? "p1";
  return base({ key: `${project}#${issue}`, issue, title: `issue ${issue}`, blocked: by.length > 0, ready: waitingIssue({ issue, title: `issue ${issue}`, blocked_by: by.map((b) => (typeof b === "number" ? { number: b } : b)), ...entry }), ...extra });
}

const run = (issue: number, column: Column, extra: Partial<FlowCard> = {}): FlowCard => base({ key: `run ${issue}`, kind: "run", column, issue, title: `run ${issue}`, run: column === "need" ? { item: heldUp(), held: "stuck" } : { item: liveRun({ run: `o__r__${issue}__1` }) }, ...extra });

const boardOf = (cards: FlowCard[]): FlowBoard => {
  const columns: FlowBoard["columns"] = { need: [], next: [], building: [], gate: [], merge: [] };
  for (const card of cards) columns[card.column].push(card);
  return { columns, offBoard: [] };
};

const holds = (cards: FlowCard[]) => holdsOf(cards.filter((c) => c.blocked && c.ready?.postponed !== true), boardOf(cards), projects);
const behind = (hold: Hold) => hold.behind.map((b) => [b.card.issue, b.depth]);

describe("what holds work back", () => {
  it("counts the whole chain behind an issue, not only the issues that name it", () => {
    const { holds: [hold], loop } = holds([ready(1), ready(2, [1]), ready(3, [2]), ready(4, [3])]);
    expect(hold).toMatchObject({ number: 1, atOnce: 1 });
    expect(behind(hold)).toEqual([[2, 1], [3, 2], [4, 3]]);
    expect(loop).toEqual([]);
  });

  it("draws an issue that waits on two links of one chain once, under the later link", () => {
    const { holds: [hold] } = holds([ready(1), ready(5, [1, 3]), ready(3, [1]), ready(4, [1])]);
    expect(behind(hold)).toEqual([[3, 1], [5, 2], [4, 1]]);
    expect(hold.atOnce).toBe(2);
  });

  it("lists an issue that waits on two separate things under both, and names the other", () => {
    const { holds: both } = holds([ready(1), run(2, "building"), ready(3, [1, 2])]);
    expect(both.map((h) => [h.number, h.atOnce, h.behind[0].also])).toEqual([
      [2, 0, ["#1"]],
      [1, 0, ["#2"]],
    ]);
  });

  it("sorts what a person can move first, then what is under way, the queue, and what has no card, each with the most held back first", () => {
    const cards = [ready(10), run(20, "building"), run(21, "gate"), run(30, "need"), run(31, "merge"), ready(40, [], {}, { postponed: true })];
    const waiting = [ready(101, [10]), ready(102, [20]), ready(103, [21]), ready(104, [21]), ready(105, [30]), ready(106, [31]), ready(107, [31]), ready(108, [40]), ready(109, [99])];
    expect(holds([...cards, ...waiting]).holds.map((h) => [h.where, h.number])).toEqual([
      ["yours", 31],
      ["yours", 30],
      ["yours", 40],
      ["underway", 21],
      ["underway", 20],
      ["queue", 10],
      ["off", 99],
    ]);
  });

  it("gives a queued blocker its place among the entries that can start", () => {
    const { holds: [hold] } = holds([ready(1), ready(2), ready(3, [2])]);
    expect(hold.place).toBe(2);
  });

  it("finds a blocker of another project on the fleet, and links one that is not", () => {
    const other = run(7, "need", { project: "p2" });
    const { holds: both } = holds([other, ready(1, [{ repo: "O/T", number: 7 }]), ready(2, [{ repo: "x/y", number: 8 }])]);
    expect(both[0]).toMatchObject({ project: "p2", number: 7, id: "#7", card: other });
    expect(both[1]).toMatchObject({ id: "x/y#8", url: "https://github.com/x/y/issues/8", where: "off" });
    expect(both[1].project).toBeUndefined();
  });

  it("keeps the same issue number in two projects apart", () => {
    expect(holds([ready(1, [4]), ready(1, [4], { project: "p2" })]).holds.map((h) => [h.project, h.behind.length])).toEqual([["p1", 1], ["p2", 1]]);
  });

  it("sets apart issues that wait on each other, and what waits behind them", () => {
    const { holds: rest, loop } = holds([ready(1), ready(2, [3]), ready(3, [2]), ready(4, [3, 1]), ready(5, [1])]);
    expect(loop.map((b) => [b.card.issue, b.also])).toEqual([[2, ["#3"]], [3, ["#2"]], [4, ["#3", "#1"]]]);
    expect(rest.map((h) => [h.number, behind(h)])).toEqual([[1, [[5, 1]]]]);
  });
});

describe("a blocked issue with no blocker named", () => {
  it("is kept apart, so it is still listed", () => {
    expect(holds([{ ...ready(1), blocked: true }]).other.map((b) => b.card.issue)).toEqual([1]);
  });
});

describe("what the ready issues wait for", () => {
  it("counts the entries that can start by the reason the daemon gives, most first", () => {
    const cards = [ready(1, [], {}, { reason: "no run slot is free" }), ready(2, [], {}, { reason: "the pool is low" }), ready(3, [], {}, { reason: "the pool is low" }), ready(4, [1], {}, { reason: "blocked by #1" }), ready(5, [], {}, { reason: "labelled postponed", postponed: true })];
    expect(waitsFor(cards)).toEqual([
      { reason: "the pool is low", count: 2 },
      { reason: "no run slot is free", count: 1 },
    ]);
  });
});
