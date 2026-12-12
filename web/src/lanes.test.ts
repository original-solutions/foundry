import { describe, expect, it } from "vitest";
import type { Changes, HeldUp, LiveRun } from "./api";
import { cards, glance, laneOf, hostRuns, laneOrder, lanes, openPrs, topFiles } from "./lanes";
import { needing } from "./needing";
import { factoryLetsGo, factoryRuns, fleet, QUIET, withFactory } from "./fleet";
import { factoryStatus, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";

const machines = fleet(
  [
    sample(ME, 1),
    sample(OTHER, 1),
    workspace(ME, "w1", "quiet one"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "idle"),
    workspace(ME, "w2", "busy one"),
    terminal(ME, "t2", "w2"),
    session(ME, "s2", "w2", "t2", "working"),
    workspace(OTHER, "w3", "asks"),
    terminal(OTHER, "t3", "w3"),
    session(OTHER, "s3", "w3", "t3", "working"),
    terminal(OTHER, "t4", "w3"),
    session(OTHER, "s4", "w3", "t4", "waiting_for_you"),
    workspace(ME, "w4", "setup broke"),
    terminal(ME, "t5", "w4", "exited", { exit_code: 2 }),
    workspace(ME, "w5", "empty"),
  ],
  settings({ machines: [] }),
);

describe("lanes", () => {
  it("sorts workspaces by their most urgent terminal: needs you, then working, then quiet", () => {
    const result = lanes(machines);
    expect(result.map((l) => [l.lane, l.cards.map((c) => c.workspace.name)])).toEqual([
      ["needs", ["asks", "setup broke"]],
      ["working", ["busy one"]],
      ["quiet", ["quiet one", "empty"]],
    ]);
  });

  it("gives each card its machine, its terminals most urgent first and the one to open", () => {
    const asks = lanes(machines)[0].cards[0];
    expect(asks.machine.id).toBe(OTHER);
    expect(asks.rows.map((r) => r.glyph)).toEqual(["waiting", "working"]);
    expect(asks.lead?.terminal).toBe("t4");
    expect(lanes(machines)[2].cards[1].lead).toBeUndefined();
  });

  it("leaves out a lane with nothing in it", () => {
    const calm = fleet([sample(ME, 1), workspace(ME, "w1", "a"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")], settings());
    expect(lanes(calm).map((l) => l.lane)).toEqual(["quiet"]);
  });
});

describe("glance", () => {
  it("says first how many need you, then how many work and rest", () => {
    expect(glance(lanes(machines), needing(machines).length)).toBe("2 need you · 1 working · 2 quiet");
  });

  it("says plainly when nothing needs you, and leaves out what has nothing in it", () => {
    const calm = fleet([sample(ME, 1), workspace(ME, "w1", "a"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")], settings());
    expect(glance(lanes(calm), needing(calm).length)).toBe("Nothing needs you · 1 quiet");
    const one = fleet([sample(ME, 1), workspace(ME, "w1", "a"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you")], settings());
    expect(glance(lanes(one), needing(one).length)).toBe("1 needs you");
    expect(glance([], 0)).toBe("Nothing needs you");
  });

  it("counts relay cards in their lanes", () => {
    expect(glance([], 0, [{ lane: "working" }])).toBe("Nothing needs you · 1 working");
    expect(glance([], 1, [{ lane: "needs" }, { lane: "quiet" }, { lane: "quiet" }])).toBe("1 needs you · 2 quiet");
  });
});

describe("laneOf", () => {
  it("puts a glyph in the lane its state says", () => {
    expect(laneOf("working", undefined)).toBe("working");
    expect(laneOf("waiting", undefined)).toBe("needs");
    expect(laneOf("done", undefined)).toBe("quiet");
    expect(laneOf(undefined, undefined)).toBe("quiet");
  });
});

describe("topFiles", () => {
  const file = (path: string, added: number | null, removed: number | null) => ({
    path,
    from: null,
    status: "modified" as const,
    added,
    removed,
    uncommitted: false,
    patch: null,
  });
  it("names the files that changed most, and how many more there are", () => {
    const changes: Changes = {
      base: "main",
      commits: [],
      files: [file("a.ts", 1, 0), file("src/big.ts", 40, 2), file("bin.png", null, null), file("docs/mid.md", 5, 5)],
    };
    expect(topFiles(changes, 2)).toEqual({ names: ["src/big.ts", "docs/mid.md"], more: 2 });
  });
});

describe("lanes of factory runs", () => {
  const records = [
    sample(ME, 1),
    workspace(ME, "w1", "fac/162-1"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "stuck"),
    workspace(ME, "w2", "fac/170-1"),
    terminal(ME, "t2", "w2"),
    session(ME, "s2", "w2", "t2", "finished"),
    workspace(ME, "w3", "by hand"),
    terminal(ME, "t3", "w3"),
    session(ME, "s3", "w3", "t3", "stuck"),
  ];
  const board = fleet(records, settings({ machines: [] }));
  const named = (b: ReturnType<typeof lanes>) => b.map((l) => [l.lane, l.cards.map((c) => c.workspace.name)]);

  it("marks a workspace a believed status names with its run, its issue and its step", () => {
    const statuses = factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] });
    const of = factoryRuns(statuses);
    const [w1, , w3] = board[0].workspaces;
    expect(of(w1)).toEqual({ run: "original-solutions__foundry__162__1", issue: 162, url: "https://github.com/original-solutions/foundry/issues/162", step: "building" });
    expect(of(w3)).toBeUndefined();
    const card = lanes(withFactory(board, statuses))
      .flatMap((l) => l.cards)
      .find((c) => c.workspace.id === "w1");
    expect(card?.workspace.factory?.issue).toBe(162);
  });

  it("marks the resume workspace of a run that lists its build workspace, then the resume workspace", () => {
    const of = factoryRuns(factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1", "w2"] }));
    const mark = { run: "original-solutions__foundry__162__1", issue: 162, url: "https://github.com/original-solutions/foundry/issues/162", step: "building" };
    expect(of(board[0].workspaces[0])).toEqual(mark);
    expect(of(board[0].workspaces[1])).toEqual(mark);
  });

  it("marks nothing for a status of another project that names the same workspace id", () => {
    const of = factoryRuns(factoryStatus("p2", { "o__r__1__1": ["w1"] }));
    expect(of(board[0].workspaces[0])).toBeUndefined();
  });

  it("keeps a factory session P1 marks stuck under its run's step, shown as Quiet 10+ min, while a session by hand that is stuck needs you", () => {
    const result = lanes(withFactory(board, factoryStatus("p1", { "o__r__162__1": ["w1"] })));
    expect(named(result)).toEqual([
      ["needs", ["by hand"]],
      ["building", ["fac/162-1"]],
      ["quiet", ["fac/170-1"]],
    ]);
    const quiet = result[1].cards[0];
    expect(quiet.rows.map((r) => r.label)).toEqual([QUIET]);
    expect(QUIET).toBe("Quiet 10+ min");
    expect(result[0].cards[0].rows.map((r) => r.label)).toEqual(["Stuck"]);
  });

  it("moves a held-up run's card to needs you only through a terminal that needs you, and a live run's never", () => {
    const statuses = factoryStatus("p1", { "o__r__162__1": ["w1"] }, { "o__r__170__1": { kind: "stuck", workspaces: ["w2"] } });
    expect(named(lanes(withFactory(board, statuses)))).toEqual([
      ["needs", ["by hand"]],
      ["building", ["fac/162-1"]],
    ]);
    const info = factoryStatus("p1", {}, { "o__r__170__1": { kind: "needs_info", workspaces: ["w2"] } });
    expect(named(lanes(withFactory(board, info)))).toEqual([["needs", ["fac/162-1", "by hand"]]]);
  });

  it("leaves a held-up run's stuck session saying Stuck, on its card under needs you", () => {
    const result = lanes(withFactory(board, factoryStatus("p1", {}, { "o__r__162__1": { kind: "stuck", workspaces: ["w1"] } })));
    const card = result[0].cards.find((c) => c.workspace.id === "w1");
    expect(result[0].lane).toBe("needs");
    expect(card?.rows.map((r) => r.label)).toEqual(["Stuck"]);
  });

  it("leaves a held-up run with nothing to answer off the lanes, though cards still has it", () => {
    const held = withFactory(board, factoryStatus("p1", {}, { "o__r__170__1": { kind: "stuck", workspaces: ["w2"] } }));
    expect(named(lanes(held)).flatMap(([, names]) => names as string[])).not.toContain("fac/170-1");
    expect(cards(held).map((c) => c.workspace.name)).toEqual(["fac/162-1", "fac/170-1", "by hand"]);
    expect(cards(held).find((c) => c.workspace.id === "w2")?.lead?.terminal).toBe("t2");
  });

  it("puts a held-up run's workspace under needs you when one of its terminals waits", () => {
    const asks = fleet([sample(ME, 1), workspace(ME, "w1", "fac/162-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you")], settings({ machines: [] }));
    expect(named(lanes(withFactory(asks, factoryStatus("p1", {}, { "o__r__162__1": { kind: "needs_info", workspaces: ["w1"] } }))))).toEqual([["needs", ["fac/162-1"]]]);
  });

  it("keeps a live run's session that waits for an answer out of needs you", () => {
    const asks = fleet([sample(ME, 1), workspace(ME, "w1", "fac/162-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you")], settings({ machines: [] }));
    expect(named(lanes(withFactory(asks, factoryStatus("p1", { "o__r__162__1": ["w1"] }))))).toEqual([["building", ["fac/162-1"]]]);
  });

  it("reads statuses from an older peer whose held-up runs name no workspaces", () => {
    const statuses = factoryStatus("p1", {});
    statuses.p1.held_up = [{ run: "o__r__170__1", kind: "stuck", reason: "why" } as HeldUp];
    expect(named(lanes(withFactory(board, statuses)))[0]).toEqual(["needs", ["fac/162-1", "by hand"]]);
  });
});

describe("lanes of a factory run's stages", () => {
  const RUN = "o__r__162__1";
  const records = [
    sample(ME, 1),
    workspace(ME, "w1", "fac/162-1"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "idle"),
    workspace(ME, "w2", "by hand"),
    terminal(ME, "t2", "w2"),
    session(ME, "s2", "w2", "t2", "working"),
  ];
  const board = fleet(records, settings({ machines: [] }));
  const at = (step: string, gating?: boolean) => {
    const statuses = factoryStatus("p1", { [RUN]: ["w1"] });
    statuses.p1.runs[0].step = step;
    if (gating !== undefined) statuses.p1.runs[0].gating = gating;
    return statuses;
  };
  const laneOf = (statuses: ReturnType<typeof at>, machines = board) => lanes(withFactory(machines, statuses)).find((l) => l.cards.some((c) => c.workspace.id === "w1"))?.lane;

  it("puts a live run's workspace in the lane of its step, whatever its session is doing", () => {
    expect(laneOf(at("claimed"))).toBe("triage");
    expect(laneOf(at("triage"))).toBe("triage");
    expect(laneOf(at("building"))).toBe("building");
    expect(laneOf(at("building", true))).toBe("gate");
    expect(laneOf(at("pr-open"))).toBe("review");
  });

  it("orders the lanes needs you first, then the workspaces by hand, then the factory's as a run moves", () => {
    const result = lanes(withFactory(board, at("building", true)));
    expect(result.map((l) => l.lane)).toEqual(["working", "gate"]);
  });

  it("puts a run's gate workspace, named for the run, in the gate lane with the run's mark, and so its build workspace too", () => {
    const withGate = fleet([...records, workspace(ME, "w9", "fac/162-1-g2"), terminal(ME, "t9", "w9")], settings({ machines: [] }));
    const result = lanes(withFactory(withGate, at("building")));
    const gate = result.find((l) => l.lane === "gate")!;
    expect(gate.cards.map((c) => c.workspace.name).sort()).toEqual(["fac/162-1", "fac/162-1-g2"]);
    expect(gate.cards.find((c) => c.workspace.id === "w9")?.workspace.factory?.issue).toBe(162);
  });

  it("trusts a status that names the run's pull request over a gate workspace left behind, which stays in the gate lane alone", () => {
    const withGate = fleet([...records, workspace(ME, "w9", "fac/162-1-g1"), terminal(ME, "t9", "w9")], settings({ machines: [] }));
    const statuses = at("building");
    statuses.p1.runs[0].pr_url = "https://github.com/o/r/pull/12";
    const result = lanes(withFactory(withGate, statuses));
    expect(result.find((l) => l.lane === "gate")?.cards.map((c) => c.workspace.name)).toEqual(["fac/162-1-g1"]);
    expect(result.find((l) => l.lane === "building")?.cards.map((c) => c.workspace.name)).toEqual(["fac/162-1"]);
  });

  it("keeps a gate workspace the run lists in the gate lane while the run is sent back to building", () => {
    const withGate = fleet([...records, workspace(ME, "w9", "fac/162-1-g1"), terminal(ME, "t9", "w9")], settings({ machines: [] }));
    const statuses = factoryStatus("p1", { [RUN]: ["w1", "w9"] });
    statuses.p1.runs[0].gating = false;
    const result = lanes(withFactory(withGate, statuses));
    expect(result.find((l) => l.lane === "gate")?.cards.map((c) => c.workspace.name)).toEqual(["fac/162-1-g1"]);
    expect(result.find((l) => l.lane === "building")?.cards.map((c) => c.workspace.name)).toEqual(["fac/162-1"]);
  });

  it("reads no gate from a gate workspace on a machine that is offline", () => {
    const offline = fleet([...records, sample(OTHER, 1), workspace(OTHER, "w9", "fac/162-1-g1"), terminal(OTHER, "t9", "w9")], settings({ machines: [] }), {}, [ME]);
    const marked = withFactory(offline, at("building")).flatMap((m) => m.workspaces).filter((w) => w.factory);
    expect(marked.map((w) => [w.name, w.factory?.gating ?? false])).toEqual([
      ["fac/162-1", false],
      ["fac/162-1-g1", false],
    ]);
  });

  it("puts a gate workspace of a run past building in the gate lane, and its build workspace by the run's step, neither gating", () => {
    const withGate = fleet([...records, workspace(ME, "w9", "fac/162-1-g1"), terminal(ME, "t9", "w9")], settings({ machines: [] }));
    const result = lanes(withFactory(withGate, at("pr-open")));
    const named = (lane: string) => result.find((l) => l.lane === lane)?.cards.map((c) => [c.workspace.name, c.workspace.factory?.gating ?? false]);
    expect(named("review")).toEqual([["fac/162-1", false]]);
    expect(named("gate")).toEqual([["fac/162-1-g1", false]]);
  });

  it("leaves a held-up run's gate workspace unmarked, in its own sessions' lane", () => {
    const withGate = fleet([...records, workspace(ME, "w9", "fac/162-1-g1"), terminal(ME, "t9", "w9"), session(ME, "s9", "w9", "t9", "idle")], settings({ machines: [] }));
    const held = factoryStatus("p1", {}, { [RUN]: { kind: "stuck", workspaces: ["w1"] } });
    const gate = withFactory(withGate, held)[0].workspaces.find((w) => w.id === "w9")!;
    expect(gate.factory).toBeUndefined();
    expect(lanes(withFactory(withGate, held)).find((l) => l.cards.some((c) => c.workspace.id === "w9"))?.lane).toBe("quiet");
  });

  it("marks a gate workspace as its run's gate, which the factory does not hold back from an archive", () => {
    const withGate = fleet([...records, workspace(ME, "w9", "fac/162-1-g1")], settings({ machines: [] }));
    const [build, , gate] = withFactory(withGate, at("building"))[0].workspaces;
    expect([build.name, build.factory?.gate, factoryLetsGo(build)]).toEqual(["fac/162-1", undefined, false]);
    expect([gate.name, gate.factory?.gate, factoryLetsGo(gate)]).toEqual(["fac/162-1-g1", true, true]);
  });

  it("counts a run on its way, from triage to its gate, as working in the glance, and a run waiting for merge on its own", () => {
    const many = fleet(
      [
        ...records,
        workspace(ME, "w3", "fac/163-1"),
        workspace(ME, "w4", "fac/164-1"),
        workspace(ME, "w5", "fac/165-1"),
        terminal(ME, "t3", "w3"),
        terminal(ME, "t4", "w4"),
        terminal(ME, "t5", "w5"),
      ],
      settings({ machines: [] }),
    );
    const statuses = factoryStatus("p1", { [RUN]: ["w1"], "o__r__163__1": ["w3"], "o__r__164__1": ["w4"], "o__r__165__1": ["w5"] });
    statuses.p1.runs[0].step = "triage";
    statuses.p1.runs[2].gating = true;
    statuses.p1.runs[3].step = "pr-open";
    const board = lanes(withFactory(many, statuses));
    expect(board.map((l) => l.lane)).toEqual(["working", "triage", "building", "gate", "review"]);
    expect(glance(board, 0)).toBe("Nothing needs you · 4 working · 1 waiting for merge");
    const left = { run: "o__r__170__1", issue: 170, url: "u", title: "t", project: "demo", machine: ME, minutes: 1 };
    const withRuns = lanes(withFactory(many, statuses), undefined, [left, { ...left, run: "o__r__171__1", issue: 171 }]);
    expect(withRuns.find((l) => l.lane === "review")?.runs.map((r) => r.issue)).toEqual([170, 171]);
    expect(glance(withRuns, 0)).toBe("Nothing needs you · 4 working · 3 waiting for merge");
    expect(lanes(fleet([sample(ME, 1)], settings({ machines: [] })), undefined, [left]).map((l) => [l.lane, l.cards.length, l.runs.length])).toEqual([["review", 0, 1]]);
  });

  it("leaves a gate workspace of another attempt or project unmarked", () => {
    const other = fleet([...records, workspace(ME, "w9", "fac/162-2-g1"), workspace(ME, "w8", "fac/162-1-g1", { project: "p2" })], settings({ machines: [] }));
    const marked = withFactory(other, at("building"))[0].workspaces.filter((w) => w.factory).map((w) => w.name);
    expect(marked).toEqual(["fac/162-1"]);
  });
});

describe("openPrs", () => {
  it("lists the runs whose pull request is open and that have no workspace on the board, with their project's name", () => {
    const statuses = factoryStatus("p1", { "o__r__162__1": ["gone"], "o__r__163__1": ["w1"], "o__r__164__1": [] });
    statuses.p1.runs[0].step = "pr-open";
    statuses.p1.runs[0].pr_url = "https://github.com/o/r/pull/12";
    statuses.p1.runs[1].step = "pr-open";
    const board = fleet([sample(ME, 1), workspace(ME, "w1", "fac/163-1"), terminal(ME, "t1", "w1")], settings({ machines: [] }));
    const prs = openPrs(statuses, cards(withFactory(board, statuses)), [{ id: "p1", name: "demo" }]);
    expect(prs.map((p) => [p.issue, p.project, p.url, p.pr])).toEqual([[162, "demo", "https://github.com/o/r/issues/162", { number: 12, url: "https://github.com/o/r/pull/12" }]]);
  });

  it("names a run's issue and repo by the parts the daemon sent, though its id does not parse", () => {
    const statuses = factoryStatus("p1", { "opaque-13": [] });
    statuses.p1.runs[0].step = "pr-open";
    statuses.p1.runs[0].parts = { owner: "acme", repo: "foundry", issue: 13, attempt: 1 };
    const board = fleet([sample(ME, 1)], settings({ machines: [] }));
    const prs = openPrs(statuses, cards(withFactory(board, statuses)), [{ id: "p1", name: "demo" }]);
    expect(prs.map((p) => [p.run, p.issue, p.url])).toEqual([["opaque-13", 13, "https://github.com/acme/foundry/issues/13"]]);
  });

  it("leaves out a run a card on the board carries the mark of, as a gate workspace left behind", () => {
    const statuses = factoryStatus("p1", { "o__r__162__1": ["gone"] });
    statuses.p1.runs[0].step = "pr-open";
    const board = fleet([sample(ME, 1), workspace(ME, "w9", "fac/162-1-g1"), terminal(ME, "t9", "w9")], settings({ machines: [] }));
    const all = cards(withFactory(board, statuses));
    expect(all.map((c) => c.workspace.factory?.run)).toEqual(["o__r__162__1"]);
    expect(openPrs(statuses, all, [{ id: "p1", name: "demo" }])).toEqual([]);
  });
});

describe("hostRuns", () => {
  const vims = (workspace: string, extra: Partial<NonNullable<LiveRun["host"]>> = {}): LiveRun["host"] => ({ kind: "vims", workspace, unreachable: false, ...extra });
  const onVims = () => {
    const statuses = factoryStatus("p1", {
      "o__r__161__1": ["v1"],
      "o__r__162__1": ["v2"],
      "o__r__163__1": ["v3"],
      "o__r__164__1": ["v4"],
      "o__r__165__1": ["w1"],
      "o__r__166__1": ["v6"],
    });
    const [claimed, building, gating, review, local, asking] = statuses.p1.runs;
    claimed.step = "claimed";
    claimed.host = vims("fac-161", { power: "running" });
    building.host = vims("fac-162", { power: "asleep", waits_on: "Vims has no room" });
    gating.gating = true;
    gating.host = vims("fac-163", { power: "paused" });
    review.step = "pr-open";
    review.title = "feat: the clock";
    review.pr_url = "https://github.com/o/r/pull/12";
    review.host = vims("fac-164");
    local.step = "pr-open";
    asking.step = "needs-info";
    asking.host = vims("fac-166", { power: "asleep" });
    return statuses;
  };
  const board = fleet([sample(ME, 1)], settings({ machines: [] }));
  const projects = [{ id: "p1", name: "demo" }];

  it("puts each live run on a host in its step's lane, as openPrs puts a run whose pull request is open in review", () => {
    const statuses = onVims();
    const all = cards(withFactory(board, statuses));
    const hosts = hostRuns(statuses, all, projects);
    const result = lanes(board, all, openPrs(statuses, all, projects), hosts);
    expect(result.map((l) => [l.lane, l.hosts.map((h) => h.host.workspace), l.runs.map((r) => r.issue)])).toEqual([
      ["working", ["fac-166"], []],
      ["triage", ["fac-161"], []],
      ["building", ["fac-162"], []],
      ["gate", ["fac-163"], []],
      ["review", ["fac-164"], [165]],
    ]);
  });

  it("gives a run on a host its issue, project, machine, step and what its host said, with no power from an older peer", () => {
    const statuses = onVims();
    const hosts = hostRuns(statuses, cards(withFactory(board, statuses)), projects);
    const review = hosts.find((h) => h.run === "o__r__164__1");
    expect(review).toMatchObject({ lane: "review", title: "feat: the clock", project: "demo", machine: ME, minutes: 3 });
    expect(review?.mark).toEqual({ run: "o__r__164__1", issue: 164, url: "https://github.com/o/r/issues/164", step: "pr-open", prUrl: "https://github.com/o/r/pull/12" });
    expect(review?.host.power).toBeUndefined();
    expect(hosts.find((h) => h.run === "o__r__162__1")?.host).toEqual({ kind: "vims", workspace: "fac-162", unreachable: false, power: "asleep", waits_on: "Vims has no room" });
  });

  it("marks a run on a host with its gate attempt and its gating, as a workspace's card is marked", () => {
    const statuses = onVims();
    statuses.p1.runs[2].gate_retries_used = 1;
    const gating = hostRuns(statuses, cards(withFactory(board, statuses)), projects).find((h) => h.run === "o__r__163__1");
    expect(gating?.mark).toEqual({ run: "o__r__163__1", issue: 163, url: "https://github.com/o/r/issues/163", step: "building", gating: true, gateTries: 1 });
  });

  it("links no pull request on a run on a host whose pull request link names no number", () => {
    const statuses = onVims();
    statuses.p1.runs[3].pr_url = "https://github.com/o/r/pulls";
    const review = hostRuns(statuses, cards(withFactory(board, statuses)), projects).find((h) => h.run === "o__r__164__1");
    expect(review?.mark.prUrl).toBeUndefined();
  });

  it("leaves a run with no host to its workspace's card or openPrs, and a run on a host out of openPrs", () => {
    const statuses = onVims();
    const all = cards(withFactory(board, statuses));
    expect(hostRuns(statuses, all, projects).map((h) => h.run)).not.toContain("o__r__165__1");
    expect(openPrs(statuses, all, projects).map((p) => p.run)).toEqual(["o__r__165__1"]);
  });

  it("leaves out a run on a host a card on the board carries the mark of", () => {
    const statuses = onVims();
    const marked = fleet([sample(ME, 1), workspace(ME, "w9", "fac/164-1-g1"), terminal(ME, "t9", "w9")], settings({ machines: [] }));
    expect(hostRuns(statuses, cards(withFactory(marked, statuses)), projects).map((h) => h.run)).not.toContain("o__r__164__1");
  });

  it("counts runs on a host in the glance", () => {
    const statuses = onVims();
    const all = cards(withFactory(board, statuses));
    expect(glance(lanes(board, all, openPrs(statuses, all, projects), hostRuns(statuses, all, projects)), 0)).toBe("Nothing needs you · 4 working · 2 waiting for merge");
  });
});

describe("laneOrder", () => {
  it("puts Working above the factory's lanes, and Waiting for merge after its gate", () => {
    expect(laneOrder).toEqual(["needs", "working", "triage", "building", "gate", "review", "quiet"]);
  });
});
