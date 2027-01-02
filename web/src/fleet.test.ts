import { describe, expect, it } from "vitest";
import type { AnyRecord, FactoryStatus, HostSession, MachineHeld, ManualWorkspace, UiMessage } from "./api";
import { apply, applyBatch, buildSessionHeld, buildSessionLetGo, offlineCount, workspaceIn, rankedMachines, waitingReleases, branchOf, builtByFactory, liveMachines, supersedes, byUrgency, coordinatorOrder, emptyState, factoryRuns, fleet, locate, machineName, needingRows, relayOwner, relayState, rows, runStage, settledSessions, terminalRunning, withFactory, type MachineView, type WorkspaceView } from "./fleet";
import type { AccountRecord } from "./generated/wire";
import type { Glyph } from "./labels";
import { factoryStatus, heldUp, liveRun, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import stateSnapshot from "./state_snapshot_cases.json?raw";
import shared from "./supersede_cases.json?raw";

const full = (records: AnyRecord[]): UiMessage => ({ type: "state", protocol: 1, records, settings: settings() });
const one = (record: AnyRecord): UiMessage => ({ type: "record", protocol: 1, record });

const status = (project: string, generation: number): FactoryStatus => ({
  project,
  pass: 1,
  holds: true,
  generation,
  not_holding: null,
  idle: null,
  owner_ignored: false,
  ready: [],
  feedback_waiting: [],
  runs: [],
  held_up: [],
  gate_infra: [],
  finished: [],
  foreign: [],
  credential: null,
});
const said = (s: FactoryStatus): UiMessage => ({ type: "factory_status", protocol: 5, status: s });

describe("apply and the AI accounts", () => {
  const account: AccountRecord = { id: "a1", owner: ME, provider: "claude", identity: "org/alex@acme.dev", email: "alex@acme.dev", directory: "/h/accounts/a1", status: "ready" };

  it("keeps the account records a state message sends, and a later message leaves them in place", () => {
    let state = apply(emptyState, { ...full([]), accounts: [account] } as UiMessage);
    expect(state.accounts).toEqual([account]);
    state = apply(state, one(session(ME, "s1", "w1", "t1")));
    state = apply(state, { type: "settings", protocol: 1, settings: settings() });
    expect(state.accounts).toEqual([account]);
  });

  it("holds no account records when the state message has none", () => {
    expect(apply(emptyState, full([])).accounts).toBeUndefined();
  });
});

describe("apply and setting access", () => {
  it("keeps each peer's protocol and the serving machine's own protocol from a state message", () => {
    const state = apply(emptyState, { type: "state", protocol: 33, records: [], settings: settings(), protocols: { [OTHER]: 29 } });
    expect(state.protocols).toEqual({ [OTHER]: 29 });
    expect(state.protocol).toBe(33);
  });

  it("keeps them through a record and a settings message, and a later state replaces them", () => {
    let state = apply(emptyState, { type: "state", protocol: 33, records: [], settings: settings(), protocols: { [OTHER]: 29 } });
    state = apply(state, one(session(ME, "s1", "w1", "t1")));
    state = apply(state, { type: "settings", protocol: 1, settings: settings() });
    expect(state.protocols).toEqual({ [OTHER]: 29 });
    expect(state.protocol).toBe(33);
    state = apply(state, { type: "state", protocol: 33, records: [], settings: settings(), protocols: { [OTHER]: 33 } });
    expect(state.protocols).toEqual({ [OTHER]: 33 });
  });

  it("holds no peer protocols when the state message has none", () => {
    expect(apply(emptyState, full([])).protocols).toBeUndefined();
  });
});

describe("apply and the factory", () => {
  it("keeps the last status the socket sent for each project, and a later one replaces only its own project's", () => {
    let state = apply(emptyState, said(status("p1", 1)));
    state = apply(state, said(status("p2", 4)));
    state = apply(state, said(status("p1", 2)));
    expect(state.factory?.p1.generation).toBe(2);
    expect(state.factory?.p2.generation).toBe(4);
  });

  it("drops the held statuses on a state message, which the daemon follows with each still believed", () => {
    let state = apply(emptyState, said(status("p1", 1)));
    state = apply(state, full([workspace(ME, "w1", "a")]));
    expect(state.factory).toEqual({});
    state = apply(state, said(status("p1", 3)));
    expect(state.factory?.p1.generation).toBe(3);
  });

  it("keeps the statuses through a record and a settings message", () => {
    let state = apply(emptyState, said(status("p1", 1)));
    state = apply(state, one(workspace(ME, "w1", "a")));
    state = apply(state, { type: "settings", protocol: 1, settings: settings({ seq: 9 }) });
    expect(state.factory?.p1.generation).toBe(1);
    expect(state.settings.seq).toBe(9);
  });

  it("keeps the very same statuses object through a record and a settings message", () => {
    const first = apply(emptyState, said(status("p1", 1)));
    const before = first.factory;
    const appended = apply(first, one(workspace(ME, "w1", "a", { version: 1 })));
    const replaced = apply(appended, one(workspace(ME, "w1", "b", { version: 2 })));
    const moved = apply(replaced, { type: "settings", protocol: 1, settings: settings({ seq: 9 }) });
    expect(appended.factory).toBe(before);
    expect(replaced.factory).toBe(before);
    expect(moved.factory).toBe(before);
  });

  it("returns the very same state for a message type it does not know", () => {
    const state = apply(apply(emptyState, full([workspace(ME, "w1", "a")])), said(status("p1", 1)));
    const next = apply(state, { type: "something_new", protocol: 6 } as unknown as UiMessage);
    expect(next).toBe(state);
    expect(next.records).toHaveLength(1);
    expect(next.settings.machines[0].name).toBe("studio");
  });
});

describe("machineName", () => {
  const live = (id: string, name: string): MachineView => ({ id, name, listed: true, status: "online", sample: null, workspaces: [] });

  it("names a machine by its live name first, then by its name in the settings, then by its id", () => {
    const name = machineName([live(ME, "renamed")], settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] }));
    expect(name(ME)).toBe("renamed");
    expect(name(OTHER)).toBe("laptop");
    expect(name("gone")).toBe("gone");
  });
});

describe("supersedes", () => {
  const { cases } = JSON.parse(shared) as { cases: { about: string; next: { owner: string; version: number }; held: { owner: string; version: number }; supersedes: boolean }[] };

  it("has the daemon's cases to run", () => {
    expect(cases.length).toBeGreaterThan(0);
  });

  it.each(cases.map((c) => [c.about, c]))("%s", (_, c) => {
    expect(supersedes(c.next, c.held)).toBe(c.supersedes);
  });
});

describe("apply", () => {
  it("keeps the statuses and the acting machine a state names, and the acting machine a settings frame names", () => {
    let state = apply(emptyState, { ...full([]), status: { [ME]: "online", [OTHER]: "offline" }, acting: ME } as UiMessage);
    expect(state.status).toEqual({ [ME]: "online", [OTHER]: "offline" });
    expect(state.acting).toBe(ME);
    state = apply(state, { type: "settings", protocol: 1, settings: settings(), acting: OTHER });
    expect(state.acting).toBe(OTHER);
    state = apply(state, { type: "settings", protocol: 1, settings: settings() });
    expect(state.acting).toBe(OTHER);
    expect(apply(state, full([])).acting).toBeUndefined();
  });

  it("replaces everything on a state message", () => {
    const first = apply(emptyState, full([workspace(ME, "w1", "a")]));
    const second = apply(first, full([workspace(ME, "w2", "b")]));
    expect(second.records.map((r) => (r.kind === "workspace" ? r.body.id : ""))).toEqual(["w2"]);
    expect(second.settings.machines[0].name).toBe("studio");
  });

  it("adds a record and replaces it only with a higher version from the same owner", () => {
    let state = apply(emptyState, one(workspace(ME, "w1", "old", { version: 2 })));
    state = apply(state, one(workspace(ME, "w1", "stale", { version: 2 })));
    state = apply(state, one(workspace(ME, "w1", "older", { version: 1 })));
    state = apply(state, one(workspace(OTHER, "w1", "intruder", { version: 9 })));
    expect(state.records).toHaveLength(1);
    expect(state.records[0].body).toMatchObject({ name: "old" });
    state = apply(state, one(workspace(ME, "w1", "new", { version: 3 })));
    expect(state.records).toHaveLength(1);
    expect(state.records[0].body).toMatchObject({ name: "new" });
  });

  it("keys a machine sample by its owner, not by a body id", () => {
    let state = apply(emptyState, one(sample(ME, 1)));
    state = apply(state, one(sample(OTHER, 1)));
    state = apply(state, one(sample(ME, 2, { sessions: 9 })));
    expect(state.records).toHaveLength(2);
    const mine = state.records.find((r) => r.owner === ME);
    expect(mine?.version).toBe(2);
  });

  it("keeps a deleted record so a stale copy cannot bring it back", () => {
    let state = apply(emptyState, one(workspace(ME, "w1", "a", { version: 1 })));
    state = apply(state, one(workspace(ME, "w1", "a", { version: 2, deleted: true })));
    expect(state.records[0].deleted).toBe(true);
  });

  it("takes the online set from a state message and keeps it across record and settings messages", () => {
    let state = apply(emptyState, { type: "state", protocol: 1, records: [], settings: settings(), online: [ME] });
    expect(state.online).toEqual([ME]);
    state = apply(state, one(sample(OTHER, 1)));
    state = apply(state, { type: "settings", protocol: 1, settings: settings({ seq: 2 }) });
    expect(state.online).toEqual([ME]);
    state = apply(state, full([]));
    expect(state.online).toBeUndefined();
  });

  it("replaces the settings on a settings message", () => {
    const next = settings({ seq: 2, projects: [] });
    const state = apply(emptyState, { type: "settings", protocol: 1, settings: next });
    expect(state.settings).toEqual(next);
  });
});

