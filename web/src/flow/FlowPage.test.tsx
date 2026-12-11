import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Launch } from "../Composer";
import { machineQuery, type FactoryStatus, type FactoryWaiting, type HeldUp, type LiveRun, type UiMessage } from "../api";
import { routeTree } from "../App";
import { emptyState, type FleetState, type MachineView, type WorkspaceView } from "../fleet";
import type { FleetViewValue } from "../FleetView";
import type { FactoryOverview } from "../generated/rest";
import type { ManualWorkspace, MachineHeld } from "../generated/wire";
import { Shell, type ShellValue } from "../pages";
import { heldUp, liveRun, ME, sample, session, settings, terminal, workspace } from "../test-fixtures";
import { fakeDaemon, FakeSocket, json, renderApp, withFleet } from "../test-utils";
import { FlowRoute } from "./FlowPage";
import { FlowTopBar } from "./FlowTopBar";

const launchpads = vi.hoisted(() => ({ seen: [] as Record<string, unknown>[] }));

vi.mock("../Launchpad", () => ({
  Launchpad: (props: Record<string, unknown>) => {
    launchpads.seen.push(props);
    const launch = props.launch as Launch;
    return (
      <>
        <h2>What should Claude work on?</h2>
        <button type="button" onClick={() => launch.create.mutate({ project: "p1", base: "", name: "first", where: { on: "here" }, model: "sonnet" })}>
          Launch first
        </button>
      </>
    );
  },
}));

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols = 80;
    rows = 24;
    loadAddon() {}
    open() {}
    focus() {}
    reset() {}
    write() {}
    onData() {
      return { dispose() {} };
    }
    onResize() {
      return { dispose() {} };
    }
    onWriteParsed() {
      return { dispose() {} };
    }
    onScroll() {
      return { dispose() {} };
    }
    buffer = { active: { length: 0, viewportY: 0, baseY: 0, cursorY: 0, getLine: () => undefined } };
    registerLinkProvider() {
      return { dispose() {} };
    }
    registerMarker() {
      return { dispose() {} };
    }
    registerDecoration() {
      return { dispose() {} };
    }
    scrollToLine() {}
    dispose() {}
  },
}));
vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit() {}
  },
}));

const sockets = (path: string) => FakeSocket.all.filter((s) => s.url.split("?")[0].endsWith(path));

