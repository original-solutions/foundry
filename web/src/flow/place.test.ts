import { describe, expect, it } from "vitest";
import type { AnyRecord, FactoryStatus, FactoryWaiting, HeldUp, HostSession, LiveRun, ManualWorkspace, ProjectFactory, SessionState, Shipping } from "../api";
import type { AttentionItem } from "../attention/attention";
import type { RunQueue } from "../generated/wire";
import { fleet, withFactory } from "../fleet";
import { runDead } from "../slots";
import { ME, OTHER, factoryStatus, heldUp, liveRun, session, settings, terminal, waitingIssue, workspace } from "../test-fixtures";
import { todosOf } from "./asks";
import { COLUMNS, type Column, type FlowBoard, type FlowCard, type FlowInput, ageText, flowBoard, headers, qualifierAge, stoppable, topBlocker, unlocks, upNextGroups } from "./place";

const SETTINGS = settings({
  machines: [
    { id: ME, name: "studio", address: "127.0.0.1", key: "" },
    { id: OTHER, name: "mini", address: "127.0.0.2", key: "" },
  ],
  projects: [
    { id: "p1", name: "demo", repo: "https://github.com/o/r" },
    { id: "p2", name: "two", repo: "https://github.com/o/s" },
  ],
});

const RUN = "o__r__12__1";
const ISSUE = "https://github.com/o/r/issues/12";
const MIN = 60_000;

type Build = Partial<Omit<FlowInput, "machines" | "versions">> & { online?: string[] };

function build(extra: Build = {}): FlowBoard {
  const { online = [ME, OTHER], ...input } = extra;
  const records = input.records ?? [];
  const machines = withFactory(fleet(records, SETTINGS, {}, online), input.statuses);
  const versions = new Map<string, number>(records.flatMap((r): [string, number][] => (r.kind === "session" || r.kind === "terminal" ? [[r.body.id, r.version]] : [])));
  return flowBoard({
    machines,
    statuses: undefined,
    attention: [],
    hostSessions: [],
    hostWorkspaces: [],
    prs: {},
    projects: SETTINGS.projects,
    projectFactory: {},
    versions,
    records,
    synced: true,
    onHost: {},
    ...input,
  });
}

function status(project: string, extra: Partial<FactoryStatus> = {}): FactoryStatus {
  return { ...factoryStatus(project, {})[project], ...extra };
}

function statuses(...list: FactoryStatus[]): Record<string, FactoryStatus> {
  return Object.fromEntries(list.map((s) => [s.project, s]));
}

const runs = (...live: LiveRun[]) => statuses(status("p1", { runs: live }));

const all = (board: FlowBoard): FlowCard[] => Object.values(board.columns).flat();

function card(board: FlowBoard, key: string): FlowCard {
  const found = all(board).filter((c) => c.key === key);
  expect(found).toHaveLength(1);
  return found[0];
}

const keys = (board: FlowBoard, column: Column) => board.columns[column].map((c) => c.key);

function item(id: string, extra: Partial<AttentionItem> = {}): AttentionItem {
  return { id, kind: "session_waiting", project: null, machine: ME, machine_name: "studio", what: `what ${id}`, todo: "", terminal: null, issue_url: null, pr_url: null, retryable: false, ...extra };
}

function hostSession(id: string, ws: string, extra: Partial<HostSession> = {}): HostSession {
  return {
    session: id,
    generation: 1,
    owner: OTHER,
    workspace: ws,
    project: "p1",
    task: { kind: "manual" },
    state: "working",
    offset: 0,
    prompts: 0,
    steps: { launch: 0, capture: 0, kill: 0, wake: 0 },
    keyboard: { holder: "person" },
    power: "running",
    ...extra,
  };
}

function manual(ws: string, extra: Partial<ManualWorkspace> = {}): ManualWorkspace {
  return { workspace: ws, owner: OTHER, name: `task ${ws}`, project: "p1", branch: "b", source: "main", power: "running", ...extra };
}

function shipping(state: "open" | "merged" | "closed", draft = false): Shipping {
  return { branch: "b", pushed: true, unpushed: 0, pr: { number: 5, title: "x", url: "https://github.com/o/r/pull/5", state, draft, checks: "passing", review: "none" }, unreachable: false, at_head: true };
}

function manualWith(state: SessionState, extra: { version?: number; since?: number; ws?: string; owner?: string } = {}): AnyRecord[] {
  const ws = extra.ws ?? "w1";
  return [workspace(extra.owner ?? ME, ws, `task ${ws}`), session(extra.owner ?? ME, `s-${ws}`, ws, `t-${ws}`, state, { version: extra.version, since: extra.since })];
}

const factory = (priority: ProjectFactory["priority"]): ProjectFactory => ({ on: true, logins: [], paused: false, priority });

const SEAT_NAMES = ["intent", "correctness", "shipping risk"];

function shadowOf(k: number, extra: { run?: string; states?: SessionState[]; names?: (string | undefined)[]; since?: number[] } = {}): AnyRecord[] {
  const ws = `x${k}`;
  const names = extra.names ?? SEAT_NAMES;
  return [
    workspace(OTHER, ws, `${extra.run ?? "fac/12-1"}-s${k}`),
    ...names.map((name, i) => session(OTHER, `${ws}-${i}`, ws, `t-${ws}-${i}`, extra.states?.[i] ?? "working", { version: 10 * k + i, name, since: extra.since?.[i] })),
  ];
}

describe("shadow council", () => {
  const building = [workspace(ME, "w1", "fac/12-1"), session(ME, "s1", "w1", "t1", "working", { version: 90 })];
  const shadows = [...shadowOf(2), ...shadowOf(1)];

  it("puts a live run with two shadow workspaces of three seats each on one card", () => {
    const board = build({ records: [...building, ...shadows], statuses: runs(liveRun({ run: RUN, workspaces: ["w1"] })) });
    expect(all(board).map((c) => c.key)).toEqual([RUN]);
    const c = card(board, RUN);
    expect(c.shadows?.map((s) => [s.number, s.workspace, s.seats.length])).toEqual([
      [1, "x1", 3],
      [2, "x2", 3],
    ]);
    expect(c.workspaces.map((w) => w.workspace.id)).toEqual(["w1"]);
    expect(c.terminals.map((t) => t.terminal)).toEqual(["t1"]);
  });

  it("orders the seats correctness, shipping risk, intent, and calls one with no name a seat", () => {
    const board = build({ records: [...building, ...shadowOf(1), ...shadowOf(2, { names: [undefined, "intent"] })], statuses: runs(liveRun({ run: RUN, workspaces: ["w1"] })) });
    expect(card(board, RUN).shadows?.map((s) => s.seats.map((seat) => seat.seat))).toEqual([
      ["correctness", "shipping risk", "intent"],
      ["intent", "seat"],
    ]);
  });

  it("orders two seats on one lens by their number, ten after two, each lens still in its place", () => {
    const names = ["intent 2", "correctness 10", "shipping risk", "correctness 2", undefined, "intent 1", "correctness 1"];
    const board = build({ records: [...building, ...shadowOf(1, { names })], statuses: runs(liveRun({ run: RUN, workspaces: ["w1"] })) });
    expect(card(board, RUN).shadows?.[0]?.seats.map((seat) => seat.seat)).toEqual(["correctness 1", "correctness 2", "correctness 10", "shipping risk", "intent 1", "intent 2", "seat"]);
  });

  it("speaks for a council by its most urgent seat, and by the lowest version between equals", () => {
    const board = build({ records: [...building, ...shadowOf(1, { states: ["idle", "waiting_for_you", "working"] }), ...shadowOf(2)], statuses: runs(liveRun({ run: RUN, workspaces: ["w1"] })) });
    expect(card(board, RUN).shadows?.map((s) => s.top.terminal)).toEqual(["t-x1-1", "t-x2-0"]);
  });

  it("leaves a shadow workspace with no session out of the councils and off the board", () => {
    const board = build({ records: [...building, ...shadowOf(1, { names: [] })], statuses: runs(liveRun({ run: RUN, workspaces: ["w1"] })) });
    expect(all(board).map((c) => c.key)).toEqual([RUN]);
    expect(card(board, RUN).shadows).toBeUndefined();
  });

  it.each([
    ["building", {}],
    ["gate", { step: "building", gating: true }],
    ["pr-open", { step: "pr-open", pr_url: "https://github.com/o/r/pull/5" }],
  ] as [string, Partial<LiveRun>][])("changes neither the column, the title nor the lead at the %s step", (_, extra) => {
    const statuses = runs(liveRun({ run: RUN, workspaces: ["w1"], title: "Fix it", ...extra }));
    const urgent = shadowOf(1, { states: ["failed", "stuck", "waiting_for_you"] });
    const attention = [item("session:x1-0", { terminal: "t-x1-0" }), item("session:x1-1", { terminal: "t-x1-1" })];
    const without = card(build({ records: building, statuses }), RUN);
    const board = build({ records: [...building, ...urgent], statuses, attention });
    expect(all(board)).toHaveLength(1);
    const { shadows: joined, ...rest } = card(board, RUN);
    expect(joined).toHaveLength(1);
    expect(rest).toEqual(without);
    expect(rest.lead?.terminal).toBe("t1");
  });

  it("gives a run with no other workspace no lead and no workspace of its own", () => {
    const c = card(build({ records: shadows, statuses: runs(liveRun({ run: RUN })) }), RUN);
    expect([c.lead, c.workspaces, c.terminals, c.shadows?.length]).toEqual([undefined, [], [], 2]);
  });

  it.each([
    ["is over", undefined],
    ["is held up", statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "stuck", workspaces: ["x1"] })] }))],
    ["is another attempt", runs(liveRun({ run: "o__r__12__2" }))],
    ["is in another project", statuses(status("p2", { runs: [liveRun({ run: RUN })] }))],
  ])("keeps a named card for a shadow whose run %s", (_, given) => {
    const c = card(build({ records: shadowOf(1), statuses: given }), "x1");
    expect([c.kind, c.column, c.title]).toEqual(["manual", "building", "Shadow council 1 · #12"]);
    expect(c.workspaces.map((w) => w.workspace.id)).toEqual(["x1"]);
    expect(c.shadows?.map((s) => s.seats.map((seat) => seat.seat))).toEqual([["correctness", "shipping risk", "intent"]]);
    expect(c.lead?.terminal).toBe("t-x1-0");
  });

  it("moves a shadow's own card to Need you when a seat waits", () => {
    const attention = [item("session:x1-0", { terminal: "t-x1-0" })];
    const board = build({ records: shadowOf(1, { states: ["waiting_for_you"] }), attention });
    expect(keys(board, "need")).toEqual(["x1"]);
  });
});