describe("fleet", () => {
  describe("a machine the machine list does not hold", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "mine"),
      terminal(ME, "t1", "w1"),
      session(ME, "s1", "w1", "t1"),
      terminal(ME, "sh1", "w1"),
      sample(OTHER, 1),
      workspace(OTHER, "w2", "gone"),
      terminal(OTHER, "t2", "w2"),
      session(OTHER, "s2", "w2", "t2"),
      terminal(OTHER, "sh2", "w2"),
    ];

    it("has no workspaces, sessions or shells once the list holds a machine, and keeps its card", () => {
      const machines = fleet(records, settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] }));
      expect(machines.map((m) => m.id)).toEqual([ME, OTHER]);
      const [mine, gone] = machines;
      expect(mine.workspaces.map((w) => w.name)).toEqual(["mine"]);
      expect(mine.workspaces[0].sessions.map((x) => x.id)).toEqual(["s1"]);
      expect(mine.workspaces[0].shells).toHaveLength(1);
      expect(gone.listed).toBe(false);
      expect(gone.sample).not.toBeNull();
      expect(gone.workspaces).toEqual([]);
    });

    it("hides nothing while the list is empty", () => {
      const machines = fleet(records, settings({ machines: [] }));
      expect(machines.flatMap((m) => m.workspaces.map((w) => w.name)).sort()).toEqual(["gone", "mine"]);
    });
  });

  describe("the serving machine, when the machine list does not hold it", () => {
    const X = "machine-x";
    const listed = settings({ machines: [{ id: OTHER, name: "laptop", address: "", key: "" }] });
    const mine = [workspace(ME, "w1", "mine"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1"), terminal(ME, "sh1", "w1")];
    const records = [
      sample(ME, 1),
      ...mine,
      sample(X, 1),
      workspace(X, "w2", "gone"),
      terminal(X, "t2", "w2"),
      session(X, "s2", "w2", "t2"),
      terminal(X, "sh2", "w2"),
    ];
    const card = (machines: ReturnType<typeof fleet>, id: string) => machines.find((m) => m.id === id);

    it("lists its own workspaces, sessions and terminals under its card", () => {
      const here = card(fleet(records, listed, {}, undefined, ME), ME);
      expect(here?.listed).toBe(false);
      expect(here?.workspaces.map((w) => w.name)).toEqual(["mine"]);
      expect(here?.workspaces[0].sessions.map((s) => [s.id, s.terminal])).toEqual([["s1", "t1"]]);
      expect(here?.workspaces[0].shells.map((t) => t.id)).toEqual(["sh1"]);
    });

    it("still lists none for another machine the list does not hold", () => {
      const away = card(fleet(records, listed, {}, undefined, ME), X);
      expect(away?.sample).not.toBeNull();
      expect(away?.workspaces).toEqual([]);
    });

    it("keeps its card and its records before its own first sample", () => {
      const here = card(fleet([...mine, sample(X, 1)], listed, {}, undefined, ME), ME);
      expect(here?.sample).toBeNull();
      expect(here?.workspaces.map((w) => w.name)).toEqual(["mine"]);
    });

    it("hides it as any other machine while the serving machine is not known", () => {
      const machines = fleet(records, listed, {}, undefined, undefined);
      expect(machines.map((m) => [m.id, m.workspaces.length])).toEqual([
        [OTHER, 0],
        [ME, 0],
        [X, 0],
      ]);
      expect(card(fleet(mine, listed), ME)).toBeUndefined();
    });

    it("gets no card of its own from workspaces it has deleted alone", () => {
      const deleted = [workspace(ME, "w1", "mine", { deleted: true })];
      expect(card(fleet(deleted, listed, {}, undefined, ME), ME)).toBeUndefined();
    });
  });

  it("lists machines in settings order, then others that have a sample, named by id", () => {
    const s = settings({
      machines: [
        { id: "b", name: "second", address: "", key: "" },
        { id: "a", name: "first", address: "", key: "" },
      ],
    });
    const machines = fleet([sample("z", 1), sample("a", 1), sample("c", 1)], s);
    expect(machines.map((m) => m.name)).toEqual(["second", "first", "c", "z"]);
  });

  it("names a machine settings do not name by the start of its id when the id is a UUID", () => {
    const id = "e2b2e8f1-52f2-4dd0-8575-7c6e2b6745d7";
    expect(fleet([sample(id, 1)], settings({ machines: [] })).map((m) => m.name)).toEqual(["e2b2e8f1"]);
  });

  it("takes each machine's status from the daemon, and the online set only for a machine it does not name", () => {
    const s = settings({
      machines: [
        { id: "m1", name: "one", address: "", key: "" },
        { id: "m2", name: "two", address: "", key: "" },
        { id: "m3", name: "three", address: "", key: "" },
      ],
    });
    const records = [sample("m1", 1), sample("m2", 1), sample("m3", 1)];
    const state = Object.fromEntries(fleet(records, s, {}, ["m1", "m3"], undefined, { status: { m1: "offline", m2: "online" } }).map((m) => [m.name, m.status]));
    expect(state).toEqual({ one: "offline", two: "online", three: "online" });
  });

  it("from a daemon that sends neither statuses nor the online set, is unknown whatever the records say", () => {
    const s = settings({ machines: [{ id: "m1", name: "one", address: "", key: "" }, { id: "m2", name: "two", address: "", key: "" }] });
    const records = [workspace("m1", "w1", "a"), session("m1", "s1", "w1", "t1", "unreachable"), workspace("m2", "w2", "b"), terminal("m2", "t2", "w2", "running")];
    expect(fleet(records, s).map((m) => m.status)).toEqual(["unknown", "unknown"]);
  });

  it("with the online set, is online when the set holds the machine and offline when not, before any terminal", () => {
    const s = settings({
      machines: [
        { id: "m1", name: "one", address: "", key: "" },
        { id: "m2", name: "two", address: "", key: "" },
        { id: "m3", name: "three", address: "", key: "" },
      ],
    });
    const records = [sample("m1", 1), sample("m2", 1), sample("m3", 1)];
    const state = Object.fromEntries(fleet(records, s, {}, ["m1"]).map((m) => [m.name, m.status]));
    expect(state).toEqual({ one: "online", two: "offline", three: "offline" });
  });

  it("with the online set, records do not decide: a running terminal of a machine it lacks is offline", () => {
    const s = settings({
      machines: [
        { id: "m1", name: "one", address: "", key: "" },
        { id: "m2", name: "two", address: "", key: "" },
      ],
    });
    const records = [
      workspace("m1", "w1", "a"),
      terminal("m1", "t1", "w1", "running"),
      workspace("m2", "w2", "b"),
      terminal("m2", "t2", "w2", "unreachable"),
      sample("m9", 1),
      sample("m8", 1),
    ];
    const state = Object.fromEntries(fleet(records, s, {}, ["m2", "m9"]).map((m) => [m.name, m.status]));
    expect(state).toEqual({ one: "offline", two: "online", m8: "offline", m9: "online" });
  });

  it("uses the newest sample by version", () => {
    const records = [sample(ME, 5, { sessions: 5 }), sample(ME, 7, { sessions: 7 }), sample(ME, 6, { sessions: 6 })];
    const machines = fleet(records, settings());
    expect(machines[0].sample).toEqual({ version: null, update_ready: null, update_refused: null });
    expect(liveMachines(machines, records)[0].sample?.sessions).toBe(7);
  });

  it("groups workspaces, sessions and shells, hiding what is deleted", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "fix login", { project: "p1" }),
      workspace(ME, "w2", "gone", { deleted: true }),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "idle"),
      terminal(ME, "t2", "w1", "exited", { exit_code: 1 }),
      terminal(ME, "t3", "w1", "running", { deleted: true }),
      session(ME, "s2", "w1", "t9", "working", { deleted: true }),
      terminal(ME, "t4", "w2", "running"),
      session(ME, "s3", "w2", "t4", "idle"),
    ];
    const [machine] = fleet(records, settings());
    expect(machine.workspaces.map((w) => w.name)).toEqual(["fix login"]);
    const [w] = machine.workspaces;
    expect(w).toMatchObject({ id: "w1", branch: "fix-login", project: "demo" });
    expect(w.sessions).toEqual([{ id: "s1", model: "opus", name: "opus", state: "idle", terminal: "t1" }]);
    expect(w.shells).toEqual([{ id: "t2", name: "shell", state: "exited", exitCode: 1 }]);
  });

  it("hides a session whose terminal was closed, which the daemon leaves failed behind it", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "a"),
      terminal(ME, "t1", "w1", "exited", { deleted: true, version: 2 }),
      session(ME, "s1", "w1", "t1", "failed"),
      session(ME, "s2", "w1", "t2", "starting"),
    ];
    const [w] = fleet(records, settings())[0].workspaces;
    expect(w.sessions.map((s) => s.id)).toEqual(["s2"]);
    expect(w.shells).toEqual([]);
  });

  it("lists a running terminal whose session was deleted as a shell", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "a"),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "idle", { deleted: true }),
    ];
    const [w] = fleet(records, settings())[0].workspaces;
    expect(w.sessions).toEqual([]);
    expect(w.shells).toEqual([{ id: "t1", name: "shell", state: "running", exitCode: null }]);
  });

  it("lists a workspace's sessions and shells in the order their terminals opened, so a reload, which sends records by version, does not reshuffle them", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "a"),
      terminal(ME, "t2", "w1", "running", { version: 5 }),
      terminal(ME, "sh2", "w1", "running", { version: 7 }),
      terminal(ME, "t1", "w1", "running", { version: 2 }),
      session(ME, "s2", "w1", "t2", "idle", { version: 6 }),
      terminal(ME, "sh1", "w1", "running", { version: 3 }),
      session(ME, "s1", "w1", "t1", "working", { version: 9 }),
    ];
    const [w] = fleet(records, settings())[0].workspaces;
    expect(w.sessions.map((s) => s.id)).toEqual(["s1", "s2"]);
    expect(w.shells.map((t) => t.id)).toEqual(["sh1", "sh2"]);
  });

  it("names sessions of one model and shells apart by number in opening order, and leaves a lone one plain", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "a"),
      terminal(ME, "t1", "w1", "running", { version: 1 }),
      session(ME, "s1", "w1", "t1", "idle", { version: 9 }),
      terminal(ME, "t2", "w1", "running", { version: 2 }),
      session(ME, "s2", "w1", "t2", "idle", { model: "sonnet" }),
      terminal(ME, "t3", "w1", "running", { version: 3 }),
      session(ME, "s3", "w1", "t3", "working"),
      terminal(ME, "sh1", "w1", "running", { version: 4 }),
      terminal(ME, "sh2", "w1", "exited", { version: 8, exit_code: 0 }),
      workspace(ME, "w2", "b"),
      terminal(ME, "t4", "w2", "running"),
      session(ME, "s4", "w2", "t4", "idle"),
      terminal(ME, "sh3", "w2", "running"),
    ];
    const [one, two] = fleet(records, settings())[0].workspaces;
    expect(rows(one).map((r) => r.name)).toEqual(["opus 1", "sonnet", "opus 2", "shell 1", "shell 2"]);
    expect(rows(two).map((r) => r.name)).toEqual(["opus", "shell"]);
    expect(locate(fleet(records, settings()), "t3")?.name).toBe("opus 2");
  });

  it("shows the project id when settings do not name the project", () => {
    const [machine] = fleet([sample(ME, 1), workspace(ME, "w1", "a", { project: "lost" })], settings());
    expect(machine.workspaces[0].project).toBe("lost");
  });
});

describe("terminalRunning", () => {
  it("does not know before the first state arrives", () => {
    expect(terminalRunning(emptyState, "t1")).toBeUndefined();
    expect(terminalRunning(apply(emptyState, one(terminal(ME, "t1", "w1"))), "t1")).toBeUndefined();
  });

  it("is true only for a listed terminal that runs and is not deleted", () => {
    const state = apply(
      emptyState,
      full([
        terminal(ME, "run", "w1", "running"),
        terminal(ME, "done", "w1", "exited", { exit_code: 0 }),
        terminal(ME, "gone", "w1", "running", { deleted: true }),
        terminal(OTHER, "away", "w1", "unreachable"),
      ]),
    );
    expect(terminalRunning(state, "run")).toBe(true);
    expect(terminalRunning(state, "done")).toBe(false);
    expect(terminalRunning(state, "gone")).toBe(false);
    expect(terminalRunning(state, "away")).toBe(false);
    expect(terminalRunning(state, "never")).toBe(false);
  });

  it("replaces an existing record without mutating the prior state array", () => {
    const initial = apply(emptyState, full([sample(ME, 1), workspace(ME, "w1", "a")]));
    const prevRecords = initial.records;
    const updated = apply(initial, one(sample(ME, 2, { load: 2.5 })));
    expect(prevRecords[0].version).toBe(1);
    expect(updated.records[0].version).toBe(2);
    expect(updated.records).toHaveLength(2);
  });
});

