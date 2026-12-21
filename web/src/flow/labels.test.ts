import { describe, expect, it } from "vitest";
import type { FactoryStatus, FactoryWaiting } from "../api";
import { labelled } from "./labels";

const issue = (number: number, extra: Partial<FactoryWaiting> = {}): FactoryWaiting => ({ issue: number, title: `issue ${number}`, reason: "ready", run: null, ...extra });

function statusOf(project: string, ready: FactoryWaiting[]): FactoryStatus {
  return { project, pass: 1, holds: true, generation: 1, not_holding: null, idle: null, owner_ignored: false, ready, feedback_waiting: [], runs: [], held_up: [], gate_infra: [], finished: [], foreign: [], credential: null };
}

const order = (status: FactoryStatus | undefined) => status?.ready.map((entry) => `${entry.issue}${entry.high_priority ? "!" : ""}${entry.postponed ? "~" : ""}`);

describe("labelled", () => {
  it("returns the statuses it was given when nothing is pending", () => {
    const statuses = { p1: statusOf("p1", [issue(1)]) };
    expect(labelled(statuses, [])).toBe(statuses);
    expect(labelled(undefined, [{ project: "p1", issue: 1, change: { priority: "high" } }])).toBeUndefined();
  });

  it("orders a project's entries as the pass does: high first, then by number", () => {
    const statuses = { p1: statusOf("p1", [issue(7, { high_priority: true }), issue(2), issue(4), issue(9)]) };
    const shown = labelled(statuses, [
      { project: "p1", issue: 9, change: { priority: "high" } },
      { project: "p1", issue: 7, change: { priority: "normal" } },
    ]);
    expect(order(shown?.p1)).toEqual(["9!", "2", "4", "7"]);
  });

  it("marks a postponed or released entry without moving it in its project's list", () => {
    const statuses = { p1: statusOf("p1", [issue(1), issue(2, { postponed: true })]) };
    const shown = labelled(statuses, [
      { project: "p1", issue: 1, change: { postponed: true } },
      { project: "p1", issue: 2, change: { postponed: false } },
    ]);
    expect(order(shown?.p1)).toEqual(["1~", "2"]);
  });

  it("leaves other projects and unknown issues alone", () => {
    const other = statusOf("p2", [issue(5), issue(3)]);
    const statuses = { p1: statusOf("p1", [issue(1)]), p2: other };
    const shown = labelled(statuses, [{ project: "p1", issue: 8, change: { priority: "high" } }]);
    expect(shown?.p2).toBe(other);
    expect(order(shown?.p1)).toEqual(["1"]);
  });

  it("applies the later of two asks for one issue", () => {
    const statuses = { p1: statusOf("p1", [issue(1), issue(2)]) };
    const shown = labelled(statuses, [
      { project: "p1", issue: 2, change: { priority: "high", postponed: true } },
      { project: "p1", issue: 2, change: { priority: "normal" } },
    ]);
    expect(order(shown?.p1)).toEqual(["1", "2~"]);
  });
});