describe("card identity", () => {
  it("gives a live run with no workspace on the fleet its own card keyed by run id", () => {
    const board = build({ statuses: runs(liveRun({ run: RUN, title: "Fix it" })) });
    const c = card(board, RUN);
    expect(c.kind).toBe("run");
    expect(c.column).toBe("building");
    expect(c.workspaces).toEqual([]);
    expect(c.project).toBe("p1");
    expect(c.issue).toBe(12);
    expect(c.issueUrl).toBe(ISSUE);
    expect(c.title).toBe("Fix it");
    expect(c.run?.item.run).toBe(RUN);
    expect(c.run?.held).toBeUndefined();
  });

  it("merges the one workspace a run lists and makes no manual card for it", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), session(ME, "s1", "w1", "t1", "working")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"] })) });
    const c = card(board, RUN);
    expect(c.workspaces.map((w) => [w.workspace.id, w.machine?.id])).toEqual([["w1", ME]]);
    expect(c.terminals.map((t) => t.terminal)).toEqual(["t1"]);
    expect(all(board).some((x) => x.key === "w1")).toBe(false);
  });

  it("merges two listed workspaces on different machines, each with its machine", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), workspace(OTHER, "w2", "fac/12-1-f1")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1", "w2"] })) });
    expect(card(board, RUN).workspaces.map((w) => [w.workspace.id, w.machine?.id])).toEqual([
      ["w1", ME],
      ["w2", OTHER],
    ]);
    expect(all(board)).toHaveLength(1);
  });

  it("merges a gate workspace tied to the run by name", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), workspace(OTHER, "g1", "fac/12-1-g1")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"], gating: true })) });
    expect(card(board, RUN).workspaces.map((w) => w.workspace.id)).toEqual(["w1", "g1"]);
    expect(all(board)).toHaveLength(1);
  });

  it("gives a Vims run with no fleet workspace a card in its step column", () => {
    const board = build({ statuses: runs(liveRun({ run: RUN, host: { kind: "vims", workspace: "vm-1", unreachable: false } })) });
    expect(card(board, RUN).column).toBe("building");
  });

  it("gives a held run whose workspace is gone a card from its own fields", () => {
    const board = build({ statuses: statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "stuck", workspaces: ["gone"], title: "Held title" })] })) });
    const c = card(board, RUN);
    expect(c.column).toBe("need");
    expect(c.title).toBe("Held title");
    expect(c.run?.held).toBe("stuck");
    expect(c.workspaces).toEqual([]);
  });

  it("titles the Release Manager's card by its name and puts it on no run", () => {
    const board = build({ records: [workspace(ME, "w1", "fac/release-manager", { branch: "" }), session(ME, "s-w1", "w1", "t-w1", "working")], statuses: runs(liveRun({ run: RUN })) });
    const found = card(board, "w1");
    expect(found).toMatchObject({ kind: "manual", title: "Release Manager" });
    expect(found.run).toBeUndefined();
  });

  it("gives every fleet workspace no run claims a manual card keyed by its id", () => {
    const board = build({ records: manualWith("working") });
    const c = card(board, "w1");
    expect(c.kind).toBe("manual");
    expect(c.project).toBe("p1");
    expect(c.title).toBe("task w1");
    expect(c.workspaces.map((w) => w.machine?.id)).toEqual([ME]);
  });

  it("does not claim a workspace for a run of another project", () => {
    const records = [workspace(ME, "w1", "fac/12-1", { project: "p2" }), session(ME, "s1", "w1", "t1", "working")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"] })) });
    expect(card(board, RUN).workspaces).toEqual([]);
    expect(card(board, "w1").kind).toBe("manual");
  });

  describe("relays", () => {
    it("makes a manual card for a manual relay, keyed by its workspace, from the newest generation", () => {
      const board = build({
        hostSessions: [hostSession("vs1", "vw1", { state: "waiting_for_you" }), hostSession("vs1", "vw1", { generation: 2, state: "working" })],
        hostWorkspaces: [manual("vw1")],
      });
      const c = card(board, "vw1");
      expect(c.kind).toBe("manual");
      expect(c.title).toBe("task vw1");
      expect(c.workspaces.map((w) => [w.workspace.id, w.machine?.id])).toEqual([["vw1", OTHER]]);
      expect(c.terminals).toMatchObject([{ kind: "session", terminal: "vs1", state: "working" }]);
      expect(c.column).toBe("building");
    });

    it("makes no card for a factory host session or a manual session without its workspace", () => {
      const board = build({
        hostSessions: [hostSession("vs1", "vw1", { task: { kind: "factory", run: "o__r__99__1" } }), hostSession("vs2", "vw2")],
        hostWorkspaces: [manual("vw1")],
      });
      expect(all(board).filter((c) => c.kind === "manual")).toEqual([]);
    });

    it("reads a relay session unreachable when its state is unreachable", () => {
      const board = build({ hostSessions: [hostSession("vs1", "vw1", { state: "unreachable" })], hostWorkspaces: [manual("vw1")] });
      expect(card(board, "vw1").terminals[0].state).toBe("unreachable");
      expect(card(board, "vw1").column).toBe("need");
    });

    it("reads a relay session unreachable when its owner machine is offline", () => {
      const board = build({ online: [ME], hostSessions: [hostSession("vs1", "vw1", { state: "working" })], hostWorkspaces: [manual("vw1")] });
      expect(card(board, "vw1").terminals[0].state).toBe("unreachable");
      expect(card(board, "vw1").column).toBe("need");
    });
  });

  describe("ending relays", () => {
    it("puts a relay whose workspace is removed off the board with no card", () => {
      const board = build({ hostSessions: [hostSession("vs1", "vw1")], hostWorkspaces: [manual("vw1", { removed: true })] });
      expect(all(board)).toEqual([]);
      expect(board.offBoard).toEqual(["vw1"]);
    });

    it("puts a relay whose removal was asked off the board with no card", () => {
      const board = build({ hostSessions: [hostSession("vs1", "vw1")], hostWorkspaces: [manual("vw1", { removal_asked: true })] });
      expect(all(board)).toEqual([]);
      expect(board.offBoard).toEqual(["vw1"]);
    });
  });

  describe("ready entries", () => {
    it("gives each ready entry an Up next card keyed project#issue", () => {
      const entry: FactoryWaiting = waitingIssue({ issue: 40, title: "Next one" });
      const board = build({ statuses: statuses(status("p1", { ready: [entry] })) });
      const c = card(board, "p1#40");
      expect(c.kind).toBe("ready");
      expect(c.column).toBe("next");
      expect(c.ready).toEqual(entry);
      expect(c.title).toBe("Next one");
      expect(c.issue).toBe(40);
      expect(c.issueUrl).toBe("https://github.com/o/r/issues/40");
      expect(c.blocked).toBe(false);
      expect(c.terminals).toEqual([]);
    });

    it("drops a ready entry that duplicates a live run", () => {
      const board = build({ statuses: statuses(status("p1", { runs: [liveRun({ run: RUN })], ready: [waitingIssue({ issue: 12 })] })) });
      expect(all(board).map((c) => c.key)).toEqual([RUN]);
    });

    it("drops a ready entry that duplicates a held run", () => {
      const board = build({ statuses: statuses(status("p1", { held_up: [heldUp({ run: RUN })], ready: [waitingIssue({ issue: 12 })] })) });
      expect(all(board).map((c) => c.key)).toEqual([RUN]);
    });

    it("keeps a ready entry whose issue number has a run only in another project", () => {
      const board = build({ statuses: statuses(status("p1", { runs: [liveRun({ run: RUN })] }), status("p2", { ready: [waitingIssue({ issue: 12 })] })) });
      expect(card(board, "p2#12").column).toBe("next");
    });
  });

  describe("feedback waiting", () => {
    it("marks a Building run's card and makes no card of its own", () => {
      const board = build({ statuses: statuses(status("p1", { runs: [liveRun({ run: RUN, pr_url: "https://github.com/o/r/pull/3" })], feedback_waiting: [waitingIssue({ issue: 12, run: RUN })] })) });
      expect(all(board)).toHaveLength(1);
      expect(card(board, RUN).column).toBe("building");
      expect(card(board, RUN).feedbackWaiting).toBe(true);
    });

    it("marks a Ready for merge run's card", () => {
      const board = build({ statuses: statuses(status("p1", { runs: [liveRun({ run: RUN, step: "pr-open" })], feedback_waiting: [waitingIssue({ issue: 12, run: RUN })] })) });
      expect(card(board, RUN).column).toBe("merge");
      expect(card(board, RUN).feedbackWaiting).toBe(true);
    });

    it("marks a run's card through an entry with no run by its issue number", () => {
      const board = build({ statuses: statuses(status("p1", { runs: [liveRun({ run: RUN, pr_url: "https://github.com/o/r/pull/3" })], feedback_waiting: [waitingIssue({ issue: 12 })] })) });
      expect(card(board, RUN).feedbackWaiting).toBe(true);
    });

    it("does not mark a run's card through an entry with no run for another issue", () => {
      const board = build({ statuses: statuses(status("p1", { runs: [liveRun({ run: RUN, pr_url: "https://github.com/o/r/pull/3" })], feedback_waiting: [waitingIssue({ issue: 13 })] })) });
      expect(card(board, RUN).feedbackWaiting).toBe(false);
    });

    it("leaves other cards unmarked", () => {
      const board = build({ statuses: runs(liveRun({ run: RUN })) });
      expect(card(board, RUN).feedbackWaiting).toBe(false);
    });
  });
});

describe("joins", () => {
  it("joins an item through its terminal to the manual card holding it", () => {
    const board = build({ records: manualWith("working"), attention: [item("a1", { terminal: "t-w1" })] });
    const c = card(board, "w1");
    expect(c.items.map((i) => i.id)).toEqual(["a1"]);
    expect(c.column).toBe("need");
    expect(all(board)).toHaveLength(1);
  });

  it("joins an item through its terminal to a run card, which moves to Need you", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), session(ME, "s1", "w1", "t1", "working")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"] })), attention: [item("a1", { kind: "keyboard_held", terminal: "t1" })] });
    expect(card(board, RUN).items.map((i) => i.id)).toEqual(["a1"]);
    expect(card(board, RUN).column).toBe("need");
  });

  it("joins a run item to the card of the run its id names", () => {
    const ids: [string, string][] = [
      [`run_stuck:${RUN}`, "run_stuck"],
      [`run_needs_info:${RUN}`, "run_needs_info"],
      [`gate_infra:${RUN}`, "gate_infra"],
      [`run_stuck:${RUN}:unreadable`, "run_stuck"],
    ];
    for (const [id, kind] of ids) {
      for (const issue_url of [null, ISSUE, "https://github.com/o/r/issues/99"]) {
        const board = build({
          statuses: statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "stuck" })] })),
          attention: [item(id, { kind, issue_url })],
        });
        expect(card(board, RUN).items.map((i) => i.id)).toEqual([id]);
        expect(all(board)).toHaveLength(1);
      }
    }
  });

  it("prefers the terminal join over the run the id names", () => {
    const board = build({ records: manualWith("working"), statuses: runs(liveRun({ run: RUN })), attention: [item(`run_stuck:${RUN}`, { kind: "run_stuck", terminal: "t-w1", issue_url: ISSUE })] });
    expect(card(board, "w1").items).toHaveLength(1);
    expect(card(board, RUN).items).toHaveLength(0);
  });

  it("joins a factory Vims session item to its run's card", () => {
    const board = build({
      statuses: runs(liveRun({ run: RUN, host: { kind: "vims", workspace: "vm-1", unreachable: false } })),
      hostSessions: [hostSession("vs1", "vw9", { task: { kind: "factory", run: RUN } })],
      attention: [item("session_stuck:vs1", { kind: "session_stuck" })],
    });
    expect(card(board, RUN).items.map((i) => i.id)).toEqual(["session_stuck:vs1"]);
    expect(card(board, RUN).column).toBe("need");
    expect(card(board, RUN).terminals.map((t) => t.terminal)).toEqual(["vs1"]);
    expect(card(board, RUN).lead?.terminal).toBe("vs1");
    expect(all(board)).toHaveLength(1);
  });

  it("joins a manual Vims session item to its relay card once", () => {
    const board = build({
      hostSessions: [hostSession("vs1", "vw1", { state: "stuck" })],
      hostWorkspaces: [manual("vw1")],
      attention: [item("session_stuck:vs1", { kind: "session_stuck" })],
    });
    expect(card(board, "vw1").items.map((i) => i.id)).toEqual(["session_stuck:vs1"]);
    expect(all(board)).toHaveLength(1);
  });

  it("joins a Vims session item with an id holding a further colon by the part after the first", () => {
    const board = build({
      hostSessions: [hostSession("vs:1", "vw1")],
      hostWorkspaces: [manual("vw1")],
      attention: [item("setup_failed:vs:1", { kind: "setup_failed" })],
    });
    expect(card(board, "vw1").items).toHaveLength(1);
  });

  describe("a scheduled session over its limit", () => {
    const stopped = (id: string, ws: string, owner = ME): AnyRecord[] => {
      const record = session(owner, id, ws, `t-${id}`, "finished", { since: Date.now() - MIN });
      return [terminal(owner, `t-${id}`, ws, "exited", { deleted: true }), { ...record, body: { ...record.body, conversation: `c-${id}` } } as AnyRecord];
    };
    const over = (id: string, extra: Partial<AttentionItem> = {}) => item(`scheduled_over_limit:${id}`, { kind: "scheduled_over_limit", ...extra });
    const joined = (board: FlowBoard, key: string) => card(board, key).items.map((i) => i.id);

    it("joins a settled session's item, which has no terminal, to its workspace's card in Need you", () => {
      const board = build({ records: [workspace(ME, "w1", "nightly"), ...stopped("s1", "w1")], attention: [over("s1")] });
      expect(card(board, "w1")).toMatchObject({ kind: "manual", column: "need" });
      expect(joined(board, "w1")).toEqual(["scheduled_over_limit:s1"]);
      expect(all(board)).toHaveLength(1);
    });

    it("joins it to the card while another session works in the same workspace", () => {
      const board = build({ records: [...manualWith("working"), ...stopped("s1", "w1")], attention: [over("s1")] });
      expect(joined(board, "w1")).toEqual(["scheduled_over_limit:s1"]);
      expect(all(board)).toHaveLength(1);
    });

    it("joins it when its terminal names none on the board", () => {
      const board = build({ records: [workspace(ME, "w1", "nightly"), ...stopped("s1", "w1")], attention: [over("s1", { terminal: "t-s1" })] });
      expect(joined(board, "w1")).toEqual(["scheduled_over_limit:s1"]);
      expect(all(board)).toHaveLength(1);
    });

    it("joins two sessions' items to their own cards, one of them on another machine", () => {
      const records = [workspace(ME, "w1", "nightly"), ...stopped("s1", "w1"), workspace(OTHER, "w2", "weekly"), ...stopped("s2", "w2", OTHER)];
      const board = build({ records, attention: [over("s2"), over("s1")] });
      expect(joined(board, "w1")).toEqual(["scheduled_over_limit:s1"]);
      expect(joined(board, "w2")).toEqual(["scheduled_over_limit:s2"]);
      expect(all(board)).toHaveLength(2);
    });

    it("stays an alert when its session is not among the settled ones", () => {
      const board = build({ records: [...manualWith("working"), ...stopped("s1", "w1")], attention: [over("s9")] });
      expect(card(board, "scheduled_over_limit:s9")).toMatchObject({ kind: "alert", column: "need" });
      expect(card(board, "w1").items).toEqual([]);
    });

    it("stays an alert when no card holds its session's workspace", () => {
      const board = build({ records: [...manualWith("working"), ...stopped("s1", "w-gone")], attention: [over("s1")] });
      expect(card(board, "scheduled_over_limit:s1")).toMatchObject({ kind: "alert", column: "need" });
      expect(card(board, "w1").items).toEqual([]);
    });

    it("joins through a terminal on the board before the settled session's workspace", () => {
      const board = build({ records: [...manualWith("working"), workspace(ME, "w2", "nightly"), ...stopped("s1", "w2")], attention: [over("s1", { terminal: "t-w1" })] });
      expect(joined(board, "w1")).toEqual(["scheduled_over_limit:s1"]);
      expect(all(board)).toHaveLength(1);
    });

    it("leaves an item of any other kind that names a settled session an alert", () => {
      const records = [workspace(ME, "w1", "nightly"), ...stopped("s1", "w1")];
      for (const kind of ["session_stuck", "session_failed", "session_waiting", "setup_failed", "keyboard_held"]) {
        const board = build({ records, attention: [item(`${kind}:s1`, { kind })] });
        expect(card(board, `${kind}:s1`).kind).toBe("alert");
        expect(all(board)).toHaveLength(1);
      }
    });
  });

  describe("a run item of another attempt of the same issue", () => {
    const LATER = "o__r__12__2";

    it("makes its own alert card and leaves the healthy run in Building", () => {
      const id = "run_stuck:o__r__12__1:unreadable";
      const board = build({ statuses: runs(liveRun({ run: LATER })), attention: [item(id, { kind: "run_stuck", issue_url: ISSUE })] });
      const alert = card(board, id);
      expect(alert.kind).toBe("alert");
      expect(alert.column).toBe("need");
      expect(alert.items.map((i) => i.id)).toEqual([id]);
      expect(card(board, LATER).items).toEqual([]);
      expect(card(board, LATER).column).toBe("building");
    });

    it("makes alert cards of its run_needs_info and gate_infra items", () => {
      const ids: [string, string][] = [
        ["run_needs_info:o__r__12__1", "run_needs_info"],
        ["gate_infra:o__r__12__1", "gate_infra"],
      ];
      const board = build({ statuses: runs(liveRun({ run: LATER })), attention: ids.map(([id, kind]) => item(id, { kind, issue_url: ISSUE })) });
      for (const [id] of ids) {
        expect(card(board, id).kind).toBe("alert");
        expect(card(board, id).column).toBe("need");
      }
      expect(card(board, LATER).items).toEqual([]);
      expect(card(board, LATER).column).toBe("building");
    });
  });

  describe("director_token_missing", () => {
    it("joins the item to the card of the waiting run its id names, which moves to Need you", () => {
      const id = `director_token_missing:${RUN}`;
      const board = build({ statuses: runs(liveRun({ run: RUN })), attention: [item(id, { kind: "director_token_missing", project: "p1", issue_url: ISSUE })] });
      expect(card(board, RUN).items.map((i) => i.id)).toEqual([id]);
      expect(card(board, RUN).column).toBe("need");
      expect(all(board)).toHaveLength(1);
    });

    it("makes an alert card of an item whose run has no card", () => {
      const id = "director_token_missing:o__r__13__1";
      const board = build({ statuses: runs(liveRun({ run: RUN })), attention: [item(id, { kind: "director_token_missing", project: "p1", issue_url: "https://github.com/o/r/issues/13" })] });
      expect(card(board, id).kind).toBe("alert");
      expect(card(board, id).column).toBe("need");
      expect(card(board, RUN).items).toEqual([]);
    });
  });

  it("joins no item of another kind through its issue url", () => {
    const board = build({ statuses: runs(liveRun({ run: RUN })), attention: [item("foreign_claim:p1", { kind: "foreign_claim", project: "p1", issue_url: ISSUE })] });
    expect(card(board, "foreign_claim:p1").kind).toBe("alert");
    expect(card(board, RUN).items).toEqual([]);
  });

  it("joins by the id only a run item, and only to a run card", () => {
    const board = build({
      records: manualWith("working"),
      statuses: runs(liveRun({ run: RUN })),
      attention: [item(`session_waiting:${RUN}`, { kind: "session_waiting" }), item("run_stuck:w1", { kind: "run_stuck" })],
    });
    expect(card(board, `session_waiting:${RUN}`).kind).toBe("alert");
    expect(card(board, "run_stuck:w1").kind).toBe("alert");
    expect(card(board, RUN).items).toEqual([]);
    expect(card(board, "w1").items).toEqual([]);
  });

  it("makes an alert card of an item that joins nothing", () => {
    const board = build({ attention: [item("disk_low:m1", { kind: "disk_low", project: "p2", what: "Disk low" })] });
    const c = card(board, "disk_low:m1");
    expect(c.kind).toBe("alert");
    expect(c.column).toBe("need");
    expect(c.title).toBe("Disk low");
    expect(c.project).toBe("p2");
    expect(c.items.map((i) => i.id)).toEqual(["disk_low:m1"]);
  });

  it("uses every item it is given, the kinds the Board hides included", () => {
    const kinds = ["run_stuck", "run_needs_info", "factory_idle", "placement_waiting", "session_waiting"];
    const board = build({ attention: kinds.map((kind, i) => item(`${kind}:${i}`, { kind })) });
    expect(keys(board, "need")).toEqual(kinds.map((kind, i) => `${kind}:${i}`));
  });

  it("makes no alert card while attention is unread", () => {
    expect(all(build({ attention: undefined }))).toEqual([]);
  });
});

