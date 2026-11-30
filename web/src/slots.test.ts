import { describe, expect, it } from "vitest";
import type { FactoryStatus, LiveRun } from "./api";
import { slotCounts, slotRows } from "./slots";
import { ME, session } from "./test-fixtures";

const run = (n: number, extra: Partial<LiveRun> = {}): LiveRun => ({
  run: `acme__foundry__${n}__1`,
  title: `run ${n}`,
  step: "building",
  machine: ME,
  gate_retries_used: 0,
  minutes_used: 5,
  workspaces: [],
  sessions: [`s${n}`],
  holds_slot: true,
  holds_gate: false,
  ...extra,
});

const status = (runs: LiveRun[]): FactoryStatus => ({
  project: "p1",
  pass: 1,
  holds: true,
  generation: 1,
  not_holding: null,
  idle: null,
  owner_ignored: false,
  ready: [],
  feedback_waiting: [],
  runs,
  held_up: [],
  gate_infra: [],
  finished: [],
  foreign: [],
});

const rows = (r: LiveRun, records = [session(ME, "s1", "w", "t", "working")], synced = true, onHost = false) =>
  slotRows([{ name: "foundry", status: status([r]), onHost }], records, synced);

describe("slotRows", () => {
  it("marks a run dead whose newest session failed", () => {
    const [row] = rows(run(1), [session(ME, "s1", "w", "t", "failed")]);
    expect(row).toMatchObject({ project: "foundry", session: "s1", state: "failed", dead: true });
  });

  it("marks a run dead whose newest session finished", () => {
    expect(rows(run(1), [session(ME, "s1", "w", "t", "finished")])[0].dead).toBe(true);
  });

  it("marks a run dead whose session has no record once the page is synced", () => {
    const [row] = rows(run(1), [], true);
    expect(row.dead).toBe(true);
    expect(row.state).toBeUndefined();
  });

  it("counts a deleted session record as no record", () => {
    expect(rows(run(1), [session(ME, "s1", "w", "t", "working", { deleted: true })])[0].dead).toBe(true);
  });

  it("does not mark a run whose session has no record before the page is synced", () => {
    expect(rows(run(1), [], false)[0].dead).toBe(false);
  });

  it.each(["working", "idle", "starting", "stuck", "unreachable", "waiting_for_you"] as const)("does not mark a %s session", (state) => {
    expect(rows(run(1), [session(ME, "s1", "w", "t", state)])[0].dead).toBe(false);
  });

  it("never marks a run the factory is relaunching, and says so", () => {
    const [row] = rows(run(1, { relaunching: true }), [session(ME, "s1", "w", "t", "failed")]);
    expect(row).toMatchObject({ state: "failed", relaunching: true, dead: false });
    expect(rows(run(1, { relaunching: true }), [], true)[0].dead).toBe(false);
    expect(rows(run(1), [session(ME, "s1", "w", "t", "failed")])[0]).toMatchObject({ relaunching: false, dead: true });
  });

  it("does not mark a run on a host for a session with no fleet record, but does for a failed one", () => {
    const onVims = run(1, { host: { kind: "vims", workspace: "ws", unreachable: false } });
    expect(rows(onVims, [], true)[0].dead).toBe(false);
    expect(rows(run(1), [], true, true)[0].dead).toBe(false);
    expect(rows(onVims, [session(ME, "s1", "w", "t", "failed")])[0].dead).toBe(true);
    expect(rows(run(1), [session(ME, "s1", "w", "t", "failed")], true, true)[0].dead).toBe(true);
  });

  it("reads the last of a run's sessions", () => {
    const records = [session(ME, "s1", "w", "t", "failed"), session(ME, "s2", "w", "t", "working")];
    const [row] = rows(run(1, { sessions: ["s1", "s2"] }), records);
    expect(row).toMatchObject({ session: "s2", state: "working", dead: false });
  });

  it("does not mark a run that lists no session", () => {
    expect(rows(run(1, { sessions: [] }), [], true)[0].dead).toBe(false);
  });

  it("never marks a row that holds only a gate", () => {
    const gate = run(1, { holds_slot: false, holds_gate: true });
    expect(rows(gate, [session(ME, "s1", "w", "t", "failed")])[0].dead).toBe(false);
    expect(rows(gate, [], true)[0].dead).toBe(false);
  });

  it("lists only the runs that hold a slot or a gate, by project then run order", () => {
    const listed = slotRows(
      [
        { name: "a", status: status([run(1), run(2, { holds_slot: false }), run(3, { holds_slot: false, holds_gate: true })]), onHost: false },
        { name: "none", status: undefined, onHost: false },
        { name: "b", status: status([run(4)]), onHost: false },
      ],
      [],
      false,
    );
    expect(listed.map((r) => [r.project, r.run.run])).toEqual([
      ["a", "acme__foundry__1__1"],
      ["a", "acme__foundry__3__1"],
      ["b", "acme__foundry__4__1"],
    ]);
  });

  it("reads a status from an older daemon, with neither flag, as holding nothing", () => {
    const old = run(1);
    delete old.holds_slot;
    delete old.holds_gate;
    expect(rows(old)).toEqual([]);
  });
});

describe("slotCounts", () => {
  it("sums the runs and gates held across every status", () => {
    const a = status([run(1), run(2, { holds_slot: false, holds_gate: true }), run(3, { holds_slot: false })]);
    const b = status([run(4), run(5, { holds_gate: true })]);
    expect(slotCounts([a, undefined, b])).toEqual({ runs: 3, gates: 2 });
    expect(slotCounts([])).toEqual({ runs: 0, gates: 0 });
  });
});