beforeEach(() => {
  localStorage.clear();
  launchpads.seen = [];
  FakeSocket.install();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

afterEach(() => vi.unstubAllGlobals());

function overview(extra: { max_runs?: number; paused?: boolean } = {}): FactoryOverview {
  return {
    settings: { paused: extra.paused ?? false, poll_seconds: 30, feedback_seconds: 300, max_runs: extra.max_runs ?? 4, max_gates: 3, model: "opus", effort: "high" },
    projects: [],
  };
}

function status(project: string, parts: { runs?: LiveRun[]; held_up?: HeldUp[]; ready?: FactoryWaiting[] } = {}): FactoryStatus {
  return {
    project,
    pass: 1,
    holds: true,
    generation: 1,
    not_holding: null,
    idle: null,
    owner_ignored: false,
    ready: parts.ready ?? [],
    feedback_waiting: [],
    runs: parts.runs ?? [],
    held_up: parts.held_up ?? [],
    gate_infra: [],
    finished: [],
    foreign: [],
    credential: null,
  };
}

const ready = (issue: number, blocked: number[] = []): FactoryWaiting => ({ issue, title: `issue ${issue}`, reason: "ready", run: null, blocked_by: blocked.map((number) => ({ number })) });

const holding = (issue: number, machine = ME, extra: Partial<LiveRun> = {}): LiveRun => liveRun({ run: `o__r__${issue}__1`, machine, holds_slot: true, ...extra });

const machine = (id: string, name: string, extra: Partial<MachineView> = {}): MachineView => ({ id, name, listed: true, status: "online", sample: null, workspaces: [], ...extra });

const workspaceView = (): WorkspaceView => ({ id: "w9", name: "first", branch: "first", base: "abc1234", project: "demo", projectId: "p1", sessions: [], shells: [] });

const bot: MachineHeld = { logins: ["bot"], skill: true, default: null, gateway: null, vims: null };

const busy = { p1: status("p1", { runs: [holding(1)] }) };

const noShell: ShellValue = {
  openJump: () => {},
  openCreate: () => {},
  openChanges: () => {},
  openSteps: () => {},
  started: () => {},
  notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
};

function fleet(state: Partial<FleetState>, over: Partial<FleetViewValue> = {}): Partial<FleetViewValue> {
  const full: FleetState = { ...emptyState, synced: true, settings: settings(), held: { [ME]: bot }, ...state };
  return { state: full, sent: full, machines: [machine(ME, "studio")], here: ME, ...over };
}

async function showFlow(over: Partial<FleetViewValue>, answer: () => Response = () => json(200, overview()), shell: Partial<ShellValue> = {}, routes: Parameters<typeof fakeDaemon>[0] = {}) {
  fakeDaemon({ "GET /api/factory": answer, ...routes });
  return renderApp(
    withFleet(
      <Shell.Provider value={{ ...noShell, ...shell }}>
        <FlowRoute />
      </Shell.Provider>,
      over,
    ),
    "/flow",
  );
}

const strip = () => screen.getByRole("region", { name: "Slots" });

describe("flow page", () => {
  it("shows the five column headers in order", async () => {
    await showFlow(fleet({ factory: busy }));
    expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual(["NEED YOU", "UP NEXT", "BUILDING", "GATE", "READY FOR MERGE"]);
  });

  it("gives the Need you column the accent wash and line", async () => {
    await showFlow(fleet({ factory: busy }));
    const need = screen.getByRole("region", { name: "NEED YOU" });
    expect(need.className).toContain("bg-(--flow-accent-wash)");
    expect(need.className).toContain("border-(--flow-accent-line)");
    expect(screen.getByRole("region", { name: "UP NEXT" }).className).not.toContain("bg-(--flow-accent-wash)");
  });

  it("shows the New task box in the flow look, with its start hint", async () => {
    await showFlow(fleet({ factory: busy }));
    const box = screen.getByRole("textbox", { name: "New task" });
    expect(box.id).toBe("flow-task");
    expect(box.getAttribute("placeholder")).toBe("Give Claude a new task…");
    expect(screen.getByText("↵ start")).toBeDefined();
  });

  it("keeps the New task box in the flow palette while it is open, with its options and skills", async () => {
    const skill = { id: "weekly-deps", name: "weekly-deps", description: "Bump every dependency.", digest: "a".repeat(64), size: 10, files: 1 };
    const other = { ...skill, id: "tidy-up", name: "tidy-up", description: "Tidy the repo." };
    const projects = [...settings().projects, { id: "p9", name: "api", repo: "git@github.com:o/api.git" }];
    await showFlow(fleet({ factory: busy, settings: settings({ projects, skills: { [skill.id]: skill, [other.id]: other } }) }), undefined, {}, {
      "/api/machines": () => json(200, { me: ME, machines: [{ id: "m2", name: "laptop", online: true }] }),
    });
    const box = screen.getByRole("textbox", { name: "New task" });
    fireEvent.focus(box);
    fireEvent.change(box, { target: { value: "/" } });
    const listbox = screen.getByRole("listbox", { name: "Skills" });
    const row = screen.getByRole("button", { name: "Projects" }).parentElement!;
    const chip = (screen.getByRole("radio", { name: "demo" }) as HTMLInputElement).closest("label")!;
    const start = screen.getByRole("button", { name: "Start" });
    const board = (el: Element) => [el, ...el.querySelectorAll("*")].flatMap((e) => (e.getAttribute("class") ?? "").split(/\s+/)).filter((c) => /(^|:)(\w+-)?(neutral|emerald)-/.test(c));
    expect(board(listbox)).toEqual([]);
    expect(board(row)).toEqual([]);
    expect(board(chip)).toEqual([]);
    expect(board(start)).toEqual([]);
    expect(row.className).toContain("border-(--flow-border)");
    expect(row.className).toContain("text-(--flow-muted)");
    expect(chip.className).toContain("border-(--flow-accent-line)");
    expect(chip.className).toContain("text-(--flow-accent)");
    expect(start.className).toContain("bg-(--flow-accent)");
    expect(start.className).toContain("text-(--flow-on-accent)");
    expect(listbox.querySelector("code")?.className).toContain("text-(--flow-accent)");
    expect(listbox.querySelector("span")?.className).toContain("text-(--flow-muted)");
    expect(within(listbox).getAllByRole("option")).toHaveLength(2);
    const machine = await screen.findByRole("combobox", { name: "Machine" });
    const unchosen = (screen.getByRole("radio", { name: "api" }) as HTMLInputElement).closest("label")!;
    expect(board(machine)).toEqual([]);
    expect(board(unchosen)).toEqual([]);
    expect(board(row)).toEqual([]);
    expect(machine.className).toContain("bg-(--flow-card)");
    expect(machine.className.split(/\s+/)).toContain("font-flow");
    expect(machine.className.split(/\s+/)).not.toContain("font-flow-mono");
    expect(unchosen.className).toContain("border-(--flow-border)");
    expect(unchosen.className).toContain("text-(--flow-text)");
    const base = screen.getByRole("textbox", { name: "Base" });
    expect(base.className).toContain("bg-(--flow-card)");
    expect(base.className.split(/\s+/)).toContain("font-flow-mono");
    expect(screen.getByRole("button", { name: "Projects" }).className).toContain("border-(--flow-border)");
    expect(row.querySelector("kbd")?.className).toContain("text-(--flow-dim)");
  });

  it("starts a task typed into the New task box and opens its session", async () => {
    const started = vi.fn();
    await showFlow(fleet({ factory: busy }), undefined, { started }, { "POST /api/workspaces": () => json(201, { id: "w9" }), "POST /api/workspaces/:id/sessions": () => json(201, { id: "s9" }) });
    const box = screen.getByRole("textbox", { name: "New task" });
    fireEvent.change(box, { target: { value: "Fix the login" } });
    fireEvent.keyDown(box, { key: "Enter", metaKey: true });
    await waitFor(() => expect(started).toHaveBeenCalledWith("s9", null));
  });

  it("scrolls as one page inside the outlet", async () => {
    await showFlow(fleet({ factory: busy }));
    const page = strip().closest(".overflow-y-auto");
    expect(page?.className).toMatch(/\babsolute\b/);
    expect(page?.className).toMatch(/\binset-0\b/);
    expect(page?.contains(screen.getByRole("region", { name: "READY FOR MERGE" }))).toBe(true);
  });
});

describe("flow top bar marks", () => {
  const facts = { version: "0.9.0", update_refused: null };

  async function showBar(machines: MachineView[]) {
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <FlowTopBar />
        </Shell.Provider>,
        { machines },
      ),
      "/flow",
    );
  }

  it("marks Machines with the offline count and Settings with a waiting release", async () => {
    await showBar([machine(ME, "studio", { sample: { ...facts, update_ready: "v0.9.1" } }), machine("m2", "trilogy-mac", { status: "offline" }), machine("m3", "personal", { status: "offline" })]);
    expect(screen.getByRole("link", { name: "Machines, 2 offline" })).toBeDefined();
    expect(screen.getByRole("link", { name: "Settings, release waiting" })).toBeDefined();
    expect(screen.getByRole("link", { name: "Flow" })).toBeDefined();
  });

  it("shows neither mark when every machine is online and current", async () => {
    await showBar([machine(ME, "studio", { sample: { ...facts, update_ready: null } })]);
    expect(screen.getByRole("link", { name: "Machines" })).toBeDefined();
    expect(screen.getByRole("link", { name: "Settings" })).toBeDefined();
  });
});