describe("placement", () => {
  describe("manual cards by session state", () => {
    const cases: [SessionState, Column][] = [
      ["waiting_for_you", "need"],
      ["stuck", "need"],
      ["failed", "need"],
      ["starting", "building"],
      ["working", "building"],
      ["idle", "need"],
      ["finished", "need"],
      ["unreachable", "need"],
    ];
    it.each(cases)("puts a manual card whose session is %s in %s", (state, column) => {
      expect(card(build({ records: manualWith(state) }), "w1").column).toBe(column);
    });

    it.each(["idle", "finished", "unreachable"] as SessionState[])("puts a quiet %s manual card with an open pull request in Ready for merge", (state) => {
      expect(card(build({ records: manualWith(state), prs: { w1: shipping("open") } }), "w1").column).toBe("merge");
    });

    describe("draft pull request", () => {
      it.each(["idle", "finished", "unreachable"] as SessionState[])("keeps a quiet %s manual card with an open draft pull request in Need you", (state) => {
        expect(card(build({ records: manualWith(state), prs: { w1: shipping("open", true) } }), "w1").column).toBe("need");
      });

      it.each(["starting", "working"] as SessionState[])("puts a %s manual card with an open draft pull request in Building", (state) => {
        expect(card(build({ records: manualWith(state), prs: { w1: shipping("open", true) } }), "w1").column).toBe("building");
      });

      it.each(["waiting_for_you", "stuck", "failed"] as SessionState[])("keeps a needing %s manual card with an open draft pull request in Need you", (state) => {
        expect(card(build({ records: manualWith(state), prs: { w1: shipping("open", true) } }), "w1").column).toBe("need");
      });

      it("puts a manual card with no session, no shell and an open draft pull request off the board", () => {
        const board = build({ records: [workspace(ME, "w1", "empty")], prs: { w1: shipping("open", true) } });
        expect(all(board)).toEqual([]);
        expect(board.offBoard).toEqual(["w1"]);
      });

      it("puts a manual card with only a shell and an open draft pull request off the board", () => {
        const board = build({ records: [workspace(ME, "w1", "shells"), terminal(ME, "sh1", "w1", "running")], prs: { w1: shipping("open", true) } });
        expect(all(board)).toEqual([]);
        expect(board.offBoard).toEqual(["w1"]);
      });

      it("keeps the pull request link on a manual card whose pull request is a draft", () => {
        expect(card(build({ records: manualWith("idle"), prs: { w1: shipping("open", true) } }), "w1").prUrl).toBe("https://github.com/o/r/pull/5");
      });
    });

    it.each(["waiting_for_you", "stuck", "failed"] as SessionState[])("keeps a needing %s manual card in Need you with an open pull request", (state) => {
      expect(card(build({ records: manualWith(state), prs: { w1: shipping("open") } }), "w1").column).toBe("need");
    });

    it("puts a working manual card with an open pull request in Building", () => {
      expect(card(build({ records: manualWith("working"), prs: { w1: shipping("open") } }), "w1").column).toBe("building");
    });
  });

  describe("a factory workspace no run lists", () => {
    const left = (state?: SessionState, name = "fac/12-1"): AnyRecord[] => [workspace(ME, "w1", name), ...(state ? [session(ME, "s1", "w1", "t1", state)] : [])];
    const prs = { w1: shipping("open") };

    it.each(["idle", "finished", "unreachable"] as SessionState[])("is in Need you with a %s session and an open pull request", (state) => {
      const found = card(build({ records: left(state), prs }), "w1");
      expect(found).toMatchObject({ kind: "manual", column: "need", reasons: ["workspace_idle:w1"] });
    });

    it.each(["starting", "working"] as SessionState[])("is in Building with a %s session and an open pull request, and in Need you, not Ready for merge, once that session finishes", (state) => {
      const columns = [state, "finished" as const].map((now) => card(build({ records: left(now), prs }), "w1").column);
      expect(columns).toEqual(["building", "need"]);
    });

    it("is off the board with no session and an open pull request", () => {
      const board = build({ records: left(), prs });
      expect(all(board)).toEqual([]);
      expect(board.offBoard).toEqual(["w1"]);
    });

    it("is off the board, not in Ready for merge, once its idle reason is dismissed", () => {
      const board = build({ records: left("idle"), prs, dismissed: ["workspace_idle:w1"] });
      expect(all(board)).toEqual([]);
      expect(board.offBoard).toEqual(["w1"]);
      expect(board.dismissed?.map((c) => [c.key, c.reasons])).toEqual([["w1", ["workspace_idle:w1"]]]);
    });

    it.each(["fac/12-1-r1", "fac/12-1-g1", "fac/12-1-s1"])("is in Need you when it is named %s", (name) => {
      expect(card(build({ records: left("idle", name), prs }), "w1").column).toBe("need");
    });

    it("says in Need you that its pull request is still open", () => {
      expect(todosOf(card(build({ records: left("idle"), prs }), "w1"))).toEqual(["No run lists this factory workspace; its pull request is still open."]);
    });

    it.each([
      ["a draft", shipping("open", true)],
      ["closed", shipping("closed")],
      ["not read yet", "pending" as const],
    ])("says in Need you that no pull request is ready for review when its own is %s", (_name, read) => {
      expect(todosOf(card(build({ records: left("idle"), prs: { w1: read } }), "w1"))).toEqual(["Nothing runs here, and no pull request is ready for review."]);
    });

    it("keeps its pull request link", () => {
      expect(card(build({ records: left("idle"), prs }), "w1").prUrl).toBe("https://github.com/o/r/pull/5");
    });

    it("is off the board when its pull request merged with nothing unpushed", () => {
      expect(build({ records: left("finished"), prs: { w1: shipping("merged") } }).offBoard).toEqual(["w1"]);
    });

    it.each(["fac/release-manager", "factory notes", "fac/notes"])("does not include a workspace named %s, which stays in Ready for merge", (name) => {
      expect(card(build({ records: left("idle", name), prs }), "w1").column).toBe("merge");
    });
  });

  it("puts a stuck run resumed in place on one card, in Need you, with its open pull request", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), session(ME, "s1", "w1", "t1", "finished")];
    const held = heldUp({ run: "o__r__12__2", kind: "stuck", workspaces: ["w1"], pr_url: "https://github.com/o/r/pull/5" });
    const board = build({ records, statuses: statuses(status("p1", { held_up: [held] })), prs: { w1: shipping("open") } });
    expect(all(board).map((c) => c.key)).toEqual(["o__r__12__2"]);
    expect(keys(board, "need")).toEqual(["o__r__12__2"]);
    expect(keys(board, "merge")).toEqual([]);
    expect(card(board, "o__r__12__2").workspaces.map((w) => w.workspace.id)).toEqual(["w1"]);
  });

  it("puts a manual card whose only session finished with unpushed work in Need you", () => {
    const prs = { w1: { ...shipping("open"), pr: null, pushed: false, unpushed: 2 } };
    expect(card(build({ records: manualWith("finished"), prs }), "w1").column).toBe("need");
  });

  it.each([
    ["pending", "pending" as const],
    ["failed", "failed" as const],
    ["closed", shipping("closed")],
  ])("counts a %s PR read as no open pull request", (_name, read) => {
    expect(card(build({ records: manualWith("idle"), prs: { w1: read } }), "w1").column).toBe("need");
  });

  describe("merged pull request", () => {
    it.each(["idle", "finished", "unreachable"] as SessionState[])("puts a quiet %s manual card whose pull request merged with nothing unpushed off the board", (state) => {
      const board = build({ records: manualWith(state), prs: { w1: shipping("merged") } });
      expect(all(board)).toEqual([]);
      expect(board.offBoard).toEqual(["w1"]);
    });

    it("keeps a quiet manual card whose pull request merged with unpushed commits in Need you", () => {
      const prs = { w1: { ...shipping("merged"), unpushed: 2 } };
      expect(card(build({ records: manualWith("idle"), prs }), "w1").column).toBe("need");
    });

    it("keeps a quiet manual card whose pull request merged and whose branch is not pushed in Need you", () => {
      const prs = { w1: { ...shipping("merged"), pushed: false } };
      expect(card(build({ records: manualWith("idle"), prs }), "w1").column).toBe("need");
    });

    it("keeps a quiet manual card whose worktree is not at its merged pull request's head in Need you", () => {
      const prs = { w1: { ...shipping("merged"), at_head: false } };
      const board = build({ records: manualWith("idle"), prs });
      expect(card(board, "w1").column).toBe("need");
      expect(board.offBoard).toEqual([]);
    });

    it("keeps a quiet manual card whose merged pull request read has no at_head field in Need you", () => {
      const { branch, pushed, unpushed, pr, unreachable } = shipping("merged");
      const older: Shipping = { branch, pushed, unpushed, pr, unreachable };
      const board = build({ records: manualWith("idle"), prs: { w1: older } });
      expect(card(board, "w1").column).toBe("need");
      expect(board.offBoard).toEqual([]);
    });

    it.each(["waiting_for_you", "stuck", "failed"] as SessionState[])("keeps a needing %s manual card whose pull request merged in Need you", (state) => {
      expect(card(build({ records: manualWith(state), prs: { w1: shipping("merged") } }), "w1").column).toBe("need");
    });

    it.each(["starting", "working"] as SessionState[])("puts a %s manual card whose pull request merged in Building", (state) => {
      expect(card(build({ records: manualWith(state), prs: { w1: shipping("merged") } }), "w1").column).toBe("building");
    });

    it("puts a quiet manual card whose pull request merged in Need you when an attention item joins it", () => {
      const board = build({ records: manualWith("idle"), prs: { w1: shipping("merged") }, attention: [item("a1", { terminal: "t-w1" })] });
      expect(card(board, "w1").column).toBe("need");
      expect(board.offBoard).toEqual([]);
    });
  });

  it("ignores shells when it asks whether every session is quiet", () => {
    const records = [...manualWith("idle"), terminal(ME, "sh1", "w1", "running")];
    expect(card(build({ records }), "w1").column).toBe("need");
  });

  it("puts a manual card with a working and an idle session in Building", () => {
    const records = [...manualWith("idle"), session(ME, "s2", "w1", "t2", "working")];
    expect(card(build({ records }), "w1").column).toBe("building");
  });

  it("puts a manual card with no session and no pull request off the board", () => {
    const board = build({ records: [workspace(ME, "w1", "empty"), workspace(ME, "w2", "shells"), terminal(ME, "sh1", "w2", "running")] });
    expect(all(board)).toEqual([]);
    expect(board.offBoard).toEqual(["w1", "w2"]);
  });

  it("puts a manual card with only a shell and an open pull request in Ready for merge", () => {
    const board = build({ records: [workspace(ME, "w1", "shells"), terminal(ME, "sh1", "w1", "running")], prs: { w1: shipping("open") } });
    expect(card(board, "w1").column).toBe("merge");
  });

  it("puts a manual card in each column it can reach", () => {
    const records = [...manualWith("waiting_for_you", { ws: "a" }), ...manualWith("working", { ws: "b" }), ...manualWith("idle", { ws: "c" }), workspace(ME, "d", "empty")];
    const board = build({ records, prs: { c: shipping("open") } });
    expect(keys(board, "need")).toEqual(["a"]);
    expect(keys(board, "building")).toEqual(["b"]);
    expect(keys(board, "merge")).toEqual(["c"]);
    expect(board.offBoard).toEqual(["d"]);
  });

  it.each(["stuck", "needs_info"] as HeldUp["kind"][])("puts a %s held run in Need you", (kind) => {
    const board = build({ statuses: statuses(status("p1", { held_up: [heldUp({ run: RUN, kind })] })) });
    expect(card(board, RUN).column).toBe("need");
    expect(card(board, RUN).run?.held).toBe(kind);
  });

  it.each([
    ["claimed", "building"],
    ["triage", "building"],
    ["building", "building"],
    ["pr-open", "merge"],
  ])("puts a run whose step is %s in %s", (step, column) => {
    expect(card(build({ statuses: runs(liveRun({ run: RUN, step })) }), RUN).column).toBe(column);
  });

  it("puts a run whose step no column takes off the board by its workspaces", () => {
    const records = [workspace(ME, "w1", "fac/12-1")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, step: "proposed", workspaces: ["w1"] })) });
    expect(all(board)).toEqual([]);
    expect(board.offBoard).toEqual(["w1"]);
  });

  it("puts a gating run in Gate and a building one that is not in Building", () => {
    const board = build({ statuses: runs(liveRun({ run: RUN, gating: true }), liveRun({ run: "o__r__13__1", gating: false })) });
    expect(keys(board, "gate")).toEqual([RUN]);
    expect(keys(board, "building")).toEqual(["o__r__13__1"]);
  });

  it("puts a gating run whose step is pr-open in Merge, since only the building step gates", () => {
    expect(card(build({ statuses: runs(liveRun({ run: RUN, step: "pr-open", gating: true })) }), RUN).column).toBe("merge");
  });

  it("marks a gating run as waiting for a gate slot only while its activity is gate_slot", () => {
    const board = build({ statuses: runs(liveRun({ run: RUN, gating: true, holds_gate: false, activity: "gate_slot" }), liveRun({ run: "o__r__13__1", gating: true, holds_gate: true })) });
    expect(card(board, RUN).waitsForGateSlot).toBe(true);
    expect(card(board, "o__r__13__1").waitsForGateSlot).toBe(false);
  });

  it("does not mark a gating run without holds_gate as waiting for a gate slot while it waits on CI", () => {
    const board = build({ statuses: runs(liveRun({ run: RUN, gating: true, holds_gate: false, activity: "checks" }), liveRun({ run: "o__r__13__1", gating: true, holds_gate: false })) });
    expect(card(board, RUN).column).toBe("gate");
    expect(card(board, RUN).waitsForGateSlot).toBe(false);
    expect(card(board, "o__r__13__1").waitsForGateSlot).toBe(false);
  });

  it("does not mark a Building card as waiting for a gate slot", () => {
    expect(card(build({ statuses: runs(liveRun({ run: RUN })) }), RUN).waitsForGateSlot).toBe(false);
  });

  it("keeps a feedback round in building with its pr_url in Building", () => {
    const board = build({ statuses: runs(liveRun({ run: RUN, pr_url: "https://github.com/o/r/pull/3" })) });
    expect(card(board, RUN).column).toBe("building");
    expect(card(board, RUN).prUrl).toBe("https://github.com/o/r/pull/3");
  });

  it("keeps a gate send-back in Building though its gate workspace lingers", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), workspace(OTHER, "g1", "fac/12-1-g1")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"], gate_retries_used: 1, pr_url: "https://github.com/o/r/pull/3" })) });
    expect(card(board, RUN).column).toBe("building");
  });

  it("puts the gateUnsaid case in Gate", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), workspace(OTHER, "g1", "fac/12-1-g1")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"], holds_gate: true })) });
    expect(card(board, RUN).column).toBe("gate");
    expect(card(board, RUN).waitsForGateSlot).toBe(false);
  });

  it("does not mark the gateUnsaid case as waiting for a gate slot, since its run is not gating", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), workspace(OTHER, "g1", "fac/12-1-g1")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"] })) });
    expect(card(board, RUN).column).toBe("gate");
    expect(card(board, RUN).waitsForGateSlot).toBe(false);
  });

  it("keeps the gateUnsaid case in Building while its gate machine is offline", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), workspace(OTHER, "g1", "fac/12-1-g1")];
    const board = build({ online: [ME], records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"], holds_gate: true })) });
    expect(card(board, RUN).column).toBe("building");
  });

  it("keeps a tended run whose session needs you in its step column", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), session(ME, "s1", "w1", "t1", "waiting_for_you")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"], sessions: ["s1"] })) });
    expect(card(board, RUN).column).toBe("building");
  });

  it("keeps a tended run whose session failed in Building, dead", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), session(ME, "s1", "w1", "t1", "failed")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"], sessions: ["s1"], holds_slot: true })) });
    expect(card(board, RUN).column).toBe("building");
    expect(card(board, RUN).dead).toBe(true);
  });

  it("does not mark a run dead while its session works", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), session(ME, "s1", "w1", "t1", "working")];
    const board = build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"], sessions: ["s1"], holds_slot: true })) });
    expect(card(board, RUN).dead).toBe(false);
  });

  it("asks onHost by project when it decides a run is dead", () => {
    const live = runs(liveRun({ run: RUN, sessions: ["gone"], holds_slot: true }));
    expect(card(build({ statuses: live }), RUN).dead).toBe(true);
    expect(card(build({ statuses: live, onHost: { p1: true } }), RUN).dead).toBe(false);
    expect(card(build({ statuses: live, synced: false }), RUN).dead).toBe(false);
  });

  it("places each card in exactly one column", () => {
    const records = [...manualWith("working", { ws: "a" }), workspace(ME, "w1", "fac/12-1")];
    const board = build({ records, statuses: statuses(status("p1", { runs: [liveRun({ run: RUN, workspaces: ["w1"], gating: true })], ready: [waitingIssue({ issue: 50 })] })) });
    const seen = all(board).map((c) => c.key);
    expect(new Set(seen).size).toBe(seen.length);
    for (const column of Object.keys(board.columns) as Column[]) for (const c of board.columns[column]) expect(c.column).toBe(column);
  });
});

