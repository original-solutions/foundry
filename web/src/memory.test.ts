import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { keep, KEEP_AFTER, KEEP_EVERY, MEMORY_KEY, recall, useMemory, withLatest } from "./memory";
import type { AnyRecord, MachineSample, SharedSettings } from "./api";
import { fleet, type FleetState, type LatestSamples } from "./fleet";
import { sessionEnded } from "./labels";
import type { TelemetryStore } from "./useFleet";
import { ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";

afterEach(() => {
  localStorage.clear();
  vi.restoreAllMocks();
});

const records = [sample(ME, 3), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];

describe("memory", () => {
  it("keeps the fleet the daemon last sent in this browser, with when, and gives it back", () => {
    expect(recall()).toBeUndefined();
    keep({ records, settings: settings(), synced: true, held: {}, capabilities: {} }, 1_000);
    expect(recall()).toEqual({ at: 1_000, records, settings: settings() });
  });

  it("keeps the newest live sample in place of an older one the records hold, and leaves a newer record alone", () => {
    const live = sample(ME, 5, { load: 0.9 });
    const older = sample(OTHER, 4);
    const latest = { [ME]: { version: 5, body: live.body as MachineSample }, [OTHER]: { version: 2, body: sample(OTHER, 2, { load: 3 }).body as MachineSample } };
    expect(withLatest([...records, older], latest)).toEqual([live, ...records.slice(1), older]);
  });

  it("keeps nothing before the first full state, when an empty list does not mean an empty fleet", () => {
    keep({ records: [], settings: settings(), synced: false, held: {}, capabilities: {} }, 1_000);
    expect(localStorage.getItem(MEMORY_KEY)).toBeNull();
  });

  it("gives back nothing for garbage, another shape or a version this page does not read", () => {
    localStorage.setItem(MEMORY_KEY, "{not json");
    expect(recall()).toBeUndefined();
    localStorage.setItem(MEMORY_KEY, JSON.stringify({ v: 1, at: 5, records: "no", settings: settings() }));
    expect(recall()).toBeUndefined();
    localStorage.setItem(MEMORY_KEY, JSON.stringify({ v: 99, at: 5, records, settings: settings() }));
    expect(recall()).toBeUndefined();
  });

  it("does without when storage is blocked or full", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("QuotaExceededError");
    });
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("SecurityError");
    });
    expect(() => keep({ records, settings: settings(), synced: true, held: {}, capabilities: {} }, 1)).not.toThrow();
    expect(recall()).toBeUndefined();
  });
});

const synced = (list: AnyRecord[], shared: SharedSettings = settings()): FleetState => ({
  records: list,
  settings: shared,
  synced: true,
  held: {},
  capabilities: {},
});

const uuid = (kind: number, n: number) => `${String(kind).padStart(8, "0")}-4b1d-4c3a-9e2f-${String(n).padStart(12, "0")}`;
const sha = (n: number) => n.toString(16).padStart(40, "a");
const MACHINES = Array.from({ length: 7 }, (_, i) => uuid(1, i));
const PROJECT = uuid(2, 0);
const LIVE_WORKSPACES = 25;
const RUNNING = 5;