describe("locate", () => {
  const machines = fleet(
    [
      sample(ME, 1),
      workspace(ME, "w1", "fix login"),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "waiting_for_you", { model: "sonnet" }),
      terminal(ME, "sh1", "w1", "exited", { exit_code: 2 }),
      workspace(OTHER, "w2", "docs"),
      terminal(OTHER, "sh2", "w2", "unreachable"),
    ],
    settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] }),
  );

  it("finds a session's terminal with its workspace, machine, name and state", () => {
    const found = locate(machines, "t1");
    expect(found && { machine: found.machine.name, workspace: found.workspace.name, name: found.name, label: found.label, glyph: found.glyph }).toEqual({
      machine: "studio",
      workspace: "fix login",
      name: "sonnet",
      label: "Needs you",
      glyph: "waiting",
    });
  });

  it("finds a shell, named shell, with its exit code in the label", () => {
    const found = locate(machines, "sh1");
    expect(found && [found.name, found.label, found.glyph]).toEqual(["shell", "Failed · exit 2", "failed"]);
    const away = locate(machines, "sh2");
    expect(away && [away.machine.name, away.workspace.name, away.label, away.glyph]).toEqual(["laptop", "docs", "Unreachable", "away"]);
  });

  it("lists a workspace's terminals as rows, sessions first, each with its session, name, label and glyph", () => {
    expect(rows(machines[0].workspaces[0])).toEqual([
      { terminal: "t1", session: "s1", name: "sonnet", label: "Needs you", fullLabel: "Needs you", glyph: "waiting" },
      { terminal: "sh1", name: "shell", label: "Failed · exit 2", fullLabel: "Failed · exit 2", glyph: "failed" },
    ]);
  });

  it("orders rows by what needs a person first: waiting, stuck, failed, working, then the rest", () => {
    const row = (terminal: string, glyph: Glyph) => ({ terminal, name: terminal, label: "", fullLabel: "", glyph });
    const all = ["done", "ready", "working", "away", "failed", "starting", "stuck", "waiting"].map((g) => row(g, g as Glyph));
    expect(byUrgency(all).map((r) => r.glyph)).toEqual(["waiting", "stuck", "failed", "working", "starting", "ready", "done", "away"]);
  });

  it("finds nothing for a terminal that is not listed", () => {
    expect(locate(machines, "nope")).toBeUndefined();
  });

  describe("the Director conversation", () => {
    const conversation = (owner: string, extra: { deleted?: boolean; director?: boolean } = {}): AnyRecord => {
      const record = session(owner, "ds", "dw", "dt", "working", { deleted: extra.deleted });
      return { ...record, body: { ...record.body, director_thread: extra.director ?? true } } as AnyRecord;
    };

    it("is found by its terminal with no workspace record, named Director, on the machine that runs it", () => {
      const found = locate(machines, "dt", undefined, undefined, [conversation(OTHER)]);
      expect(found).toEqual({
        machine: machines[1],
        workspace: { id: "dw", name: "Director", branch: null, base: "", project: "Fleet", projectId: "", sessions: [], shells: [] },
        session: "ds",
        relay: true,
        name: "Director",
        label: "Working",
        fullLabel: "Working",
        glyph: "working",
      });
    });

    it("is not found once deleted, on a machine the fleet does not list, by another terminal, or for a session that is not the Director's", () => {
      expect(locate(machines, "dt", undefined, undefined, [conversation(OTHER, { deleted: true })])).toBeUndefined();
      expect(locate(machines, "dt", undefined, undefined, [conversation("machine-9")])).toBeUndefined();
      expect(locate(machines, "nope", undefined, undefined, [conversation(OTHER)])).toBeUndefined();
      expect(locate(machines, "dt", undefined, undefined, [conversation(OTHER, { director: false })])).toBeUndefined();
    });

    it("leaves a terminal of a listed workspace as it was", () => {
      expect(locate(machines, "t1", undefined, undefined, [conversation(OTHER)])?.workspace.name).toBe("fix login");
    });
  });
});

describe("briefs", () => {
  const records = [
    workspace(ME, "w1", "fix login"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "working"),
    terminal(ME, "t2", "w1"),
    session(ME, "s2", "w1", "t2", "idle"),
    terminal(ME, "t3", "w1"),
    session(ME, "s3", "w1", "t3", "waiting_for_you"),
  ];
  const briefs = {
    s1: { title: "fix the login bug", now: { kind: "tool" as const, text: "Edit src/login.ts" } },
    s2: { title: "add a test", now: { kind: "prompt" as const, text: "left over" } },
    s3: { title: null, now: { kind: "ask" as const, text: "Claude needs your permission to use Bash" } },
  };

  it("gives each session its first prompt as a title, so two sessions of one model read apart", () => {
    const [machine] = fleet(records, settings(), briefs);
    const list = rows(machine.workspaces[0]);
    expect(list.map((r) => [r.name, r.title])).toEqual([
      ["opus 1", "fix the login bug"],
      ["opus 2", "add a test"],
      ["opus 3", undefined],
    ]);
    expect(locate([machine], "t1")?.title).toBe("fix the login bug");
  });

  it("gives no time to a row that shows its factory run's step instead of its session's state", () => {
    const since = Date.now() - 3 * 3_600_000;
    const timed = [workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle", { since }), terminal(ME, "t2", "w1"), session(ME, "s2", "w1", "t2", "working", { since })];
    const [machine] = fleet(timed, settings());
    const own = rows(machine.workspaces[0]);
    expect(own.map((r) => r.since)).toEqual([since, since]);
    const gating = { ...machine.workspaces[0], factory: { run: "r1", step: "building", gating: true as const } };
    const list = rows(gating);
    const idle = list.find((r) => r.session === "s1");
    const working = list.find((r) => r.session === "s2");
    expect(idle?.label).toBe("Gate");
    expect(idle?.since).toBeUndefined();
    expect(working?.since).toBe(since);
  });

  it("says what a session is doing only while it is in a turn: starting, working, waiting or stuck", () => {
    const [machine] = fleet(records, settings(), briefs);
    const list = rows(machine.workspaces[0]);
    expect(list.map((r) => r.now?.text)).toEqual(["Edit src/login.ts", undefined, "Claude needs your permission to use Bash"]);
    const starting = [workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "starting")];
    const [early] = fleet(starting, settings(), { s1: { title: "fix the login bug", now: { kind: "prompt" as const, text: "fix the login bug" } } });
    expect(rows(early.workspaces[0])[0].now?.text).toBe("fix the login bug");
  });

  it("keeps what Claude said at the end of a turn only for a session that is idle or finished", () => {
    const said = "All done.";
    const finished = [...records, terminal(ME, "t4", "w1"), session(ME, "s4", "w1", "t4", "finished"), terminal(ME, "t5", "w1"), session(ME, "s5", "w1", "t5", "failed")];
    const all = Object.fromEntries(["s1", "s2", "s3", "s4", "s5"].map((id) => [id, { title: null, now: null, said }]));
    const [machine] = fleet(finished, settings(), all);
    expect(rows(machine.workspaces[0]).map((r) => r.said)).toEqual([undefined, said, undefined, said, undefined]);
  });

  it("shows the name a session was given in place of its first prompt, a peer's session too, and the first prompt once it has none", () => {
    const named = [
      ...records.map((r) => (r.kind === "session" && r.body.id === "s1" ? session(ME, "s1", "w1", "t1", "working", { name: "login redirect" }) : r)),
      terminal(OTHER, "t9", "w9"),
      workspace(OTHER, "w9", "far"),
      session(OTHER, "s9", "w9", "t9", "idle", { name: "far work" }),
    ];
    const listed = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "attic", address: "", key: "" }] });
    const view = fleet(named, listed, briefs);
    const mine = view.find((m) => m.id === ME)!;
    expect(rows(mine.workspaces[0]).map((r) => r.title)).toEqual(["login redirect", "add a test", undefined]);
    expect(locate(view, "t1")?.title).toBe("login redirect");
    const theirs = view.find((m) => m.id === OTHER)!;
    expect(rows(theirs.workspaces[0])[0].title).toBe("far work");
  });

  it("leaves a session with no brief, as a peer's is, as it was", () => {
    const [machine] = fleet(records, settings());
    expect(rows(machine.workspaces[0]).every((r) => r.title === undefined && r.now === undefined)).toBe(true);
  });
});

describe("the coordinator order", () => {
  const A = "00000000-0000-4000-8000-00000000000a";
  const B = "00000000-0000-4000-8000-00000000000b";
  const C = "00000000-0000-4000-8000-00000000000c";
  const named = (...ids: string[]) => ids.map((id) => ({ id, name: `m-${id.slice(-1)}`, address: "", key: "" }));
  const view = (machines: string[], priority: string[], online?: string[]) =>
    fleet([], settings({ machines: named(...machines), priority }), {}, online);
  const rank = (views: ReturnType<typeof view>) => Object.fromEntries(views.map((m) => [m.id.slice(-1), m.rank]));

  it("orders the listed machines by the priority, then the rest by id, and ranks no unlisted machine", () => {
    expect(coordinatorOrder([C], [A, B, C])).toEqual([C, A, B]);
    expect(coordinatorOrder([], [B, A])).toEqual([A, B]);
    expect(coordinatorOrder(["gone", B, B], [A, B, C])).toEqual([B, A, C]);
  });

  it("gives each listed machine its place, with a partial priority and an unlisted id in it", () => {
    expect(rank(view([A, B, C], [C, "gone", B]))).toEqual({ a: 2, b: 1, c: 0 });
    const unlisted = fleet([sampleOf("stranger")], settings({ machines: named(A), priority: [A] }));
    expect(unlisted.find((m) => m.id === "stranger")?.rank).toBeUndefined();
  });

  it("marks the first machine of the priority that is online as acting", () => {
    const views = view([A, B, C], [A, B, C], [B, C]);
    expect(views.filter((m) => m.acting).map((m) => m.id)).toEqual([B]);
  });

  it("marks the lowest online id when the priority names none that is online", () => {
    expect(view([A, B, C], [], [C, B]).find((m) => m.acting)?.id).toBe(B);
    expect(view([A, B, C], [A], [C, B]).find((m) => m.acting)?.id).toBe(B);
  });

  it("marks the first of the priority when nothing is online, and nothing when it is empty too", () => {
    expect(view([A, B], [B, A], []).find((m) => m.acting)?.id).toBe(B);
    expect(view([A, B], [], []).some((m) => m.acting)).toBe(false);
  });

  it("marks the machine the daemon says acts, over its own reading of the priority", () => {
    const views = fleet([], settings({ machines: named(A, B, C), priority: [A] }), {}, [A, B, C], undefined, { acting: C });
    expect(views.filter((m) => m.acting).map((m) => m.id)).toEqual([C]);
  });

  it("marks no machine when the state did not say which are online", () => {
    expect(view([A, B], [A, B]).some((m) => m.acting)).toBe(false);
  });
});

function sampleOf(owner: string): AnyRecord {
  return sample(owner, 1);
}