describe("PR read failed", () => {
  it.each([
    ["failed", "failed" as const, true],
    ["pending", "pending" as const, undefined],
    ["open", shipping("open"), undefined],
  ])("marks a manual card whose PR read is %s", (_name, read, failed) => {
    expect(card(build({ records: manualWith("idle"), prs: { w1: read } }), "w1").prReadFailed).toBe(failed);
  });

  it("marks a relayed manual card whose PR read failed", () => {
    const board = build({ hostSessions: [hostSession("vs1", "vw1", { state: "idle" })], hostWorkspaces: [manual("vw1")], prs: { vw1: "failed" } });
    expect(card(board, "vw1").prReadFailed).toBe(true);
  });
});

describe("runDead", () => {
  const records = (state: SessionState) => [session(ME, "s1", "w1", "t1", state)];
  const run = (extra: Partial<LiveRun> = {}) => liveRun({ sessions: ["s0", "s1"], holds_slot: true, ...extra });

  it("is true when the newest session ended while the run holds a slot", () => {
    expect(runDead(run(), records("failed"), true, false)).toBe(true);
    expect(runDead(run(), records("finished"), true, false)).toBe(true);
  });

  it("is false while the newest session lives", () => {
    for (const state of ["starting", "working", "waiting_for_you", "idle", "stuck", "unreachable"] as SessionState[]) expect(runDead(run(), records(state), true, false)).toBe(false);
  });

  it("is false while relaunching, without a slot, or with no session", () => {
    expect(runDead(run({ relaunching: true }), records("failed"), true, false)).toBe(false);
    expect(runDead(run({ holds_slot: false }), records("failed"), true, false)).toBe(false);
    expect(runDead(run({ sessions: [] }), records("failed"), true, false)).toBe(false);
  });

  it("counts a missing or deleted session gone only once synced, off host and with no Vims host", () => {
    expect(runDead(run(), [], true, false)).toBe(true);
    expect(runDead(run(), [session(ME, "s1", "w1", "t1", "working", { deleted: true })], true, false)).toBe(true);
    expect(runDead(run(), [], false, false)).toBe(false);
    expect(runDead(run(), [], true, true)).toBe(false);
    expect(runDead(run({ host: { kind: "vims", workspace: "vm", unreachable: false } }), [], true, false)).toBe(false);
  });
});

describe("terminals and lead", () => {
  it("lists sessions first then shells, each in record-version order, with state and since", () => {
    const records = [
      workspace(ME, "w1", "task"),
      session(ME, "s2", "w1", "t2", "idle", { version: 7, since: 500 }),
      session(ME, "s1", "w1", "t1", "working", { version: 3, since: 400 }),
      terminal(ME, "sh2", "w1", "running", { version: 9 }),
      terminal(ME, "sh1", "w1", "exited", { version: 2, exit_code: 0 }),
    ];
    const c = card(build({ records }), "w1");
    expect(c.terminals.map((t) => [t.kind, t.terminal, t.state])).toEqual([
      ["session", "t1", "working"],
      ["session", "t2", "idle"],
      ["shell", "sh1", "exited"],
      ["shell", "sh2", "running"],
    ]);
    expect(c.terminals[0]).toMatchObject({ session: "s1", since: 400, workspace: "w1" });
  });

  it("leads with the most urgent session, then the lowest version", () => {
    const records = [workspace(ME, "w1", "task"), session(ME, "s1", "w1", "t1", "working", { version: 1 }), session(ME, "s2", "w1", "t2", "stuck", { version: 5 }), session(ME, "s3", "w1", "t3", "stuck", { version: 4 })];
    expect(card(build({ records }), "w1").lead?.terminal).toBe("t3");
  });

  it("leads with the first shell when there is no session", () => {
    const records = [workspace(ME, "w1", "task"), terminal(ME, "sh1", "w1", "running")];
    expect(card(build({ records, prs: { w1: shipping("open") } }), "w1").lead?.terminal).toBe("sh1");
  });

  it("has no lead on a ready or alert card", () => {
    const board = build({ statuses: statuses(status("p1", { ready: [waitingIssue({ issue: 40 })] })), attention: [item("x")] });
    expect(card(board, "p1#40").lead).toBeUndefined();
    expect(card(board, "x").lead).toBeUndefined();
  });
});

