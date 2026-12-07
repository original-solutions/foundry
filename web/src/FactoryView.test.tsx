import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HIDDEN_BEFORE_FLAG, type FactoryOverview, type FactorySettings, type FactoryStatus, type FinishedRun, type PoolLine, type PoolMode, type ProjectFactory } from "./api";
import { FactoryView } from "./FactoryView";
import { fleet } from "./fleet";
import type { AnyRecord } from "./api";
import { ME, OTHER, heldUp, liveRun, sample, session, settings, terminal, waitingIssue, workspace } from "./test-fixtures";
import type { SharedSettings } from "./api";
import { json, mockFetch, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());


const RUN = "acme__foundry__12__1";
const fleetSettings: FactorySettings = { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high" };

const shared = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
  projects: [{ id: "p1", name: "foundry", repo: "https://github.com/acme/foundry.git" }],
});
const machines = fleet(
  [
    sample(ME, 1),
    workspace(ME, "w0", "fac/12-0"),
    workspace(ME, "w1", "fac/12-1"),
    terminal(ME, "t1", "w1", "running"),
    terminal(ME, "t2", "w1", "running"),
    session(ME, "s1", "w1", "t2", "working"),
  ],
  shared,
);

const finished = (n: number): FinishedRun => ({ run: `acme__foundry__${n}__1`, title: `done ${n}`, outcome: "pr-open", pr_end: null, pr_url: null });

function status(extra: Partial<FactoryStatus> = {}): FactoryStatus {
  return {
    project: "p1",
    pass: 3,
    holds: true,
    generation: 7,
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
    ...extra,
  };
}

const holding = status({
  owner_ignored: true,
  ready: [
    waitingIssue({ issue: 20, title: "Add search", reason: "next in line" }),
    waitingIssue({ issue: 21, title: "Fix login", reason: "waits for #20" }),
  ],
  feedback_waiting: [{ issue: 12, title: "Rework the form", reason: "review feedback is 4 minutes old", run: RUN }],
  runs: [liveRun({ run: RUN, title: "Rework the form", step: "building", machine: ME, gate_retries_used: 2, minutes_used: 17, workspaces: ["w0", "w1"], sessions: ["s1"] })],
  held_up: [heldUp({ run: "acme__foundry__9__2", kind: "stuck", reason: "the gate failed 3 times" })],
  foreign: [{ issue: 33, title: "Taken elsewhere", state: "claimed" }],
  finished: [
    { run: "acme__foundry__5__1", title: "Shipped one", outcome: "pr-open", pr_end: "merged", pr_url: "https://github.com/acme/foundry/pull/50" },
    { run: "acme__foundry__6__1", title: "Needed words", outcome: "needs-info", pr_end: null, pr_url: null },
    ...Array.from({ length: 23 }, (_, i) => finished(100 + i)),
  ],
});