describe("a workspace's base, project and branch", () => {
  const commitOnly = (): AnyRecord => {
    const record = workspace(ME, "w1", "review a commit");
    if (record.kind === "workspace") record.body = { ...record.body, branch: "", base: "0123456789abcdef0123456789abcdef01234567" };
    return record;
  };

  it("carries its record's base and its project's id beside the project's name", () => {
    const [machine] = fleet([sample(ME, 1), workspace(ME, "w1", "fix login")], settings());
    expect(machine.workspaces[0]).toMatchObject({ project: "demo", projectId: "p1", base: "main" });
  });

  it("shows its branch, or the first 7 characters of its commit when its branch is empty", () => {
    const [machine] = fleet([sample(ME, 1), workspace(ME, "w2", "fix login"), commitOnly()], settings());
    expect(machine.workspaces.map(branchOf)).toEqual(["fix-login", "0123456"]);
  });

  it("has no branch for a workspace on a commit, and keeps the name of one on a branch", () => {
    const [machine] = fleet([sample(ME, 1), workspace(ME, "w2", "fix login"), commitOnly()], settings());
    expect(machine.workspaces.map((w) => w.branch)).toEqual(["fix-login", null]);
  });
});

describe("factoryRuns for a shadow council", () => {
  it("ties a shadow workspace to its live run, unlisted and not as its gate, and never to a held one", () => {
    const statuses = factoryStatus("p1", { o__r__9__3: ["w1", "x3"] }, { o__r__12__1: { kind: "stuck", workspaces: ["x9"] } });
    const runOf = factoryRuns(statuses);
    const at = (id: string, name: string, projectId = "p1") => runOf({ id, name, projectId } as WorkspaceView);
    for (const id of ["x1", "x3"]) {
      expect(at(id, "fac/9-3-s2")).toMatchObject({ run: "o__r__9__3", issue: 9, unlisted: true });
      expect(at(id, "fac/9-3-s2")?.gate).toBeUndefined();
      expect(builtByFactory(at(id, "fac/9-3-s2"))).toBe(false);
    }
    expect([at("x9", "fac/12-1-s1"), at("x1", "fac/9-2-s1"), at("x1", "fac/9-3-s1", "p2"), at("x1", "fac/9-3-a1")]).toEqual([undefined, undefined, undefined, undefined]);
  });
});

describe("factoryRuns", () => {
  it("marks a run's workspaces and its gate workspaces by the parts the daemon sent", () => {
    const statuses = factoryStatus("p1", { "run-9-3": ["w1"] });
    statuses.p1.runs[0].parts = { owner: "acme", repo: "foundry", issue: 9, attempt: 3 };
    const runOf = factoryRuns(statuses);
    const at = (id: string, name: string) => runOf({ id, name, projectId: "p1" } as WorkspaceView);
    expect(at("w1", "fac/9-3")).toMatchObject({ issue: 9, url: "https://github.com/acme/foundry/issues/9" });
    expect(at("w9", "fac/9-3-g1")).toMatchObject({ issue: 9, gate: true });
  });

  it("marks a prefixed run's workspaces with its key and no link, apart from the same number on GitHub", () => {
    const runOf = factoryRuns(factoryStatus("p1", { "acme__foundry__ISS-9__3": ["w1"], "acme__foundry__9__3": ["w2"] }));
    const at = (id: string, name: string) => runOf({ id, name, projectId: "p1" } as WorkspaceView);
    expect(at("w1", "fac/ISS-9-3")).toMatchObject({ run: "acme__foundry__ISS-9__3", issue: "ISS-9" });
    expect(at("w1", "fac/ISS-9-3")).not.toHaveProperty("url");
    expect(at("w8", "fac/ISS-9-3-g1")).toMatchObject({ run: "acme__foundry__ISS-9__3", gate: true });
    expect(at("w9", "fac/9-3-g1")).toMatchObject({ run: "acme__foundry__9__3", issue: 9, gate: true });
  });

  it("carries the title the daemon sent for a live run, a held run and the run's gate workspaces", () => {
    const statuses = factoryStatus("p1", { o__r__9__3: ["w1"] }, { o__r__12__1: { kind: "stuck", workspaces: ["w2"] }, o__r__14__1: { kind: "stuck", workspaces: ["w3"] } });
    statuses.p1.runs[0] = { ...statuses.p1.runs[0], title: "fix the cart" };
    statuses.p1.held_up[0] = { ...statuses.p1.held_up[0], title: "retry webhooks" };
    const runOf = factoryRuns(statuses);
    const at = (id: string, name: string) => runOf({ id, name, projectId: "p1" } as WorkspaceView);
    expect([at("w1", "fac/9-3")?.title, at("w9", "fac/9-3-g1")?.title, at("w2", "fac/12-1")?.title, at("w3", "fac/14-1")?.title]).toEqual(["fix the cart", "fix the cart", "retry webhooks", undefined]);
  });

  it("marks a gate workspace the run lists as its gate, and its build workspace as not", () => {
    const statuses = factoryStatus("p1", { "run-9-3": ["w1", "w9"] });
    const runOf = factoryRuns(statuses);
    const at = (id: string, name: string) => runOf({ id, name, projectId: "p1" } as WorkspaceView);
    expect(at("w9", "fac/9-3-g1")).toMatchObject({ run: "run-9-3", gate: true });
    expect(at("w1", "fac/9-3")?.gate).toBeUndefined();
    expect([builtByFactory(at("w9", "fac/9-3-g1")), builtByFactory(at("w1", "fac/9-3"))]).toEqual([true, true]);
  });
});

describe("the Release Manager's session", () => {
  const shown = (records: AnyRecord[]) => fleet(records, settings()).flatMap((m) => m.workspaces);
  const asked = [workspace(ME, "w1", "fac/release-manager", { branch: "" }), session(ME, "s1", "w1", "t1", "working"), terminal(ME, "t1", "w1")];

  it("reads as Release Manager", () => {
    expect(shown(asked).map((w) => w.name)).toEqual(["Release Manager"]);
  });

  it("reads as Release Manager once it has ended", () => {
    const ended = [workspace(ME, "w1", "fac/release-manager", { deleted: true, branch: "" }), { ...session(ME, "s1", "w1", "t1", "finished") }, terminal(ME, "t1", "w1", "exited", { deleted: true })];
    for (const r of ended) if (r.kind === "session") r.body.conversation = "c1";
    expect(settledSessions(ended, 1_800_000_000_000).map((s) => [s.name, s.workspace, s.run])).toEqual([["Release Manager", "Release Manager", undefined]]);
  });

  it("leaves a person's workspace of that name its own name", () => {
    expect(shown([workspace(ME, "w1", "fac/release-manager", { branch: "theirs" })]).map((w) => w.name)).toEqual(["fac/release-manager"]);
  });

  it("leaves every other workspace its own name", () => {
    const names = ["fac/12-1", "fac/12-1-director", "fac/release-manager-2", "release-manager"];
    expect(shown(names.map((name, i) => workspace(ME, `w${i}`, name))).map((w) => w.name).sort()).toEqual([...names].sort());
  });

  it("is no build session, whether or not the project has live runs", () => {
    const lives: Record<string, string[]>[] = [{}, { o__r__12__1: ["w2"] }];
    for (const live of lives) {
      const [marked] = withFactory(fleet(asked, settings()), factoryStatus("p1", live)).flatMap((m) => m.workspaces);
      expect(marked.factory).toBeUndefined();
      expect(builtByFactory(marked.factory)).toBe(false);
    }
  });
});

describe("a gate workspace's terminal", () => {
  const named = (name: string, extra: AnyRecord[] = []) => fleet([sample(ME, 1), workspace(ME, "w1", name), terminal(ME, "t1", "w1"), ...extra], settings());

  it("is named gate in a factory gate workspace, on its row and where it is located", () => {
    const machines = named("fac/22-1-g1");
    expect(rows(machines[0].workspaces[0]).map((r) => r.name)).toEqual(["gate"]);
    expect(locate(machines, "t1")?.name).toBe("gate");
  });

  it("numbers several gate terminals apart in opening order", () => {
    const [w] = named("fac/22-1-g2", [terminal(ME, "t2", "w1", "running", { version: 2 })])[0].workspaces;
    expect(rows(w).map((r) => r.name)).toEqual(["gate 1", "gate 2"]);
  });

  it("is named shell beside a session in a factory build workspace", () => {
    const [w] = named("fac/22-1", [terminal(ME, "t2", "w1", "running", { version: 2 }), session(ME, "s1", "w1", "t2", "working")])[0].workspaces;
    expect(rows(w).map((r) => [r.terminal, r.name])).toEqual([
      ["t2", "opus"],
      ["t1", "shell"],
    ]);
  });

  it("is named shell in any other workspace", () => {
    expect(rows(named("my-branch")[0].workspaces[0]).map((r) => r.name)).toEqual(["shell"]);
  });

  it("says the factory archives the gate with its workspace, where another workspace says shell", () => {
    const statuses = factoryStatus("p1", { o__r__22__1: ["w2"] });
    const [gate] = rows(withFactory(named("fac/22-1-g1"), statuses)[0].workspaces[0]);
    expect([gate.label, gate.fullLabel]).toEqual(["Gate", "Open — Gate. The factory archives this workspace, and this gate with it, when the run moves on."]);
  });
});

describe("a workspace's setup terminal", () => {
  const shellsOf = (name: string, setup: string | null, extra: AnyRecord[]) => fleet([sample(ME, 1), workspace(ME, "w1", name, { setup }), ...extra], settings())[0].workspaces[0];
  const names = (name: string, setup: string | null, extra: AnyRecord[]) => shellsOf(name, setup, extra).shells.map((t) => [t.id, t.name]);
  const t1 = terminal(ME, "t1", "w1");
  const t2 = terminal(ME, "t2", "w1", "running", { version: 2 });
  const t3 = terminal(ME, "t3", "w1", "running", { version: 3 });

  it("is named setup, and the shell beside it shell", () => {
    expect(names("add search", "t1", [t1, t2])).toEqual([
      ["t1", "setup"],
      ["t2", "shell"],
    ]);
  });

  it("is named setup beside two shells, which are numbered among themselves", () => {
    expect(names("add search", "t1", [t1, t2, t3]).map(([, n]) => n)).toEqual(["setup", "shell 1", "shell 2"]);
    expect(names("add search", "t2", [t1, t2, t3]).map(([, n]) => n)).toEqual(["shell 1", "setup", "shell 2"]);
  });

  it("leaves the shells named as before when the workspace has no setup terminal, or its setup terminal is gone", () => {
    expect(names("add search", null, [t1, t2]).map(([, n]) => n)).toEqual(["shell 1", "shell 2"]);
    expect(names("add search", "t0", [t1, t2]).map(([, n]) => n)).toEqual(["shell 1", "shell 2"]);
    expect(names("add search", "t1", [terminal(ME, "t1", "w1", "exited", { deleted: true }), t2, t3]).map(([, n]) => n)).toEqual(["shell 1", "shell 2"]);
  });

  it("keeps the name gate in a gate workspace, numbered as before", () => {
    expect(names("fac/22-1-g1", "t1", [t1, t2]).map(([, n]) => n)).toEqual(["gate 1", "gate 2"]);
  });

  it("is named setup on its row and where it is located", () => {
    const machines = fleet([sample(ME, 1), workspace(ME, "w1", "add search", { setup: "t1" }), t1, t2], settings());
    expect(rows(machines[0].workspaces[0]).map((r) => r.name)).toEqual(["setup", "shell"]);
    expect(locate(machines, "t1")?.name).toBe("setup");
  });

  it("says the factory archives this setup with a build workspace, and this shell beside it", () => {
    const statuses = factoryStatus("p1", { o__r__22__1: ["w1"] });
    const [setup, shell] = rows(withFactory(fleet([sample(ME, 1), workspace(ME, "w1", "fac/22-1", { setup: "t1" }), t1, t2], settings()), statuses)[0].workspaces[0]);
    expect(setup.fullLabel).toBe("Open — Building. The factory archives this workspace, and this setup with it, when the run moves on.");
    expect(shell.fullLabel).toBe("Open — Building. The factory archives this workspace, and this shell with it, when the run moves on.");
  });

  it("says the factory archives this gate in a gate workspace, setup or not", () => {
    const statuses = factoryStatus("p1", { o__r__22__1: ["w2"] });
    const [gate] = rows(withFactory(fleet([sample(ME, 1), workspace(ME, "w1", "fac/22-1-g1", { setup: "t1" }), t1], settings()), statuses)[0].workspaces[0]);
    expect(gate.fullLabel).toBe("Open — Gate. The factory archives this workspace, and this gate with it, when the run moves on.");
  });
});

