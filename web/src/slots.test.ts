import { describe, expect, it } from "vitest";
import type { FactoryStatus, FactoryWaiting, LiveRun } from "./api";
import { NO_MAX_SESSIONS } from "./generated/limits";
import { rightNow, runDead, slotCounts, slotRoom } from "./slots";
import { ME, OTHER, session } from "./test-fixtures";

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
    expect(rightNow([])).toEqual({ runs: 0, gates: 0, building: 0, buildMinutes: undefined, freeing: 0, waiting: 0, blocked: 0 });
  });

  it("counts a run asked to stop as freeing up only while it holds a slot and no gate", () => {
    const stop = { stop_requested: true };
    const now = rightNow([status([run(1), run(2, stop), run(3, { ...stop, holds_gate: true }), run(4, { ...stop, holds_slot: false })])]);
    expect(now).toMatchObject({ runs: 3, building: 1, freeing: 1 });
  });
});

describe("slotRoom", () => {
  const machine = (max_sessions: number | undefined, over: Partial<Parameters<typeof slotRoom>[1][number]> = {}) => ({
    id: ME,
    listed: true,
    status: "online" as const,
    ...(max_sessions !== undefined && { limits: { max_sessions, max_load_per_core: 2, min_free_disk: 0 } }),
    ...over,
  });

  it("is Runs at once, or what the machines hold together when that is less", () => {
    expect(slotRoom(20, [machine(10), machine(6)], [], false)).toBe(16);
    expect(slotRoom(12, [machine(10), machine(6)], [], false)).toBe(12);
    expect(slotRoom(12, [machine(0), machine(6)], [], false)).toBe(6);
  });

  it("leaves out a machine that is offline or not in the fleet", () => {
    expect(slotRoom(20, [machine(10), machine(6, { status: "offline" }), machine(3, { listed: false })], [], false)).toBe(10);
  });

  it("gives a paused machine no room for more, whatever its own limit", () => {
    expect(slotRoom(20, [machine(6), machine(10, { paused: true })], [], false)).toBe(6);
    expect(slotRoom(20, [machine(6), machine(undefined, { paused: true })], [], false)).toBe(6);
    expect(slotRoom(20, [machine(undefined, { paused: true })], [], false)).toBe(0);
  });

  it("counts the slots still held on a machine that takes no new run, over every project", () => {
    const here = run(1);
    const there = [2, 3, 4].map((n) => run(n, { machine: OTHER }));
    const released = run(5, { machine: OTHER, holds_slot: false });
    const runs = [status([here, there[0]!, released]), undefined, status(there.slice(1))];
    expect(slotRoom(20, [machine(6), machine(10, { id: OTHER, paused: true })], runs, false)).toBe(9);
    expect(slotRoom(20, [machine(6), machine(10, { id: OTHER, status: "offline" })], runs, false)).toBe(9);
    expect(slotRoom(20, [machine(10, { id: OTHER, paused: true })], [status(there)], false)).toBe(3);
    expect(slotRoom(8, [machine(6), machine(10, { id: OTHER, paused: true })], runs, false)).toBe(8);
    const vims = run(6, { host: { kind: "vims", workspace: "fac-6", unreachable: false } });
    expect(slotRoom(20, [machine(6)], [status([here, vims])], false)).toBe(7);
  });

  it("counts every run held on a machine whose limit was lowered under them, and the room left on the others", () => {
    const there = Array.from({ length: 8 }, (_, at) => run(at + 2, { machine: OTHER }));
    const runs = [status([run(1), ...there])];
    expect(slotRoom(20, [machine(6), machine(2, { id: OTHER })], runs, false)).toBe(14);
    expect(slotRoom(20, [machine(6), machine(0, { id: OTHER })], runs, false)).toBe(14);
    expect(slotRoom(20, [machine(6), machine(8, { id: OTHER })], runs, false)).toBe(14);
    expect(slotRoom(20, [machine(6), machine(10, { id: OTHER })], runs, false)).toBe(16);
    const vims = run(10, { machine: OTHER, host: { kind: "vims", workspace: "fac-10", unreachable: false } });
    expect(slotRoom(20, [machine(6), machine(10, { id: OTHER })], [status([vims])], false)).toBe(17);
    expect(slotRoom(20, [machine(6), machine(0, { id: OTHER })], [status([vims])], false)).toBe(7);
  });

  it("is Runs at once when no machine is known, one has no limit, or builds can go to Vims", () => {
    expect(slotRoom(20, [], [], false)).toBe(20);
    expect(slotRoom(20, [machine(4), machine(NO_MAX_SESSIONS)], [], false)).toBe(20);
    expect(slotRoom(20, [machine(4), machine(undefined)], [], false)).toBe(20);
    expect(slotRoom(20, [machine(4)], [], true)).toBe(20);
  });
});