function tomsFleet(): { records: AnyRecord[]; shared: SharedSettings } {
  const shared = settings({
    machines: MACHINES.map((id, i) => ({
      id,
      name: `mac-${i}`,
      address: `100.64.0.${i + 1}`,
      key: "",
    })),
    priority: MACHINES,
    projects: [
      {
        id: PROJECT,
        name: "foundry",
        repo: "git@github.com:original-solutions/foundry.git",
      },
    ],
  });
  const owner = (n: number) => MACHINES[n % MACHINES.length];
  const samples = MACHINES.map((id, i) => sample(id, 900_000 + i));
  const workspaces: AnyRecord[] = Array.from({ length: 3_825 }, (_, i) => ({
    kind: "workspace",
    owner: owner(i),
    version: 10_000 + i,
    deleted: i >= LIVE_WORKSPACES,
    body: {
      id: uuid(3, i),
      project: PROJECT,
      name: `original-solutions__foundry__${1_000 + i}__1`,
      branch: `fac/${1_000 + i}-1`,
      base: sha(i),
      setup: i % 3 === 0 ? uuid(4, i) : null,
    },
  }));
  const terminals: AnyRecord[] = Array.from({ length: 6_837 }, (_, i) => ({
    kind: "terminal",
    owner: owner(i % 3_825),
    version: 20_000 + i,
    deleted: i >= RUNNING && i % 2 === 0,
    body: {
      id: uuid(4, i),
      workspace: uuid(3, i % 3_825),
      state: i < RUNNING ? "running" : "exited",
      exit_code: i < RUNNING ? null : 0,
    },
  }));
  const sessions: AnyRecord[] = Array.from({ length: 4_156 }, (_, i) => ({
    kind: "session",
    owner: owner(i % 3_825),
    version: 30_000 + i,
    deleted: i >= RUNNING && i % 3 === 0,
    body: {
      id: uuid(5, i),
      workspace: uuid(3, i % 3_825),
      terminal: uuid(4, i),
      model: "opus",
      state: i < RUNNING ? "working" : i % 10 === 0 ? "failed" : "finished",
      name: `Build issue ${1_000 + i}`,
      since: 1_765_000_000_000 + i,
      conversation: uuid(6, i),
    },
  }));
  return {
    records: [...samples, ...workspaces, ...terminals, ...sessions],
    shared,
  };
}

describe("what the warm start keeps", () => {
  it("leaves out finished and failed sessions and exited terminals, and keeps settings, samples, every other session and terminal and the workspaces the page shows", () => {
    const shared = settings();
    const live = sample(ME, 7, { load: 0.8 });
    const latest: LatestSamples = {
      [ME]: { version: 7, body: live.body as MachineSample },
    };
    const working = [workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];
    const gone = [workspace(ME, "w2", "old", { deleted: true }), terminal(ME, "t2", "w2", "exited", { exit_code: 0 }), session(ME, "s2", "w2", "t2", "finished")];
    const atRest = [workspace(ME, "w3", "at rest"), terminal(ME, "t3", "w3", "exited", { exit_code: 1 }), session(ME, "s3", "w3", "t3", "failed")];
    const archived = [workspace(OTHER, "w4", "archived", { deleted: true }), terminal(OTHER, "t4", "w4", "running", { deleted: true }), session(OTHER, "s4", "w4", "t4", "idle")];
    const shellOnly = [workspace(OTHER, "w6", "shell only", { deleted: true }), terminal(OTHER, "t6", "w6", "unreachable")];
    const nobody = workspace(OTHER, "w5", "nobody", { deleted: true });
    keep(synced([sample(ME, 3), ...working, ...gone, ...atRest, ...archived, ...shellOnly, nobody, sample(OTHER, 2)], shared), 1_000, latest);
    expect(recall()).toEqual({
      at: 1_000,
      records: [live, ...working, atRest[0], ...archived, ...shellOnly, sample(OTHER, 2)],
      settings: shared,
    });
  });

  it("stores a fleet shaped like Tom's, 14,800 records and 4 MB, in under 1 MB", () => {
    const { records: whole, shared } = tomsFleet();
    expect(whole).toHaveLength(14_825);
    expect(JSON.stringify(whole).length).toBeGreaterThan(4_000_000);
    keep(synced(whole, shared), 1_000);
    expect(localStorage.getItem(MEMORY_KEY)!.length).toBeLessThan(1_000_000);
    const back = recall()!.records;
    expect(back.filter((r) => r.kind === "session")).toHaveLength(RUNNING);
    expect(back.filter((r) => r.kind === "terminal")).toHaveLength(RUNNING);
    expect(back.filter((r) => r.kind === "workspace")).toHaveLength(LIVE_WORKSPACES);
    expect(back.filter((r) => r.kind === "machine_sample")).toHaveLength(MACHINES.length);
  });
});