describe("a factory run's stage", () => {
  const run = "o__r__1027__2";
  const records = (): AnyRecord[] => [
    sample(ME, 1),
    workspace(ME, "w1", "fac/1027-2"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "finished"),
    terminal(ME, "t2", "w1"),
    session(ME, "s2", "w1", "t2", "working"),
    terminal(ME, "t3", "w1"),
    session(ME, "s3", "w1", "t3", "waiting_for_you"),
    terminal(ME, "t4", "w1"),
    session(ME, "s4", "w1", "t4", "idle"),
    terminal(ME, "sh1", "w1", "exited", { exit_code: 0 }),
    terminal(ME, "sh2", "w1", "exited", { exit_code: 2 }),
    terminal(ME, "sh3", "w1"),
  ];
  const workspaceIn = (statuses: Record<string, FactoryStatus>) => withFactory(fleet(records(), settings()), statuses)[0].workspaces[0];
  const labels = (statuses: Record<string, FactoryStatus>) => rows(workspaceIn(statuses)).map((r) => [r.terminal, r.label]);

  it("says what a stuck run is stuck on, cut short, on each terminal at rest, with the whole reason beside it", () => {
    const reason = "gate red: make check fails on main, see the gate log for the failing target";
    const statuses = factoryStatus("p1", {}, { [run]: { kind: "stuck", workspaces: ["w1"], reason } });
    const short = "Stuck · gate red: make check…";
    expect(labels(statuses)).toEqual([
      ["t1", short],
      ["t2", "Working"],
      ["t3", "Needs you"],
      ["t4", short],
      ["sh1", short],
      ["sh2", short],
      ["sh3", short],
    ]);
    expect(rows(workspaceIn(statuses))[0].fullLabel).toBe(`Stuck · ${reason}`);
    expect(rows(workspaceIn(statuses))[5].fullLabel).toBe(`Failed · exit 2 — Stuck · ${reason}`);
    expect(rows(workspaceIn(statuses))[1].fullLabel).toBe("Working");
  });

  it("gives a label that already says the whole reason as its own uncut words", () => {
    const statuses = factoryStatus("p1", {}, { [run]: { kind: "stuck", workspaces: ["w1"], reason: "make check fails on main" } });
    const [ended] = rows(workspaceIn(statuses));
    expect([ended.label, ended.fullLabel]).toEqual(["Stuck · make check fails on main", "Stuck · make check fails on main"]);
  });

  it("cuts a reason with no word break in its second half at the room itself", () => {
    const stage = runStage({ run, held: "stuck", reason: "npm ERR! /Users/ci/work/foundry/web/node_modules/vite" })!;
    expect(stage.label).toBe("Stuck · npm ERR! /Users/ci/work…");
    expect(stage.label).toHaveLength(32);
    expect(stage.full).toBe("Stuck · npm ERR! /Users/ci/work/foundry/web/node_modules/vite");
  });

  it("says needs info with the reason's first line, and a run held up with no reason by its kind alone", () => {
    const info = factoryStatus("p1", {}, { [run]: { kind: "needs_info", workspaces: ["w1"], reason: "Which API version?\nThe issue names two." } });
    expect(runStage(factoryRuns(info)(workspaceIn(info))!)).toEqual({ label: "Needs info · Which API version?", full: "Needs info · Which API version?\nThe issue names two." });
    expect(runStage({ run, held: "stuck", reason: " " })).toEqual({ label: "Stuck", full: "Stuck" });
  });

  it("says a live run's step in words, with the gate attempt it is on while it builds", () => {
    expect(runStage({ run, step: "building" })?.label).toBe("Building");
    expect(runStage({ run, step: "building", gateTries: 2 })?.label).toBe("Building · gate attempt 3");
    expect(runStage({ run, step: "building", gating: true })?.label).toBe("Gate");
    expect(runStage({ run, step: "building", gating: true, gateTries: 1 })?.label).toBe("Gate · attempt 2");
    expect(runStage({ run, step: "pr-open", gateTries: 1 })?.label).toBe("Waiting for merge");
    expect(runStage({ run, step: "pr-open" })?.label).toBe("Waiting for merge");
    expect(runStage({ run, step: "claimed" })?.label).toBe("Claimed");
    expect(runStage({ run, step: "triage" })?.label).toBe("Triage");
    expect(runStage({ run, step: "merge-queue" })?.label).toBe("Merge queue");
    expect(runStage({ run })).toBeUndefined();
  });

  it("says Gate for a run's gate workspace whatever step the run is at, with no attempt for a gate left behind by a send-back", () => {
    expect(runStage({ run, step: "building", gate: true })?.label).toBe("Gate");
    expect(runStage({ run, step: "building", gate: true, gateTries: 1 })?.label).toBe("Gate");
    expect(runStage({ run, step: "building", gate: true, gating: true, gateTries: 1 })?.label).toBe("Gate · attempt 2");
    expect(runStage({ run, step: "pr-open", gate: true, gateTries: 1 })?.label).toBe("Gate");
    expect(runStage({ run, step: "pr-open", gating: true, gateTries: 1 })?.label).toBe("Gate");
    expect(runStage({ run, step: "pr-open", gate: true, gating: true, gateTries: 1 })?.label).toBe("Gate");
  });

  it("carries a live run's step and gate tries from its status, and names its stage on its terminals that ended", () => {
    const statuses = factoryStatus("p1", { [run]: ["w1"] });
    statuses.p1.runs[0].gate_retries_used = 1;
    expect(workspaceIn(statuses).factory).toMatchObject({ step: "building", gateTries: 1 });
    const building = "Building · gate attempt 2";
    const has = (stage: string) => ` — ${stage}. The factory runs this session and archives its workspace when the run moves on.`;
    const shellHas = (stage: string) => ` — ${stage}. The factory archives this workspace, and this shell with it, when the run moves on.`;
    expect(labels(statuses).map(([, label]) => label)).toEqual([building, "Working", "Needs you", building, building, building, building]);
    expect(rows(workspaceIn(statuses)).map((r) => r.fullLabel)).toEqual([
      building,
      "Working",
      "Needs you",
      `Ready${has(building)}`,
      building,
      `Failed · exit 2 — ${building}`,
      `Open${shellHas(building)}`,
    ]);
    expect(rows(workspaceIn(statuses)).map((r) => r.glyph)).toEqual(["done", "working", "waiting", "ready", "done", "failed", "ready"]);
    expect(needingRows(workspaceIn(statuses))).toEqual([]);
  });

  it("reads a plain Building and Waiting for merge on a live run's ready session", () => {
    const building = rows(workspaceIn(factoryStatus("p1", { [run]: ["w1"] })))[3];
    expect([building.label, building.fullLabel]).toEqual(["Building", "Ready — Building. The factory runs this session and archives its workspace when the run moves on."]);
    const open = factoryStatus("p1", { [run]: ["w1"] });
    open.p1.runs[0].step = "pr-open";
    const [ready, shell] = [rows(workspaceIn(open))[3], rows(workspaceIn(open))[6]];
    expect([ready.label, ready.fullLabel]).toEqual(["Waiting for merge", "Ready — Waiting for merge. The factory runs this session and archives its workspace when the run moves on."]);
    expect([shell.label, shell.fullLabel]).toEqual(["Waiting for merge", "Open — Waiting for merge. The factory archives this workspace, and this shell with it, when the run moves on."]);
  });

  it("keeps a held-up run's ready session's reason, and a live run's working session Working", () => {
    const held = factoryStatus("p1", {}, { [run]: { kind: "stuck", workspaces: ["w1"], reason: "make check fails on main" } });
    const [, , , ready] = rows(workspaceIn(held));
    expect([ready.label, ready.fullLabel]).toEqual(["Stuck · make check fails on main", "Stuck · make check fails on main"]);
    const [, working] = rows(workspaceIn(factoryStatus("p1", { [run]: ["w1"] })));
    expect([working.label, working.fullLabel]).toEqual(["Working", "Working"]);
  });

  it("keeps a live run's starting and unreachable sessions in their own state", () => {
    const fresh = [sample(ME, 1), workspace(ME, "w1", "fac/1027-2"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "starting"), terminal(ME, "t2", "w1"), session(ME, "s2", "w1", "t2", "unreachable")];
    const live = withFactory(fleet(fresh, settings()), factoryStatus("p1", { [run]: ["w1"] }))[0].workspaces[0];
    expect(rows(live).map((r) => [r.label, r.fullLabel])).toEqual([
      ["Starting", "Starting"],
      ["Unreachable", "Unreachable"],
    ]);
  });

  it("leaves a workspace no run tends with its terminals' own labels", () => {
    const own = rows(fleet(records(), settings())[0].workspaces[0]);
    expect(own.map((r) => r.label)).toEqual(["Ended", "Working", "Needs you", "Ready", "Ended", "Failed · exit 2", "Open"]);
    expect(own.every((r) => r.fullLabel === r.label)).toBe(true);
  });
});

describe("apply and what machines hold", () => {
  const held = (logins: string[]): MachineHeld => ({ logins, skill: true, default: logins[0] ?? null, gateway: { key: true, management: false }, vims: null });

  it("keeps held and capabilities from a state message", () => {
    const message: UiMessage = { ...(full([]) as Extract<UiMessage, { type: "state" }>), held: { m1: held(["os-factory"]) }, protocols: { m1: 7 }, capabilities: { m1: { machine_settings: true, hosts: false } } };
    const state = apply(emptyState, message);
    expect(state.held).toEqual({ m1: held(["os-factory"]) });
    expect(state.capabilities).toEqual({ m1: { machine_settings: true, hosts: false } });
  });

  it("gives empty maps for a state without them", () => {
    let state = apply(emptyState, { ...(full([]) as Extract<UiMessage, { type: "state" }>), held: { m1: held(["a"]) }, capabilities: { m1: { machine_settings: true, hosts: true } } });
    state = apply(state, full([]));
    expect(state.held).toEqual({});
    expect(state.capabilities).toEqual({});
    expect(emptyState.held).toEqual({});
    expect(emptyState.capabilities).toEqual({});
  });

  it("replaces one machine's held on a held message and leaves the others", () => {
    let state = apply(emptyState, { ...(full([]) as Extract<UiMessage, { type: "state" }>), held: { m1: held(["a"]), m2: held(["b"]) } });
    state = apply(state, { type: "held", protocol: 6, machine: "m1", held: held(["c"]) });
    expect(state.held.m1.logins).toEqual(["c"]);
    expect(state.held.m2.logins).toEqual(["b"]);
  });
});