describe("a stuck run's ended build session", () => {
  const SINCE = Date.now() - MIN;
  const built = (id: string, terminalId: string, run: string, extra: { version?: number } = {}): AnyRecord => {
    const record = session(ME, id, "w1", terminalId, "failed", { version: extra.version ?? 5, since: SINCE });
    return { ...record, body: { ...record.body, conversation: `c-${id}`, run } } as AnyRecord;
  };
  const ended = (archived = false) => [workspace(ME, "w1", "fac/12-1", { deleted: archived }), terminal(ME, "t1", "w1", "exited", { deleted: true, version: 3 }), built("s1", "t1", RUN)];
  const stuck = statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "stuck", workspaces: ["w1"] })] }));

  it("is a settled session row on the stuck run's card, among its sessions in version order", () => {
    const records = [...ended(), session(ME, "s2", "w1", "t2", "idle", { version: 9 }), terminal(ME, "t2", "w1"), terminal(ME, "sh1", "w1", "running", { version: 2 })];
    const c = card(build({ records, statuses: stuck }), RUN);
    expect(c.terminals.map((t) => [t.kind, t.terminal])).toEqual([
      ["session", "t1"],
      ["session", "t2"],
      ["shell", "sh1"],
    ]);
    expect(c.terminals[0]).toMatchObject({ kind: "session", session: "s1", state: "failed", since: SINCE, model: "opus", workspace: "w1", settled: true });
    expect(c.terminals[0].machine?.id).toBe(ME);
    expect(c.terminals[1]).not.toHaveProperty("settled");
  });

  it("can be resumed when its build session has a conversation recorded, archived or not", () => {
    expect(card(build({ records: ended(), statuses: stuck }), RUN).resumable).toBe(true);
    expect(card(build({ records: ended(true), statuses: stuck }), RUN).resumable).toBe(true);
  });

  it("can be resumed from the session a lost resume left behind as the next attempt", () => {
    const next = `${RUN.slice(0, RUN.lastIndexOf("__"))}__2`;
    const left = built("s2", "t2", next);
    const records = [workspace(ME, "w1", "fac/12-1"), { ...left, body: { ...left.body, resumed_from: "s1" } } as AnyRecord];
    expect(card(build({ records, statuses: stuck }), RUN).resumable).toBe(true);
  });

  it.each([
    ["has no conversation recorded", { conversation: undefined }, false],
    ["is not marked with the run", { run: undefined }, false],
    ["belongs to a later run", { run: "o__r__12__3" }, false],
    ["is deleted", {}, true],
  ])("cannot be resumed when its build session %s", (_, body, deleted) => {
    const session = built("s1", "t1", RUN);
    const records = [workspace(ME, "w1", "fac/12-1"), { ...session, deleted, body: { ...session.body, ...body } } as AnyRecord];
    expect(card(build({ records, statuses: stuck }), RUN)).not.toHaveProperty("resumable");
  });

  it("cannot be resumed while it needs information", () => {
    const asks = statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "needs_info", workspaces: ["w1"] })] }));
    expect(card(build({ records: ended(), statuses: asks }), RUN)).not.toHaveProperty("resumable");
  });

  it("moves from Need you to building with the new session once its resume is the next attempt", () => {
    const next = `${RUN.slice(0, RUN.lastIndexOf("__"))}__2`;
    expect(card(build({ records: ended(), statuses: stuck }), RUN).column).toBe("need");
    const working = session(ME, "s2", "w1", "t2", "working", { version: 9 });
    const records = [...ended(), { ...working, body: { ...working.body, run: next, resumed_from: "s1" } } as AnyRecord, terminal(ME, "t2", "w1")];
    const board = build({ records, statuses: statuses(status("p1", { runs: [liveRun({ run: next, step: "building", workspaces: ["w1"] })] })) });
    expect(Object.values(board.columns).flat().filter((c) => c.kind === "run").map((c) => c.key)).toEqual([next]);
    const c = card(board, next);
    expect(c.column).toBe("building");
    expect(c.terminals.map((t) => [t.terminal, t.kind === "session" && t.state, t.kind === "session" && t.settled])).toEqual([["t2", "working", undefined]]);
  });

  it("is on the card when its workspace is archived", () => {
    const c = card(build({ records: ended(true), statuses: stuck }), RUN);
    expect(c.workspaces).toEqual([]);
    expect(c.terminals.map((t) => [t.terminal, t.kind === "session" && t.settled])).toEqual([["t1", true]]);
  });

  it.each([
    ["pr-open", statuses(status("p1", { runs: [liveRun({ run: RUN, step: "pr-open", workspaces: ["w1"] })] }))],
    ["needs-info", statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "needs_info", workspaces: ["w1"] })] }))],
  ])("is not on a %s run's card", (_, said) => {
    expect(card(build({ records: ended(), statuses: said }), RUN).terminals).toEqual([]);
  });

  it("is not on a needs-info run's card even when the machines it is given still list it", () => {
    const records = ended();
    const said = statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "needs_info", workspaces: ["w1"] })] }));
    const machines = fleet(records, SETTINGS, {}, [ME, OTHER]);
    expect(machines[0].settled?.map((s) => s.run)).toEqual([RUN]);
    const board = flowBoard({ machines, statuses: said, attention: [], hostSessions: [], hostWorkspaces: [], prs: {}, projects: SETTINGS.projects, projectFactory: {}, versions: new Map(), records, synced: true, onHost: {} });
    expect(card(board, RUN).terminals).toEqual([]);
  });

  it("is not on another stuck run's card", () => {
    const other = "o__r__13__1";
    const said = statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "stuck" }), heldUp({ run: other, kind: "stuck", workspaces: ["w1"] })] }));
    const board = build({ records: [...ended(), built("s9", "t9", other), terminal(ME, "t9", "w1", "exited", { deleted: true })], statuses: said });
    expect(card(board, RUN).terminals.map((t) => t.terminal)).toEqual(["t1"]);
    expect(card(board, other).terminals.map((t) => t.terminal)).toEqual(["t9"]);
  });
});

describe("a held run while a session a person started works in its workspace", () => {
  type Held = HeldUp["kind"];
  const marked = (record: AnyRecord, run: string): AnyRecord => ({ ...record, body: { ...record.body, run } }) as AnyRecord;
  const built = marked(session(ME, "s1", "w1", "t1", "failed", { version: 5, since: Date.now() - MIN }), RUN);
  const ended = [workspace(ME, "w1", "fac/12-1"), terminal(ME, "t1", "w1", "exited", { deleted: true, version: 3 }), { ...built, body: { ...built.body, conversation: "c1" } } as AnyRecord];
  const second = (state: SessionState, since?: number) => [terminal(ME, "t2", "w1"), session(ME, "s2", "w1", "t2", state, { version: 9, since })];
  const third = (state: SessionState, since?: number) => [terminal(ME, "t3", "w1"), session(ME, "s3", "w1", "t3", state, { version: 7, since })];
  const said = (kind: Held) => statuses(status("p1", { held_up: [heldUp({ run: RUN, kind, workspaces: ["w1"] })] }));
  const own = (kind: Held) => item(`run_${kind}:${RUN}`, { kind: `run_${kind}` });
  const kinds: Held[] = ["stuck", "needs_info"];
  const held = (kind: Held, records: AnyRecord[], extra: Build = {}) => build({ records: [...ended, ...records], statuses: said(kind), attention: [own(kind)], ...extra });
  const pairs = <T>(list: T[]) => kinds.flatMap((kind) => list.map((one): [Held, T] => [kind, one]));

  it.each(pairs<SessionState>(["working", "starting"]))("is one card in Building, led by that session and with no reason, for a %s run whose second session is %s", (kind, state) => {
    const board = held(kind, second(state));
    expect(all(board).map((c) => [c.key, c.column])).toEqual([[RUN, "building"]]);
    expect(board.columns.need).toEqual([]);
    const c = card(board, RUN);
    expect(c.reasons).toEqual([]);
    expect(c.items).toEqual([]);
    expect(c.lead?.terminal).toBe("t2");
    expect(board.dismissed).toEqual([]);
  });

  it.each(pairs<SessionState>(["idle", "finished", "unreachable", "waiting_for_you", "stuck", "failed"]))("stays in Need you with its own reason for a %s run whose second session is %s", (kind, state) => {
    const board = held(kind, second(state));
    expect(all(board).map((c) => [c.key, c.column])).toEqual([[RUN, "need"]]);
    expect(card(board, RUN).reasons).toEqual([`run_${kind}:${RUN}`]);
    expect(card(board, RUN).items.map((i) => i.id)).toEqual([`run_${kind}:${RUN}`]);
  });

  it.each(kinds)("stays in Need you with its own reason for a %s run whose second session is gone", (kind) => {
    const gone = second("working").map((r) => ({ ...r, deleted: true }) as AnyRecord);
    for (const records of [[], gone]) {
      const board = held(kind, records);
      expect(all(board).map((c) => [c.key, c.column])).toEqual([[RUN, "need"]]);
      expect(card(board, RUN).reasons).toEqual([`run_${kind}:${RUN}`]);
    }
  });

  it.each([
    ["the held run", RUN],
    ["another run", "o__r__12__2"],
  ])("does not count a working session marked with %s", (_, run) => {
    const [t2, s2] = second("working");
    const board = held("stuck", [t2, marked(s2, run)]);
    expect(card(board, RUN).terminals.map((t) => t.terminal)).toContain("t2");
    expect(card(board, RUN).column).toBe("need");
  });

  it("does not count a running shell", () => {
    const board = held("stuck", [terminal(ME, "sh1", "w1", "running")]);
    expect(card(board, RUN).terminals.map((t) => [t.kind, t.terminal])).toContainEqual(["shell", "sh1"]);
    expect(card(board, RUN).column).toBe("need");
  });

  it("does not count the session the factory runs in the run's gate workspace", () => {
    const board = held("stuck", [workspace(OTHER, "g1", "fac/12-1-g1"), terminal(OTHER, "t9", "g1"), session(OTHER, "s9", "g1", "t9", "working")], { statuses: statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "stuck", workspaces: ["w1", "g1"] })] })) });
    const c = card(board, RUN);
    expect(c.terminals.map((t) => t.terminal)).toContain("t9");
    expect(c.column).toBe("need");
  });

  it("does not count the run's own session on a host", () => {
    const board = held("stuck", [], { hostSessions: [hostSession("vs1", "vw1", { task: { kind: "factory", run: RUN } as HostSession["task"] })] });
    expect(card(board, RUN).terminals.map((t) => t.terminal)).toContain("vs1");
    expect(card(board, RUN).column).toBe("need");
  });

  it("stays in Need you with every reason while a person holds the keyboard", () => {
    const board = held("stuck", second("working"), { attention: [own("stuck"), item("keyboard_held:s2", { kind: "keyboard_held", terminal: "t2" })] });
    const c = card(board, RUN);
    expect(c.column).toBe("need");
    expect(c.reasons?.sort()).toEqual(["keyboard_held:s2", `run_stuck:${RUN}`]);
    expect(c.items.map((i) => i.id)).toEqual([`run_stuck:${RUN}`, "keyboard_held:s2"]);
  });

  it("goes to Building once the keyboard's reason is dismissed", () => {
    const attention = [own("stuck"), item("keyboard_held:s2", { kind: "keyboard_held", terminal: "t2" })];
    const board = held("stuck", second("working"), { attention, dismissed: ["keyboard_held:s2"] });
    expect(card(board, RUN).column).toBe("building");
    expect(card(board, RUN).items).toEqual([]);
    expect(board.dismissed?.map((c) => [c.key, c.reasons])).toEqual([[RUN, ["keyboard_held:s2"]]]);
  });

  it.each(kinds)("gives way to the working session when the %s run's item was raised at another time than its record says", (kind) => {
    const records = second("working");
    const raised = item(`run_${kind}:${RUN}`, { kind: `run_${kind}`, card: `run_${kind}:${RUN}@5` });
    expect(card(held(kind, records, { attention: [raised] }), RUN).column).toBe("building");
  });

  it("does not count a wait of the factory's own session as another reason while that session works", () => {
    const records = [...second("working"), terminal(ME, "t4", "w1"), marked(session(ME, "s4", "w1", "t4", "waiting_for_you", { version: 8 }), RUN)];
    const c = card(held("stuck", records), RUN);
    expect(c.column).toBe("building");
    expect(c.lead?.terminal).toBe("t2");
  });

  it.each(["session_waiting", "session_stuck", "session_failed"])("stays in Need you while a %s item is raised for the run's build session, until it is dismissed", (kind) => {
    const exited = [workspace(ME, "w1", "fac/12-1"), terminal(ME, "t1", "w1", "exited", { version: 3 }), built];
    const extra = { records: [...exited, ...second("working")], attention: [own("stuck"), item(`${kind}:s1`, { kind, terminal: "t1" })] };
    const c = card(held("stuck", [], extra), RUN);
    expect(c.column).toBe("need");
    expect(c.reasons?.sort()).toEqual([`run_stuck:${RUN}`, `${kind}:s1`].sort());
    expect(card(held("stuck", [], { ...extra, dismissed: [`${kind}:s1`] }), RUN).column).toBe("building");
  });

  it.each<[SessionState, string, string]>([
    ["waiting_for_you", "session_waiting:s3@5", "t3"],
    ["stuck", "session_stuck:s3@5", "t3"],
    ["failed", "session_failed:s3@5", "t1"],
  ])("stays in Need you while another person's session is %s, until that wait is dismissed", (state, wait, lead) => {
    const records = [...second("working"), ...third(state, 5)];
    const waiting = card(held("stuck", records), RUN);
    expect(waiting.column).toBe("need");
    expect(waiting.reasons?.sort()).toEqual([`run_stuck:${RUN}`, wait].sort());
    expect(waiting.lead?.terminal).toBe(lead);
    const board = held("stuck", records, { dismissed: [wait] });
    expect(card(board, RUN).column).toBe("building");
    expect(card(board, RUN).lead?.terminal).toBe("t2");
    expect(board.dismissed?.map((c) => [c.key, c.reasons, c.lead?.terminal])).toEqual([[RUN, [wait], "t3"]]);
  });

  it.each(kinds)("puts a dismissed %s run in Building, still listed as dismissed, and off the board without the session", (kind) => {
    const dismissed = [`run_${kind}:${RUN}`];
    const board = held(kind, second("working"), { dismissed });
    expect(all(board).map((c) => [c.key, c.column])).toEqual([[RUN, "building"]]);
    expect(card(board, RUN).items).toEqual([]);
    expect(board.dismissed?.map((c) => [c.key, c.reasons, c.items.map((i) => i.id)])).toEqual([[RUN, dismissed, dismissed]]);

    const idle = held(kind, second("idle"), { dismissed });
    expect(all(idle)).toEqual([]);
    expect(idle.offBoard).toEqual(["w1"]);
    expect(idle.dismissed?.map((c) => [c.key, c.reasons])).toEqual([[RUN, dismissed]]);
  });
});

