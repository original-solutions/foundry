import { describe, expect, it } from "vitest";
import type { MachineView } from "../fleet";
import { heldUp, liveRun, ME, OTHER, settings } from "../test-fixtures";
import { reachIn, strandedOn } from "./reach";
import type { Column, FlowBoard, FlowCard } from "./place";

const machine = (id: string, status: MachineView["status"]): MachineView => ({ id, name: id, listed: true, status, sample: null, workspaces: [] });
const machines = [machine(ME, "online"), machine(OTHER, "offline"), machine("m3", "unknown"), machine("m4", "unknown")];
const contact = { awaited: { machines: ["m3"], projects: [] }, since: { [OTHER]: 5000 } };
const reachOf = reachIn(machines, contact);

const card = (column: Column, extra: Partial<FlowCard> = {}): FlowCard => ({ key: "k", kind: "run", column, project: settings().projects[0].id, title: "t", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });
const on = (column: Column, run: Parameters<typeof liveRun>[0], extra: Partial<FlowCard> = {}) => card(column, { run: { item: liveRun(run) }, ...extra });

describe("reachIn", () => {
  it("says a building run's machine is offline, and since when", () => {
    expect(reachOf(on("building", { machine: OTHER }))).toEqual({ machine: OTHER, offline: true, since: 5000 });
  });

  it("says nothing of a machine in reach, one it knows nothing about, or one off the fleet", () => {
    expect(reachOf(on("building", { machine: ME }))).toBeUndefined();
    expect(reachOf(on("building", { machine: "m4" }))).toBeUndefined();
    expect(reachOf(on("building", { machine: "nowhere" }))).toBeUndefined();
  });

  it("tells a machine the daemon waits to hear from again from an offline one", () => {
    expect(reachOf(on("building", { machine: "m3" }))).toEqual({ machine: "m3", offline: false });
  });

  it("goes by the gate's machine at the gate, since the build is over", () => {
    expect(reachOf(on("gate", { machine: OTHER, gate_machine: ME }))).toBeUndefined();
    expect(reachOf(on("gate", { machine: ME, gate_machine: OTHER }))?.machine).toBe(OTHER);
    expect(reachOf(on("gate", { machine: OTHER }))?.machine).toBe(OTHER);
  });

  it("goes by the workspace's machine for a card you made and a held run", () => {
    const workspaces = [{ workspace: {} as never, machine: machines[1] }];
    expect(reachOf(card("need", { kind: "manual", workspaces }))?.machine).toBe(OTHER);
    expect(reachOf(card("need", { run: { item: heldUp(), held: "stuck" }, workspaces }))?.machine).toBe(OTHER);
  });

  it("leaves out what no longer depends on the machine, and a run on Vims", () => {
    expect(reachOf(on("merge", { machine: OTHER }))).toBeUndefined();
    expect(reachOf(card("next", { kind: "ready" }))).toBeUndefined();
    expect(reachOf(on("building", { machine: OTHER, host: { kind: "vims", workspace: "v", unreachable: false } }))).toBeUndefined();
  });
});

describe("strandedOn", () => {
  it("lists the runs a machine took with it, in the board's order, at the build or at the gate", () => {
    const lost = on("building", { machine: OTHER }, { key: "a" });
    const gate = on("gate", { machine: OTHER }, { key: "b" });
    const board: FlowBoard = { columns: { need: [], next: [], building: [on("building", { machine: ME }), lost], gate: [gate], merge: [] }, offBoard: [] };
    expect(strandedOn(OTHER, board, reachOf).map((c) => c.key)).toEqual(["a", "b"]);
    expect(strandedOn(ME, board, reachOf)).toEqual([]);
  });
});
