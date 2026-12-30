import { describe, expect, it } from "vitest";
import type { FactoryStatus, FactoryWaiting, LiveRun } from "./api";
import { rightNow, runDead, slotCounts } from "./slots";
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
  relaunching: false,
  ...extra,
});

const waiting = (issue: number, blocked = false): FactoryWaiting => ({ issue, title: `issue ${issue}`, reason: "ready", run: null, ...(blocked && { blocked_by: [{ repo: "acme/foundry", number: 1 }] }) });

const status = (runs: LiveRun[], ready: FactoryWaiting[] = []): FactoryStatus => ({
  project: "p1",
  pass: 1,
  holds: true,
  generation: 1,
  not_holding: null,
  idle: null,
  owner_ignored: false,
  ready,
  feedback_waiting: [],
  runs,
  held_up: [],
  gate_infra: [],
  finished: [],
  foreign: [],
  credential: null,
});

const dead = (r: LiveRun, records = [session(ME, "s1", "w", "t", "working")], synced = true, onHost = false) => runDead(r, records, synced, onHost);

describe("runDead", () => {
  it("marks a run dead whose newest session failed", () => {
    expect(dead(run(1), [session(ME, "s1", "w", "t", "failed")])).toBe(true);
  });

  it("marks a run dead whose newest session finished", () => {
    expect(dead(run(1), [session(ME, "s1", "w", "t", "finished")])).toBe(true);
  });

  it("marks a run dead whose session has no record once the page is synced", () => {
    expect(dead(run(1), [], true)).toBe(true);
  });

  it("counts a deleted session record as no record", () => {
    expect(dead(run(1), [session(ME, "s1", "w", "t", "working", { deleted: true })])).toBe(true);
  });

  it("does not mark a run whose session has no record before the page is synced", () => {
    expect(dead(run(1), [], false)).toBe(false);
  });

  it.each(["working", "idle", "starting", "stuck", "unreachable", "waiting_for_you"] as const)("does not mark a %s session", (state) => {
    expect(dead(run(1), [session(ME, "s1", "w", "t", state)])).toBe(false);
  });

  it("never marks a run the factory is relaunching", () => {
    expect(dead(run(1, { relaunching: true }), [session(ME, "s1", "w", "t", "failed")])).toBe(false);
    expect(dead(run(1, { relaunching: true }), [], true)).toBe(false);
  });

  it("does not mark a run on a host for a session with no fleet record, but does for a failed one", () => {
    const onVims = run(1, { host: { kind: "vims", workspace: "ws", unreachable: false } });
    expect(dead(onVims, [], true)).toBe(false);
    expect(dead(run(1), [], true, true)).toBe(false);
    expect(dead(onVims, [session(ME, "s1", "w", "t", "failed")])).toBe(true);
    expect(dead(run(1), [session(ME, "s1", "w", "t", "failed")], true, true)).toBe(true);
  });

  it("reads the last of a run's sessions", () => {
    const records = [session(ME, "s1", "w", "t", "failed"), session(ME, "s2", "w", "t", "working")];
    expect(dead(run(1, { sessions: ["s1", "s2"] }), records)).toBe(false);
  });

  it("does not mark a run that lists no session", () => {
    expect(dead(run(1, { sessions: [] }), [], true)).toBe(false);
  });

  it("never marks a run that holds only a gate", () => {
    const gate = run(1, { holds_slot: false, holds_gate: true });
    expect(dead(gate, [session(ME, "s1", "w", "t", "failed")])).toBe(false);
    expect(dead(gate, [], true)).toBe(false);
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

describe("rightNow", () => {
  it("counts building runs apart from gating ones, with their average minutes", () => {
    const a = status([run(1, { minutes_used: 40 }), run(2, { minutes_used: 60 }), run(3, { holds_slot: false, holds_gate: true })]);
    const b = status([run(4, { holds_gate: true }), run(5, { holds_slot: false })]);
    expect(rightNow([a, undefined, b])).toMatchObject({ runs: 3, gates: 2, building: 2, buildMinutes: 50 });
  });

  it("splits waiting issues from blocked ones", () => {
    const a = status([], [waiting(1), waiting(2, true)]);
    const b = status([], [waiting(3), waiting(4, true), waiting(5, true)]);
    expect(rightNow([a, b])).toMatchObject({ waiting: 2, blocked: 3 });
  });

  it("has no average with nothing building", () => {
    expect(rightNow([])).toEqual({ runs: 0, gates: 0, building: 0, buildMinutes: undefined, waiting: 0, blocked: 0 });
  });
});