describe("ended gate session row", () => {
  const RUN2 = "o__r__13__1";
  const build1 = [workspace(ME, "w1", "fac/12-1"), session(ME, "s1", "w1", "t1", "idle"), terminal(ME, "t1", "w1"), terminal(ME, "sh1", "w1", "exited", { exit_code: 0 })];
  const gateEnded = (id: string, name: string, state: SessionState = "finished", since?: number) => [
    workspace(OTHER, id, name),
    session(OTHER, `s-${id}`, id, `t-${id}`, state, { version: 5, ...(since !== undefined && { since }) }),
    terminal(OTHER, `t-${id}`, id, "exited", { deleted: true }),
  ];
  const gating = (run = RUN) => liveRun({ run, workspaces: ["w1"], sessions: ["s1"], gating: true, holds_gate: true });

  it("carries the newest gate workspace's ended session on the run card, apart from its terminals", () => {
    const board = build({ records: [...build1, ...gateEnded("g1", "fac/12-1-g1", "finished", 1000)], statuses: runs(gating()) });
    const c = card(board, RUN);
    expect(c.ended).toEqual({ workspace: "g1", state: "finished", model: "opus", since: 1000 });
    expect(c.terminals.map((t) => t.terminal)).toEqual(["t1", "sh1"]);
  });

  it("carries a failed one with no since when the session never said when", () => {
    const board = build({ records: [...build1, ...gateEnded("g1", "fac/12-1-g1", "failed")], statuses: runs(gating()) });
    expect(card(board, RUN).ended).toEqual({ workspace: "g1", state: "failed", model: "opus" });
  });

  it("carries nothing while the gate workspace has a session open", () => {
    const records = [...build1, ...gateEnded("g1", "fac/12-1-g1"), session(OTHER, "review", "g1", "t-review", "working"), terminal(OTHER, "t-review", "g1")];
    const c = card(build({ records, statuses: runs(gating()) }), RUN);
    expect(c.ended).toBeUndefined();
    expect(c.terminals.map((t) => t.terminal)).toContain("t-review");
  });

  it("carries nothing from the build workspace's ended session", () => {
    const records = [workspace(ME, "w1", "fac/12-1"), session(ME, "s0", "w1", "t0", "finished"), terminal(ME, "t0", "w1", "exited", { deleted: true }), terminal(ME, "sh1", "w1")];
    const c = card(build({ records, statuses: runs(liveRun({ run: RUN, workspaces: ["w1"] })) }), RUN);
    expect(c.workspaces[0].workspace.ended).toBeDefined();
    expect(c.ended).toBeUndefined();
  });

  it("carries nothing from an older gate workspace, only from the newest", () => {
    const older = build({ records: [...build1, ...gateEnded("g1", "fac/12-1-g1"), workspace(OTHER, "g2", "fac/12-1-g2")], statuses: runs(gating()) });
    expect(card(older, RUN).ended).toBeUndefined();
    const newest = build({ records: [...build1, ...gateEnded("g1", "fac/12-1-g1", "failed"), ...gateEnded("g10", "fac/12-1-g10")], statuses: runs(gating()) });
    expect(card(newest, RUN).ended).toEqual({ workspace: "g10", state: "finished", model: "opus" });
  });

  it("gives a manual card nothing from its workspace's ended session", () => {
    const records = [workspace(ME, "m1", "task m1"), session(ME, "s-m1", "m1", "t-m1", "working"), terminal(ME, "t-m1", "m1"), session(ME, "s-old", "m1", "t-old", "finished"), terminal(ME, "t-old", "m1", "exited", { deleted: true })];
    const c = card(build({ records }), "m1");
    expect(c.workspaces[0].workspace.ended).toBeDefined();
    expect(c.ended).toBeUndefined();
  });

  it("leaves the column, the lead, the dead mark and the order as they are without it", () => {
    const other = [workspace(ME, "w2", "fac/13-1"), session(ME, "s2", "w2", "t2", "working"), terminal(ME, "t2", "w2")];
    const statuses = runs(gating(), liveRun({ run: RUN2, workspaces: ["w2"], sessions: ["s2"], gating: true, holds_gate: true }));
    const without = build({ records: [...build1, ...other, workspace(OTHER, "g1", "fac/12-1-g1")], statuses });
    const withIt = build({ records: [...build1, ...other, ...gateEnded("g1", "fac/12-1-g1", "failed")], statuses });
    expect(card(withIt, RUN).ended).toBeDefined();
    expect(card(without, RUN).ended).toBeUndefined();
    for (const c of COLUMNS) expect(keys(withIt, c)).toEqual(keys(without, c));
    const a = card(without, RUN);
    const b = card(withIt, RUN);
    expect(b.column).toBe(a.column);
    expect(b.lead).toEqual(a.lead);
    expect(b.dead).toBe(a.dead);
  });

  it("joins no attention item to the card through the ended session's terminal or workspace", () => {
    const attention = [item("a1", { terminal: "t-g1" }), item("a2", { terminal: "g1" })];
    const board = build({ records: [...build1, ...gateEnded("g1", "fac/12-1-g1")], statuses: runs(gating()), attention });
    expect(card(board, RUN).items).toEqual([]);
    expect(card(board, "a1").kind).toBe("alert");
    expect(card(board, "a2").kind).toBe("alert");
  });
});

describe("the seats of a council review", () => {
  const LABELS = ["correctness 1", "correctness 2", "shipping risk", "intent 1", "intent 2"];
  const reviewing = runs(liveRun({ run: RUN, workspaces: ["w1", "g1"], gating: true }));
  const named = (names: (string | undefined)[], open = true) => [
    workspace(ME, "w1", "fac/12-1"),
    workspace(OTHER, "g1", "fac/12-1-g1"),
    ...names.flatMap((name, i) => [session(OTHER, `c${i}`, "g1", `t-c${i}`, open ? "working" : "finished", { version: 10 + i, name }), terminal(OTHER, `t-c${i}`, "g1", open ? "running" : "exited", { deleted: !open })]),
  ];
  const seatsIn = (c: FlowCard) => c.terminals.flatMap((t) => (t.kind === "session" ? [t] : []));
  const councilOf = (records: AnyRecord[]) => seatsIn(card(build({ records, statuses: reviewing }), RUN)).map((s) => s.council);

  it("carries each seat's own label, and keeps the seats among the run's terminals", () => {
    const c = card(build({ records: named(LABELS), statuses: reviewing }), RUN);
    expect(seatsIn(c).map((s) => [s.council, s.seat])).toEqual(LABELS.map((label) => [label, undefined]));
  });

  it("gives no label to a gate session, named by a person or not", () => {
    expect(councilOf(named([undefined, "my intent", "correctness check", "gate"]))).toEqual([undefined, undefined, undefined, undefined]);
  });

  it("gives no label to a build session a person named as a seat", () => {
    expect(councilOf([workspace(ME, "w1", "fac/12-1"), session(ME, "s1", "w1", "t1", "working", { name: "intent" }), terminal(ME, "t1", "w1")])).toEqual([undefined]);
  });

  it("carries the label of the last seat to close on the ended row, and none for a gate session", () => {
    expect(card(build({ records: named(LABELS, false), statuses: reviewing }), RUN).ended).toEqual({ workspace: "g1", state: "finished", model: "opus", council: "intent 2" });
    expect(card(build({ records: named(["my gate"], false), statuses: reviewing }), RUN).ended).toEqual({ workspace: "g1", state: "finished", model: "opus" });
  });
});

describe("order", () => {
  it("orders Need you by urgency, then the lead version, then held runs by id, then alerts in attention order", () => {
    const records = [
      ...manualWith("idle", { ws: "idle", version: 1 }),
      ...manualWith("failed", { ws: "failed", version: 1 }),
      ...manualWith("waiting_for_you", { ws: "late", version: 9 }),
      ...manualWith("waiting_for_you", { ws: "early", version: 2 }),
      ...manualWith("finished", { ws: "done", version: 1 }),
      ...manualWith("stuck", { ws: "stuck", version: 1 }),
    ];
    const board = build({
      records,
      hostSessions: [hostSession("vs1", "away", { state: "unreachable" })],
      hostWorkspaces: [manual("away")],
      statuses: statuses(status("p2", { held_up: [heldUp({ run: "o__s__3__1" })] }), status("p1", { held_up: [heldUp({ run: "o__r__10__1" }), heldUp({ run: "o__r__9__2" }), heldUp({ run: "o__r__9__1" })] })),
      attention: [item("z"), item("a")],
    });
    expect(keys(board, "need")).toEqual(["early", "late", "stuck", "failed", "idle", "done", "away", "o__r__9__1", "o__r__9__2", "o__r__10__1", "o__s__3__1", "z", "a"]);
  });

  it("orders Building by project position, issue and attempt as numbers, then manual cards by lead version", () => {
    const board = build({
      records: [...manualWith("working", { ws: "m2", version: 8 }), ...manualWith("working", { ws: "m1", version: 3 })],
      statuses: statuses(status("p2", { runs: [liveRun({ run: "o__s__1__1" })] }), status("p1", { runs: [liveRun({ run: "o__r__10__1" }), liveRun({ run: "o__r__9__10" }), liveRun({ run: "o__r__9__2" })] })),
    });
    expect(keys(board, "building")).toEqual(["o__r__9__2", "o__r__9__10", "o__r__10__1", "o__s__1__1", "m1", "m2"]);
  });

  it("orders Gate and Ready for merge by run id, then manual cards", () => {
    const board = build({
      records: [...manualWith("idle", { ws: "m1" })],
      prs: { m1: shipping("open") },
      statuses: runs(liveRun({ run: "o__r__20__1", step: "pr-open" }), liveRun({ run: "o__r__3__1", step: "pr-open" }), liveRun({ run: "o__r__8__1", gating: true }), liveRun({ run: "o__r__7__1", gating: true })),
    });
    expect(keys(board, "merge")).toEqual(["o__r__3__1", "o__r__20__1", "m1"]);
    expect(keys(board, "gate")).toEqual(["o__r__7__1", "o__r__8__1"]);
  });

  describe("Up next", () => {
    const ready = (project: string, ...issues: number[]) => issues.map((issue) => waitingIssue({ issue, title: `${project}${issue}` }));
    const slot = (run: string) => liveRun({ run, holds_slot: true });

    it("merges projects by simulated claims", () => {
      const board = build({
        statuses: statuses(status("p2", { ready: ready("b", 1, 2, 3), runs: [slot("o__s__90__1"), liveRun({ run: "o__s__91__1" })] }), status("p1", { ready: ready("a", 1, 2, 3) })),
        projectFactory: { p1: factory("normal"), p2: factory("high") },
      });
      expect(board.columns.next.map((c) => c.title)).toEqual(["a1", "b1", "b2", "a2", "b3", "a3"]);
    });

    it("keeps each project's status order and breaks a tie by Settings position", () => {
      const board = build({
        statuses: statuses(status("p2", { ready: ready("b", 9, 1) }), status("p1", { ready: ready("a", 7, 2) })),
        projectFactory: { p1: factory("normal"), p2: factory("normal") },
      });
      expect(board.columns.next.map((c) => c.title)).toEqual(["a7", "b9", "a2", "b1"]);
    });

    it("weighs low against high", () => {
      const board = build({
        statuses: statuses(status("p1", { ready: ready("a", 1, 2) }), status("p2", { ready: ready("b", 1, 2, 3, 4) })),
        projectFactory: { p1: factory("low"), p2: factory("high") },
      });
      expect(board.columns.next.map((c) => c.title)).toEqual(["b1", "b2", "b3", "a1", "b4", "a2"]);
    });

    it("puts unblocked entries first and counts blockers_read false as unblocked", () => {
      const board = build({
        statuses: statuses(
          status("p1", {
            ready: [waitingIssue({ issue: 1, title: "x1", blocked_by: [{ number: 5 }] }), waitingIssue({ issue: 2, title: "x2", blockers_read: false }), waitingIssue({ issue: 3, title: "x3", blocked_by: [] })],
          }),
        ),
      });
      expect(board.columns.next.map((c) => [c.title, c.blocked])).toEqual([
        ["x2", false],
        ["x3", false],
        ["x1", true],
      ]);
    });
  });
});