describe("slots strip", () => {
  it("shows the slots held against max_runs, amber only when they are equal", async () => {
    const two = { p1: status("p1", { runs: [holding(1), holding(2), liveRun({ run: "o__r__3__1", holds_slot: false })] }) };
    await showFlow(fleet({ factory: two }), () => json(200, overview({ max_runs: 2 })));
    const full = await within(strip()).findByText("2/2");
    expect(full.className).toContain("text-(--flow-warn)");
  });

  it("does not show amber while a slot is free", async () => {
    await showFlow(fleet({ factory: busy }), () => json(200, overview({ max_runs: 3 })));
    const value = await within(strip()).findByText("1/3");
    expect(value.className).not.toContain("text-(--flow-warn)");
    expect(within(strip()).getByText("SLOTS")).toBeDefined();
  });

  it("joins each qualifier part that is not zero", async () => {
    const waiting = { p1: status("p1", { runs: [holding(1)], ready: [ready(10), ready(11, [10]), ready(12, [3])] }) };
    await showFlow(fleet({ factory: waiting }), () => json(200, overview({ paused: true })));
    expect(await within(strip()).findByText("1 start as slots free · 2 wait on other issues · claims paused")).toBeDefined();
  });

  it("leaves out each qualifier part that is zero", async () => {
    const unblocked = { p1: status("p1", { runs: [holding(1)], ready: [ready(10), ready(11)] }) };
    await showFlow(fleet({ factory: unblocked }));
    expect(await within(strip()).findByText("2 start as slots free")).toBeDefined();
    expect(within(strip()).queryByText(/wait on other issues/)).toBeNull();
    expect(within(strip()).queryByText(/claims paused/)).toBeNull();
  });

  it("shows only claims paused when nothing is ready", async () => {
    const blocked = { p1: status("p1", { runs: [holding(1)], ready: [ready(10, [1])] }) };
    await showFlow(fleet({ factory: blocked }), () => json(200, overview({ paused: true })));
    expect(await within(strip()).findByText("1 wait on other issues · claims paused")).toBeDefined();
    expect(within(strip()).queryByText(/start as slots free/)).toBeNull();
  });

  it("shows no qualifier when nothing is ready and claims run", async () => {
    await showFlow(fleet({ factory: busy }));
    await within(strip()).findByText("1/4");
    expect(within(strip()).queryByText(/start as slots free|wait on other issues|claims paused/)).toBeNull();
  });

  it("leaves out of both counts a ready entry whose issue has a live run or a held-up run in its project", async () => {
    const dupes = {
      p1: status("p1", {
        runs: [holding(5)],
        held_up: [heldUp({ run: "o__r__6__1" })],
        ready: [ready(5), ready(6, [2]), ready(7), ready(8, [2])],
      }),
      p2: status("p2", { ready: [ready(6)] }),
    };
    await showFlow(fleet({ factory: dupes }));
    expect(await within(strip()).findByText("2 start as slots free · 1 wait on other issues")).toBeDefined();
  });

  it("labels each machine with its short name, in fleet order, with its slot bars and whether it is offline or paused", async () => {
    const factory = { p1: status("p1", { runs: [holding(1, "m1"), holding(2, "m1"), holding(3, "m3"), liveRun({ run: "o__r__4__1", machine: "m1", holds_slot: false })] }) };
    const machines = [
      machine("m1", "foundry-w1"),
      machine("m2", "trilogy-mac", { status: "offline" }),
      machine("m3", "personal"),
      machine("m4", "foundry-ci-box", { limits: { max_sessions: 0, max_load_per_core: 1, min_free_disk: 0 } }),
    ];
    const held = { m1: bot, m2: bot, m3: { ...bot, logins: [] }, m4: bot };
    await showFlow(fleet({ factory, held }, { machines }));
    const groups = within(within(strip()).getByRole("list", { name: "Machines" })).getAllByRole("listitem");
    expect(groups.map((g) => g.textContent)).toEqual(["w1", "trilogyoffline", "personalpaused", "cipaused"]);
    expect(groups.map((g) => g.querySelectorAll("[data-slot-bar]").length)).toEqual([2, 0, 1, 0]);
    expect(within(groups[1]).getByText("offline").className).toContain("text-(--flow-dim)");
    expect(within(groups[2]).getByText("paused").className).toContain("text-(--flow-dim)");
  });

  it("adds a vims group for a project on Vims, counting its runs on a host that hold a slot", async () => {
    const host = { kind: "vims" as const, workspace: "vw", unreachable: false };
    const factory = { p1: status("p1", { runs: [holding(1, ME, { host }), holding(2, ME, { host }), holding(3), liveRun({ run: "o__r__4__1", host, holds_slot: false })] }) };
    const onVims = settings({ project_host: { p1: { on: true, paused: false, login: "bot", kind: "vims", template: "t", gate_template: "g" } } });
    await showFlow(fleet({ factory, settings: onVims }));
    const groups = within(within(strip()).getByRole("list", { name: "Machines" })).getAllByRole("listitem");
    expect(groups.map((g) => g.textContent)).toEqual(["studio", "vims"]);
    expect(groups.map((g) => g.querySelectorAll("[data-slot-bar]").length)).toEqual([1, 2]);
  });

  it("adds no vims group when no project is on Vims", async () => {
    await showFlow(fleet({ factory: busy }));
    const groups = within(within(strip()).getByRole("list", { name: "Machines" })).getAllByRole("listitem");
    expect(groups.map((g) => g.textContent)).toEqual(["studio"]);
  });
});