describe("needingRows", () => {
  const records = [sample(ME, 1), workspace(ME, "w1", "a"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "finished"), terminal(ME, "t2", "w1"), session(ME, "s2", "w1", "t2", "waiting_for_you")];
  const first = (m: ReturnType<typeof fleet>) => m[0].workspaces[0];

  it("returns the terminals that wait, are stuck or failed, most urgent first", () => {
    expect(needingRows(first(fleet(records, settings()))).map((r) => r.terminal)).toEqual(["t2"]);
  });

  it("returns none for a held-up run none of whose terminals needs you", () => {
    const held = withFactory(fleet(records.slice(0, 4), settings()), factoryStatus("p1", {}, { o__r__1__1: { kind: "stuck", workspaces: ["w1"] } }));
    expect(needingRows(first(held))).toEqual([]);
  });

  it("returns a held-up run's terminal that waits, and none for a live run's", () => {
    const held = withFactory(fleet(records, settings()), factoryStatus("p1", {}, { o__r__1__1: { kind: "stuck", workspaces: ["w1"] } }));
    expect(needingRows(first(held)).map((r) => r.terminal)).toEqual(["t2"]);
    const live = withFactory(fleet(records, settings()), factoryStatus("p1", { o__r__1__1: ["w1"] }));
    expect(needingRows(first(live))).toEqual([]);
  });
});

describe("apply and the relay records", () => {
  const relaySession = (session: string, generation: number, overrides: Partial<HostSession> = {}): HostSession => ({
    session,
    generation,
    owner: OTHER,
    workspace: "w9",
    project: "p1",
    task: { kind: "manual" },
    state: "waiting_for_you",
    offset: 0,
    prompts: 1,
    steps: { launch: 1, capture: 0, kill: 0, wake: 0 },
    keyboard: { holder: "person" },
    power: "asleep",
    ...overrides,
  });
  const manual = (workspace: string, overrides: Partial<ManualWorkspace> = {}): ManualWorkspace => ({
    workspace,
    owner: OTHER,
    name: "foundry-manual-ab12",
    project: "p1",
    branch: "tom/relay",
    source: "tpl_foundry@sha256:aa",
    power: "asleep",
    ...overrides,
  });
  const hosts = (sessions: HostSession[], workspaces: ManualWorkspace[]): UiMessage => ({ type: "host_records", protocol: 1, sessions, workspaces });

  it("keeps the newest relay sessions and manual workspaces the socket sent, and a later message replaces them whole", () => {
    let state = apply(apply(emptyState, full([])), hosts([relaySession("s1", 1)], [manual("w9")]));
    expect(state.hostSessions).toEqual([relaySession("s1", 1)]);
    expect(state.hostWorkspaces).toEqual([manual("w9")]);
    state = apply(state, hosts([relaySession("s1", 2, { owner: ME })], [manual("w9", { setup_failed: true })]));
    expect(state.hostSessions).toEqual([relaySession("s1", 2, { owner: ME })]);
    expect(state.hostWorkspaces).toEqual([manual("w9", { setup_failed: true })]);
  });

  it("keeps the relay records through a record, a settings, a held and a status message", () => {
    let state = apply(apply(emptyState, full([])), hosts([relaySession("s1", 1)], [manual("w9")]));
    const before = { sessions: state.hostSessions, workspaces: state.hostWorkspaces };
    state = apply(state, one(workspace(ME, "w1", "a")));
    state = apply(state, { type: "settings", protocol: 1, settings: settings({ seq: 9 }) });
    state = apply(state, said(status("p1", 1)));
    state = apply(state, { type: "held", protocol: 1, machine: OTHER, held: { logins: [], skill: true, default: null, gateway: { key: true, management: false }, vims: null } });
    expect(state.held[OTHER]).toBeDefined();
    expect(state.hostSessions).toBe(before.sessions);
    expect(state.hostWorkspaces).toBe(before.workspaces);
  });

  it("drops the relay records on a state message, which the daemon follows with the records it holds", () => {
    let state = apply(apply(emptyState, full([])), hosts([relaySession("s1", 1)], [manual("w9")]));
    state = apply(state, full([workspace(ME, "w1", "a")]));
    expect(state.hostSessions).toBeUndefined();
    expect(state.hostWorkspaces).toBeUndefined();
  });

  it("keeps the relay records it had on a state that withholds them, until they are sent or a later state says nothing", () => {
    const withheld = { ...full([workspace(ME, "w1", "a")]), hosts_withheld: true } as UiMessage;
    const known = apply(apply(emptyState, full([])), hosts([relaySession("s1", 1)], [manual("w9")]));
    const state = apply(apply(known, withheld), withheld);
    expect(state.records).toHaveLength(1);
    expect(state.hostsWithheld).toBe(true);
    expect(state.hostSessions).toEqual([relaySession("s1", 1)]);
    expect(state.hostWorkspaces).toEqual([manual("w9")]);
    expect(terminalRunning(state, "s1")).toBe(true);

    const sent = apply(state, hosts([], []));
    expect([sent.hostSessions, sent.hostWorkspaces]).toEqual([[], []]);
    const plain = apply(state, full([]));
    expect([plain.hostSessions, plain.hostWorkspaces]).toEqual([undefined, undefined]);
  });

  it("drops the held statuses on a state that withholds relay records, which the daemon follows with each still believed", () => {
    const known = apply(emptyState, said(status("p1", 1)));
    expect(apply(known, { ...full([]), hosts_withheld: true } as UiMessage).factory).toEqual({});
  });

  it("knows relay records are withheld from the state that says so, until they are sent or a later state says nothing", () => {
    const withheld = { ...full([]), hosts_withheld: true } as UiMessage;
    let state = apply(emptyState, withheld);
    expect(state.hostsWithheld).toBe(true);
    state = apply(state, one(workspace(ME, "w1", "a")));
    expect(state.hostsWithheld).toBe(true);
    expect(apply(state, hosts([], [])).hostsWithheld).toBeFalsy();
    expect(apply(state, full([])).hostsWithheld).toBeFalsy();
  });

  it("leaves an older daemon's UI, which is sent no relay records, with none and the rest as it was", () => {
    let state = apply(emptyState, full([workspace(ME, "w1", "a")]));
    state = apply(state, said(status("p1", 1)));
    state = apply(state, one(workspace(ME, "w2", "b")));
    expect(state.hostSessions).toBeUndefined();
    expect(state.hostWorkspaces).toBeUndefined();
    expect(state.records).toHaveLength(2);
    expect(state.factory?.p1.generation).toBe(1);
  });
});

describe("rows and locate caching", () => {
  it("reuses the computed rows array and located entry for an immutable fleet snapshot", () => {
    const records: AnyRecord[] = [sample(ME, 1)];
    for (let i = 0; i < 40; i += 1) {
      records.push(workspace(ME, `w-${i}`, `ws-${i}`));
      records.push(terminal(ME, `t-${i}`, `w-${i}`, "running"));
      records.push(session(ME, `s-${i}`, `w-${i}`, `t-${i}`, "working", { model: "sonnet" }));
    }
    const machines = fleet(records, settings(), {}, [ME]);
    const firstWorkspace = machines[0].workspaces[0];
    expect(rows(firstWorkspace)).toBe(rows(firstWorkspace));
    expect(locate(machines, "t-39")).toBe(locate(machines, "t-39"));
    expect(locate(machines, "missing")).toBeUndefined();
  });

  it("applies a burst of messages in applyBatch identically to sequential apply", () => {
    const initial = apply(emptyState, full([workspace(ME, "w1", "alpha", { version: 1 }), sample(ME, 2)]));
    const messages: UiMessage[] = [
      one(sample(ME, 3)),
      one(sample(ME, 4)),
      one(workspace(ME, "w2", "beta", { version: 5 })),
      one(workspace(ME, "w1", "alpha-2", { version: 6 })),
      one(workspace(ME, "w1", "stale", { version: 2 })),
      said(status("p1", 7)),
      { type: "held", protocol: 1, machine: ME, held: { logins: ["octo"], skill: true, default: null, gateway: null, vims: null } },
      { type: "settings", protocol: 1, settings: settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] }), acting: OTHER },
      { type: "settings", protocol: 1, settings: settings() },
      { type: "host_records", protocol: 1, sessions: [], workspaces: [] },
      one(workspace(ME, "w3", "before reset", { version: 8 })),
      full([workspace(ME, "w9", "after reset", { version: 1 }), sample(OTHER, 1)]),
      one(workspace(ME, "w9", "after reset 2", { version: 2 })),
      one(sample(OTHER, 2)),
      { type: "held", protocol: 1, machine: OTHER, held: { logins: [], skill: false, default: null, gateway: null, vims: null } },
      one(workspace(ME, "w10", "last", { version: 3 })),
    ];
    const batched = applyBatch(initial, messages);
    const sequential = messages.reduce((acc, m) => apply(acc, m), initial);
    expect(batched).toEqual(sequential);
    expect(applyBatch(batched, [one(workspace(ME, "w9", "stale", { version: 1 })), one(sample(OTHER, 1))])).toBe(batched);
  });
});

describe("a relay session's shown state", () => {
  const relay = (state: HostSession["state"]): HostSession => ({
    session: "s1",
    generation: 1,
    owner: OTHER,
    workspace: "w9",
    project: "p1",
    task: { kind: "manual" },
    state,
    offset: 0,
    prompts: 1,
    steps: { launch: 1, capture: 0, kill: 0, wake: 0 },
    keyboard: { holder: "person" },
    power: "asleep",
  });
  const owner = (status: MachineView["status"]) => [{ id: OTHER, status } as MachineView];

  it("shows the session's own state while its owner answers", () => {
    expect(relayState(relay("working"), owner("online"))).toBe("working");
  });

  it("shows unreachable when its owner machine is offline", () => {
    expect(relayState(relay("working"), owner("offline"))).toBe("unreachable");
  });

  it("shows unreachable when the session says so", () => {
    expect(relayState(relay("unreachable"), owner("online"))).toBe("unreachable");
  });

  it("shows the session's own state when its owner is not listed", () => {
    expect(relayState(relay("idle"), [])).toBe("idle");
  });

  it("finds the owner machine by the session's owner id", () => {
    const machines = [{ id: ME, status: "online" } as MachineView, ...owner("offline")];
    expect(relayOwner(relay("working"), machines)).toBe(machines[1]);
    expect(relayOwner(relay("working"), [machines[0]])).toBeUndefined();
  });
});

describe("fleet-wide machine counts and orders", () => {
  const machine = (id: string, extra: Partial<MachineView> = {}): MachineView => ({ id, name: id, listed: true, status: "online", sample: null, workspaces: [], ...extra });
  const facts = (update_ready: string | null) => ({ version: "1.0.0", update_ready, update_refused: null }) as MachineView["sample"];

  it("counts the offline machines", () => {
    expect(offlineCount([machine("a"), machine("b", { status: "offline" }), machine("c", { status: "offline" })])).toBe(2);
    expect(offlineCount([])).toBe(0);
  });

  it("orders the ranked machines by rank and leaves out the unranked", () => {
    const ranked = rankedMachines([machine("c", { rank: 2 }), machine("x"), machine("a", { rank: 0 }), machine("b", { rank: 1 })]);
    expect(ranked.map((m) => m.id)).toEqual(["a", "b", "c"]);
  });

  it("lists the release each listed machine has waiting", () => {
    const ready = machine("a", { sample: facts("v2.0.0") });
    const unlisted = machine("b", { listed: false, sample: facts("v2.0.0") });
    const none = machine("c", { sample: facts(null) });
    expect(waitingReleases([ready, unlisted, none, machine("d")])).toEqual([{ machine: ready, tag: "v2.0.0" }]);
  });
});