describe("headers", () => {
  const NOW = 10_000 * MIN;

  it("counts every column's cards and leaves every qualifier out on an empty board", () => {
    const h = headers(build(), NOW, 3);
    expect(h.need).toEqual({ count: 0 });
    expect(h.next).toEqual({ count: 0 });
    expect(h.building).toEqual({ count: 0 });
    expect(h.gate).toEqual({ count: 0, qualifier: "gates 0 of 3" });
    expect(h.merge).toEqual({ count: 0 });
  });

  it("gives Need you the oldest of held_since and needing sessions' since", () => {
    const board = build({
      records: [...manualWith("waiting_for_you", { ws: "a", since: NOW - 130 * MIN }), ...manualWith("idle", { ws: "b", since: NOW - 500 * MIN })],
      statuses: statuses(status("p1", { held_up: [heldUp({ run: RUN, held_since: NOW - 70 * MIN })] })),
    });
    expect(headers(board, NOW).need).toEqual({ count: 3, qualifier: "oldest 2 h" });
  });

  it("gives Need you a held run's age when no session waits", () => {
    const board = build({ statuses: statuses(status("p1", { held_up: [heldUp({ run: RUN, held_since: NOW - 12 * MIN })] })) });
    expect(headers(board, NOW).need).toEqual({ count: 1, qualifier: "oldest 12m" });
  });

  it("leaves Need you's qualifier out with neither", () => {
    const board = build({ statuses: statuses(status("p1", { held_up: [heldUp({ run: RUN })] })), attention: [item("x")] });
    expect(headers(board, NOW).need).toEqual({ count: 2 });
  });

  it("counts Up next's unblocked entries and names the blocked ones", () => {
    const ready = [waitingIssue({ issue: 1 }), waitingIssue({ issue: 2, blocked_by: [{ number: 1 }] }), waitingIssue({ issue: 3, blocked_by: [{ number: 1 }] })];
    expect(headers(build({ statuses: statuses(status("p1", { ready })) }), NOW).next).toEqual({ count: 1, qualifier: "+2 blocked" });
    expect(headers(build({ statuses: statuses(status("p1", { ready: ready.slice(0, 1) })) }), NOW).next).toEqual({ count: 1 });
  });

  it("gives Building the rounded mean minutes of its runs and leaves it out with none", () => {
    const board = build({ records: manualWith("working"), statuses: runs(liveRun({ run: "o__r__1__1", minutes_used: 10 }), liveRun({ run: "o__r__2__1", minutes_used: 15 })) });
    expect(headers(board, NOW).building).toEqual({ count: 3, qualifier: "avg 13 min" });
    expect(headers(build({ records: manualWith("working") }), NOW).building).toEqual({ count: 1 });
  });

  it("gives Gate the runs holding a gate against maxGates, and nothing while maxGates is unknown", () => {
    const board = build({ statuses: runs(liveRun({ run: "o__r__1__1", gating: true, holds_gate: true }), liveRun({ run: "o__r__2__1", gating: true })) });
    expect(headers(board, NOW, 2).gate).toEqual({ count: 2, qualifier: "gates 1 of 2" });
    expect(headers(board, NOW).gate).toEqual({ count: 2 });
  });

  it("gives Ready for merge the oldest built_at in card form and leaves it out with none", () => {
    const board = build({ statuses: runs(liveRun({ run: "o__r__1__1", step: "pr-open", built_at: NOW - 72 * MIN }), liveRun({ run: "o__r__2__1", step: "pr-open", built_at: NOW - 5 * MIN })) });
    expect(headers(board, NOW).merge).toEqual({ count: 2, qualifier: "oldest 1h 12m" });
    expect(headers(build({ statuses: runs(liveRun({ run: "o__r__1__1", step: "pr-open" })) }), NOW).merge).toEqual({ count: 1 });
  });
});

describe("ages", () => {
  it.each([
    [59, "59m", "59m"],
    [60, "1h 00m", "1 h"],
    [72, "1h 12m", "1 h"],
    [124, "2h 04m", "2 h"],
  ])("reads %i minutes as %s on a card and %s in a qualifier", (minutes, card, qualifier) => {
    expect(ageText(minutes * MIN)).toBe(card);
    expect(qualifierAge(minutes * MIN)).toBe(qualifier);
  });

  it("reads under a minute and a negative age as 0m", () => {
    expect(ageText(30_000)).toBe("0m");
    expect(qualifierAge(-5 * MIN)).toBe("0m");
  });
});

describe("stoppable", () => {
  const card = (extra: Partial<FlowCard>): FlowCard => ({ key: "k", kind: "run", column: "building", issue: 42, title: "", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });
  const live = (item: Partial<LiveRun>) => ({ item: liveRun({ run: "o__r__42__1", ...item }) });

  it("lets a live run at its building step be stopped, gating or not", () => {
    expect(stoppable(card({ run: live({ step: "building" }) }))).toBe(true);
    expect(stoppable(card({ column: "gate", run: live({ step: "building", gating: true }) }))).toBe(true);
  });

  it.each(["claimed", "triage", "pr-open"] as const)("keeps a live run at step %s from being stopped", (step) => {
    expect(stoppable(card({ run: live({ step }) }))).toBe(false);
  });

  it("keeps a held run, a run with no issue and a manual card from being stopped", () => {
    const item = heldUp({ run: "o__r__42__1" });
    expect(stoppable(card({ column: "need", run: { item, held: item.kind } }))).toBe(false);
    expect(stoppable(card({ issue: undefined, run: live({ step: "building" }) }))).toBe(false);
    expect(stoppable(card({ kind: "manual", run: live({ step: "building" }) }))).toBe(false);
  });
});

describe("Up next queue", () => {
  const NOW = 10_000 * MIN;
  const entry = (issue: number, extra: Partial<FactoryWaiting> = {}) => waitingIssue({ issue, title: `i${issue}`, ...extra });
  const titles = (cards: FlowCard[]) => cards.map((c) => c.title);

  it("splits Up next into claimable, postponed and waiting, merging each group on its own", () => {
    const board = build({
      statuses: statuses(
        status("p1", { ready: [entry(5, { postponed: true }), entry(1), entry(2), entry(3, { blocked_by: [{ number: 1 }] })] }),
        status("p2", { ready: [entry(9), entry(10), entry(11, { postponed: true, blocked_by: [{ number: 9 }] })] }),
      ),
      projectFactory: { p1: factory("normal"), p2: factory("normal") },
    });
    const groups = upNextGroups(board.columns.next);
    expect(titles(groups.claimable)).toEqual(["i1", "i9", "i2", "i10"]);
    expect(titles(groups.postponed)).toEqual(["i5", "i11"]);
    expect(titles(groups.waiting)).toEqual(["i3"]);
    expect(titles(board.columns.next)).toEqual([...titles(groups.claimable), ...titles(groups.postponed), ...titles(groups.waiting)]);
  });

  it("counts a postponed entry that is also blocked as postponed", () => {
    const board = build({ statuses: statuses(status("p1", { ready: [entry(1), entry(2, { postponed: true, blocked_by: [{ number: 1 }] })] })) });
    const groups = upNextGroups(board.columns.next);
    expect(titles(groups.postponed)).toEqual(["i2"]);
    expect(groups.waiting).toEqual([]);
  });

  it("counts the claimable entries and names postponed and blocked ones in the qualifier", () => {
    const next = (ready: FactoryWaiting[]) => headers(build({ statuses: statuses(status("p1", { ready })) }), NOW).next;
    const blocked = (n: number) => Array.from({ length: n }, (_, k) => entry(100 + k, { blocked_by: [{ number: 1 }] }));
    const postponed = (n: number) => Array.from({ length: n }, (_, k) => entry(200 + k, { postponed: true }));
    expect(next([entry(1), ...blocked(34)])).toEqual({ count: 1, qualifier: "+34 blocked" });
    expect(next([entry(1), ...postponed(2), ...blocked(34)])).toEqual({ count: 1, qualifier: "+2 postponed · 34 blocked" });
    expect(next([entry(1), entry(2), ...postponed(2)])).toEqual({ count: 2, qualifier: "+2 postponed" });
    expect(next([entry(1), entry(2)])).toEqual({ count: 2 });
  });

  it("counts the entries of the same project that name an entry as its blocker", () => {
    const board = build({
      statuses: statuses(
        status("p1", { ready: [entry(1), entry(2), entry(3, { blocked_by: [{ number: 1 }] }), entry(4, { blocked_by: [{ repo: "o/r", number: 1 }] }), entry(5, { blocked_by: [{ repo: "o/other", number: 1 }] })] }),
        status("p2", { ready: [entry(6, { blocked_by: [{ number: 2 }] })] }),
      ),
    });
    const counts = unlocks(board.columns.next, SETTINGS.projects);
    expect(counts.get("p1#1")).toBe(2);
    expect(counts.has("p1#2")).toBe(false);
  });

  it("counts an entry that names one blocker twice once", () => {
    const board = build({ statuses: statuses(status("p1", { ready: [entry(1), entry(3, { blocked_by: [{ number: 1 }, { repo: "O/R", number: 1 }] })] })) });
    expect(unlocks(board.columns.next, SETTINGS.projects).get("p1#1")).toBe(1);
  });

  it("names the blocker most waiting entries name, the lower number on a tie", () => {
    const waiting = (ready: FactoryWaiting[]) => upNextGroups(build({ statuses: statuses(status("p1", { ready })) }).columns.next).waiting;
    expect(topBlocker(waiting([entry(1, { blocked_by: [{ number: 9 }] }), entry(2, { blocked_by: [{ number: 7 }, { number: 9 }] }), entry(3, { blocked_by: [{ number: 7 }] }), entry(4, { blocked_by: [{ number: 8 }] })]))).toEqual({ blocker: "#7", count: 2 });
    expect(topBlocker(waiting([entry(1, { blocked_by: [{ repo: "a/b", number: 73 }] }), entry(2, { blocked_by: [{ repo: "a/b", number: 73 }] }), entry(3, { blocked_by: [{ number: 80 }] })]))).toEqual({ blocker: "a/b#73", count: 2 });
    expect(topBlocker([])).toBeUndefined();
  });
});

describe("an issue key with a prefix", () => {
  const same = (extra: Partial<FactoryWaiting> = {}) => [1, "ISS-1", "ABC-1"].map((issue) => waitingIssue({ issue, ...extra }));

  it("gives a run's card its key and no GitHub link", () => {
    const [card] = all(build({ statuses: runs(liveRun({ run: "o__r__ISS-12__1" })) }));
    expect(card.issue).toBe("ISS-12");
    expect(card.issueUrl).toBeUndefined();
  });

  it("puts one card in Up next for each key with the same number", () => {
    const board = build({ statuses: statuses(status("p1", { ready: same() })) });
    expect(board.columns.next.map((card) => card.key).sort()).toEqual(["p1#1", "p1#ABC-1", "p1#ISS-1"]);
  });

  it("names a blocker by its key, and by its repo when it is in another one", () => {
    const top = (blocked_by: FactoryWaiting["blocked_by"]) => topBlocker(upNextGroups(build({ statuses: statuses(status("p1", { ready: [waitingIssue({ issue: 5, blocked_by })] })) }).columns.next).waiting);
    expect(top([{ number: "ISS-7" }])).toEqual({ blocker: "ISS-7", count: 1 });
    expect(top([{ repo: "a/b", number: "ISS-7" }])).toEqual({ blocker: "a/b ISS-7", count: 1 });
  });
});

describe("the model version a session ran, on a card", () => {
  it("is on a live session's row and on a stuck run's settled one", () => {
    const gone = session(ME, "s1", "w1", "t1", "failed", { version: 5, since: Date.now() - MIN, ran_model: "claude-opus-5-6" });
    const records = [
      workspace(ME, "w1", "fac/12-1"),
      terminal(ME, "t1", "w1", "exited", { deleted: true, version: 3 }),
      { ...gone, body: { ...gone.body, conversation: "c-s1", run: RUN } } as AnyRecord,
      terminal(ME, "t2", "w1"),
      session(ME, "s2", "w1", "t2", "idle", { version: 9, ran_model: "claude-haiku-4-5-20251001" }),
    ];
    const c = card(build({ records, statuses: statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "stuck", workspaces: ["w1"] })] })) }), RUN);
    expect(c.terminals.map((t) => (t.kind === "session" ? [t.session, t.model] : []))).toEqual([
      ["s1", "opus 5.6"],
      ["s2", "haiku 4.5"],
    ]);
  });
});