describe("a copy written before the warm start was trimmed", () => {
  it("is still given back whole, finished sessions and all", () => {
    const { records: whole, shared } = tomsFleet();
    localStorage.setItem(MEMORY_KEY, JSON.stringify({ v: 1, at: 5, records: whole, settings: shared }));
    expect(recall()).toEqual({ at: 5, records: whole, settings: shared });
  });

  it("paints the same running sessions, machines and settings from the trimmed copy as from the whole fleet", () => {
    const { records: whole, shared } = tomsFleet();
    const painted = (list: AnyRecord[], with_: SharedSettings) =>
      fleet(list, with_, {}, undefined, undefined, {
        now: 1_765_000_000_000,
      }).map((m) => ({
        id: m.id,
        name: m.name,
        address: m.address,
        rank: m.rank,
        sample: m.sample,
        running: m.workspaces.flatMap((w) => w.sessions.filter((s) => !sessionEnded(s.state)).map(({ id, model, state, terminal, title, since }) => ({ workspace: w.name, id, model, state, terminal, title, since }))),
        workspaces: m.workspaces.map((w) => w.name),
      }));
    keep(synced(whole, shared), 1);
    const back = recall()!;
    expect(back.settings).toEqual(shared);
    const trimmed = painted(back.records, back.settings);
    expect(trimmed).toEqual(painted(whole, shared));
    expect(trimmed.flatMap((m) => m.running)).toHaveLength(RUNNING);
  });

  it("paints a session whose terminal has exited as the whole fleet does: ended, not running, and in the same order", () => {
    const shared = settings();
    const talked = (r: AnyRecord): AnyRecord => (r.kind === "session" ? { ...r, body: { ...r.body, conversation: "c2" } } : r);
    const whole = [
      sample(ME, 3),
      workspace(ME, "w1", "closed, no conversation"),
      terminal(ME, "t1", "w1", "exited", { exit_code: 0, deleted: true }),
      session(ME, "s1", "w1", "t1", "working", { since: 5 }),
      workspace(ME, "w2", "closed, with a conversation"),
      terminal(ME, "t2", "w2", "exited", { exit_code: 0, deleted: true }),
      talked(session(ME, "s2", "w2", "t2", "idle")),
      workspace(ME, "w3", "two sessions"),
      terminal(ME, "t3", "w3", "exited", { exit_code: 1, version: 1 }),
      session(ME, "s3", "w3", "t3", "idle"),
      terminal(ME, "t4", "w3", "running", { version: 2 }),
      session(ME, "s4", "w3", "t4", "working"),
    ];
    const painted = (list: AnyRecord[]) => fleet(list, shared, {}, undefined, undefined, { now: 1_765_000_000_000 });
    keep(synced(whole, shared), 1);
    const back = recall()!.records;
    expect(painted(back)).toEqual(painted(whole));
    const [w1, w2, w3] = painted(back)[0].workspaces;
    expect(w1.sessions).toEqual([]);
    expect(w1.ended).toEqual({ model: "opus", state: "working", since: 5 });
    expect(w2.sessions).toEqual([]);
    expect(w3.sessions.map((s) => [s.id, s.name])).toEqual([
      ["s3", "opus 1"],
      ["s4", "opus 2"],
    ]);
  });

  it("paints no bare shell for a running terminal whose only session has finished, and numbers the other shells the same", () => {
    const shared = settings();
    const whole = [
      sample(ME, 3),
      workspace(ME, "w1", "finished, child still running"),
      terminal(ME, "t1", "w1", "running", { version: 1 }),
      session(ME, "s1", "w1", "t1", "finished"),
      terminal(ME, "t2", "w1", "running", { version: 2 }),
      terminal(ME, "t3", "w1", "running", { version: 3 }),
      session(ME, "s3", "w1", "t3", "working"),
      terminal(ME, "t4", "w1", "running", { version: 4 }),
      session(ME, "s4", "w1", "t4", "failed"),
      session(ME, "s5", "w1", "t4", "idle"),
    ];
    const painted = (list: AnyRecord[]) => fleet(list, shared, {}, undefined, undefined, { now: 1_765_000_000_000 });
    keep(synced(whole, shared), 1);
    const back = recall()!.records;
    expect(back.map((r) => (r.kind === "workspace" || r.kind === "terminal" || r.kind === "session" ? r.body.id : r.kind))).toEqual(["machine_sample", "w1", "t2", "t3", "s3", "t4", "s5"]);
    const [then] = painted(back)[0].workspaces;
    const [now] = painted(whole)[0].workspaces;
    expect(then.shells).toEqual(now.shells);
    expect(then.shells.map((t) => t.id)).toEqual(["t2"]);
    const unnamed = (list: typeof now.sessions) => list.map((s) => ({ ...s, name: "" }));
    expect(unnamed(then.sessions)).toEqual(unnamed(now.sessions.filter((s) => !sessionEnded(s.state))));
  });

  it("keeps a running terminal that only a deleted session names, as the whole fleet paints it a shell", () => {
    const shared = settings();
    const whole = [
      sample(ME, 3),
      workspace(ME, "w1", "deleted session, shell still running"),
      terminal(ME, "t1", "w1", "running", { version: 1 }),
      session(ME, "s1", "w1", "t1", "finished", { deleted: true }),
      terminal(ME, "t2", "w1", "running", { version: 2 }),
      workspace(ME, "w2", "deleted live session, shell exited"),
      terminal(ME, "t3", "w2", "exited", { exit_code: 0, version: 3 }),
      session(ME, "s3", "w2", "t3", "working", { deleted: true }),
    ];
    const painted = (list: AnyRecord[]) => fleet(list, shared, {}, undefined, undefined, { now: 1_765_000_000_000 });
    keep(synced(whole, shared), 1);
    const back = recall()!.records;
    expect(back.map((r) => (r.kind === "workspace" || r.kind === "terminal" || r.kind === "session" ? r.body.id : r.kind))).toEqual(["machine_sample", "w1", "t1", "t2", "w2", "s3"]);
    const [then] = painted(back)[0].workspaces;
    const [now] = painted(whole)[0].workspaces;
    expect(then.shells).toEqual(now.shells);
    expect(then.shells.map((t) => t.id)).toEqual(["t1", "t2"]);
  });
});