function overview(entry: { status?: FactoryStatus | null; factory?: ProjectFactory; writer?: string | null } = {}): FactoryOverview {
  return {
    settings: fleetSettings,
    projects: [
      {
        id: "p1",
        name: "foundry",
        factory: entry.factory ?? { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" },
        writer: entry.writer === undefined ? ME : entry.writer,
        status: entry.status === undefined ? holding : entry.status,
      },
    ],
  };
}

async function show(over: FactoryOverview, statuses?: Record<string, FactoryStatus>, extra: Response[] = [], onChanges: (workspace: string) => void = () => {}, given: SharedSettings = shared) {
  const calls = mockFetch(json(200, over), ...extra);
  await renderApp(<FactoryView statuses={statuses} settings={given} machines={machines} onChanges={onChanges} records={[]} synced={false} />);
  return { calls, project: await screen.findByRole("region", { name: "foundry" }) };
}

describe("FactoryView", () => {
  it("shows a holding project's lease, queue, runs and finished runs from a fixed status", async () => {
    const { project } = await show(overview(), { p1: holding });
    const p = within(project);
    expect(screen.getByRole("heading", { name: "Factory" })).toBeDefined();
    expect(screen.queryByRole("link", { name: "Board" })).toBeNull();
    expect(screen.queryByRole("link", { name: "Machines" })).toBeNull();
    expect(p.getByText(/Holds the lease at generation 7, on studio/)).toBeDefined();
    expect(p.getByText("This repo sets factory.owner, which Foundry ignores: the lease decides which machine acts.")).toBeDefined();

    const ready = within(p.getByRole("list", { name: "Ready" })).getAllByRole("listitem");
    expect(ready).toHaveLength(2);
    expect(ready[0].textContent).toContain("#20");
    expect(ready[0].textContent).toContain("Add search");
    expect(ready[0].textContent).toContain("next in line");
    expect(ready[1].textContent).toContain("waits for #20");
    expect(within(ready[0]).getByRole("link", { name: "#20" }).getAttribute("href")).toBe("https://github.com/acme/foundry/issues/20");

    const waiting = within(p.getByRole("list", { name: "Feedback waiting" })).getByRole("listitem");
    expect(waiting.textContent).toContain("review feedback is 4 minutes old");

    const live = within(p.getByRole("list", { name: "Live runs" })).getByRole("listitem");
    expect(live.textContent).toContain("Rework the form");
    expect(live.textContent).toContain("building");
    expect(live.textContent).toContain("studio");
    expect(live.textContent).toContain("attempt 1");
    expect(live.textContent).toContain("gate retries 2");
    expect(live.textContent).toContain("17 min");
    expect(within(live).getByRole("link", { name: "#12" }).getAttribute("href")).toBe("https://github.com/acme/foundry/issues/12");
    expect(within(live).getByRole("link", { name: "fac/12-1" }).getAttribute("href")).toBe("/terminals/t2");
    expect(within(live).getByRole("button", { name: "Stop #12" })).toBeDefined();

    const held = within(p.getByRole("list", { name: "Held up" })).getByRole("listitem");
    expect(held.textContent).toContain("#9");
    expect(held.textContent).toContain("stuck");
    expect(held.textContent).toContain("the gate failed 3 times");
    expect(held.textContent).toContain("any uncommitted work there is lost then");

    expect(p.queryByText(/Taken elsewhere/)).toBeNull();

    const done = within(p.getByRole("list", { name: "Finished" })).getAllByRole("listitem");
    expect(done).toHaveLength(20);
    expect(done[0].textContent).toContain("Shipped one");
    expect(done[0].textContent).toContain("merged");
    expect(within(done[0]).getByRole("link", { name: "PR" }).getAttribute("href")).toBe("https://github.com/acme/foundry/pull/50");
    expect(done[1].textContent).toContain("needs-info");
  });

  it("links each run's issue by the parts the daemon sent, not by its id", async () => {
    const parts = (issue: number, attempt = 1) => ({ owner: "acme", repo: "foundry", issue, attempt });
    const opaque = status({
      feedback_waiting: [{ issue: 12, title: "Rework the form", reason: "feedback", run: "opaque-12", parts: parts(12) }],
      runs: [liveRun({ run: "opaque-13", parts: parts(13, 3), title: "Live one", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: [], sessions: [] })],
      held_up: [heldUp({ run: "opaque-9", parts: parts(9), kind: "stuck", reason: "the gate failed" })],
      finished: [{ run: "opaque-5", parts: parts(5), title: "Shipped one", outcome: "pr-open", pr_end: "merged", pr_url: null }],
    });
    const { project } = await show(overview({ status: opaque }), { p1: opaque });
    const p = within(project);
    const link = (list: string, n: number) => within(p.getByRole("list", { name: list })).getByRole("link", { name: `#${n}` }).getAttribute("href");
    expect(link("Feedback waiting", 12)).toBe("https://github.com/acme/foundry/issues/12");
    expect(link("Live runs", 13)).toBe("https://github.com/acme/foundry/issues/13");
    expect(within(p.getByRole("list", { name: "Live runs" })).getByRole("listitem").textContent).toContain("attempt 3");
    expect(link("Held up", 9)).toBe("https://github.com/acme/foundry/issues/9");
    expect(within(p.getByRole("list", { name: /Finished/ })).getByRole("link", { name: "#5" }).getAttribute("href")).toBe("https://github.com/acme/foundry/issues/5");
  });

  it("names the GitHub credential each project's newest pass used, or none", async () => {
    const cases: [string, Partial<FactoryStatus> | null, string][] = [
      ["app", { credential: { kind: "app", slug: "original-solutions-foundry", text: "app original-solutions-foundry" } }, "GitHub credential: app original-solutions-foundry"],
      ["login", { credential: { kind: "login", login: "tomkaczocha", text: "login tomkaczocha" } }, "GitHub credential: login tomkaczocha"],
      ["the daemon's words", { credential: { kind: "login", login: "tomkaczocha", text: "as the daemon says it" } }, "GitHub credential: as the daemon says it"],
      ["an app from a daemon that sends no words", { credential: { kind: "app", slug: "original-solutions-foundry" } }, "GitHub credential: app original-solutions-foundry"],
      ["a login from a daemon that sends no words", { credential: { kind: "login", login: "tomkaczocha" } }, "GitHub credential: login tomkaczocha"],
      ["null", { credential: null }, "GitHub credential: none"],
      ["absent (an older daemon)", {}, "GitHub credential: none"],
      ["no status", null, "GitHub credential: none"],
    ];
    for (const [name, extra, line] of cases) {
      const said = extra === null ? null : status(extra);
      const { project } = await show(overview({ status: said }), said ? { p1: said } : undefined);
      expect(within(project).getByText(line), name).toBeDefined();
      document.body.innerHTML = "";
    }
  });

  it("names no credential for a project whose factory is off", async () => {
    const { project } = await show(overview({ factory: { on: false, logins: [], login: "", paused: false, priority: "normal" }, status: null }));
    expect(within(project).queryByText(/GitHub credential/)).toBeNull();
  });

  it("shows an empty holding project: its lease and no lists", async () => {
    const { project } = await show(overview({ status: status() }), { p1: status() });
    expect(within(project).getByText(/Holds the lease at generation 7, on studio/)).toBeDefined();
    for (const name of ["Ready", "Feedback waiting", "Live runs", "Held up", "Finished"]) expect(within(project).queryByRole("list", { name })).toBeNull();
  });

  it("says a run's workspace is not here yet when no machine holds it", async () => {
    const live = status({ runs: [liveRun({ run: RUN, title: "t", step: "s", machine: OTHER, gate_retries_used: 0, minutes_used: 0, workspaces: ["gone"], sessions: [] })] });
    const { project } = await show(overview({ status: live }), { p1: live });
    expect(within(project).getByText("workspace not here yet")).toBeDefined();
  });

  describe("a held-up run's workspace", () => {
    const held = (workspaces?: string[]) => status({ held_up: [heldUp({ run: "acme__foundry__9__2", kind: "stuck", reason: "the gate failed", workspaces })] });
    const row = (project: HTMLElement) => within(within(project).getByRole("list", { name: "Held up" })).getByRole("listitem");

    it("links to a terminal of the newest workspace some machine holds, and opens its changes", async () => {
      const onChanges = vi.fn();
      const stuck = held(["w1", "gone"]);
      const { project } = await show(overview({ status: stuck }), { p1: stuck }, [], onChanges);
      const link = within(row(project)).getByRole("link", { name: "fac/12-1" });
      expect(link.getAttribute("href")).toMatch(/^\/terminals\/t[12]$/);
      fireEvent.click(within(row(project)).getByRole("button", { name: "Changes in fac/12-1" }));
      expect(onChanges).toHaveBeenCalledWith("w1");
    });

    it("says the workspace is not here, with no Changes button, when no machine holds it or the status names none", async () => {
      for (const workspaces of [["gone"], [], undefined]) {
        const stuck = held(workspaces);
        const { project } = await show(overview({ status: stuck }), { p1: stuck });
        expect(within(row(project)).getByText("workspace not here")).toBeDefined();
        expect(within(row(project)).queryByRole("button", { name: /^Changes/ })).toBeNull();
        cleanup();
      }
    });
  });

  it("links a run with no session of its own to the first terminal its workspace lists", async () => {
    const live = status({ runs: [liveRun({ run: RUN, title: "t", step: "s", machine: ME, gate_retries_used: 0, minutes_used: 0, workspaces: ["w1"], sessions: [] })] });
    const { project } = await show(overview({ status: live }), { p1: live });
    expect(within(project).getByRole("link", { name: "fac/12-1" }).getAttribute("href")).toBe("/terminals/t2");
  });

  it("names a run's workspace that has no terminal, without a link", async () => {
    const live = status({ runs: [liveRun({ run: RUN, title: "t", step: "s", machine: ME, gate_retries_used: 0, minutes_used: 0, workspaces: ["w0"], sessions: [] })] });
    const { project } = await show(overview({ status: live }), { p1: live });
    expect(within(project).getByText("fac/12-0")).toBeDefined();
    expect(within(project).queryByRole("link", { name: "fac/12-0" })).toBeNull();
  });

  it("shows an off factory, a project with no status, and each reason a holder is idle", async () => {
    const cases: [string, Parameters<typeof overview>[0], Record<string, FactoryStatus> | undefined, RegExp][] = [
      ["off", { factory: { on: false, logins: [], login: "", paused: false, priority: "normal" }, status: null }, undefined, /Factory off/],
      ["no status", { status: null }, undefined, /No status yet/],
      ["no token", { status: null }, { p1: status({ holds: false, generation: 0, not_holding: { kind: "no_token", login: "bot" } }) }, /Idle: this coordinator holds no token for bot/],
      ["held by", { status: null }, { p1: status({ holds: false, generation: 4, not_holding: { kind: "held_by", machine: OTHER, generation: 4 } }) }, /Idle here: laptop holds the lease at generation 4/],
      ["idle, no reason", { status: null }, { p1: status({ holds: false, not_holding: null }) }, /^Idle$/],
      ["idle, only text", { status: null }, { p1: status({ holds: false, not_holding: null, idle: "x" }) }, /Idle: x/],
      ["idle text", { status: null }, { p1: status({ idle: "the factory is paused" }) }, /Idle: the factory is paused/],
    ];
    for (const [name, entry, statuses, line] of cases) {
      const { project } = await show(overview(entry), statuses);
      expect(within(project).getByText(line), name).toBeDefined();
      document.body.innerHTML = "";
    }
  });

  describe("a factory idle item", () => {
    const quiet = {
      id: "factory_idle:p1",
      kind: "factory_idle",
      project: "p1",
      machine: OTHER,
      machine_name: "laptop",
      what: "The factory of foundry has had no word for 10 minutes from laptop, which holds its lease at generation 4",
      todo: "Check that the acting coordinator is on, speaks protocol 5 and can reach GitHub",
      terminal: null,
      issue_url: null,
      pr_url: null,
    };
    const heldBy = { p1: status({ holds: false, generation: 4, not_holding: { kind: "held_by", machine: OTHER, generation: 4 } }) };

    async function showWith(items: unknown[], entry: Parameters<typeof overview>[0], statuses?: Record<string, FactoryStatus>) {
      const calls = mockFetch(json(200, overview(entry)));
      const inner = globalThis.fetch;
      vi.stubGlobal("fetch", (url: string, init?: RequestInit) => (url === "/api/attention" ? Promise.resolve(json(200, { items })) : inner(url, init)));
      await renderApp(<FactoryView statuses={statuses} settings={shared} machines={machines} onChanges={() => {}} records={[]} synced={false} />);
      return { calls, project: await screen.findByRole("region", { name: "foundry" }) };
    }

    it("shows what happened and what to do on its project, beside a lease holder that has gone quiet", async () => {
      const { project } = await showWith([quiet], { status: null }, heldBy);
      expect(within(project).getByText(/Idle here: laptop holds the lease at generation 4/)).toBeDefined();
      expect(await within(project).findByText(quiet.what)).toBeDefined();
      expect(within(project).getByText(quiet.todo)).toBeDefined();
    });

    it("shows nothing of another project's item, or of another kind", async () => {
      const other = { ...quiet, id: "factory_idle:p2", project: "p2", what: "The factory of docs has had no word" };
      const offline = { ...quiet, id: "machine_offline:" + OTHER, kind: "machine_offline", what: "laptop has not been heard from for 15 seconds" };
      const { project } = await showWith([other, offline], { status: null }, heldBy);
      await waitFor(() => expect(within(project).getByText(/Idle here/)).toBeDefined());
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(within(project).queryByText(other.what)).toBeNull();
      expect(within(project).queryByText(offline.what)).toBeNull();
      expect(within(project).queryByText(quiet.todo)).toBeNull();
    });

    it("places the item by its project field, not by the form of its id", async () => {
      const named = { ...quiet, id: "idle-of-a-project", project: "p1" };
      const elsewhere = { ...quiet, id: "factory_idle:p1", project: "p2", what: "The factory of docs has had no word" };
      const { project } = await showWith([named, elsewhere], { status: null }, heldBy);
      expect(await within(project).findByText(named.what)).toBeDefined();
      expect(within(project).queryByText(elsewhere.what)).toBeNull();
    });

    it("shows nothing on a project whose factory is off", async () => {
      const { project } = await showWith([quiet], { factory: { on: false, logins: [], login: "", paused: false, priority: "normal" }, status: null });
      await waitFor(() => expect(within(project).getByText("Factory off")).toBeDefined());
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(within(project).queryByText(quiet.what)).toBeNull();
    });

    it("keeps the command in its todo as code", async () => {
      const noToken = { ...quiet, what: "The factory of foundry is idle: studio, the acting coordinator, holds no token for the GitHub login bot", todo: "Run `foundryd secret set github:bot` on studio" };
      const { project } = await showWith([noToken], { status: null }, { p1: status({ holds: false, generation: 0, not_holding: { kind: "no_token", login: "bot" } }) });
      expect((await within(project).findByText("foundryd secret set github:bot")).tagName).toBe("CODE");
    });
  });

  it("says a needs-info run waits without the stuck workspace sentence", async () => {
    const waiting = status({ held_up: [heldUp({ run: "acme__foundry__9__2", kind: "needs_info", reason: "which database?" })] });
    const { project } = await show(overview({ status: waiting }), { p1: waiting });
    const held = within(within(project).getByRole("list", { name: "Held up" })).getByRole("listitem");
    expect(held.textContent).toContain("needs info");
    expect(held.textContent).toContain("which database?");
    expect(held.textContent).not.toContain("uncommitted work");
  });

  it("shows no lists for an off project, whatever status the socket holds", async () => {
    const { project } = await show(overview({ factory: { on: false, logins: [], login: "", paused: false, priority: "normal" }, status: null }), { p1: holding });
    expect(within(project).getByText("Factory off")).toBeDefined();
    expect(within(project).queryByRole("list", { name: "Ready" })).toBeNull();
  });

  it("shows the alert when the overview is refused", async () => {
    mockFetch(json(500, { error: "the store cannot be read" }));
    await renderApp(<FactoryView statuses={undefined} settings={shared} machines={machines} onChanges={() => {}} records={[]} synced={false} />);
    expect((await screen.findByRole("alert")).textContent).toContain("the store cannot be read");
  });

  it("says what could not be read, not only the daemon's or the browser's bare words", async () => {
    mockFetch(json(500, { error: "disk full" }));
    await renderApp(<FactoryView statuses={undefined} settings={shared} machines={machines} onChanges={() => {}} records={[]} synced={false} />);
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the factory: disk full.");
  });

  describe("the socket's status and the overview's", () => {
    const at = (generation: number, extra: Partial<FactoryStatus> = {}) => status({ generation, ...extra });

    it("does not name the writer when the socket's generation differs from the overview's", async () => {
      const { project } = await show(overview({ status: at(7) }), { p1: at(8) });
      expect(within(project).getByText(/Holds the lease at generation 8/)).toBeDefined();
      expect(within(project).queryByText(/on studio/)).toBeNull();
    });

    it("names the writer when both are at the same generation", async () => {
      const { project } = await show(overview({ status: at(7) }), { p1: at(7) });
      expect(within(project).getByText(/Holds the lease at generation 7, on studio/)).toBeDefined();
    });

    it("does not name the writer when the overview's status does not hold but the socket's does", async () => {
      const away = at(7, { holds: false, not_holding: { kind: "held_by", machine: ME, generation: 7 } });
      const { project } = await show(overview({ status: away, writer: OTHER }), { p1: at(7) });
      expect(within(project).getByText(/Holds the lease at generation 7/)).toBeDefined();
      expect(within(project).queryByText(/on laptop/)).toBeNull();
    });

    it("shows the socket's content over the overview's", async () => {
      const socket = at(7, { ready: [waitingIssue({ issue: 77, title: "From the socket", reason: "fresh" })] });
      const { project } = await show(overview({ status: at(7, { ready: [waitingIssue({ issue: 1, title: "From the overview", reason: "old" })] }) }), { p1: socket });
      expect(within(project).getByText(/From the socket/)).toBeDefined();
      expect(within(project).queryByText(/From the overview/)).toBeNull();
    });
  });

  describe("reading the overview again", () => {
    type Props = { statuses?: Record<string, FactoryStatus>; seq: number };
    let set: (props: Props) => void = () => {};
    function Harness() {
      const [props, setProps] = useState<Props>({ seq: 1 });
      set = setProps;
      const withSeq: SharedSettings = { ...shared, seq: props.seq };
      return <FactoryView statuses={props.statuses} settings={withSeq} machines={machines} onChanges={() => {}} records={[]} synced={false} />;
    }
    const reads = (calls: { url: string; method: string }[]) => calls.filter((c) => c.url === "/api/factory" && c.method === "GET").length;
    const believed = (extra: Partial<FactoryStatus> = {}) => status({ pass: 3, generation: 7, ...extra });

    async function start() {
      const calls = mockFetch(json(200, overview({ status: believed() })), json(200, overview({ status: believed({ generation: 8 }) })), json(200, overview()));
      await renderApp(<Harness />);
      await screen.findByRole("region", { name: "foundry" });
      return calls;
    }

    it("reads it again when the settings' seq changes", async () => {
      const calls = await start();
      expect(reads(calls)).toBe(1);
      act(() => set({ seq: 2 }));
      await waitFor(() => expect(reads(calls)).toBe(2));
    });

    it("does not read it again for the same statuses and seq, whatever else is new", async () => {
      const same = { p1: believed() };
      const calls = mockFetch(json(200, overview({ status: believed() })), json(200, overview()));
      let bump = () => {};
      function Quiet() {
        const [, setN] = useState(0);
        bump = () => setN((x) => x + 1);
        return <FactoryView statuses={same} settings={{ ...shared, seq: 1 }} machines={[...machines]} onChanges={() => {}} records={[]} synced={false} />;
      }
      await renderApp(<Quiet />);
      await screen.findByRole("region", { name: "foundry" });
      act(() => bump());
      await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
      expect(reads(calls)).toBe(1);
    });

    it("reads it again for any new status from the socket", async () => {
      const calls = await start();
      act(() => set({ seq: 1, statuses: { p1: believed({ pass: 4 }) } }));
      await waitFor(() => expect(reads(calls)).toBe(2));
    });

    it("after a failed read, the next status reads it again and the view shows the project", async () => {
      const calls = mockFetch(json(500, { error: "the store cannot be read" }), json(200, overview()));
      await renderApp(<Harness />);
      await screen.findByRole("alert");
      act(() => set({ seq: 1, statuses: { p1: believed() } }));
      expect(await screen.findByRole("region", { name: "foundry" })).toBeDefined();
      expect(reads(calls)).toBe(2);
    });

    it("reads it again when the statuses are reset, and a project with none believed says so", async () => {
      const calls = mockFetch(json(200, overview({ status: believed() })), json(200, overview({ status: null })));
      await renderApp(<Harness />);
      await screen.findByRole("region", { name: "foundry" });
      act(() => set({ seq: 1, statuses: {} }));
      await waitFor(() => expect(reads(calls)).toBe(2));
      expect(await screen.findByText("No status yet")).toBeDefined();
    });
  });

  it("shows an empty state for a fleet with no projects, that says to add one in Settings → Projects", async () => {
    mockFetch(json(200, { settings: fleetSettings, projects: [] }));
    await renderApp(<FactoryView statuses={undefined} settings={shared} machines={machines} onChanges={() => {}} records={[]} synced={false} />);
    const empty = await screen.findByText(/No projects yet\. Add one in/);
    expect(empty.textContent).toBe("No projects yet. Add one in Settings → Projects, then turn its factory on there.");
    expect(within(empty).getByRole("link", { name: "Settings → Projects" }).getAttribute("href")).toBe("/settings/projects");
  });

  it("gives each project a link to its block in Settings → Projects in place of its controls, whether its factory is on or off", async () => {
    const { project } = await show(overview({ factory: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" } }), { p1: holding });
    expect(within(project).getByRole("link", { name: "Factory settings for foundry" }).getAttribute("href")).toBe("/settings/projects#project-p1");
    expect(within(project).getByText("Claims paused")).toBeDefined();
    expect(within(project).queryByRole("switch")).toBeNull();
    expect(within(project).queryByRole("textbox")).toBeNull();
    expect(within(project).queryByRole("checkbox")).toBeNull();
    expect(within(project).queryByLabelText(/GitHub login/)).toBeNull();
    document.body.innerHTML = "";
    const off = await show(overview({ factory: { on: false, logins: [], login: "", paused: false, priority: "normal" }, status: null }));
    expect(within(off.project).getByRole("link", { name: "Factory settings for foundry" })).toBeDefined();
    expect(within(off.project).getByText("Factory off")).toBeDefined();
  });

  describe("the line", () => {
    const off: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };
    const stations = (name: string) => within(screen.getByRole("list", { name })).getAllByRole("listitem").map((li) => li.textContent);

    it("heads the view with what every project that is on has at each station, and each project with its own", async () => {
      const { project } = await show(overview(), { p1: holding });
      expect(stations("The line")).toEqual(["2 Ready", "1 Building", "0 In review", "1 Held up", "25 Finished"]);
      expect(screen.getByText("across 1 project")).toBeDefined();
      expect(within(project).getByRole("list", { name: "Line for foundry" })).toBeDefined();
    });

    it("shows the empty line and tells what the factory does and how to start it when no project has it on, with a link to its settings in the project", async () => {
      const { calls, project } = await show(overview({ factory: off, status: null }), { p1: holding });
      expect(stations("The line")).toEqual(["0 Ready", "0 Building", "0 In review", "0 Held up", "0 Finished"]);
      expect(screen.getByText(/builds the GitHub issues labelled/)).toBeDefined();
      expect(screen.getByText(/builds the GitHub issues labelled/).textContent).toContain("needs a GitHub token for the project's login");
      expect(screen.getByRole("link", { name: "Settings → Machines" }).getAttribute("href")).toBe("/settings/machines");
      expect(screen.queryByText(/^across/)).toBeNull();
      expect(within(project).queryByRole("list", { name: "Line for foundry" })).toBeNull();
      expect(within(project).getByText("Factory off")).toBeDefined();
      expect(within(project).queryByRole("switch")).toBeNull();
      expect(within(project).getByRole("link", { name: "Factory settings for foundry" }).getAttribute("href")).toBe("/settings/projects#project-p1");
      expect(calls.filter((c) => c.method === "POST")).toHaveLength(0);
    });

    it("counts and lists a run whose pull request is open in review, not building", async () => {
      const open = liveRun({ run: "acme__foundry__14__1", title: "Waits on review", step: "pr-open", machine: ME, gate_retries_used: 0, minutes_used: 40, workspaces: [], sessions: [] });
      const some = status({ runs: [...holding.runs, open] });
      const { project } = await show(overview({ status: some }), { p1: some });
      expect(stations("The line")).toEqual(["0 Ready", "1 Building", "1 In review", "0 Held up", "0 Finished"]);
      const building = within(within(project).getByRole("group", { name: "Building" })).getAllByRole("listitem");
      expect(building.map((li) => li.textContent).join()).not.toContain("Waits on review");
      const review = within(within(project).getByRole("group", { name: "In review" })).getAllByRole("listitem");
      expect(review).toHaveLength(1);
      expect(review[0].textContent).toContain("Waits on review");
    });

    it("lays a project's lists out as the line's stations, saying which stand empty", async () => {
      const some = status({ ready: holding.ready });
      const { project } = await show(overview({ status: some }), { p1: some });
      const columns = within(project).getAllByRole("group").map((g) => g.getAttribute("aria-label"));
      expect(columns).toEqual(["Ready", "Building", "In review", "Held up", "Finished"]);
      expect(within(within(project).getByRole("group", { name: "Ready" })).getByRole("list", { name: "Ready" })).toBeDefined();
      expect(within(project).getByText("Nothing building")).toBeDefined();
      expect(within(project).getByText("Nothing in review")).toBeDefined();
      expect(within(project).getByText("Nothing held up")).toBeDefined();
      expect(within(project).getByText("Nothing finished yet")).toBeDefined();
    });

    it("holds the settings as one line that links to Settings → Factory, with no form", async () => {
      await show(overview(), { p1: holding });
      expect(screen.queryByRole("form", { name: "Factory settings" })).toBeNull();
      expect(screen.getByText("opus · high effort · 2 runs at once · 3 gates at once · looks every 30s · feedback every 300s")).toBeDefined();
      const link = screen.getByRole("link", { name: "Factory settings" });
      expect(link.getAttribute("href")).toBe("/settings/factory");
      expect(screen.queryByText(/Settings for every project/)).toBeNull();
    });

    it("says when claims are paused, for every project or for one", async () => {
      const paused = { ...overview(), settings: { ...fleetSettings, paused: true } };
      await show(paused, { p1: holding });
      expect(screen.getByText("Claims are paused for every project")).toBeDefined();
      document.body.innerHTML = "";
      const { project } = await show(overview({ factory: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" } }), { p1: holding });
      expect(screen.queryByText("Claims are paused for every project")).toBeNull();
      expect(within(project).getByText("Claims paused")).toBeDefined();
    });
  });

  describe("the pool line", () => {
    const at905 = "2026-12-06T03:35:00Z";
    beforeEach(() => vi.stubEnv("TZ", "Asia/Kolkata"));
    afterEach(() => vi.unstubAllEnvs());
    const withPool = (pool: PoolLine | undefined, mode?: PoolMode) => {
      const said = status({ ready: holding.ready, pool });
      const over = overview({ status: said });
      return { over: { ...over, settings: mode === undefined ? fleetSettings : { ...fleetSettings, pool: mode } }, said };
    };
    const lineIn = async (pool: PoolLine | undefined, mode?: PoolMode) => {
      const { over, said } = withPool(pool, mode);
      const { project } = await show(over, { p1: said });
      return { project, line: within(project).queryByText(/^Model pool:/) };
    };

    it.each<[string, PoolLine, PoolMode, string]>([
      ["free under defer_bulk", { state: "free" }, "defer_bulk", "Model pool: free"],
      ["spent with a horizon under defer_bulk", { state: "spent", horizon: at905 }, "defer_bulk", "Model pool: spent · capacity expected around 09:05 · issues without priority:high wait"],
      ["spent with no horizon under defer_bulk", { state: "spent" }, "defer_bulk", "Model pool: spent · capacity time unknown · issues without priority:high wait"],
      ["no accounts under defer_bulk", { state: "no_accounts" }, "defer_bulk", "Model pool: no enabled accounts · issues without priority:high wait"],
      ["unknown under defer_bulk", { state: "unknown", reason: "the gateway's last reading is 95 seconds old" }, "defer_bulk", "Model pool: unknown (the gateway's last reading is 95 seconds old) · claims as usual"],
      ["free under ignore", { state: "free" }, "ignore", "Model pool: free · not held back (Settings → Factory)"],
      ["spent with a horizon under ignore", { state: "spent", horizon: at905 }, "ignore", "Model pool: spent · capacity expected around 09:05 · not held back (Settings → Factory)"],
      ["spent with no horizon under ignore", { state: "spent" }, "ignore", "Model pool: spent · capacity time unknown · not held back (Settings → Factory)"],
      ["no accounts under ignore", { state: "no_accounts" }, "ignore", "Model pool: no enabled accounts · not held back (Settings → Factory)"],
      ["unknown under ignore", { state: "unknown", reason: "the gateway does not answer" }, "ignore", "Model pool: unknown (the gateway does not answer) · not held back (Settings → Factory)"],
    ])("reads %s as one line", async (_, pool, mode, words) => {
      const { line } = await lineIn(pool, mode);
      expect(line?.textContent).toBe(words);
    });

    it("reads settings that name no pool, as a daemon sends them under ignore, as ignore", async () => {
      const { line } = await lineIn({ state: "spent" });
      expect(line?.textContent).toBe("Model pool: spent · capacity time unknown · not held back (Settings → Factory)");
    });

    it("says the capacity time is unknown when the horizon cannot be read as a time", async () => {
      const { line } = await lineIn({ state: "spent", horizon: "soon" }, "defer_bulk");
      expect(line?.textContent).toBe("Model pool: spent · capacity time unknown · issues without priority:high wait");
    });

    it("reads a state it does not know as unknown", async () => {
      const { line } = await lineIn({ state: "overflowing" as PoolLine["state"] }, "defer_bulk");
      expect(line?.textContent).toBe("Model pool: unknown · claims as usual");
    });

    it("sits above the ready queue, as a status and not an alert", async () => {
      const { project, line } = await lineIn({ state: "spent" }, "defer_bulk");
      const ready = within(project).getByRole("list", { name: "Ready" });
      expect(line!.compareDocumentPosition(ready) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(line!.closest("[role='alert']")).toBeNull();
      expect(within(project).queryByRole("alert")).toBeNull();
    });

    it("shows while the project has nothing to list", async () => {
      const said = status({ pool: { state: "free" } });
      const { project } = await show({ ...overview({ status: said }), settings: { ...fleetSettings, pool: "defer_bulk" } }, { p1: said });
      expect(within(project).getByText("Model pool: free")).toBeDefined();
    });

    it("shows no line when the status has no pool", async () => {
      const { project, line } = await lineIn(undefined, "defer_bulk");
      expect(line).toBeNull();
      expect(within(project).queryByText(/Model pool/)).toBeNull();
    });
  });

  describe("Stop", () => {
    const live = status({ runs: holding.runs });
    const stops = (calls: { url: string; method: string }[]) => calls.filter((c) => c.method === "POST");

    it("asks before it sends, and sends once only when confirmed", async () => {
      const { calls, project } = await show(overview({ status: live }), { p1: live }, [json(200, { stopped: true, already: false, message: "Stop recorded for #12." })]);
      fireEvent.click(within(project).getByRole("button", { name: "Stop #12" }));
      expect(within(project).getByText(/Stop run #12\?/)).toBeDefined();
      expect(stops(calls)).toHaveLength(0);

      fireEvent.click(within(project).getByRole("button", { name: "Cancel" }));
      expect(stops(calls)).toHaveLength(0);
      expect(within(project).queryByText(/Stop run #12\?/)).toBeNull();

      fireEvent.click(within(project).getByRole("button", { name: "Stop #12" }));
      fireEvent.click(within(project).getByRole("button", { name: "Stop the run" }));
      await waitFor(() => expect(stops(calls)).toHaveLength(1));
      expect(stops(calls)[0]).toMatchObject({ url: `/api/factory/runs/${encodeURIComponent(RUN)}/stop`, method: "POST" });
      expect(await within(project).findByText("Stop recorded for #12.")).toBeDefined();
    });

    it("sends once when Stop the run is pressed twice before the answer", async () => {
      let answer: (r: Response) => void = () => {};
      const later = new Promise<Response>((resolve) => (answer = resolve));
      const { calls, project } = await show(overview({ status: live }), { p1: live }, [later as unknown as Response]);
      fireEvent.click(within(project).getByRole("button", { name: "Stop #12" }));
      const confirm = within(project).getByRole("button", { name: "Stop the run" });
      fireEvent.click(confirm);
      await waitFor(() => expect(stops(calls)).toHaveLength(1));
      fireEvent.click(confirm);
      await act(async () => answer(json(200, { stopped: true, already: false, message: "Stop recorded for #12." })));
      expect(await within(project).findByText("Stop recorded for #12.")).toBeDefined();
      expect(stops(calls)).toHaveLength(1);
    });

    it("says the stop was recorded, never the daemon's placeholder, when its answer says it is unreadable", async () => {
      const { project } = await show(overview({ status: live }), { p1: live }, [json(200, { stopped: true, already: false, message: "•••", unreadable: true })]);
      fireEvent.click(within(project).getByRole("button", { name: "Stop #12" }));
      fireEvent.click(within(project).getByRole("button", { name: "Stop the run" }));
      expect(await within(project).findByText("Stop recorded.")).toBeDefined();
      expect(within(project).queryByText("•••")).toBeNull();
    });

    it("shows the message of an answer that says it is readable, even one that spells the old placeholder", async () => {
      const { project } = await show(overview({ status: live }), { p1: live }, [json(200, { stopped: true, already: false, message: HIDDEN_BEFORE_FLAG, unreadable: false })]);
      fireEvent.click(within(project).getByRole("button", { name: "Stop #12" }));
      fireEvent.click(within(project).getByRole("button", { name: "Stop the run" }));
      expect(await within(project).findByText(HIDDEN_BEFORE_FLAG)).toBeDefined();
    });

    it("shows the daemon's refusal", async () => {
      const { project } = await show(overview({ status: live }), { p1: live }, [json(409, { error: "this machine does not hold the lease" })]);
      fireEvent.click(within(project).getByRole("button", { name: "Stop #12" }));
      fireEvent.click(within(project).getByRole("button", { name: "Stop the run" }));
      expect((await within(project).findByRole("alert")).textContent).toContain("this machine does not hold the lease");
    });
  });

  describe("a Vims run", () => {
    const onVims: SharedSettings = { ...shared, project_host: { p1: { kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "t", gate_template: "g" } } };
    const off: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };
    const vimsRun = (host: Partial<NonNullable<FactoryStatus["runs"][number]["host"]>> = {}): FactoryStatus =>
      status({
        runs: [{ ...holding.runs[0], workspaces: [], sessions: [], host: { kind: "vims", workspace: "vims-ws-12", unreachable: false, waits_on: "the gate", ...host } }],
      });
    const showVims = (s: FactoryStatus, extra: Response[] = []) => show(overview({ status: s, factory: off }), { p1: s }, extra, () => {}, onVims);

    it("shows Vims and its workspace name in place of the machine and the workspace link, with what it waits on", async () => {
      const { project } = await showVims(vimsRun());
      const live = within(within(project).getByRole("list", { name: "Live runs" })).getByRole("listitem");
      expect(live.textContent).toContain("Vims");
      expect(live.textContent).toContain("vims-ws-12");
      expect(live.textContent).toContain("vims shell vims-ws-12");
      expect(live.textContent).toContain("waits on the gate");
      expect(live.textContent).not.toContain("studio");
      expect(live.textContent).not.toContain("workspace not here yet");
      expect(within(live).queryByRole("link", { name: "vims-ws-12" })).toBeNull();
      expect(within(live).queryByRole("link", { name: "fac/12-1" })).toBeNull();
      expect(within(live).getByRole("button", { name: "Stop #12" })).toBeDefined();
    });

    it("says nothing of waiting when it waits on nothing, and says when Vims cannot be reached", async () => {
      const { project } = await showVims(vimsRun({ waits_on: undefined }));
      const live = within(within(project).getByRole("list", { name: "Live runs" })).getByRole("listitem");
      expect(live.textContent).not.toContain("waits on");
      expect(live.textContent).not.toContain("cannot be reached");
      cleanup();
      const again = await showVims(vimsRun({ unreachable: true }));
      expect(within(again.project).getByText("Vims cannot be reached")).toBeDefined();
    });

    it("lists the workspaces still to be removed under the project", async () => {
      const s = status({ to_remove: [{ kind: "vims", run: RUN, name: "vims-ws-old" }, { kind: "vims", run: "acme__foundry__13__1", name: "vims-ws-older" }] });
      const { project } = await showVims(s);
      const list = within(project).getByRole("list", { name: "Workspaces still to be removed" });
      expect(within(list).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["vims-ws-old", "vims-ws-older"]);
    });

    it("shows no such list while none is to be removed", async () => {
      const { project } = await showVims(vimsRun());
      expect(within(project).queryByRole("list", { name: "Workspaces still to be removed" })).toBeNull();
    });

    it("shows Stop pending in place of Stop once the stop is accepted, until the run leaves the list", async () => {
      const s = vimsRun();
      const { project } = await showVims(s, [json(200, { stopped: true, already: false, message: "Stop recorded for #12." })]);
      fireEvent.click(within(project).getByRole("button", { name: "Stop #12" }));
      fireEvent.click(within(project).getByRole("button", { name: "Stop the run" }));
      expect(await within(project).findByText("Stop pending")).toBeDefined();
      expect(within(project).queryByRole("button", { name: "Stop #12" })).toBeNull();
      expect(within(project).queryByRole("button", { name: "Stop the run" })).toBeNull();
    });

    it("shows Stop pending for a fleet run too once the stop is accepted", async () => {
      const live = status({ runs: holding.runs });
      const { project } = await show(overview({ status: live }), { p1: live }, [json(200, { stopped: true, already: false, message: "Stop recorded for #12." })]);
      fireEvent.click(within(project).getByRole("button", { name: "Stop #12" }));
      fireEvent.click(within(project).getByRole("button", { name: "Stop the run" }));
      expect(await within(project).findByText("Stop pending")).toBeDefined();
      expect(within(project).queryByRole("button", { name: "Stop #12" })).toBeNull();
    });

    it("shows Stop again for a fleet run once the stop was refused", async () => {
      const live = status({ runs: holding.runs });
      const { project } = await show(overview({ status: live }), { p1: live }, [json(409, { error: "this machine does not hold the lease" })]);
      fireEvent.click(within(project).getByRole("button", { name: "Stop #12" }));
      fireEvent.click(within(project).getByRole("button", { name: "Stop the run" }));
      await within(project).findByRole("alert");
      expect(within(project).queryByText("Stop pending")).toBeNull();
      expect(within(project).getByRole("button", { name: "Stop #12" })).toBeDefined();
    });

    it("shows Vims's pause when only the Vims switch is on, and puts the project on the line", async () => {
      const paused: SharedSettings = { ...shared, project_host: { p1: { ...onVims.project_host!.p1, paused: true } } };
      const s = vimsRun();
      const { project } = await show(overview({ status: s, factory: off }), { p1: s }, [], () => {}, paused);
      expect(within(project).getByText("Claims paused")).toBeDefined();
      expect(within(project).getByRole("list", { name: "Line for foundry" })).toBeDefined();
      expect(screen.getByText("across 1 project")).toBeDefined();
    });

    it("shows the fleet's pause, not Vims's, when both switches are on", async () => {
      const vimsPaused: SharedSettings = { ...shared, project_host: { p1: { ...onVims.project_host!.p1, paused: true } } };
      const fleetOn: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" };
      const s = vimsRun();
      const { project } = await show(overview({ status: s, factory: fleetOn }), { p1: s }, [], () => {}, vimsPaused);
      expect(within(project).queryByText("Claims paused")).toBeNull();
      cleanup();
      const fleetPaused = await show(overview({ status: s, factory: { ...fleetOn, paused: true } }), { p1: s }, [], () => {}, onVims);
      expect(within(fleetPaused.project).getByText("Claims paused")).toBeDefined();
    });

    it("lists the workspaces still to be removed with both switches off", async () => {
      const s = status({ to_remove: [{ kind: "vims", run: RUN, name: "vims-ws-old" }] });
      const { project } = await show(overview({ status: s, factory: off }), { p1: s });
      const list = within(project).getByRole("list", { name: "Workspaces still to be removed" });
      expect(within(list).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["vims-ws-old"]);
    });
  });

  describe("Slots", () => {
    const held = (n: number, extra: Partial<FactoryStatus["runs"][number]> = {}): FactoryStatus["runs"][number] => ({
      run: `acme__foundry__${n}__1`,
      title: `Run ${n}`,
      step: "building",
      machine: ME,
      gate_retries_used: 0,
      minutes_used: 7,
      workspaces: [],
      sessions: [`slot-s${n}`],
      holds_slot: true,
      holds_gate: false,
      relaunching: false,
      ...extra,
    });
    const alive = (n: number): AnyRecord => session(ME, `slot-s${n}`, "w1", "t2", "working");
    const dead = (n: number): AnyRecord => session(ME, `slot-s${n}`, "w1", "t2", "failed");
    const stops = (calls: { url: string; method: string }[]) => calls.filter((c) => c.method === "POST");

    async function showSlots(runs: FactoryStatus["runs"], records: AnyRecord[], extra: Response[] = [], synced = true, given: SharedSettings = shared) {
      const s = status({ runs });
      const calls = mockFetch(json(200, overview({ status: s })), ...extra);
      await renderApp(<FactoryView statuses={{ p1: s }} settings={given} machines={machines} onChanges={() => {}} records={records} synced={synced} />);
      await screen.findByRole("region", { name: "foundry" });
      return { calls, slots: screen.getByRole("region", { name: "Slots" }) };
    }

    it("counts the run and gate slots taken against the fleet's limits", async () => {
      await showSlots([held(1), held(2, { holds_slot: false, holds_gate: true }), held(3, { holds_slot: false })], [alive(1), alive(2), alive(3)]);
      const counts = screen.getByTestId("slot-counts");
      expect(counts.textContent).toBe("Run slots 1 of 2 \u00b7 Gate slots 1 of 3");
      expect(screen.getByTestId("run-slots").className).not.toContain("text-amber-300");
      cleanup();
      await showSlots([held(1), held(2)], [alive(1), alive(2)]);
      expect(screen.getByTestId("slot-counts").textContent).toBe("Run slots 2 of 2 \u00b7 Gate slots 0 of 3");
      expect(screen.getByTestId("run-slots").className).toContain("text-amber-300");
    });

    it("lists each holder with its project, issue, step, machine, minutes and newest session, marking the dead one", async () => {
      const { slots } = await showSlots([held(1), held(2)], [dead(1), alive(2)]);
      const [first, second] = within(slots).getAllByRole("listitem");
      for (const text of ["foundry", "#1", "Run 1", "building", "studio", "7 min", "session failed", "dead"]) expect(first.textContent).toContain(text);
      expect(second.textContent).toContain("session working");
      expect(second.textContent).not.toContain("dead");
    });

    it("says a listed session has no record when the page is synced, and marks it dead", async () => {
      const { slots } = await showSlots([held(1)], []);
      const [row] = within(slots).getAllByRole("listitem");
      expect(row.textContent).toContain("no session record");
      expect(row.textContent).toContain("dead");
    });

    it("does not mark a run dead for a missing record before the page is synced", async () => {
      const { slots } = await showSlots([held(1)], [], [], false);
      expect(within(slots).getAllByRole("listitem")[0].textContent).not.toContain("dead");
      expect(within(slots).queryByRole("button", { name: /dead run/ })).toBeNull();
    });

    it("reads No slots held when no run holds a slot", async () => {
      const { slots } = await showSlots([held(1, { holds_slot: false })], [alive(1)]);
      expect(within(slots).getByText("No slots held")).toBeDefined();
      expect(within(slots).queryAllByRole("listitem")).toHaveLength(0);
    });

    it("stops each dead building run in turn after one question, and no other run", async () => {
      const runs = [held(1), held(2), held(3, { step: "triage" }), held(4), held(5, { relaunching: true })];
      const records = [dead(1), dead(2), dead(3), alive(4), dead(5)];
      const answer = (n: number) => json(200, { stopped: true, already: false, message: `Stop recorded for #${n}.` });
      let release: (r: Response) => void = () => {};
      const first = new Promise<Response>((resolve) => (release = resolve));
      const { calls, slots } = await showSlots(runs, records, [first as unknown as Response, json(404, { error: "no such run" }), answer(2)]);
      expect(within(slots).getAllByRole("button", { name: /^Stop #/ }).map((b) => b.getAttribute("aria-label"))).toEqual(["Stop #1", "Stop #2", "Stop #4", "Stop #5"]);
      fireEvent.click(within(slots).getByRole("button", { name: "Stop 2 dead runs" }));
      expect(stops(calls)).toHaveLength(0);
      fireEvent.click(within(slots).getByRole("button", { name: "Stop the dead runs" }));
      await waitFor(() => expect(stops(calls)).toHaveLength(1));
      await act(async () => {
        await new Promise((r) => setTimeout(r, 20));
      });
      expect(stops(calls)).toHaveLength(1);
      release(answer(1));
      await waitFor(() => expect(stops(calls)).toHaveLength(2));
      expect(stops(calls).map((c) => c.url)).toEqual(["acme__foundry__1__1", "acme__foundry__2__1"].map((r) => `/api/factory/runs/${encodeURIComponent(r)}/stop`));
      expect(await within(slots).findByText("foundry #1: Stop recorded for #1.")).toBeDefined();
      expect(within(slots).getByRole("alert").textContent).toBe("foundry #2: no such run");
    });

    it("names a holder by the parts the daemon sent, though its id does not parse, in its row, its Stop and the dead-run answers", async () => {
      const opaque = held(13, { run: "opaque-13", parts: { owner: "acme", repo: "foundry", issue: 13, attempt: 1 } });
      const { slots } = await showSlots([opaque], [dead(13)], [json(200, { stopped: true, already: false, message: "Stop recorded." })]);
      const [row] = within(slots).getAllByRole("listitem");
      expect(row.textContent).toContain("#13");
      expect(row.textContent).not.toContain("opaque-13");
      expect(within(row).getByRole("link", { name: /#13/ }).getAttribute("href")).toBe("https://github.com/acme/foundry/issues/13");
      expect(within(row).getByRole("button", { name: "Stop #13" })).toBeDefined();
      fireEvent.click(within(slots).getByRole("button", { name: "Stop 1 dead run" }));
      fireEvent.click(within(slots).getByRole("button", { name: "Stop the dead runs" }));
      expect(await within(slots).findByText("foundry #13: Stop recorded.")).toBeDefined();
    });

    it("does not offer to stop, or mark dead, a run the factory is relaunching", async () => {
      const { slots, calls } = await showSlots([held(1, { relaunching: true })], [dead(1)]);
      const [row] = within(slots).getAllByRole("listitem");
      expect(row.textContent).toContain("relaunching");
      expect(row.textContent).not.toContain("dead");
      expect(within(slots).queryByRole("button", { name: /dead run/ })).toBeNull();
      expect(stops(calls)).toHaveLength(0);
    });

    it("does not mark a run dead for a missing record when the project builds on a host", async () => {
      const onVims: SharedSettings = { ...shared, project_host: { p1: { kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "t", gate_template: "g" } } };
      const { slots } = await showSlots([held(1)], [], [], true, onVims);
      expect(within(slots).getAllByRole("listitem")[0].textContent).not.toContain("dead");
    });

    it("tells two projects' answers for the same issue number apart", async () => {
      const a = status({ runs: [held(1)] });
      const b = status({ runs: [{ ...held(1), run: "acme__bar__1__1" }] });
      const two = { ...overview({ status: a }), projects: [overview({ status: a }).projects[0], { ...overview({ status: b }).projects[0], id: "p2", name: "bar" }] };
      mockFetch(json(200, two), json(200, { stopped: true, already: false, message: "Stopped." }), json(200, { stopped: true, already: false, message: "Stopped too." }));
      await renderApp(<FactoryView statuses={{ p1: a, p2: b }} settings={shared} machines={machines} onChanges={() => {}} records={[session(ME, "slot-s1", "w1", "t2", "failed")]} synced />);
      const slots = await screen.findByRole("region", { name: "Slots" });
      fireEvent.click(within(slots).getByRole("button", { name: "Stop 2 dead runs" }));
      fireEvent.click(within(slots).getByRole("button", { name: "Stop the dead runs" }));
      const answers = within(await within(slots).findByRole("list", { name: "Stop answers" }));
      await waitFor(() => expect(answers.getAllByRole("listitem")).toHaveLength(2));
      expect(answers.getAllByRole("listitem").map((li) => li.textContent)).toEqual(["foundry #1: Stopped.", "bar #1: Stopped too."]);
    });

    it("keeps the answers once the stopped runs have left the list", async () => {
      type Props = { statuses: Record<string, FactoryStatus>; records: AnyRecord[] };
      let set: (props: Props) => void = () => {};
      const s = status({ runs: [held(1)] });
      function Harness() {
        const [props, setProps] = useState<Props>({ statuses: { p1: s }, records: [dead(1)] });
        set = setProps;
        return <FactoryView statuses={props.statuses} settings={shared} machines={machines} onChanges={() => {}} records={props.records} synced />;
      }
      mockFetch(json(200, overview({ status: s })), json(200, { stopped: true, already: false, message: "Stop recorded for #1." }), json(200, overview({ status: status() })));
      await renderApp(<Harness />);
      const slots = await screen.findByRole("region", { name: "Slots" });
      fireEvent.click(within(slots).getByRole("button", { name: "Stop 1 dead run" }));
      fireEvent.click(within(slots).getByRole("button", { name: "Stop the dead runs" }));
      expect(await within(slots).findByText("foundry #1: Stop recorded for #1.")).toBeDefined();
      act(() => set({ statuses: { p1: status({ pass: 2 }) }, records: [] }));
      await waitFor(() => expect(within(slots).getByText("No slots held")).toBeDefined());
      expect(within(slots).queryByRole("button", { name: /dead run/ })).toBeNull();
      expect(within(slots).getByText("foundry #1: Stop recorded for #1.")).toBeDefined();
    });

    it("does not stop a run that stopped being dead while the earlier stops were answered", async () => {
      type Props = { statuses: Record<string, FactoryStatus>; records: AnyRecord[] };
      let set: (props: Props) => void = () => {};
      const s = status({ runs: [held(1), held(2)] });
      function Harness() {
        const [props, setProps] = useState<Props>({ statuses: { p1: s }, records: [dead(1), dead(2)] });
        set = setProps;
        return <FactoryView statuses={props.statuses} settings={shared} machines={machines} onChanges={() => {}} records={props.records} synced />;
      }
      let release: (r: Response) => void = () => {};
      const first = new Promise<Response>((resolve) => (release = resolve));
      const calls = mockFetch(json(200, overview({ status: s })), first as unknown as Response, json(200, overview({ status: s })));
      await renderApp(<Harness />);
      const slots = await screen.findByRole("region", { name: "Slots" });
      fireEvent.click(within(slots).getByRole("button", { name: "Stop 2 dead runs" }));
      fireEvent.click(within(slots).getByRole("button", { name: "Stop the dead runs" }));
      await waitFor(() => expect(stops(calls)).toHaveLength(1));
      act(() => set({ statuses: { p1: status({ pass: 2, runs: [held(1), held(2, { relaunching: true })] }) }, records: [dead(1), dead(2)] }));
      release(json(200, { stopped: true, already: false, message: "Stop recorded for #1." }));
      expect(await within(slots).findByText("foundry #2: not stopped, it is no longer dead")).toBeDefined();
      expect(stops(calls).map((c) => c.url)).toEqual([`/api/factory/runs/${encodeURIComponent("acme__foundry__1__1")}/stop`]);
    });

    it("gives up on a stop that gets no answer in 30 s, says so, and stops the next run", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        const posts: string[] = [];
        const inner = mockFetch(json(200, overview({ status: status({ runs: [held(1), held(2)] }) })));
        const read = globalThis.fetch;
        vi.stubGlobal("fetch", (url: string, init: RequestInit = {}) => {
          if (init.method !== "POST") return read(url, init);
          posts.push(url);
          if (posts.length === 1) return new Promise((_, reject) => init.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError"))));
          return Promise.resolve(json(200, { stopped: true, already: false, message: "Stop recorded for #2." }));
        });
        const s = status({ runs: [held(1), held(2)] });
        await renderApp(<FactoryView statuses={{ p1: s }} settings={shared} machines={machines} onChanges={() => {}} records={[dead(1), dead(2)]} synced />);
        const slots = await screen.findByRole("region", { name: "Slots" });
        fireEvent.click(within(slots).getByRole("button", { name: "Stop 2 dead runs" }));
        fireEvent.click(within(slots).getByRole("button", { name: "Stop the dead runs" }));
        await waitFor(() => expect(posts).toHaveLength(1));
        await act(async () => {
          await vi.advanceTimersByTimeAsync(30_000);
        });
        await waitFor(() => expect(posts).toHaveLength(2));
        expect(within(slots).getByRole("alert").textContent).toBe("foundry #1: no answer in 30 s; the stop may still have been recorded");
        expect(await within(slots).findByText("foundry #2: Stop recorded for #2.")).toBeDefined();
        expect(inner).toHaveLength(1);
      } finally {
        vi.useRealTimers();
      }
    });

    it("sits the counts under the line and the Slots section between the line and the projects", async () => {
      const { slots } = await showSlots([held(1)], [alive(1)]);
      const counts = screen.getByTestId("slot-counts");
      const line = screen.getByRole("list", { name: "The line" });
      const project = screen.getByRole("region", { name: "foundry" });
      const follows = (a: Node, b: Node) => Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
      expect(follows(line, counts)).toBe(true);
      expect(follows(counts, slots)).toBe(true);
      expect(follows(slots, project)).toBe(true);
    });

    it("says Stop 1 dead run for one, and offers no bulk Stop for a dead run that is not building", async () => {
      const { slots } = await showSlots([held(1)], [dead(1)]);
      expect(within(slots).getByRole("button", { name: "Stop 1 dead run" })).toBeDefined();
      cleanup();
      const other = await showSlots([held(1, { step: "triage" })], [dead(1)]);
      expect(within(other.slots).queryByRole("button", { name: /dead run/ })).toBeNull();
    });
  });
});

describe("FactoryView: runs of a project with both switches off", () => {
  const offBoth: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };
  const unended = status({
    ready: [waitingIssue({ issue: 20, title: "Add search", reason: "next in line" })],
    runs: [
      liveRun({ run: RUN, title: "Rework the form", step: "building", machine: ME }),
      liveRun({ run: "acme__foundry__14__1", title: "Open review", step: "pr-open", machine: OTHER, pr_url: "https://github.com/acme/foundry/pull/15" }),
    ],
  });

  it("lists the runs that have not ended, each with its Stop, and no other list", async () => {
    const { project, calls } = await show(overview({ factory: offBoth, status: unended }), { p1: unended }, [json(200, { message: "Stop recorded." })]);
    const p = within(project);
    expect(p.getByText("Factory off")).toBeDefined();
    const items = within(p.getByRole("list", { name: "Runs that have not ended" })).getAllByRole("listitem");
    expect(items).toHaveLength(2);
    expect(items[0].textContent).toContain("#12");
    expect(items[1].textContent).toContain("#14");
    expect(items[1].textContent).toContain("laptop");
    expect(p.queryByRole("list", { name: "Ready" })).toBeNull();
    fireEvent.click(within(items[0]).getByRole("button", { name: "Stop #12" }));
    fireEvent.click(within(items[0]).getByRole("button", { name: "Stop the run" }));
    await waitFor(() => expect(calls.filter((c) => c.method === "POST")).toHaveLength(1));
    expect(calls.filter((c) => c.method === "POST")[0]).toMatchObject({ url: `/api/factory/runs/${encodeURIComponent(RUN)}/stop` });
  });

  it("lists no runs for a project with both switches off and no runs", async () => {
    const none = status({ ready: [waitingIssue({ issue: 20, title: "Add search", reason: "next in line" })] });
    const { project } = await show(overview({ factory: offBoth, status: none }), { p1: none });
    expect(within(project).getByText("Factory off")).toBeDefined();
    expect(within(project).queryByRole("list", { name: "Runs that have not ended" })).toBeNull();
    expect(within(project).queryAllByRole("list")).toHaveLength(0);
  });
});