describe("Ready for merge with the merge queue on", () => {
  const queued = (issue: number, state: RunQueue["state"], extra: Partial<RunQueue> = {}, repo = "r") =>
    liveRun({ run: `o__${repo}__${issue}__1`, step: "pr-open", queue: { state, head: "a".repeat(40), ...extra } });
  const plain = (issue: number, repo = "r") => liveRun({ run: `o__${repo}__${issue}__1`, step: "pr-open" });
  const issues = (board: FlowBoard) => keys(board, "merge").map((key) => key.split("__").slice(1, 3).join(""));

  it("sorts testing by place, then waiting by place, then the ones that wait for a person, then the ones not in the queue", () => {
    const board = build({
      statuses: runs(
        queued(1, "out", { why: "lint has not finished" }),
        queued(2, "person", { holds: [{ key: "path:a", text: "It changes a." }] }),
        queued(3, "waiting", { place: 4 }),
        queued(4, "waiting", { place: 3 }),
        queued(5, "testing", { place: 2 }),
        queued(6, "testing", { place: 1 }),
      ),
    });
    expect(issues(board)).toEqual(["r6", "r5", "r4", "r3", "r2", "r1"]);
  });

  it("puts a card being tested before one that waits whatever their places say, and one with no place after its state's others", () => {
    const board = build({ statuses: runs(queued(1, "waiting", { place: 1 }), queued(2, "testing"), queued(3, "testing", { place: 9 }), queued(4, "waiting")) });
    expect(issues(board)).toEqual(["r3", "r2", "r1", "r4"]);
  });

  it("keeps issue order between two cards in the same state with no place, whatever place a person's card names", () => {
    const board = build({ statuses: runs(queued(20, "person", { place: 1 }), queued(3, "person", { place: 2 }), queued(11, "out", { place: 1 }), queued(9, "out", { place: 2 })) });
    expect(issues(board)).toEqual(["r3", "r20", "r9", "r11"]);
  });

  it("sorts a state from a newer Foundry after the ones not in the queue and before a run with no queue", () => {
    const board = build({ statuses: runs(plain(1), queued(4, "unknown", { place: 1 }), queued(3, "unknown", { place: 2 }), queued(9, "out")) });
    expect(issues(board)).toEqual(["r9", "r3", "r4", "r1"]);
  });

  it("keeps today's order for a project with no queue and for cards with no run", () => {
    const board = build({
      records: [...manualWith("idle", { ws: "m2", version: 8 }), ...manualWith("idle", { ws: "m1", version: 3 })],
      prs: { m1: shipping("open"), m2: shipping("open") },
      statuses: statuses(status("p2", { runs: [plain(20, "s"), plain(3, "s")] }), status("p1", { runs: [queued(1, "waiting", { place: 2 }), queued(9, "testing", { place: 1 })] })),
    });
    expect(keys(board, "merge")).toEqual(["o__r__9__1", "o__r__1__1", "o__s__3__1", "o__s__20__1", "m1", "m2"]);
  });

  it("keeps projects in their own order, a queue in the second never lifting a card over the first's", () => {
    const board = build({ statuses: statuses(status("p2", { runs: [queued(1, "testing", { place: 1 }, "s")] }), status("p1", { runs: [plain(8), plain(7)] })) });
    expect(keys(board, "merge")).toEqual(["o__r__7__1", "o__r__8__1", "o__s__1__1"]);
  });

  it("leaves the other columns alone", () => {
    const gating = (issue: number, place: number) => ({ ...queued(issue, "testing", { place }), step: "building", gating: true });
    expect(keys(build({ statuses: runs(gating(8, 1), gating(7, 2)) }), "gate")).toEqual(["o__r__7__1", "o__r__8__1"]);
  });
});

describe("dismissed for good", () => {
  const reasons = (board: FlowBoard, key: string) => card(board, key).reasons;
  const hidden = (board: FlowBoard) => (board.dismissed ?? []).map((c) => [c.key, c.reasons]);
  const alert = (id: string, extra: Partial<AttentionItem> = {}) => item(id, { kind: "factory_idle", ...extra });

  it("takes a dismissed alert out of Need you and its count, lists it, and keeps every other alert", () => {
    const attention = [alert("factory_idle:p1", { project: "p1" }), alert("factory_idle:p2", { project: "p2" }), item("foreign_claim:p1__7", { kind: "foreign_claim", project: "p1" })];
    const board = build({ attention, dismissed: ["factory_idle:p1"] });
    expect(keys(board, "need").sort()).toEqual(["factory_idle:p2", "foreign_claim:p1__7"]);
    expect(headers(board, 0).need.count).toBe(2);
    expect(hidden(board)).toEqual([["factory_idle:p1", ["factory_idle:p1"]]]);
    expect(reasons(board, "factory_idle:p2")).toEqual(["factory_idle:p2"]);
  });

  it("brings a restored alert back", () => {
    const board = build({ attention: [alert("factory_idle:p1", { project: "p1" })], dismissed: [] });
    expect(keys(board, "need")).toEqual(["factory_idle:p1"]);
    expect(board.dismissed).toEqual([]);
  });

  it("dismisses a held run's reason by its run, and a later run of the same issue still shows", () => {
    const statusOf = (run: string) => statuses(status("p1", { held_up: [heldUp({ run, kind: "needs_info", workspaces: [] })] }));
    expect(reasons(build({ statuses: statusOf(RUN) }), RUN)).toEqual([`run_needs_info:${RUN}`]);
    const board = build({ statuses: statusOf(RUN), dismissed: [`run_needs_info:${RUN}`] });
    expect(all(board)).toEqual([]);
    expect(hidden(board)).toEqual([[RUN, [`run_needs_info:${RUN}`]]]);
    expect(keys(build({ statuses: statusOf("o__r__12__2"), dismissed: [`run_needs_info:${RUN}`] }), "need")).toEqual(["o__r__12__2"]);
  });

  it("does not take a stuck run off the board for a dismissed question of the same run", () => {
    const board = build({ statuses: statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "stuck", workspaces: [] })] })), dismissed: [`run_needs_info:${RUN}`] });
    expect(reasons(board, RUN)).toEqual([`run_stuck:${RUN}`]);
  });

  it.each([
    ["waiting_for_you", "session_waiting"],
    ["stuck", "session_stuck"],
    ["failed", "session_failed"],
  ] as const)("dismisses a workspace whose session is %s, off the board and in the list", (state, kind) => {
    const records = manualWith(state, { ws: "m1" });
    expect(reasons(build({ records }), "m1")).toEqual([`${kind}:s-m1`]);
    const board = build({ records, dismissed: [`${kind}:s-m1`] });
    expect(all(board)).toEqual([]);
    expect(board.offBoard).toEqual(["m1"]);
    expect(hidden(board)).toEqual([["m1", [`${kind}:s-m1`]]]);
  });

  it.each([
    ["waiting_for_you", "session_waiting"],
    ["stuck", "session_stuck"],
    ["failed", "session_failed"],
  ] as const)("dismisses a session on Vims that is %s for that one time", (state, kind) => {
    const board = (since: number, dismissed: string[] = []) => build({ hostSessions: [hostSession("vs1", "vw1", { state, since })], hostWorkspaces: [manual("vw1")], dismissed });
    expect(reasons(board(5), "vw1")).toEqual([`${kind}:vs1@5`]);
    const dismissed = [`${kind}:vs1@5`];
    expect(all(board(5, dismissed))).toEqual([]);
    expect(hidden(board(5, dismissed))).toEqual([["vw1", dismissed]]);
    expect(keys(board(6, dismissed), "need")).toEqual(["vw1"]);
  });

  it("names a wait on Vims once when the daemon raised an item for it too", () => {
    const attention = [item("session_waiting:vs1", { card: "session_waiting:vs1@5" })];
    const board = build({ hostSessions: [hostSession("vs1", "vw1", { state: "waiting_for_you", since: 5 })], hostWorkspaces: [manual("vw1")], attention });
    expect([...new Set(all(board).flatMap((c) => c.reasons ?? []))]).toEqual(["session_waiting:vs1@5"]);
  });

  it("dismisses an idle workspace, which shows again when its session needs an answer", () => {
    expect(reasons(build({ records: manualWith("idle", { ws: "m1" }) }), "m1")).toEqual(["workspace_idle:m1"]);
    const dismissed = ["workspace_idle:m1"];
    expect(all(build({ records: manualWith("idle", { ws: "m1" }), dismissed }))).toEqual([]);
    expect(keys(build({ records: manualWith("waiting_for_you", { ws: "m1" }), dismissed }), "need")).toEqual(["m1"]);
  });

  it("moves a dismissed workspace to the column its own state gives", () => {
    const records = manualWith("waiting_for_you", { ws: "m1" });
    const board = build({ records, prs: { m1: shipping("open") }, dismissed: ["session_waiting:s-m1"] });
    expect(keys(board, "need")).toEqual([]);
    expect(keys(board, "merge")).toEqual(["m1"]);
    expect(hidden(board)).toEqual([["m1", ["session_waiting:s-m1"]]]);
  });

  it("keeps a card while one of its reasons is not dismissed, with only that one on it", () => {
    const attention = [item("session_waiting:s-m1", { terminal: "t-m1" }), item("setting_overwritten:x@1.a", { kind: "setting_overwritten", terminal: "t-m1" })];
    const records = manualWith("waiting_for_you", { ws: "m1" });
    const board = build({ records, attention, dismissed: ["session_waiting:s-m1"] });
    const shown = card(board, "m1");
    expect(shown.column).toBe("need");
    expect(shown.items.map((i) => i.id)).toEqual(["setting_overwritten:x@1.a"]);
    expect(shown.reasons).toEqual(["setting_overwritten:x@1.a"]);
    expect(board.dismissed?.map((c) => [c.key, c.items.map((i) => i.id), c.reasons])).toEqual([["m1", ["session_waiting:s-m1"], ["session_waiting:s-m1"]]]);
  });

  it("names a session's wait once when the daemon raised an item for it too", () => {
    const attention = [item("session_waiting:s-m1", { terminal: "t-m1" })];
    expect(reasons(build({ records: manualWith("waiting_for_you", { ws: "m1" }), attention }), "m1")).toEqual(["session_waiting:s-m1"]);
  });

  it("does not count a dismissed run's wait as the oldest one", () => {
    const now = 100 * MIN;
    const held = [heldUp({ run: RUN, kind: "stuck", held_since: 0, workspaces: [] }), heldUp({ run: "o__r__13__1", kind: "stuck", held_since: 90 * MIN, workspaces: [] })];
    const board = build({ statuses: statuses(status("p1", { held_up: held })), dismissed: [`run_stuck:${RUN}@0`] });
    expect(headers(board, now).need).toEqual({ count: 1, qualifier: "oldest 10m" });
  });

  it("leads a card whose first session is dismissed with the session that still needs you", () => {
    const records = [workspace(ME, "w1", "task"), session(ME, "s1", "w1", "t1", "stuck", { version: 1 }), session(ME, "s2", "w1", "t2", "stuck", { version: 2 })];
    expect(card(build({ records }), "w1").lead?.terminal).toBe("t1");
    const shown = card(build({ records, dismissed: ["session_stuck:s1"] }), "w1");
    expect(shown.reasons).toEqual(["session_stuck:s2"]);
    expect(shown.lead?.terminal).toBe("t2");
  });

  it("does not count a dismissed session's wait on a card that still needs you as the oldest one", () => {
    const now = 100 * MIN;
    const records = [workspace(ME, "w1", "task"), session(ME, "s1", "w1", "t1", "stuck", { version: 1, since: 0 }), session(ME, "s2", "w1", "t2", "stuck", { version: 2, since: 90 * MIN })];
    expect(headers(build({ records }), now).need).toEqual({ count: 1, qualifier: "oldest 1 h" });
    expect(headers(build({ records, dismissed: ["session_stuck:s1@0"] }), now).need).toEqual({ count: 1, qualifier: "oldest 10m" });
  });

  it("shows a run held again after its dismissed question was answered", () => {
    const at = (held_since: number) => statuses(status("p1", { held_up: [heldUp({ run: RUN, kind: "stuck", held_since, workspaces: [] })] }));
    const dismissed = [`run_stuck:${RUN}@5`];
    expect(all(build({ statuses: at(5), dismissed }))).toEqual([]);
    const again = build({ statuses: at(6), dismissed });
    expect(keys(again, "need")).toEqual([RUN]);
    expect(reasons(again, RUN)).toEqual([`run_stuck:${RUN}@6`]);
  });

  it("shows a session that waits again after its dismissed wait", () => {
    const at = (since: number) => manualWith("waiting_for_you", { ws: "m1", since });
    const dismissed = ["session_waiting:s-m1@5"];
    expect(all(build({ records: at(5), dismissed }))).toEqual([]);
    expect(reasons(build({ records: at(6), dismissed }), "m1")).toEqual(["session_waiting:s-m1@6"]);
  });

  it("names a timed wait once with the daemon's item for it, and hides both", () => {
    const attention = [item("session_waiting:s-m1", { terminal: "t-m1", card: "session_waiting:s-m1@5" })];
    const records = manualWith("waiting_for_you", { ws: "m1", since: 5 });
    expect(reasons(build({ records, attention }), "m1")).toEqual(["session_waiting:s-m1@5"]);
    const board = build({ records, attention, dismissed: ["session_waiting:s-m1@5"] });
    expect(all(board)).toEqual([]);
    expect(board.dismissed?.map((c) => c.items.map((i) => i.id))).toEqual([["session_waiting:s-m1"]]);
  });

  it("gives a card that needs nothing no reason", () => {
    const board = build({ statuses: runs(liveRun({ run: RUN })) });
    expect(reasons(board, RUN)).toEqual([]);
    expect(board.dismissed).toEqual([]);
  });
});