describe("fleet and settled sessions", () => {
  const NOW = 1_800_000_000_000;
  const DAY = 24 * 60 * 60 * 1000;
  const talked = (record: AnyRecord, conversation = "c1"): AnyRecord => (record.kind === "session" ? { ...record, body: { ...record.body, conversation } } : record);
  const two = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
  const view = (records: AnyRecord[], shared = settings()) => fleet(records, shared, {}, undefined, undefined, { now: NOW });
  const settledOf = (records: AnyRecord[], shared = settings()) => view(records, shared).map((m) => (m.settled ?? []).map((s) => s.id));

  it("lists a session ended with End as one settled entry, named for its workspace, and not as the workspace's ended one", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "auth-fix"),
      terminal(ME, "t1", "w1", "running", { deleted: true, version: 3 }),
      talked(session(ME, "s1", "w1", "t1", "failed", { version: 4, since: NOW - 1000 })),
    ];
    const [machine] = view(records);
    expect(machine.settled).toEqual([{ id: "s1", terminal: "t1", model: "opus", name: "auth-fix", workspace: "auth-fix", workspaceId: "w1", state: "failed", since: NOW - 1000 }]);
    expect(machine.workspaces[0].sessions).toEqual([]);
    expect(machine.workspaces[0].ended).toBeUndefined();
  });

  it("lists a session cleared after it finished as one settled entry, named by its rename", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "auth-fix"),
      talked(session(ME, "s1", "w1", "t1", "finished", { version: 3, since: NOW - DAY, name: "login bug" })),
      terminal(ME, "t1", "w1", "exited", { exit_code: 0, deleted: true, version: 4 }),
    ];
    const [machine] = view(records);
    expect(machine.settled?.map((s) => [s.id, s.name, s.workspace])).toEqual([["s1", "login bug", "auth-fix"]]);
    expect(machine.workspaces[0].ended).toBeUndefined();
  });

  it("keeps the workspace's ended slot for a session without a conversation when Clear N ended in it sweeps settled ones too", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "auth-fix"),
      talked(session(ME, "s1", "w1", "t1", "finished", { version: 2, since: NOW - 1000 })),
      talked(session(ME, "s2", "w1", "t2", "failed", { version: 5, since: NOW - 1000 }), "c2"),
      session(ME, "s3", "w1", "t3", "finished", { version: 3, since: NOW - 1000 }),
      terminal(ME, "t1", "w1", "exited", { deleted: true, version: 6 }),
      terminal(ME, "t2", "w1", "exited", { deleted: true, version: 7 }),
      terminal(ME, "t3", "w1", "exited", { deleted: true, version: 8 }),
    ];
    const [machine] = view(records);
    expect(machine.settled?.map((s) => s.id)).toEqual(["s2", "s1"]);
    expect(machine.workspaces[0].sessions).toEqual([]);
    expect(machine.workspaces[0].ended).toEqual({ model: "opus", state: "finished", since: NOW - 1000 });
  });

  it("keeps a gate's settled session in its workspace's ended slot, and lists it with the issue and the part it judged", () => {
    const gate = { run: "original-solutions__foundry__3001__1", k: 1, part: "criteria", head: "68a0f0c" };
    const ended = talked(session(ME, "s1", "w1", "t1", "finished", { version: 3, since: NOW - 1000 }));
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "fac/3001-1-g1"),
      terminal(ME, "t1", "w1", "exited", { deleted: true, version: 4 }),
      { ...ended, body: { ...ended.body, gate } } as AnyRecord,
    ];
    const [machine] = view(records);
    expect(machine.workspaces[0].ended).toEqual({ model: "opus", state: "finished", since: NOW - 1000 });
    expect(machine.settled?.map((s) => [s.id, s.gate])).toEqual([["s1", "gate #3001 · criteria"]]);
  });

  it("lists a session whose workspace was archived, with the deleted workspace's name", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "auth-fix", { deleted: true, version: 9 }),
      terminal(ME, "t1", "w1", "exited", { deleted: true, version: 7 }),
      talked(session(ME, "s1", "w1", "t1", "failed", { version: 8, since: NOW - 1000 })),
    ];
    const [machine] = view(records);
    expect(machine.workspaces).toEqual([]);
    expect(machine.settled?.map((s) => [s.id, s.name, s.workspace, s.archived])).toEqual([["s1", "auth-fix", "auth-fix", true]]);
  });

  it("keeps a session and drops a shell cleared together", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "auth-fix"),
      talked(session(ME, "s1", "w1", "t1", "finished", { version: 3, since: NOW - 1000 })),
      terminal(ME, "t1", "w1", "exited", { deleted: true, version: 4 }),
      terminal(ME, "t2", "w1", "exited", { deleted: true, version: 5 }),
    ];
    const [machine] = view(records);
    expect(machine.settled?.map((s) => s.terminal)).toEqual(["t1"]);
    expect(machine.workspaces[0].shells).toEqual([]);
    expect(machine.workspaces[0].ended).toBeUndefined();
  });

  it("orders each machine's settled sessions by their owner's record version, newest first", () => {
    const records = [
      sample(ME, 1),
      sample(OTHER, 1),
      workspace(ME, "w1", "a"),
      workspace(OTHER, "w2", "b"),
      talked(session(ME, "s1", "w1", "t1", "failed", { version: 9, since: NOW - 3 * DAY })),
      talked(session(ME, "s2", "w1", "t2", "failed", { version: 4, since: NOW - 1000 })),
      talked(session(OTHER, "s3", "w2", "t3", "failed", { version: 2, since: NOW - 1000 })),
      talked(session(ME, "s4", "w1", "t4", "finished", { version: 12, since: NOW - 2 * DAY })),
      terminal(ME, "t1", "w1", "exited", { deleted: true, version: 3 }),
      terminal(ME, "t2", "w1", "exited", { deleted: true, version: 3 }),
      terminal(OTHER, "t3", "w2", "exited", { deleted: true, version: 3 }),
      terminal(ME, "t4", "w1", "exited", { deleted: true, version: 3 }),
    ];
    expect(settledOf(records, two)).toEqual([["s4", "s1", "s2"], ["s3"]]);
  });

  it("leaves out a settled session that ended 7 days ago or more by the browser's clock, and keeps one whose owner gave no time", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "a"),
      talked(session(ME, "s1", "w1", "t1", "failed", { version: 5, since: NOW - 7 * DAY })),
      talked(session(ME, "s2", "w1", "t2", "failed", { version: 4, since: NOW - 7 * DAY + 1 })),
      talked(session(ME, "s3", "w1", "t3", "failed", { version: 3 })),
      terminal(ME, "t1", "w1", "exited", { deleted: true, version: 3 }),
      terminal(ME, "t2", "w1", "exited", { deleted: true, version: 3 }),
      terminal(ME, "t3", "w1", "exited", { deleted: true, version: 3 }),
    ];
    expect(settledOf(records)).toEqual([["s2", "s3"]]);
  });

  it("lists a settled session only once its state is ended, since its time is the old state's until then", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "a"),
      terminal(ME, "t1", "w1", "running", { deleted: true, version: 3 }),
      talked(session(ME, "s1", "w1", "t1", "idle", { version: 2, since: NOW - 8 * DAY })),
    ];
    const [machine] = view(records);
    expect(machine.settled).toEqual([]);
    expect(machine.workspaces[0].sessions).toEqual([]);
    expect(machine.workspaces[0].ended).toBeUndefined();
  });

  it("lists nothing for a deleted session, an empty conversation or a terminal still there", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "a"),
      talked(session(ME, "s1", "w1", "t1", "failed", { version: 4, deleted: true, since: NOW - 1000 })),
      talked(session(ME, "s2", "w1", "t2", "failed", { version: 4, since: NOW - 1000 }), ""),
      talked(session(ME, "s3", "w1", "t3", "finished", { version: 4, since: NOW - 1000 })),
      terminal(ME, "t1", "w1", "exited", { deleted: true, version: 3 }),
      terminal(ME, "t2", "w1", "exited", { deleted: true, version: 3 }),
      terminal(ME, "t3", "w1", "exited", { version: 3 }),
    ];
    const [machine] = view(records);
    expect(machine.settled).toEqual([]);
    expect(machine.workspaces[0].sessions.map((s) => s.id)).toEqual(["s3"]);
    expect(machine.workspaces[0].ended?.state).toBe("failed");
  });

  it("shows no settled sessions for a machine the machine list does not hold, as it shows none of its workspaces", () => {
    const records = [
      sample(OTHER, 1),
      workspace(OTHER, "w2", "b"),
      terminal(OTHER, "t3", "w2", "exited", { deleted: true, version: 3 }),
      talked(session(OTHER, "s3", "w2", "t3", "failed", { version: 4, since: NOW - 1000 })),
    ];
    expect(settledOf(records)).toEqual([[], []]);
  });
});

describe("machine pause", () => {
  const two = settings({
    machines: [
      { id: ME, name: "studio", address: "", key: "" },
      { id: OTHER, name: "laptop", address: "", key: "" },
    ],
    priority: [ME, OTHER],
  });

  it("marks a machine paused when the shared settings pause it, and leaves the others unmarked", () => {
    const machines = fleet([sample(ME, 1), sample(OTHER, 1)], { ...two, paused: [OTHER] });
    expect(machines.find((m) => m.id === OTHER)?.paused).toBe(true);
    expect(machines.find((m) => m.id === ME)?.paused).toBeFalsy();
  });

  it("marks no machine paused when the settings come from a daemon that carries no pause", () => {
    const machines = fleet([sample(ME, 1), sample(OTHER, 1)], two);
    expect(machines.every((m) => !m.paused)).toBe(true);
  });
});