describe("flow factory error", () => {
  it("says Up next could not read the factory and shows the held count with no max", async () => {
    await showFlow(fleet({ factory: busy }), () => json(500, { error: "down" }));
    const upNext = screen.getByRole("region", { name: "UP NEXT" });
    const said = await within(upNext).findByText("Could not read the factory");
    expect(said.className).toContain("text-(--flow-err)");
    expect(within(strip()).getByText("1")).toBeDefined();
    expect(within(strip()).queryByText(/\//)).toBeNull();
  });
});

describe("flow launchpad", () => {
  it("shows the launchpad in place of the columns on an empty fleet, with its seven props, and keeps the strip and task box", async () => {
    const started = vi.fn();
    const openJump = vi.fn();
    const state = { factory: { p1: status("p1") } };
    const shown = fleet(state);
    await showFlow(shown, undefined, { started, openJump });
    expect(screen.getByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
    expect(screen.queryByRole("heading", { name: "NEED YOU" })).toBeNull();
    expect(strip()).toBeDefined();
    expect(screen.getByRole("textbox", { name: "New task" })).toBeDefined();
    const props = launchpads.seen.at(-1)!;
    expect(Object.keys(props).sort()).toEqual(["held", "launch", "onCreated", "onMenu", "projects", "settings", "workspaces"]);
    expect(props.projects).toBe(shown.state!.settings.projects);
    expect(props.workspaces).toEqual([]);
    expect(props.launch).toHaveProperty("create");
    expect(props.onCreated).toBe(started);
    expect(props.onMenu).toBe(openJump);
    expect(props.settings).toBe(shown.state!.settings);
    expect(props.held).toBe(bot);
  });

  it("places the launchpad in its own positioned area below the strip and task box", async () => {
    await showFlow(fleet({ factory: { p1: status("p1") } }));
    const area = screen.getByRole("heading", { name: "What should Claude work on?" }).parentElement!;
    expect(area.className).toMatch(/\brelative\b/);
    expect(area.className).toMatch(/\bflex-1\b/);
    expect(area.contains(strip())).toBe(false);
    expect(area.contains(screen.getByRole("textbox", { name: "New task" }))).toBe(false);
  });

  const manual = (extra: Partial<ManualWorkspace> = {}): ManualWorkspace => ({ workspace: "h1", owner: ME, name: "by hand", project: "p1", branch: "by-hand", source: "", power: "running", ...extra });

  it("shows the columns when the only workspace is a host workspace", async () => {
    await showFlow(fleet({ hostWorkspaces: [manual()] }));
    expect(screen.queryByRole("heading", { name: "What should Claude work on?" })).toBeNull();
    expect(screen.getByRole("heading", { name: "NEED YOU" })).toBeDefined();
  });

  it("keeps the launchpad when every host workspace is removed", async () => {
    await showFlow(fleet({ hostWorkspaces: [manual({ removed: true })] }));
    expect(screen.getByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
  });

  function Arriving({ before, after, routes }: { before: Partial<FleetViewValue>; after: Partial<FleetViewValue>; routes: Parameters<typeof fakeDaemon>[0] }) {
    const [arrived, setArrived] = useState(false);
    fakeDaemon({ "GET /api/factory": () => json(200, overview()), ...routes });
    return (
      <>
        <button type="button" onClick={() => setArrived(true)}>
          Workspace arrives
        </button>
        {withFleet(
          <Shell.Provider value={noShell}>
            <FlowRoute />
          </Shell.Provider>,
          arrived ? after : before,
        )}
      </>
    );
  }

  it.each([
    ["while the first launch is pending", () => new Promise<Response>(() => {})],
    ["when the first launch fails after its workspace is made", () => json(500, { error: "no" })],
  ])("keeps the launchpad %s, even once a workspace record arrives", async (_, sessionReply) => {
    const routes = { "POST /api/workspaces": () => json(201, { id: "w9" }), "POST /api/workspaces/:id/sessions": sessionReply };
    const before = fleet({});
    const after = fleet({}, { machines: [machine(ME, "studio", { workspaces: [workspaceView()] })] });
    await renderApp(<Arriving before={before} after={after} routes={routes} />, "/flow");
    fireEvent.click(screen.getByRole("button", { name: "Launch first" }));
    await waitFor(() => expect(launchpads.seen.at(-1)!.launch).toHaveProperty("name", "first"));
    fireEvent.click(screen.getByRole("button", { name: "Workspace arrives" }));
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.getByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
    expect(screen.queryByRole("heading", { name: "NEED YOU" })).toBeNull();
  });

  it("passes no held when the page has no machine of its own", async () => {
    await showFlow(fleet({}, { here: undefined }));
    expect(launchpads.seen.at(-1)!.held).toBeUndefined();
  });

  it.each([
    ["a ready entry", { factory: { p1: status("p1", { ready: [ready(4)] }) } }],
    ["a held-up run", { factory: { p1: status("p1", { held_up: [heldUp()] }) } }],
    ["a live run", { factory: { p1: status("p1", { runs: [liveRun()] }) } }],
  ])("shows the columns, not the launchpad, with %s", async (_, state) => {
    await showFlow(fleet(state));
    expect(screen.queryByRole("heading", { name: "What should Claude work on?" })).toBeNull();
    expect(screen.getByRole("heading", { name: "NEED YOU" })).toBeDefined();
  });
});

describe("flow in the layout", () => {
  const live: UiMessage & { type: "state" } = {
    type: "state",
    protocol: 1,
    records: [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "waiting_for_you", { model: "sonnet" })],
    settings: settings(),
  };

  const topBar = () => within(screen.getByRole("navigation", { name: "Foundry" }).closest("header") as HTMLElement);

  async function open(path: string) {
    fakeDaemon({ "GET /api/factory": () => json(200, overview()), "/api/machines": () => json(200, { me: ME, machines: [] }) });
    const fresh = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: [path] }) });
    await fresh.load();
    const client = new QueryClient();
    client.setQueryData(machineQuery.queryKey, ME);
    render(
      <QueryClientProvider client={client}>
        <RouterProvider router={fresh} />
      </QueryClientProvider>,
    );
    const events = sockets("/api/events").at(-1)!;
    act(() => events.open());
    act(() => events.deliver(JSON.stringify(live)));
    return fresh;
  }

  it("renders one header, the flow top bar, with no Sessions button and no Board link", async () => {
    await open("/flow");
    const headers = document.querySelectorAll("header");
    expect(headers).toHaveLength(1);
    const bar = within(headers[0] as HTMLElement);
    expect(bar.getByRole("navigation", { name: "Foundry" })).toBeDefined();
    expect(bar.queryByRole("button", { name: /Sessions/ })).toBeNull();
    expect(bar.queryByRole("link", { name: "Board" })).toBeNull();
    expect(bar.getByRole("link", { name: "Flow" }).getAttribute("href")).toBe("/flow");
    expect(bar.getByRole("link", { name: "Machines" }).getAttribute("href")).toBe("/machines");
    expect(bar.getByRole("link", { name: "Settings" }).getAttribute("href")).toBe("/settings");
    expect(bar.getByRole("button", { name: "Jump to" }).textContent).toContain("Jump to anything");
    expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual(["NEED YOU", "UP NEXT", "BUILDING", "GATE", "READY FOR MERGE"]);
  });

  it("hides the next-up strip on /flow that other pages show", async () => {
    await open("/machines");
    expect(screen.getByRole("link", { name: /Next that needs you/ })).toBeDefined();
    document.body.innerHTML = "";
    await open("/flow");
    expect(screen.queryByRole("link", { name: /Next that needs you/ })).toBeNull();
  });

  it("hides a docked sessions list on /flow that other pages keep", async () => {
    localStorage.setItem("foundry.sessions", "docked");
    await open("/machines");
    expect(screen.getByRole("region", { name: "Sessions" })).toBeDefined();
    document.body.innerHTML = "";
    await open("/flow");
    expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();
  });

  it("leaves Cmd+B alone on /flow, so a docked sessions list is still open on the next page", async () => {
    localStorage.setItem("foundry.sessions", "docked");
    const router = await open("/flow");
    fireEvent.keyDown(window, { key: "b", metaKey: true });
    expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();
    await act(() => router.navigate({ to: "/machines" }));
    expect(screen.getByRole("region", { name: "Sessions" })).toBeDefined();
  });

  it("leaves the palette's Sessions command out on /flow, where the sessions list is hidden", async () => {
    const sessionsCommand = async () => {
      fireEvent.keyDown(window, { key: "k", metaKey: true });
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "Sessions" } });
      return within(dialog)
        .queryAllByRole("option")
        .filter((o) => o.textContent?.includes("Every terminal in the fleet by state"));
    };
    await open("/machines");
    expect(await sessionsCommand()).toHaveLength(1);
    document.body.innerHTML = "";
    await open("/flow");
    expect(await sessionsCommand()).toHaveLength(0);
  });

  it("on a phone, shows no sessions page on /flow and takes the Sessions tab to the one on /", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false }));
    const router = await open("/flow");
    fireEvent.keyDown(window, { key: "b", metaKey: true });
    expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();
    expect(router.state.location.pathname).toBe("/flow");
    fireEvent.click(within(screen.getByRole("navigation", { name: "Home" })).getByRole("button", { name: "Sessions" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(await screen.findByRole("region", { name: "Sessions" })).toBeDefined();
  });

  it("follows the top bar's links", async () => {
    const router = await open("/flow");
    const bar = within(document.querySelector("header") as HTMLElement);
    fireEvent.click(bar.getByRole("link", { name: "Machines" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/machines"));
    expect(screen.getAllByRole("navigation", { name: "Foundry" })).toHaveLength(1);
    expect(topBar().getByRole("link", { name: /^Board/ })).toBeDefined();
  });

  it("goes to settings and back to /flow from the top bar", async () => {
    const router = await open("/flow");
    fireEvent.click(topBar().getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/settings"));
    await router.navigate({ to: "/flow" });
    fireEvent.click(topBar().getByRole("link", { name: "Foundry" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/flow"));
    fireEvent.click(topBar().getByRole("link", { name: "Flow" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/flow"));
    expect(topBar().getByRole("link", { name: "Flow" })).toBeDefined();
  });

  it("opens Jump to and New task from the top bar", async () => {
    await open("/flow");
    const bar = within(document.querySelector("header") as HTMLElement);
    fireEvent.click(bar.getByRole("button", { name: "Jump to" }));
    expect(await screen.findByRole("dialog", { name: "Jump to" })).toBeDefined();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
    fireEvent.click(bar.getByRole("button", { name: "New task" }));
    expect(await screen.findByRole("dialog", { name: "New task" })).toBeDefined();
  });

  it("shows the disconnected notice once on /flow", async () => {
    await open("/flow");
    act(() => sockets("/api/events").at(-1)!.end(1006));
    expect(screen.getAllByText(/Lost the daemon/)).toHaveLength(1);
  });

  it("still renders today's Board and TopBar on /", async () => {
    await open("/");
    expect(screen.getAllByRole("navigation", { name: "Foundry" })).toHaveLength(1);
    const bar = topBar();
    expect(bar.getByRole("link", { name: /^Board/ })).toBeDefined();
    expect(bar.getByRole("button", { name: /Sessions/ })).toBeDefined();
    expect(screen.queryByText("SLOTS")).toBeNull();
    expect(screen.queryByText("↵ start")).toBeNull();
    expect(screen.getAllByText("fix login").length).toBeGreaterThan(0);
  });
});