function telemetryOf() {
  const listeners = new Set<() => void>();
  let snapshot = { samples: {}, latest: {} as LatestSamples };
  const store: TelemetryStore = {
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getSnapshot: () => snapshot,
  };
  const tick = (latest: LatestSamples) => {
    snapshot = { samples: {}, latest };
    for (const listener of listeners) listener();
  };
  return { store, tick };
}

describe("when the warm-start copy is written", () => {
  let hidden: boolean | undefined;
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(Storage.prototype, "setItem");
    hidden = undefined;
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => (hidden ? "hidden" : "visible"),
    });
  });
  afterEach(() => {
    vi.useRealTimers();
    delete (document as { visibilityState?: unknown }).visibilityState;
  });

  const writes = () => vi.mocked(Storage.prototype.setItem).mock.calls.filter(([key]) => key === MEMORY_KEY).length;
  const shared = settings();
  const base = [sample(ME, 3), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];
  const changed = (n: number) => synced([...base, workspace(ME, `w${n + 10}`, `task ${n}`)], shared);
  const newest = (version: number, load: number): LatestSamples => ({
    [ME]: {
      version,
      body: sample(ME, version, { load }).body as MachineSample,
    },
  });

  function mount(state: FleetState, live = true) {
    const telemetry = telemetryOf();
    const hook = renderHook(({ state, live }) => useMemory(state, live, telemetry.store), { initialProps: { state, live } });
    return { ...hook, telemetry };
  }

  const pass = (ms: number) => act(() => vi.advanceTimersByTime(ms));

  it("writes nothing on a telemetry tick alone, or when only records it leaves out change", () => {
    const { rerender, telemetry } = mount(synced(base, shared));
    pass(KEEP_AFTER);
    expect(writes()).toBe(1);
    act(() => telemetry.tick(newest(9, 0.9)));
    pass(30_000);
    expect(writes()).toBe(1);
    rerender({
      state: synced([...base, session(ME, "s9", "w1", "t9", "finished"), terminal(ME, "t9", "w1", "exited")], shared),
      live: true,
    });
    pass(30_000);
    expect(writes()).toBe(1);
  });

  it("writes when only the settings change, with the new settings", () => {
    const { rerender } = mount(synced(base, shared));
    pass(KEEP_AFTER);
    expect(writes()).toBe(1);
    const renamed = settings({ priority: [ME] });
    rerender({ state: synced(base, renamed), live: true });
    pass(KEEP_EVERY);
    expect(writes()).toBe(2);
    expect(recall()!.settings).toEqual(renamed);
  });

  it("writes once for ten changes inside 10 seconds, then the newest fleet with the newest samples", () => {
    const { rerender, telemetry } = mount(changed(0));
    for (let n = 1; n < 10; n++) {
      pass(1_000);
      rerender({ state: changed(n), live: true });
    }
    pass(999);
    expect(writes()).toBe(1);
    act(() => telemetry.tick(newest(9, 0.7)));
    pass(1_001);
    expect(writes()).toBe(2);
    const kept = recall()!;
    expect(kept.records.some((r) => r.kind === "workspace" && r.body.name === "task 9")).toBe(true);
    const held = kept.records.find((r) => r.kind === "machine_sample");
    expect(held?.version).toBe(9);
    expect(held?.kind === "machine_sample" && held.body.load_per_core).toBe(0.7);
    expect(KEEP_EVERY).toBe(10_000);
  });

  it("writes a pending copy at once when the page is hidden or closed, and not when it shows again", () => {
    const { rerender } = mount(changed(0));
    pass(KEEP_AFTER);
    expect(writes()).toBe(1);
    rerender({ state: changed(1), live: true });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(writes()).toBe(1);
    hidden = true;
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(writes()).toBe(2);
    expect(recall()!.records.some((r) => r.kind === "workspace" && r.body.name === "task 1")).toBe(true);
    pass(KEEP_EVERY * 2);
    expect(writes()).toBe(2);
    hidden = false;
    rerender({ state: changed(2), live: true });
    act(() => {
      window.dispatchEvent(new Event("pagehide"));
    });
    expect(writes()).toBe(3);
    expect(recall()!.records.some((r) => r.kind === "workspace" && r.body.name === "task 2")).toBe(true);
    act(() => {
      window.dispatchEvent(new Event("pagehide"));
    });
    expect(writes()).toBe(3);
  });

  it("writes nothing while the link is lost, and writes the fleet once it is back", () => {
    const { rerender } = mount(changed(0), false);
    pass(KEEP_EVERY * 2);
    expect(writes()).toBe(0);
    rerender({ state: changed(0), live: true });
    pass(KEEP_AFTER);
    expect(writes()).toBe(1);
    rerender({ state: changed(1), live: true });
    rerender({ state: changed(1), live: false });
    pass(KEEP_EVERY * 2);
    expect(writes()).toBe(1);
    rerender({ state: changed(1), live: true });
    pass(KEEP_EVERY);
    expect(writes()).toBe(2);
  });

  it("writes 1 second after a change that comes long after the last write", () => {
    const { rerender } = mount(changed(0));
    pass(KEEP_AFTER);
    expect(writes()).toBe(1);
    pass(30_000);
    rerender({ state: changed(1), live: true });
    pass(KEEP_AFTER - 1);
    expect(writes()).toBe(1);
    pass(1);
    expect(writes()).toBe(2);
    expect(recall()!.records.some((r) => r.kind === "workspace" && r.body.name === "task 1")).toBe(true);
  });

  it("tries again when a write fails, even if the fleet has not changed since", () => {
    vi.mocked(Storage.prototype.setItem).mockImplementationOnce(() => {
      throw new Error("QuotaExceededError");
    });
    const first = changed(0);
    const { rerender } = mount(first);
    pass(KEEP_AFTER);
    expect(writes()).toBe(1);
    expect(recall()).toBeUndefined();
    rerender({ state: synced(first.records, shared), live: true });
    pass(KEEP_EVERY);
    expect(writes()).toBe(2);
    expect(recall()!.records.some((r) => r.kind === "workspace" && r.body.name === "task 0")).toBe(true);
  });
});