describe("a factory build session", () => {
  const NOW = 1_800_000_000_000;
  const RUN = "o__r__12__1";
  const built = (id: string, terminalId: string, run: string | undefined, version: number): AnyRecord => {
    const record = session(ME, id, "w1", terminalId, "failed", { version, since: NOW - 1000 });
    return { ...record, body: { ...record.body, conversation: `c-${id}`, ...(run && { run }) } } as AnyRecord;
  };
  const records = [
    sample(ME, 1),
    workspace(ME, "w1", "fac/12-1"),
    terminal(ME, "t1", "w1", "exited", { deleted: true, version: 3 }),
    terminal(ME, "t2", "w1", "exited", { deleted: true, version: 3 }),
    built("s1", "t1", RUN, 5),
    built("s2", "t2", undefined, 4),
  ];
  const listed = (statuses: Record<string, FactoryStatus> | undefined) => withFactory(fleet(records, settings(), {}, undefined, undefined, { now: NOW }), statuses)[0].settled;
  const factoryOf = (extra: Partial<FactoryStatus>): Record<string, FactoryStatus> => ({ p1: { ...status("p1", 1), ...extra } });

  it("lists a stuck run's ended build session whose terminal record is deleted, with its run", () => {
    expect(listed(factoryOf({ held_up: [heldUp({ run: RUN, kind: "stuck", retryable: true, approved_at: "2026-12-01T00:00:00Z" })] }))).toEqual([
      { id: "s1", terminal: "t1", model: "opus", name: "fac/12-1", workspace: "fac/12-1", workspaceId: "w1", state: "failed", since: NOW - 1000, run: RUN, project: "p1", stuck: "Stuck. Retry for a fresh run." },
      { id: "s2", terminal: "t2", model: "opus", name: "fac/12-1", workspace: "fac/12-1", workspaceId: "w1", state: "failed", since: NOW - 1000 },
    ]);
  });

  it.each([
    ["a pr-open run", factoryOf({ runs: [liveRun({ run: RUN, step: "pr-open", pr_url: "https://github.com/o/r/pull/3" })] })],
    ["a building run", factoryOf({ runs: [liveRun({ run: RUN, workspaces: ["w1"] })] })],
    ["a needs-info run", factoryOf({ held_up: [heldUp({ run: RUN, kind: "needs_info" })] })],
    ["another run that is stuck", factoryOf({ held_up: [heldUp({ run: "o__r__13__1", kind: "stuck" })] })],
    ["a run no status names", factoryOf({})],
  ])("leaves out the build session of %s, and keeps a person's settled session", (_, statuses) => {
    expect(listed(statuses)?.map((s) => s.id)).toEqual(["s2"]);
  });

  it.each([
    ["no factory status has arrived at all", undefined],
    ["its project's status has not arrived yet", { p2: status("p2", 1) }],
  ])("keeps the build session listed while its run's status is unknown, as its page stays open, and does not call it stuck: %s", (_, statuses) => {
    expect(listed(statuses)?.map((s) => s.id)).toEqual(["s1", "s2"]);
    expect(listed(statuses)?.find((s) => s.id === "s1")?.stuck).toBeUndefined();
  });

  it.each([
    ["a stuck run", factoryOf({ held_up: [heldUp({ run: RUN, kind: "stuck" })] })],
    ["a pr-open run", factoryOf({ runs: [liveRun({ run: RUN, step: "pr-open", pr_url: "https://github.com/o/r/pull/3" })] })],
    ["a needs-info run", factoryOf({ held_up: [heldUp({ run: RUN, kind: "needs_info" })] })],
    ["a run no status names", factoryOf({})],
    ["a run whose project's status has not arrived", { p2: status("p2", 1) }],
    ["no factory status at all", undefined],
  ])("lists the build session of %s exactly when its page is kept open", (_, statuses) => {
    const s1 = settledSessions(records, NOW).find((s) => s.id === "s1")!;
    const shown = listed(statuses)?.some((s) => s.id === "s1");
    expect(shown).toBe(!buildSessionLetGo(statuses)(s1));
  });

  it.each([
    ["a building run", factoryOf({ runs: [liveRun({ run: RUN, workspaces: ["w1"] })] })],
    ["a pr-open run", factoryOf({ runs: [liveRun({ run: RUN, step: "pr-open", pr_url: "https://github.com/o/r/pull/3" })] })],
    ["a stuck run", factoryOf({ held_up: [heldUp({ run: RUN, kind: "stuck" })] })],
    ["no factory status at all", undefined],
  ])("keeps the workspace's ended slot for the build session of %s, not for a person's session with a conversation", (_, statuses) => {
    const [machine] = withFactory(fleet(records, settings(), {}, undefined, undefined, { now: NOW }), statuses);
    expect(machine.workspaces[0].ended).toEqual({ model: "opus", state: "failed", since: NOW - 1000 });
  });

  it.each([
    ["stuck", "a stuck run", factoryOf({ held_up: [heldUp({ run: RUN, kind: "stuck" })] }), "p1"],
    ["stuck", "a stuck run whose workspace's project is not known", factoryOf({ held_up: [heldUp({ run: RUN, kind: "stuck" })] }), undefined],
    ["gone", "a building run", factoryOf({ runs: [liveRun({ run: RUN, workspaces: ["w1"] })] }), "p1"],
    ["gone", "a pr-open run", factoryOf({ runs: [liveRun({ run: RUN, step: "pr-open", pr_url: "https://github.com/o/r/pull/3" })] }), "p1"],
    ["gone", "a needs-info run", factoryOf({ held_up: [heldUp({ run: RUN, kind: "needs_info" })] }), "p1"],
    ["gone", "a run its project's status does not name", factoryOf({}), "p1"],
    ["unknown", "a run whose project has no status", factoryOf({}), "p2"],
    ["unknown", "a run whose workspace's project is not known", factoryOf({}), undefined],
    ["unknown", "a run with no factory status at all", undefined, "p1"],
  ])("buildSessionHeld reads %s for %s", (held, _, statuses, project) => {
    expect(buildSessionHeld(statuses)(RUN, project)).toBe(held);
  });

  it("leaves the workspace's ended slot empty when its only ended session with a conversation is a person's", () => {
    const [machine] = fleet(records.filter((r) => !(r.kind === "session" && r.body.id === "s1")), settings(), {}, undefined, undefined, { now: NOW });
    expect(machine.workspaces[0].ended).toBeUndefined();
  });

  it("lists a stuck run's build session in another project's status too", () => {
    const statuses = { ...factoryOf({}), p2: { ...status("p2", 1), held_up: [heldUp({ run: RUN, kind: "stuck" })] } };
    expect(listed(statuses)?.map((s) => s.id)).toEqual(["s1", "s2"]);
  });

  describe("that a lost resume left behind as the next attempt", () => {
    const NEXT = "o__r__12__2";
    const left = (run: string, resumedFrom?: string): AnyRecord[] => {
      const record = built("s3", "t1", run, 6);
      return [...records.filter((r) => !(r.kind === "session" && r.body.id === "s1")), { ...record, body: { ...record.body, ...(resumedFrom && { resumed_from: resumedFrom }) } } as AnyRecord];
    };
    const RESUME_ONLY = "Stuck. Resume it.";
    const stuckRun = factoryOf({ held_up: [heldUp({ run: RUN, kind: "stuck", sessions: ["s1"], approved_at: "2026-12-01T00:00:00Z" })] });
    const listedOf = (of: AnyRecord[], statuses: Record<string, FactoryStatus>) => withFactory(fleet(of, settings(), {}, undefined, undefined, { now: NOW }), statuses)[0].settled?.map((s) => [s.id, s.run, s.stuck]);

    it("is listed as the stuck run's build session, and its page stays open", () => {
      const of = left(NEXT, "s1");
      expect(listedOf(of, stuckRun)).toEqual([["s3", RUN, RESUME_ONLY], ["s2", undefined, undefined]]);
      expect(buildSessionLetGo(stuckRun)(settledSessions(of, NOW).find((s) => s.id === "s3")!)).toBe(false);
    });

    it.each([
      ["a session of the next attempt that resumed nothing", left(NEXT), stuckRun],
      ["a session two attempts on", left("o__r__12__3", "s1"), stuckRun],
      ["a session of another issue's next attempt", left("o__r__13__2", "s1"), stuckRun],
      ["the replacement once the run is no longer stuck", left(NEXT, "s1"), factoryOf({})],
    ])("does not list %s", (_, of, statuses) => {
      expect(listedOf(of, statuses)).toEqual([["s2", undefined, undefined]]);
      expect(buildSessionLetGo(statuses)(settledSessions(of, NOW).find((s) => s.id === "s3")!)).toBe(true);
    });

    it("is listed under its own run once that attempt is the stuck one", () => {
      const statuses = factoryOf({ held_up: [heldUp({ run: NEXT, kind: "stuck", sessions: ["s3"], approved_at: "2026-12-01T00:00:00Z" })] });
      expect(listedOf(left(NEXT, "s1"), statuses)).toEqual([["s3", NEXT, RESUME_ONLY], ["s2", undefined, undefined]]);
    });
  });
});

describe("the model version a session ran", () => {
  const NOW = 1_800_000_000_000;

  it("names a workspace's sessions, numbered only when they ran the same version", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "a"),
      ...(["claude-opus-5-6", "claude-opus-4-8", "claude-opus-5-6", undefined, "gpt-5.5-codex"] as const).flatMap((ran_model, i) => [
        terminal(ME, `t${i}`, "w1", "running", { version: i + 1 }),
        session(ME, `s${i}`, "w1", `t${i}`, "idle", { ran_model }),
      ]),
    ];
    const [w] = fleet(records, settings())[0].workspaces;
    expect(rows(w).map((r) => r.name)).toEqual(["opus 5.6 1", "opus 4.8", "opus 5.6 2", "opus", "gpt-5.5-codex"]);
    expect(w.sessions.map((s) => s.model)).toEqual(["opus 5.6", "opus 4.8", "opus 5.6", "opus", "gpt-5.5-codex"]);
  });

  it("is on a settled session and on a workspace's ended one", () => {
    const gone = session(ME, "s1", "w1", "t1", "finished", { ran_model: "claude-opus-5-6", since: NOW - 1000 });
    const records = [sample(ME, 1), workspace(ME, "w1", "a"), terminal(ME, "t1", "w1", "running", { deleted: true })];
    const view = (record: AnyRecord) => fleet([...records, record], settings(), {}, undefined, undefined, { now: NOW })[0];
    expect(view(gone).workspaces[0].ended).toEqual({ model: "opus 5.6", state: "finished", since: NOW - 1000 });
    const talked = { ...gone, body: { ...gone.body, conversation: "c1" } } as AnyRecord;
    expect(view(talked).settled).toMatchObject([{ id: "s1", model: "opus 5.6", ranModel: "claude-opus-5-6" }]);
  });
});

describe("workspaceIn", () => {
  const machines = fleet([sample(ME, 1), sample(OTHER, 1), workspace(ME, "w1", "one"), workspace(OTHER, "w2", "two")], settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] }));

  it("gives a workspace with the machine that holds it", () => {
    expect(workspaceIn(machines, "w2")?.workspace.id).toBe("w2");
    expect(workspaceIn(machines, "w2")?.machine.id).toBe(OTHER);
  });

  it("gives nothing for a workspace no machine holds", () => {
    expect(workspaceIn(machines, "w3")).toBeUndefined();
  });
});

describe("the state snapshot without its unreferenced deleted records", () => {
  const NOW = 1_800_000_000_000;
  const { cases } = JSON.parse(stateSnapshot) as { cases: { about: string; kept: boolean; record: AnyRecord }[] };
  const [first, second] = [cases[0].record.owner, cases[1].record.owner];
  const everything = cases.map((c) => c.record);
  const kept = cases.filter((c) => c.kept).map((c) => c.record);
  const both = settings({ machines: [{ id: first, name: "studio", address: "", key: "" }, { id: second, name: "laptop", address: "", key: "" }] });
  const view = (records: AnyRecord[], online?: string[]) => fleet(records, both, {}, online, undefined, { now: NOW });

  it("leaves records out", () => {
    expect(kept.length).toBeLessThan(everything.length);
  });

  it.each([undefined, [], [first], [first, second]])("shows the same fleet, with %j online", (online) => {
    const shown = view(kept, online);
    expect(shown).toEqual(view(everything, online));
    expect(shown.map((m) => m.workspaces.length)).toEqual([2, 1]);
  });

  it("lists the same settled sessions, each with its archived workspace's name and project", () => {
    const settled = settledSessions(kept, NOW);
    expect(settled).toEqual(settledSessions(everything, NOW));
    expect(settled.map((s) => [s.name, s.workspace, s.archived ?? false, s.project])).toEqual([
      ["settled", "settled", true, undefined],
      ["live", "live", false, undefined],
      ["build", "build", true, "00000000-0000-4000-8000-0000000000a1"],
      ["renamed", "other-settled", true, undefined],
    ]);
  });
});
