import { focusManager, onlineManager, QueryClient, QueryClientProvider, useQueryClient } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Launch } from "../Composer";
import { machineQuery, type FactoryStatus, type FactoryWaiting, type HeldUp, type HostSession, type LiveRun, type Shipping, type UiMessage } from "../api";
import { routeTree } from "../App";
import { archiveOf } from "../Archive";
import { emptyState, fleet as fleetOf, type FleetState, type MachineView, type WorkspaceView, withFactory } from "../fleet";
import type { FleetViewValue } from "../FleetView";
import type { FactoryOverview } from "../generated/rest";
import type { AnyRecord, ManualWorkspace, MachineHeld, PoolMode } from "../generated/wire";
import type { AttentionItem } from "../attention/attention";
import { Shell, type ShellValue } from "../pages";
import { heldUp, liveRun, ME, OTHER, sample, session, settings, terminal, workspace } from "../test-fixtures";
import { fakeDaemon, FakeSocket, json, renderApp, withBoard, withFleet } from "../test-utils";
import { forgetExperiments, setExperiment } from "../experiments";
import { forgetColumn } from "./columnInView";
import { forgetPicks } from "./decisionDraft";
import { forgetPeekDrafts } from "./peekDraft";
import { setFlowFilter, toggleMachine } from "./filter";
import { FlowRoute } from "./FlowPage";
import { RECENT_KEY } from "./recent";
import { FlowTopBar, useFlowNeeds } from "./FlowTopBar";
import { look } from "./look";
import { useFlowBoard } from "./useFlowBoard";

function Bar() {
  return <FlowTopBar needs={useFlowNeeds(useFlowBoard())} />;
}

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

vi.mock("@xterm/xterm", async () => (await import("../test-xterm")).xtermMock(0));
vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit() {}
    proposeDimensions() {}
  },
}));

const peekMode = vi.hoisted(() => ({ real: false }));

vi.mock("./FlowPeek", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./FlowPeek")>();
  return {
    FlowPeek: (props: Parameters<typeof actual.FlowPeek>[0]) =>
      peekMode.real ? (
        <actual.FlowPeek {...props} />
      ) : (
        <aside aria-label="Peek">
          <span>{props.card.key}</span>
          <button type="button" onClick={(event) => props.onClose(event.currentTarget.parentElement!.contains(document.activeElement))}>
            Close peek
          </button>
        </aside>
      ),
  };
});

const sockets = (path: string) => FakeSocket.all.filter((s) => s.url.split("?")[0].endsWith(path));

beforeEach(() => {
  localStorage.clear();
  forgetExperiments();
  forgetPeekDrafts();
  forgetColumn();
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

function overview(extra: { max_runs?: number; paused?: boolean; pool?: PoolMode } = {}): FactoryOverview {
  return {
    settings: { paused: extra.paused ?? false, poll_seconds: 30, feedback_seconds: 300, max_runs: extra.max_runs ?? 4, max_gates: 3, model: "opus", effort: "high", ...(extra.pool && { pool: extra.pool }) },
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

const ready = (issue: number, blocked: number[] = []): FactoryWaiting => ({ issue, title: `issue ${issue}`, reason: "no run slot is free", run: null, blocked_by: blocked.map((number) => ({ number })) });

const holding = (issue: number, machine = ME, extra: Partial<LiveRun> = {}): LiveRun => liveRun({ run: `o__r__${issue}__1`, machine, holds_slot: true, ...extra });

const machine = (id: string, name: string, extra: Partial<MachineView> = {}): MachineView => ({ id, name, listed: true, status: "online", sample: null, workspaces: [], ...extra });

const workspaceView = (): WorkspaceView => ({ id: "w9", name: "first", branch: "first", base: "abc1234", project: "demo", projectId: "p1", sessions: [], shells: [] });

const bot: MachineHeld = { logins: ["bot"], skill: true, default: null, gateway: null, vims: null };

const busy = { p1: status("p1", { runs: [holding(1)] }) };

const noShell: ShellValue = {
  openJump: () => {},
  openKeys: () => {},
  openCreate: () => {},
  openSchedule: () => {},
  openChanges: () => {},
  openSteps: () => {},
  started: () => {},
  notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
};

function fleet(state: Partial<FleetState>, over: Partial<FleetViewValue> = {}): Partial<FleetViewValue> {
  const full: FleetState = { ...emptyState, synced: true, settings: settings(), held: { [ME]: bot }, ...state };
  return { state: full, sent: full, machines: [machine(ME, "studio")], here: ME, ...over };
}

const flowTree = (over: Partial<FleetViewValue>, shell: ShellValue = noShell) =>
  withFleet(
    withBoard(
      <Shell.Provider value={shell}>
        <FlowRoute />
      </Shell.Provider>,
    ),
    over,
  );

async function showFlow(over: Partial<FleetViewValue>, answer: () => Response = () => json(200, overview()), shell: Partial<ShellValue> = {}, routes: Parameters<typeof fakeDaemon>[0] = {}) {
  const daemon = fakeDaemon({ "GET /api/factory": answer, ...routes });
  const shown = await renderApp(flowTree(over, { ...noShell, ...shell }), "/");
  return { ...shown, daemon };
}

const strip = () => screen.getByRole("region", { name: "Slots" });

describe("flow page", () => {
  it("shows the five column headers in order", async () => {
    await showFlow(fleet({ factory: busy }));
    expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual(["NEED YOU", "UP NEXT", "BUILDING", "GATE", "READY FOR MERGE"]);
  });

  it("gives the Need you column the accent wash and line", async () => {
    await showFlow(fleet({ factory: busy }));
    const need = screen.getByRole("region", { name: "Need you" });
    expect(need.className).toContain("bg-(--flow-accent-wash)");
    expect(need.className).toContain("outline-(--flow-accent-line)");
    expect(screen.getByRole("region", { name: "Up next" }).className).not.toContain("bg-(--flow-accent-wash)");
  });

  it("has no New task box, holds the Filter in the slots strip, and puts the columns straight under the strip", async () => {
    await showFlow(fleet({ factory: busy }));
    expect(screen.queryByRole("textbox", { name: "New task" })).toBeNull();
    expect(strip().contains(screen.getByRole("region", { name: "Filter" }))).toBe(true);
    const columns = strip().nextElementSibling!;
    expect(columns.contains(screen.getByRole("region", { name: "Need you" }))).toBe(true);
    expect(columns.className.split(/\s+/)).toContain("pt-4.5");
  });

  it("scrolls as one page inside the outlet", async () => {
    await showFlow(fleet({ factory: busy }));
    const page = strip().closest(".overflow-y-auto");
    expect(page?.className).toMatch(/\babsolute\b/);
    expect(page?.className).toMatch(/\binset-0\b/);
    expect(page?.contains(screen.getByRole("region", { name: "Ready for merge" }))).toBe(true);
  });
});

describe("flow top bar marks", () => {
  const facts = { version: "0.9.0", update_refused: null };

  async function showBar(machines: MachineView[], held: Record<string, MachineHeld> = {}) {
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <Bar />
        </Shell.Provider>,
        { machines, state: { ...emptyState, synced: true, held } },
      ),
      "/",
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

  describe("a waiting agent CLI update", () => {
    const waiting: MachineHeld = { logins: [], skill: true, default: null, gateway: null, vims: null, cli_updates: [{ provider: "codex", installed: "0.179.0", latest: "0.180.0" }] };

    it("marks Settings and leads to the machines' settings", async () => {
      await showBar([machine(ME, "studio")], { [ME]: waiting });
      const link = screen.getByRole("link", { name: "Settings, CLI update waiting" });
      expect(link.getAttribute("href")).toBe("/settings/machines");
      expect(link.querySelector("[aria-hidden='true'].rounded-full")).not.toBeNull();
    });

    it("keeps the release's words when a release waits too", async () => {
      await showBar([machine(ME, "studio", { sample: { ...facts, update_ready: "v0.9.1" } })], { [ME]: waiting });
      expect(screen.getByRole("link", { name: "Settings, release waiting" })).toBeDefined();
    });

    it.each([
      ["an offline", { status: "offline" as const }],
      ["a removed", { listed: false }],
    ])("lights no dot for %s machine", async (_, extra) => {
      await showBar([machine(ME, "studio", extra)], { [ME]: waiting });
      const link = screen.getByRole("link", { name: "Settings" });
      expect(link.getAttribute("href")).toBe("/settings");
      expect(link.querySelector("[aria-hidden='true'].rounded-full")).toBeNull();
    });
  });
});

describe("slot by slot", () => {
  const slowFleet = () => {
    const runs = [holding(1, ME, { title: "Fix the drift", minutes_used: 171, limits_minutes: 180 }), holding(2, OTHER, { title: "Export invoices", minutes_used: 12, limits_minutes: 180 })];
    return fleet({ factory: { p1: { ...status("p1", { runs, ready: [ready(10)] }), typical_minutes: 75 } } }, { machines: [machine(ME, "studio"), machine(OTHER, "rack-1"), machine("m3", "mini", { status: "offline" })] });
  };
  const view = () => screen.queryByRole("region", { name: "Slot by slot" });
  const toggle = () => within(strip()).getByRole("button", { name: /^SLOTS/ });

  it("opens under the strip from the slot count, with each run under its machine, and closes again", async () => {
    await showFlow(slowFleet());
    await within(strip()).findByText("2/4");
    expect(view()).toBeNull();
    expect(toggle().getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle());
    expect(toggle().getAttribute("aria-expanded")).toBe("true");
    const studio = within(view()!).getByRole("list", { name: "studio" });
    expect(within(studio).getAllByRole("button").map((row) => row.textContent)).toEqual([expect.stringContaining("Fix the drift")]);
    expect(within(studio).getByText("1h 36m past usual")).toBeDefined();
    expect(within(studio).getByText("9m to its limit")).toBeDefined();
    const rack = within(view()!).getByRole("list", { name: "rack-1" });
    expect(within(rack).getByText("12m of a usual 1h 15m")).toBeDefined();
    expect(within(view()!).getByText("mini is offline")).toBeDefined();
    expect(within(view()!).getByText("2 of 4 slots free")).toBeDefined();
    fireEvent.click(within(view()!).getByRole("button", { name: "Hide slot by slot" }));
    expect(view()).toBeNull();
    expect(document.activeElement).toBe(toggle());
  });

  it("names the slow run that is closest to being stopped, and opens its peek", async () => {
    await showFlow(slowFleet());
    fireEvent.click(toggle());
    fireEvent.click(within(view()!).getByRole("button", { name: "#1 has 9m of work before the factory stops it" }));
    expect((await screen.findByRole("complementary", { name: "Peek" })).textContent).toContain("o__r__1__1");
  });

  it("opens the peek of a run picked from its row, even one a filter hides, and marks the row", async () => {
    setFlowFilter({ machine: ME });
    await showFlow(slowFleet());
    fireEvent.click(toggle());
    fireEvent.click(within(view()!).getByRole("button", { name: /Export invoices/ }));
    expect((await screen.findByRole("complementary", { name: "Peek" })).textContent).toContain("o__r__2__1");
    expect(within(view()!).getByRole("button", { name: /Export invoices/ }).getAttribute("aria-current")).toBe("true");
  });

  it("says what is likely next, on the view and on the queue, leaving out a run on an offline machine", async () => {
    const ago = (minutes: number) => ({ claimed_at: Date.now() - minutes * 60_000 });
    const runs = [holding(1, ME, ago(10)), holding(2, OTHER, ago(28))];
    const factory = { p1: { ...status("p1", { runs, ready: [ready(10), ready(11)] }), typical_build_minutes: 30 } };
    await showFlow(fleet({ factory }, { machines: [machine(ME, "studio"), machine(OTHER, "rack-1", { status: "offline" })] }));
    fireEvent.click(toggle());
    expect(within(view()!).getByRole("button", { name: "#1 frees its slot in ~20m, then #10 starts" })).toBeDefined();
    expect(within(view()!).queryByRole("button", { name: /^#2 frees/ })).toBeNull();
    expect(within(within(view()!).getByRole("list", { name: "studio" })).getByText("frees in ~20m")).toBeDefined();
    expect(within(screen.getByRole("region", { name: "Up next" })).getAllByText("Likely to start in about 20m")).toHaveLength(1);
  });

  it("opens and closes on S, but not while typing", async () => {
    await showFlow(slowFleet());
    fireEvent.keyDown(document.body, { key: "s" });
    expect(view()).not.toBeNull();
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Filter by project" }), { key: "s" });
    expect(view()).not.toBeNull();
    fireEvent.keyDown(document.body, { key: "s" });
    expect(view()).toBeNull();
  });

  it("stays open across a reload", async () => {
    const first = await showFlow(slowFleet());
    fireEvent.click(toggle());
    first.unmount();
    await showFlow(slowFleet());
    expect(view()).not.toBeNull();
  });

  it("says in Building's header how many are past their usual time, which opens it too, and nothing while none is", async () => {
    const shown = await showFlow(slowFleet());
    const building = () => screen.getByRole("region", { name: "Building" });
    fireEvent.click(within(building()).getByRole("button", { name: "1 past usual" }));
    expect(view()).not.toBeNull();
    shown.unmount();
    await showFlow(fleet({ factory: { p1: { ...status("p1", { runs: [holding(1, ME, { minutes_used: 75 })] }), typical_minutes: 75 } } }));
    expect(within(building()).queryByText(/past usual/)).toBeNull();
  });

  it("does not offer it on the launchpad", async () => {
    await showFlow(fleet({}));
    expect(within(strip()).queryByRole("button", { name: /^SLOTS/ })).toBeNull();
  });
});

async function showLive(first: Partial<FleetViewValue>, routes: Parameters<typeof fakeDaemon>[0] = {}) {
  let setView: (view: Partial<FleetViewValue>) => void = () => {};
  function Live() {
    const [over, set] = useState(first);
    useEffect(() => {
      setView = set;
    }, []);
    return flowTree(over);
  }
  fakeDaemon({ "GET /api/factory": () => json(200, overview()), ...routes });
  await renderApp(<Live />);
  return (view: Partial<FleetViewValue>) => setView(view);
}

describe("going through what needs you", () => {
  const held = (issue: number) => heldUp({ run: `o__r__${issue}__1`, title: `run ${issue}`, reason: `why ${issue}` });
  const two = (held_up = [held(1), held(2)]) => fleet({ factory: { p1: status("p1", { runs: [holding(5)], held_up }) } });
  const view = () => screen.queryByRole("dialog", { name: "NEED YOU" });
  const card = (name: string) => screen.getByRole("article", { name });

  it("opens on the first card from the column's header, and Esc goes back to the board with the card it was on selected", async () => {
    await showFlow(two());
    fireEvent.click(screen.getByRole("button", { name: "Go through what needs you, one by one" }));
    expect(within(view()!).getByRole("heading", { name: "run 1" })).toBeDefined();
    fireEvent.keyDown(view()!, { key: "j" });
    expect(within(view()!).getByRole("heading", { name: "run 2" })).toBeDefined();
    fireEvent.keyDown(view()!, { key: "Escape" });
    expect(view()).toBeNull();
    expect(card("run 2").getAttribute("aria-current")).toBe("true");
    expect(document.activeElement).toBe(card("run 2"));
    expect(screen.queryByRole("complementary", { name: "Peek" })).toBeNull();
  });

  it("keeps the board still while the view is open, even when the keyboard is on the page behind it", async () => {
    await showFlow(two());
    fireEvent.click(card("run 1"));
    fireEvent.click(screen.getByRole("button", { name: "Close peek" }));
    fireEvent.keyDown(document.body, { key: "a" });
    for (const key of ["j", " "]) fireEvent.keyDown(document.body, { key });
    expect(view()).not.toBeNull();
    expect(screen.getAllByRole("article", { hidden: true }).filter((one) => one.getAttribute("aria-current") === "true").map((one) => one.getAttribute("aria-label"))).toEqual(["run 1"]);
    expect(screen.queryByRole("complementary", { name: "Peek", hidden: true })).toBeNull();
  });

  it("goes back to the board on the new card of an issue the factory took up again", async () => {
    const setView = await showLive(two());
    fireEvent.click(card("run 2"));
    fireEvent.keyDown(document.body, { key: "a" });
    act(() => setView(fleet({ factory: { p1: status("p1", { runs: [holding(5), holding(2, ME, { run: "o__r__2__2", title: "run 2" })], held_up: [held(1)] }) } })));
    expect(within(view()!).getByText("It no longer needs you. It is in Building now.")).toBeDefined();
    fireEvent.keyDown(view()!, { key: "Escape" });
    expect(card("run 2").getAttribute("aria-current")).toBe("true");
    expect(document.activeElement).toBe(card("run 2"));
  });

  it("gives the keyboard to the first card when the one it was on has left the board", async () => {
    const [first, second] = [two(), two([held(1)])];
    const setView = await showLive(first);
    fireEvent.click(card("run 2"));
    fireEvent.keyDown(document.body, { key: "a" });
    act(() => setView(second));
    expect(within(view()!).getByText("It no longer needs you, and it has left the board.")).toBeDefined();
    fireEvent.keyDown(view()!, { key: "Escape" });
    await act(() => new Promise((go) => setTimeout(go, 20)));
    expect(document.activeElement).toBe(card("run 1"));
  });

  it("finds the issue's new card behind a machine filter, and lifts the filter to go back to it", async () => {
    const [first, second] = [{ runs: [holding(5)], held_up: [{ ...held(1), machine: ME }] }, { runs: [holding(5)], ready: [ready(1)] }].map((parts) => fleet({ factory: { p1: status("p1", parts) } }));
    const setView = await showLive(first);
    act(() => setFlowFilter({ machine: ME }));
    fireEvent.keyDown(document.body, { key: "a" });
    act(() => setView(second));
    expect(within(view()!).getByText("It no longer needs you. It is in Up next now.")).toBeDefined();
    fireEvent.keyDown(view()!, { key: "Escape" });
    const back = await screen.findByRole("article", { name: "issue 1" });
    await waitFor(() => expect(back.getAttribute("aria-current")).toBe("true"));
    expect(document.activeElement).toBe(back);
  });

  it("brings the card out from behind the More row to go back to it, with its peek closed", async () => {
    const building = [11, 12, 13, 14, 15, 16, 17].map((issue) => holding(issue));
    const setView = await showLive(fleet({ factory: { p1: status("p1", { runs: building, held_up: [held(20)] }) } }));
    fireEvent.keyDown(document.body, { key: "a" });
    act(() => setView(fleet({ factory: { p1: status("p1", { runs: [...building, holding(20, ME, { title: "run 20" })] }) } })));
    expect(screen.queryByRole("article", { name: "run 20", hidden: true })).toBeNull();
    fireEvent.keyDown(view()!, { key: "Escape" });
    const back = await screen.findByRole("article", { name: "run 20" });
    await waitFor(() => expect(document.activeElement).toBe(back));
    expect(back.getAttribute("aria-current")).toBe("true");
    expect(screen.queryByRole("complementary", { name: "Peek" })).toBeNull();
  });

  it("opens with A on the selected card, closing its peek, and not while typing", async () => {
    await showFlow(two());
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Filter by project" }), { key: "a" });
    expect(view()).toBeNull();
    fireEvent.click(card("run 2"));
    expect(screen.getByRole("complementary", { name: "Peek" })).toBeDefined();
    fireEvent.keyDown(document.body, { key: "a" });
    expect(within(view()!).getByRole("heading", { name: "run 2" })).toBeDefined();
    expect(screen.queryByRole("complementary", { name: "Peek", hidden: true })).toBeNull();
  });

  it("is not offered while nothing needs you", async () => {
    await showFlow(two([]));
    expect(screen.queryByRole("button", { name: "Go through what needs you, one by one" })).toBeNull();
    fireEvent.keyDown(document.body, { key: "a" });
    expect(view()).toBeNull();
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

  it("counts a ready entry whose blockers were not read as free, as the Flow card does, and one whose blockers were read as waiting", async () => {
    const unread = { p1: status("p1", { runs: [holding(1)], ready: [{ ...ready(10, [3]), blockers_read: false }, { ...ready(11, [3]), blockers_read: true }] }) };
    await showFlow(fleet({ factory: unread }));
    expect(await within(strip()).findByText("1 start as slots free · 1 wait on other issues")).toBeDefined();
  });

  it("shows only claims paused when nothing is ready", async () => {
    const blocked = { p1: status("p1", { runs: [holding(1)], ready: [ready(10, [1])] }) };
    await showFlow(fleet({ factory: blocked }), () => json(200, overview({ paused: true })));
    expect(await within(strip()).findByText("1 wait on other issues · claims paused")).toBeDefined();
    expect(within(strip()).queryByText(/start as slots free/)).toBeNull();
  });

  it("reads the pool mode from the factory's settings, so a spent pool says bulk issues wait", async () => {
    const spent = { p1: { ...status("p1", { runs: [holding(1)], ready: [{ ...ready(10), reason: "held for the pool" }] }), pool: { state: "spent" as const } } };
    await showFlow(fleet({ factory: spent }), () => json(200, overview({ pool: "defer_bulk" })));
    expect(await within(strip()).findByText("1 held back · model pool spent · capacity time unknown · issues without priority:high wait")).toBeDefined();
  });

  it("reads the pool mode from the shared settings when the factory cannot be read", async () => {
    const spent = { p1: { ...status("p1", { runs: [holding(1)], ready: [] }), pool: { state: "spent" as const } } };
    const deferred = settings({ factory: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 4, max_gates: 3, model: "opus", effort: "high", pool: "defer_bulk" } });
    await showFlow(fleet({ factory: spent, settings: deferred }), () => json(500, { error: "down" }));
    expect(await within(strip()).findByText("model pool spent · capacity time unknown · issues without priority:high wait")).toBeDefined();
  });

  it("takes the factory's pool mode as ignore when its settings leave it out, so a spent pool is not held back", async () => {
    const spent = { p1: { ...status("p1", { runs: [holding(1)], ready: [] }), pool: { state: "spent" as const } } };
    await showFlow(fleet({ factory: spent }), () => json(200, overview()));
    expect(await within(strip()).findByText("model pool spent · capacity time unknown · not held back (Settings → Factory)")).toBeDefined();
  });

  it("reads the factory's pool mode before the shared settings' copy", async () => {
    const spent = { p1: { ...status("p1", { runs: [holding(1)], ready: [] }), pool: { state: "spent" as const } } };
    const ignored = settings({ factory: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 4, max_gates: 3, model: "opus", effort: "high", pool: "ignore" } });
    await showFlow(fleet({ factory: spent, settings: ignored }), () => json(200, overview({ pool: "defer_bulk" })));
    expect(await within(strip()).findByText("model pool spent · capacity time unknown · issues without priority:high wait")).toBeDefined();
  });

  it("says only the pool state when neither the factory nor the shared settings give a pool mode", async () => {
    const spent = { p1: { ...status("p1", { runs: [holding(1)], ready: [] }), pool: { state: "spent" as const } } };
    await showFlow(fleet({ factory: spent }), () => json(500, { error: "down" }));
    expect(await within(strip()).findByText("model pool spent · capacity time unknown")).toBeDefined();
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
    await showFlow(fleet({ factory, held, settings: settings({ project_factory: { p1: { on: true, paused: false, logins: ["bot"], login: "bot", priority: "normal" } } }) }, { machines }));
    const groups = within(within(strip()).getByRole("list", { name: "Machines" })).getAllByRole("listitem");
    expect(groups.map((g) => g.textContent)).toEqual(["w1", "trilogyoffline", "personalpaused", "cipaused"]);
    expect(groups.map((g) => g.querySelectorAll("[data-slot-bar]").length)).toEqual([2, 0, 1, 0]);
    expect(within(groups[1]).getByText("offline").className).toContain("text-(--flow-dim)");
    expect(within(groups[2]).getByText("paused").className).toContain("text-(--flow-dim)");
    expect(groups.map((g) => g.getAttribute("title"))).toEqual([
      "foundry-w1",
      "trilogy-mac is offline",
      "personal is paused for the factory: it holds no GitHub login. Tasks you start still run here.",
      "foundry-ci-box is paused: its session limit is 0.",
    ]);
  });

  it("does not call a machine with no GitHub login paused while no project's factory is on", async () => {
    const machines = [machine("m1", "studio"), machine("m2", "rack", { limits: { max_sessions: 0, max_load_per_core: 1, min_free_disk: 0 } })];
    const none = { ...bot, logins: [] };
    await showFlow(fleet({ held: { m1: none, m2: none }, factory: { p1: status("p1", { ready: [ready(10)] }) } }, { machines }));
    const groups = within(within(strip()).getByRole("list", { name: "Machines" })).getAllByRole("listitem");
    expect(groups.map((g) => g.textContent)).toEqual(["studio", "rackpaused"]);
    expect(groups.map((g) => g.getAttribute("title"))).toEqual(["studio", "rack is paused: its session limit is 0."]);
    fireEvent.click(within(strip()).getByRole("button", { name: /^SLOTS/ }));
    const idle = within(screen.getByRole("list", { name: "Machines with no run" })).getAllByRole("listitem");
    expect(idle.map((row) => row.textContent)).toEqual(["studio is online", "rack is paused: its session limit is 0."]);
  });

  it("calls a machine with no GitHub login paused while a project has only Overflow to Vims on", async () => {
    const onVims = settings({ project_host: { p1: { on: true, paused: false, login: "bot", kind: "vims", template: "t", gate_template: "g" } } });
    await showFlow(fleet({ held: { m1: { ...bot, logins: [] } }, factory: { p1: status("p1", { ready: [ready(10)] }) }, settings: onVims }, { machines: [machine("m1", "studio")] }));
    expect(within(within(strip()).getByRole("list", { name: "Machines" })).getAllByRole("listitem")[0].textContent).toBe("studiopaused");
    fireEvent.click(within(strip()).getByRole("button", { name: /^SLOTS/ }));
    expect(within(screen.getByRole("list", { name: "Machines with no run" })).getByText(/^studio is paused for the factory/)).toBeDefined();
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
    const upNext = screen.getByRole("region", { name: "Up next" });
    const said = await within(upNext).findByText("Could not read the factory");
    expect(said.className).toContain("text-(--flow-err)");
    expect(within(strip()).getByText("1")).toBeDefined();
    expect(within(strip()).queryByText(/\//)).toBeNull();
  });

  it("reads the factory again while it could not, and drops the error once a read succeeds", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let answers = 0;
    await showFlow(fleet({ factory: busy }), () => (answers++ === 0 ? json(500, { error: "down" }) : json(200, overview())));
    const upNext = screen.getByRole("region", { name: "Up next" });
    await within(upNext).findByText("Could not read the factory");
    await act(async () => {
      vi.advanceTimersByTime(10_000);
    });
    await waitFor(() => expect(within(upNext).queryByText("Could not read the factory")).toBeNull());
    expect(answers).toBe(2);
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    expect(answers).toBe(2);
    vi.useRealTimers();
  });
});

describe("flow launchpad", () => {
  it("shows the launchpad in place of the columns on an empty fleet, with its seven props, and keeps the strip", async () => {
    const started = vi.fn();
    const openJump = vi.fn();
    const state = { factory: { p1: status("p1") } };
    const shown = fleet(state);
    await showFlow(shown, undefined, { started, openJump });
    expect(screen.getByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
    expect(screen.queryByRole("heading", { name: "NEED YOU" })).toBeNull();
    expect(strip()).toBeDefined();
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

  it("places the launchpad in its own positioned area below the strip", async () => {
    await showFlow(fleet({ factory: { p1: status("p1") } }));
    const area = screen.getByRole("heading", { name: "What should Claude work on?" }).parentElement!;
    expect(area.className).toMatch(/\brelative\b/);
    expect(area.className).toMatch(/\bflex-1\b/);
    expect(area.contains(strip())).toBe(false);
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
        {flowTree(arrived ? after : before)}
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
    await renderApp(<Arriving before={before} after={after} routes={routes} />, "/");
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
    await open("/");
    const headers = document.querySelectorAll("header");
    expect(headers).toHaveLength(1);
    const bar = within(headers[0] as HTMLElement);
    expect(bar.getByRole("navigation", { name: "Foundry" })).toBeDefined();
    expect(bar.queryByRole("button", { name: /Sessions/ })).toBeNull();
    expect(bar.queryByRole("link", { name: "Board" })).toBeNull();
    expect(bar.getByRole("link", { name: "Flow, 1 needs you" }).getAttribute("href")).toBe("/");
    expect(bar.getByRole("link", { name: "Foundry" }).getAttribute("href")).toBe("/");
    expect(bar.getByRole("link", { name: "Machines" }).getAttribute("href")).toBe("/machines");
    expect(bar.getByRole("link", { name: "Director" }).getAttribute("href")).toBe("/director");
    expect(bar.getByRole("link", { name: "Settings" }).getAttribute("href")).toBe("/settings");
    expect(bar.getAllByRole("link").map((l) => l.textContent)).toEqual(["Foundry", "Flow", "Machines", "Director", "Settings"]);
    expect(bar.getByRole("button", { name: "Jump to" }).textContent).toContain("Jump to anything");
    expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual(["NEED YOU", "UP NEXT", "BUILDING", "GATE", "READY FOR MERGE"]);
  });

  describe("the light theme", () => {
    it("draws the top bar's Foundry logo through flow-accent-icon, not a fixed accent text colour", async () => {
      await open("/");
      const logo = screen.getByRole("link", { name: "Foundry" }).querySelector("svg");
      expect(logo?.getAttribute("class")?.split(" ")).toContain("flow-accent-icon");
      expect(logo?.getAttribute("class") ?? "").not.toContain("text-(--flow-accent)");
    });
  });

  it("rings the Jump to button with the focus outline, keeping the border colour only while it is not focused, and narrows it below lg so the nav fits", async () => {
    await open("/");
    const jump = within(document.querySelector("header") as HTMLElement).getByRole("button", { name: "Jump to" });
    const classes = jump.className.split(" ");
    expect(classes).toContain("not-focus-visible:outline-(--flow-border)");
    expect(classes).not.toContain("outline-(--flow-border)");
    expect(classes).toEqual(expect.arrayContaining(["md:w-48", "lg:w-70"]));
    expect(classes).not.toContain("md:w-70");
  });

  it.each(["/", "/machines", "/settings"])("renders the flow top bar, and no next-up strip or Sessions list, on %s", async (path) => {
    localStorage.setItem("foundry.sessions", "docked");
    await open(path);
    expect(screen.getAllByRole("navigation", { name: "Foundry" })).toHaveLength(1);
    expect(topBar().getByRole("link", { name: /^Flow/ })).toBeDefined();
    expect(screen.queryByRole("link", { name: /Next that needs you/ })).toBeNull();
    expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();
    expect(screen.queryByText("No terminal needs you")).toBeNull();
  });

  it("renders the board for a path no route knows, such as an old /factory link", async () => {
    const router = await open("/factory");
    expect(router.state.location.pathname).toBe("/factory");
    expect(await screen.findByRole("heading", { name: "NEED YOU" })).toBeDefined();
    expect(document.querySelectorAll("header")).toHaveLength(1);
  });

  it("opens no Sessions list on Cmd+B", async () => {
    localStorage.setItem("foundry.sessions", "docked");
    const router = await open("/");
    fireEvent.keyDown(window, { key: "b", metaKey: true });
    expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();
    await act(() => router.navigate({ to: "/machines" }));
    fireEvent.keyDown(window, { key: "b", metaKey: true });
    expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();
  });

  it("offers no Sessions command in the palette", async () => {
    await open("/machines");
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "Sessions" } });
    expect(
      within(dialog)
        .queryAllByRole("option")
        .filter((o) => o.textContent?.includes("Every terminal in the fleet by state")),
    ).toHaveLength(0);
  });

  it("on a phone, shows the Flow, Machines and Settings tabs and no Sessions tab", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false }));
    const router = await open("/machines");
    const nav = within(screen.getByRole("navigation", { name: "Home" }));
    expect(nav.queryByRole("button", { name: "Sessions" })).toBeNull();
    fireEvent.click(nav.getByRole("link", { name: /^Flow/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();
  });

  it("follows the top bar's links", async () => {
    const router = await open("/");
    const bar = within(document.querySelector("header") as HTMLElement);
    fireEvent.click(bar.getByRole("link", { name: "Machines" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/machines"));
    expect(screen.getAllByRole("navigation", { name: "Foundry" })).toHaveLength(1);
    expect(topBar().getByRole("link", { name: /^Flow/ })).toBeDefined();
    expect(topBar().queryByRole("link", { name: /^Board/ })).toBeNull();
  });

  it("goes to settings and back to / from the top bar", async () => {
    const router = await open("/");
    fireEvent.click(topBar().getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/settings"));
    fireEvent.click(topBar().getByRole("link", { name: "Foundry" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    fireEvent.click(topBar().getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/settings"));
    fireEvent.click(topBar().getByRole("link", { name: "Flow, 1 needs you" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(topBar().getByRole("link", { name: "Flow, 1 needs you" })).toBeDefined();
  });

  it("opens Jump to and New task from the top bar", async () => {
    await open("/");
    const bar = within(document.querySelector("header") as HTMLElement);
    fireEvent.click(bar.getByRole("button", { name: "Jump to" }));
    expect(await screen.findByRole("dialog", { name: "Jump to" })).toBeDefined();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
    fireEvent.click(bar.getByRole("button", { name: "New task" }));
    expect(await screen.findByRole("dialog", { name: "New task" })).toBeDefined();
  });

  it("shows the disconnected notice once on /", async () => {
    await open("/");
    act(() => sockets("/api/events").at(-1)!.end(1006));
    expect(screen.getAllByText(/Lost the daemon/)).toHaveLength(1);
  });
});

const shipping = (): Shipping => ({
  branch: "first",
  pushed: true,
  unpushed: 0,
  pr: { number: 5, title: "t", url: "https://github.com/o/r/pull/5", state: "open", draft: false, checks: "none", review: "none" },
  unreachable: false,
});

const manualView = (id: string, name: string, state: "idle" | "working" = "idle", extra: Partial<WorkspaceView> = {}): WorkspaceView => ({
  id,
  name,
  branch: name,
  base: "abc1234",
  project: "demo",
  projectId: "p1",
  sessions: [{ id: `s-${id}`, model: "opus", name: `s-${id}`, state, terminal: `t-${id}` }],
  shells: [],
  ...extra,
});

describe("what holds work back", () => {
  const next = () => screen.getByRole("region", { name: "Up next" });
  const view = () => screen.queryByRole("dialog", { name: "WHAT HOLDS WORK BACK" });
  const chain = () => fleet({ factory: { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: [ready(10), ready(11, [1]), ready(12, [11]), ready(13, [10])] }) } });

  it("opens from the Up next header and with W, and goes back to the board with W or Esc", async () => {
    await showFlow(chain());
    fireEvent.click(within(next()).getByRole("button", { name: "What holds work back" }));
    expect(within(view()!).getByText("3 issues wait on 2 others")).toBeDefined();
    fireEvent.keyDown(document.activeElement!, { key: "w" });
    expect(view()).toBeNull();
    fireEvent.keyDown(document.body, { key: "w" });
    expect(view()).not.toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(view()).toBeNull();
  });

  it.each(["w", "Escape"])("gives the keyboard back to the selected card with %s, or to the button that opened it", async (key) => {
    await showFlow(chain());
    const opener = within(next()).getByRole("button", { name: "What holds work back" });
    act(() => opener.focus());
    fireEvent.click(opener);
    fireEvent.keyDown(document.activeElement!, { key });
    await act(() => new Promise((go) => setTimeout(go, 20)));
    expect(document.activeElement).toBe(opener);
    act(() => opener.blur());
    fireEvent.keyDown(document.body, { key: "j" });
    const card = document.activeElement!;
    expect(card.getAttribute("aria-current")).toBe("true");
    fireEvent.keyDown(card, { key: "w" });
    expect(view()!.contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(document.activeElement!, { key });
    await act(() => new Promise((go) => setTimeout(go, 20)));
    expect(document.activeElement).toBe(card);
    act(() => opener.focus());
    fireEvent.click(opener);
    fireEvent.keyDown(document.activeElement!, { key });
    await act(() => new Promise((go) => setTimeout(go, 20)));
    expect(document.activeElement).toBe(card);
  });

  it("goes to the card of the run that holds the work back, with its peek open", async () => {
    await showFlow(chain());
    fireEvent.keyDown(document.body, { key: "w" });
    fireEvent.click(within(view()!).getByRole("button", { name: /one.*holds back 2/ }));
    expect((await screen.findByRole("complementary", { name: "Peek" })).textContent).toContain("o__r__1__1");
    expect(view()).toBeNull();
  });

  it("shows the Postponed group and gives a postponed blocker the keyboard", async () => {
    await showFlow(fleet({ factory: { p1: status("p1", { ready: [{ ...ready(10), postponed: true }, ready(11, [10])] }) } }));
    expect(screen.queryByRole("article", { name: ready(10).title })).toBeNull();
    fireEvent.click(within(next()).getByRole("button", { name: "What holds work back" }));
    fireEvent.click(within(view()!).getByRole("button", { name: /holds back 1/ }));
    const card = await screen.findByRole("article", { name: ready(10).title });
    await act(() => new Promise((go) => setTimeout(go, 20)));
    expect(document.activeElement).toBe(card);
  });

  it("is not offered while every entry only waits for a slot", async () => {
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1)], ready: [ready(10)] }) } }));
    expect(within(next()).queryByRole("button", { name: "What holds work back" })).toBeNull();
    fireEvent.keyDown(document.body, { key: "w" });
    expect(view()).toBeNull();
  });

  it("is offered when the factory gives a ready entry another reason to wait, and says it", async () => {
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1)], ready: [{ ...ready(10), reason: "the pool is low" }] }) } }));
    fireEvent.click(within(next()).getByRole("button", { name: "What holds work back" }));
    expect(within(view()!).getByText(/the pool is low/)).toBeDefined();
  });
});

describe("flow cards", () => {
  const column = (name: string) => screen.getByRole("region", { name });
  const cards = (name: string) => within(column(name)).queryAllByRole("article");
  const many = (from: number, count: number, blocked: number[] = []) => Array.from({ length: count }, (_, i) => ready(from + i, blocked));

  it("fills each column with its cards and its header from the board", async () => {
    const factory = {
      p1: status("p1", {
        runs: [holding(1, ME, { title: "one", minutes_used: 10 }), holding(2, ME, { title: "two", minutes_used: 20 }), holding(3, ME, { title: "three", gating: true, holds_gate: true })],
        ready: [ready(10), ready(11, [3])],
      }),
    };
    await showFlow(fleet({ factory }));
    expect(cards("Building").map((c) => c.getAttribute("aria-label"))).toEqual(["one", "two"]);
    expect(within(column("Building")).getByText("2")).toBeDefined();
    expect(within(column("Building")).getByText("avg 15 min")).toBeDefined();
    expect(cards("Up next").map((c) => c.getAttribute("aria-label"))).toEqual(["issue 10"]);
    expect(within(column("Up next")).getByText("+1 blocked")).toBeDefined();
    expect(cards("Gate").map((c) => c.getAttribute("aria-label"))).toEqual(["three"]);
    expect(cards("Need you")).toHaveLength(0);
  });

  it("leaves the Gate qualifier out until the factory settings answer", async () => {
    let release = () => {};
    const answered = new Promise<Response>((resolve) => (release = () => resolve(json(200, overview()))));
    const factory = { p1: status("p1", { runs: [holding(3, ME, { title: "three", gating: true, holds_gate: true })] }) };
    await showFlow(fleet({ factory }), undefined, {}, { "GET /api/factory": () => answered });
    expect(cards("Gate")).toHaveLength(1);
    expect(within(column("Gate")).queryByText(/gates/)).toBeNull();
    await act(async () => release());
    expect(await within(column("Gate")).findByText("gates 1 of 3")).toBeDefined();
  });

  it("shows the Next card, Then places 2 to 15 and a dashed More row of the rest that are ready, which expands the column", async () => {
    const factory = { p1: status("p1", { runs: [holding(1)], ready: [...many(10, 18), ...many(40, 3, [2])] }) };
    await showFlow(fleet({ factory }));
    expect(cards("Up next").map((c) => c.getAttribute("aria-label"))).toEqual(many(10, 15).map((r) => r.title));
    const more = within(column("Up next")).getByRole("button", { name: "3 more ready" });
    expect(more.className).toContain("outline-dashed");
    fireEvent.click(more);
    expect(cards("Up next").map((c) => c.getAttribute("aria-label"))).toEqual(many(10, 18).map((r) => r.title));
    expect(within(column("Up next")).queryByRole("button", { name: /more/ })).toBeNull();
  });

  it("shows six Building cards and a More row for the rest", async () => {
    const runs = Array.from({ length: 8 }, (_, i) => holding(i + 1, ME, { title: `run ${i + 1}` }));
    await showFlow(fleet({ factory: { p1: status("p1", { runs }) } }));
    expect(cards("Building")).toHaveLength(6);
    fireEvent.click(within(column("Building")).getByRole("button", { name: "2 more building" }));
    expect(cards("Building")).toHaveLength(8);
  });

  it("goes to a run on an offline machine that is behind the More row", async () => {
    const runs = Array.from({ length: 8 }, (_, i) => holding(i + 1, i === 7 ? OTHER : ME, { title: `run ${i + 1}` }));
    await showFlow(fleet({ factory: { p1: status("p1", { runs }) } }, { machines: [machine(ME, "studio"), machine(OTHER, "rack-1", { status: "offline" })] }));
    expect(screen.queryByRole("article", { name: "run 8" })).toBeNull();
    fireEvent.click(within(column("Building")).getByRole("button", { name: "1 on an offline machine: go to the next" }));
    const far = screen.getByRole("article", { name: "run 8" });
    expect(far.getAttribute("aria-current")).toBe("true");
    expect(document.activeElement).toBe(far);
  });

  it("shows exactly fifteen Up next and six Building cards with no More row", async () => {
    const runs = Array.from({ length: 6 }, (_, i) => holding(i + 1, ME, { title: `run ${i + 1}` }));
    await showFlow(fleet({ factory: { p1: status("p1", { runs, ready: many(10, 15) }) } }));
    expect(cards("Up next")).toHaveLength(15);
    expect(cards("Building")).toHaveLength(6);
    expect(within(column("Up next")).queryByRole("button", { name: /more|blocked/ })).toBeNull();
    expect(within(column("Building")).queryByRole("button", { name: /more/ })).toBeNull();
  });

  it("shows every card in the other columns", async () => {
    const runs = Array.from({ length: 8 }, (_, i) => holding(i + 1, ME, { title: `gate ${i + 1}`, gating: true, holds_gate: true }));
    await showFlow(fleet({ factory: { p1: status("p1", { runs }) } }));
    expect(cards("Gate")).toHaveLength(8);
    expect(within(column("Gate")).queryByRole("button", { name: /more/ })).toBeNull();
  });

  it("gives a Building card its project's typical time for the progress bar", async () => {
    const factory = { p1: { ...status("p1", { runs: [holding(1, ME, { title: "one", minutes_used: 15 })] }), typical_minutes: 60 } };
    await showFlow(fleet({ factory }));
    const bar = within(column("Building")).getByRole("progressbar");
    expect((bar.firstElementChild as HTMLElement).style.width).toBe("25%");
  });

  it("moves an idle manual workspace to Ready for merge once its PR read says open", async () => {
    const machines = [machine(ME, "studio", { workspaces: [manualView("w1", "first")] })];
    const records = [workspace(ME, "w1", "first"), terminal(ME, "t-w1", "w1"), session(ME, "s-w1", "w1", "t-w1", "idle")];
    await showFlow(fleet({ factory: busy, records }, { machines }), undefined, {}, { "POST /api/workspaces/:id/pr": () => json(200, shipping()) });
    expect(await within(column("Ready for merge")).findByRole("article", { name: "first" })).toBeDefined();
    expect(cards("Need you")).toHaveLength(0);
    expect(screen.queryByText("PR read failed")).toBeNull();
  });
});

describe("flow PR reads", () => {
  function Harness() {
    const [version, setVersion] = useState(1);
    const [, setTick] = useState(0);
    const machines = [machine(ME, "studio", { workspaces: [manualView("w1", "first"), manualView("w2", "fac", "working", { factory: { run: "o__r__1__1" } })] })];
    const records = [
      workspace(ME, "w1", "first"),
      terminal(ME, "t-w1", "w1"),
      session(ME, "s-w1", "w1", "t-w1", "idle", { version }),
      workspace(ME, "w2", "fac"),
      terminal(ME, "t-w2", "w2"),
      session(ME, "s-w2", "w2", "t-w2", "working"),
    ];
    return (
      <>
        <button type="button" onClick={() => setVersion((v) => v + 1)}>
          Bump
        </button>
        <button type="button" onClick={() => setTick((t) => t + 1)}>
          Rerender
        </button>
        {flowTree(fleet({ factory: busy, records }, { machines }))}
      </>
    );
  }

  afterEach(() => {
    vi.useRealTimers();
    focusManager.setFocused(undefined);
    onlineManager.setOnline(true);
  });

  it("reads a manual workspace's PR once, and again only when its records' version changes", async () => {
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => json(200, shipping()) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    await renderApp(<Harness />, "/");
    await waitFor(() => expect(reads("w1")).toBe(1));
    fireEvent.click(screen.getByRole("button", { name: "Rerender" }));
    act(() => {
      focusManager.setFocused(false);
      focusManager.setFocused(true);
      onlineManager.setOnline(false);
      onlineManager.setOnline(true);
    });
    await new Promise((r) => setTimeout(r, 20));
    expect(reads("w1")).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: "Bump" }));
    await waitFor(() => expect(reads("w1")).toBe(2));
    vi.useFakeTimers({ shouldAdvanceTime: true });
    act(() => vi.advanceTimersByTime(30 * 60_000));
    await act(async () => {});
    expect(reads("w1")).toBe(2);
    expect(reads("w2")).toBe(0);
  });

  it("reads no PR for, and shows no card of, a factory run's workspace whose project's factory status has not arrived", async () => {
    const machines = [machine(ME, "studio", { workspaces: [manualView("w1", "first"), manualView("w3", "fac/12-1", "idle", { statusUnknown: true }), manualView("w7", "fac/12-1-g1", "idle", { statusUnknown: true, branch: null })] })];
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => json(200, shipping()) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    await renderApp(flowTree(fleet({ factory: busy }, { machines })), "/");
    await waitFor(() => expect(reads("w1")).toBe(1));
    await new Promise((r) => setTimeout(r, 20));
    expect(reads("w3")).toBe(0);
    expect(reads("w7")).toBe(0);
    expect(screen.queryByText("fac/12-1")).toBeNull();
    expect(screen.queryByText("fac/12-1-g1")).toBeNull();
    screen.getByText("first");
  });

  it("reads no PR for, and shows no card of, a factory-on project's run workspace while the board is drawn from remembered state, but shows one made by hand or in a project without the factory", async () => {
    const machines = [machine(ME, "studio", { workspaces: [manualView("w1", "fac/30-1", "idle", { projectId: "p2" }), manualView("w4", "fac/12-1-g1", "idle", { branch: null }), manualView("w8", "fac/8-1-f1", "idle", { branch: "feat/pr-12" }), manualView("w5", "by hand")] })];
    const on = settings({ project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } });
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => json(200, shipping()) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    await renderApp(flowTree(fleet({ factory: undefined, settings: on }, { machines })), "/");
    await waitFor(() => expect(reads("w1")).toBe(1));
    await new Promise((r) => setTimeout(r, 20));
    await waitFor(() => expect(reads("w5")).toBe(1));
    expect(reads("w4")).toBe(0);
    expect(reads("w8")).toBe(0);
    expect(screen.queryByText("fac/12-1-g1")).toBeNull();
    expect(screen.queryByText("fac/8-1-f1")).toBeNull();
    screen.getByText("fac/30-1");
    screen.getByText("by hand");
  });

  it("reads a PR for, and shows a card of, a hand-made workspace whose project's factory status never arrives", async () => {
    const machines = [machine(ME, "studio", { workspaces: [manualView("w6", "by hand", "idle", { statusUnknown: true })] })];
    const on = settings({ project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } });
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => json(200, shipping()) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    await renderApp(flowTree(fleet({ factory: {}, settings: on }, { machines })), "/");
    await waitFor(() => expect(reads("w6")).toBe(1));
    screen.getByText("by hand");
  });

  it("reads a PR for, and shows a card of, a factory-on project's run workspace once its factory status has arrived", async () => {
    const machines = [machine(ME, "studio", { workspaces: [manualView("w4", "fac/12-1")] })];
    const on = settings({ project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } });
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => json(200, shipping()) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    await renderApp(flowTree(fleet({ factory: busy, settings: on }, { machines })), "/");
    await waitFor(() => expect(reads("w4")).toBe(1));
    screen.getByText("fac/12-1");
  });

  it("says a failed PR read on the card and reads it again after a minute, then moves the card to Ready for merge", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let answers = 0;
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => (answers++ === 0 ? json(503, { error: "offline" }) : json(200, shipping())) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    const column = (name: string) => screen.getByRole("region", { name });
    await renderApp(<Harness />, "/");
    await waitFor(() => expect(reads("w1")).toBe(1));
    const failing = await within(column("Need you")).findByRole("article", { name: "first" });
    await waitFor(() => expect(within(failing).getByText("PR read failed").className).toContain("text-(--flow-warn)"));
    await act(async () => {
      vi.advanceTimersByTime(59_000);
    });
    expect(reads("w1")).toBe(1);
    await act(async () => {
      vi.advanceTimersByTime(1_000);
    });
    await waitFor(() => expect(reads("w1")).toBe(2));
    const moved = await within(column("Ready for merge")).findByRole("article", { name: "first" });
    expect(within(moved).queryByText("PR read failed")).toBeNull();
    expect(screen.queryByText("PR read failed")).toBeNull();
    await act(async () => {
      vi.advanceTimersByTime(5 * 60_000);
    });
    expect(reads("w1")).toBe(2);
  });

  it("keeps saying the PR read failed while the read is tried again", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let answers = 0;
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => (answers++ === 0 ? json(503, { error: "offline" }) : new Promise<Response>(() => {})) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    await renderApp(<Harness />, "/");
    const failing = await within(screen.getByRole("region", { name: "Need you" })).findByRole("article", { name: "first" });
    await waitFor(() => expect(within(failing).getByText("PR read failed")).toBeDefined());
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    await waitFor(() => expect(reads("w1")).toBe(2));
    await act(async () => {});
    expect(within(screen.getByRole("region", { name: "Need you" })).getByText("PR read failed")).toBeDefined();
  });

  it("reads a PR again every minute while each read fails", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => json(503, { error: "offline" }) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    await renderApp(<Harness />, "/");
    await waitFor(() => expect(reads("w1")).toBe(1));
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    await waitFor(() => expect(reads("w1")).toBe(2));
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    await waitFor(() => expect(reads("w1")).toBe(3));
    expect(screen.getByText("PR read failed")).toBeDefined();
  });

  it.each([404, 400])("does not read a PR again when its read answers %i, the workspace being gone, and says the read failed", async (status) => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => json(status, { error: "no such workspace" }) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    await renderApp(<Harness />, "/");
    await waitFor(() => expect(reads("w1")).toBe(1));
    await waitFor(() => expect(screen.getByText("PR read failed")).toBeDefined());
    await act(async () => {
      vi.advanceTimersByTime(5 * 60_000);
    });
    expect(reads("w1")).toBe(1);
  });

  it("reads a PR again after a minute when a version-change read fails after a success, and keeps the card on its last known PR meanwhile", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let answers = 0;
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => (answers++ === 1 ? json(503, { error: "offline" }) : json(200, shipping())) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    const column = (name: string) => screen.getByRole("region", { name });
    await renderApp(<Harness />, "/");
    expect(await within(column("Ready for merge")).findByRole("article", { name: "first" })).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Bump" }));
    await waitFor(() => expect(reads("w1")).toBe(2));
    await act(async () => {});
    expect(within(column("Ready for merge")).getByRole("article", { name: "first" })).toBeDefined();
    expect(screen.queryByText("PR read failed")).toBeNull();
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    await waitFor(() => expect(reads("w1")).toBe(3));
    await act(async () => {
      vi.advanceTimersByTime(5 * 60_000);
    });
    expect(reads("w1")).toBe(3);
    expect(within(column("Ready for merge")).getByRole("article", { name: "first" })).toBeDefined();
  });

  it("does not read a successful PR again when a minute passes", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => json(200, shipping()) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    await renderApp(<Harness />, "/");
    await waitFor(() => expect(reads("w1")).toBe(1));
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    expect(reads("w1")).toBe(1);
    expect(screen.queryByText("PR read failed")).toBeNull();
  });

  it("shows no PR read failed while the read is pending", async () => {
    fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => new Promise<Response>(() => {}) });
    await renderApp(<Harness />, "/");
    expect(await within(screen.getByRole("region", { name: "Need you" })).findByRole("article", { name: "first" })).toBeDefined();
    expect(screen.queryByText("PR read failed")).toBeNull();
  });

  it("reads the PR of a manual task relayed from a host, and not of one being removed", async () => {
    const relay = (id: string, ws: string): HostSession => ({
      session: id,
      generation: 1,
      owner: ME,
      workspace: ws,
      project: "p1",
      task: { kind: "manual" },
      state: "idle",
      offset: 0,
      prompts: 0,
      steps: { launch: 0, capture: 0, kill: 0, wake: 0 },
      keyboard: { holder: "person" },
      power: "running",
    });
    const made = (ws: string, extra: Partial<ManualWorkspace> = {}): ManualWorkspace => ({ workspace: ws, owner: ME, name: `task ${ws}`, project: "p1", branch: "b", source: "main", power: "running", ...extra });
    const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => json(200, shipping()) });
    const reads = (ws: string) => daemon.reads.filter((r) => r.url.endsWith(`/api/workspaces/${ws}/pr`)).length;
    const state = fleet({ factory: busy, hostSessions: [relay("v1", "h1"), relay("v2", "h2"), relay("v3", "h3")], hostWorkspaces: [made("h1"), made("h2", { removed: true }), made("h3", { removal_asked: true })] });
    await renderApp(flowTree(state), "/");
    await waitFor(() => expect(reads("h1")).toBe(1));
    await new Promise((r) => setTimeout(r, 20));
    expect(reads("h2")).toBe(0);
    expect(reads("h3")).toBe(0);
  });
});

describe("selecting a card and the peek", () => {
  const studio = () => machine(ME, "studio", { workspaces: [manualView("w1", "first", "working")] });
  const records = [workspace(ME, "w1", "first"), terminal(ME, "t-w1", "w1"), session(ME, "s-w1", "w1", "t-w1", "working")];
  const factory = { p1: status("p1", { runs: [holding(1, ME, { title: "one" }), holding(2, ME, { title: "two" }), holding(3, ME, { title: "three", gating: true, holds_gate: true })], ready: [ready(10)] }) };
  const articles = () => screen.getAllByRole("article");
  const card = (name: string) => screen.getByRole("article", { name });
  const selected = () => articles().filter((a) => a.getAttribute("aria-current") === "true").map((a) => a.getAttribute("aria-label"));
  const peeked = () => screen.queryByRole("complementary", { name: "Peek" })?.querySelector("span")?.textContent ?? null;
  const press = (key: string, target: Element = document.body, extra: Record<string, boolean> = {}) => fireEvent.keyDown(target, { key, ...extra });

  async function showBoard(routes: Parameters<typeof fakeDaemon>[0] = {}) {
    return showFlow(fleet({ factory, records }, { machines: [studio()] }), undefined, {}, routes);
  }

  it("selects a run card on click, strokes it in the accent at 1.5 px and opens its peek", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    expect(selected()).toEqual(["one"]);
    expect(card("one").className).toContain("outline-[1.5px]");
    expect(card("two").className).not.toContain("outline-(--flow-accent)");
    expect(peeked()).toBe("o__r__1__1");
  });

  it("marks the selected card, and only it, with aria-current", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    expect(card("one").getAttribute("aria-current")).toBe("true");
    for (const other of articles().filter((a) => a !== card("one"))) expect(other.hasAttribute("aria-current")).toBe(false);
    press("j");
    expect(card("two").getAttribute("aria-current")).toBe("true");
    expect(card("one").hasAttribute("aria-current")).toBe(false);
    expect(articles().filter((a) => a.hasAttribute("aria-current"))).toEqual([card("two")]);
  });

  it("selects a manual workspace card on click and opens its peek", async () => {
    await showBoard();
    fireEvent.click(await screen.findByRole("article", { name: "first" }));
    expect(selected()).toEqual(["first"]);
    expect(peeked()).not.toBeNull();
  });

  it.each([["metaKey"], ["ctrlKey"]])("opens the lead terminal on %s-click without a peek", async (key) => {
    const { router } = await showBoard();
    fireEvent.click(await screen.findByRole("article", { name: "first" }), { [key]: true });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t-w1"));
    expect(peeked()).toBeNull();
  });

  it("opens a ready card's issue in a new tab and selects nothing", async () => {
    const opened = vi.fn();
    vi.stubGlobal("open", opened);
    await showFlow(fleet({ factory, records, settings: settings({ projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }] }) }, { machines: [studio()] }));
    fireEvent.click(card("issue 10"));
    expect(opened).toHaveBeenCalledWith(expect.stringContaining("/issues/10"), "_blank", "noopener,noreferrer");
    expect(selected()).toEqual([]);
    expect(peeked()).toBeNull();
  });

  it("does an alert card's primary action on click and opens no peek", async () => {
    const offline: AttentionItem = { id: "i1", kind: "machine_offline", project: null, machine: "m2", machine_name: "trilogy-mac", what: "Machine offline: trilogy-mac", todo: "start it", terminal: null, issue_url: null, pr_url: null, retryable: false };
    const { router } = await showBoard({ "/api/attention": () => json(200, { items: [offline] }) });
    const need = screen.getByRole("region", { name: "Need you" });
    const alert = await within(need).findByRole("article");
    fireEvent.click(alert);
    await waitFor(() => expect(router.state.location.pathname).toBe("/settings/machines/m2"));
    expect(peeked()).toBeNull();
  });

  it("runs an alert card's primary button on click, as its Retry does", async () => {
    const stuck: AttentionItem = { id: "r1", kind: "run_stuck", project: null, machine: "m1", machine_name: "studio", what: "Run stuck: o/r#42", todo: "retry it", terminal: null, issue_url: null, pr_url: null, retryable: true };
    const { daemon } = await showBoard({ "/api/attention": () => json(200, { items: [stuck] }), "POST /api/attention/:id/retry": () => json(200, {}) });
    const need = screen.getByRole("region", { name: "Need you" });
    fireEvent.click(await within(need).findByRole("article"));
    await waitFor(() => expect(daemon.reads.some((r) => r.method === "POST" && r.url === "/api/attention/r1/retry")).toBe(true));
    expect(peeked()).toBeNull();
  });

  it("opens an alert card's terminal on click when Open is its primary", async () => {
    const waiting: AttentionItem = { id: "i2", kind: "session_waiting", project: null, machine: "m1", machine_name: "studio", what: "Waiting: t7", todo: "answer it", terminal: "t7", issue_url: null, pr_url: null, retryable: false };
    const { router } = await showBoard({ "/api/attention": () => json(200, { items: [waiting] }) });
    const need = screen.getByRole("region", { name: "Need you" });
    fireEvent.click(await within(need).findByRole("article"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t7"));
    expect(peeked()).toBeNull();
  });

  it("does not select a card when a link or button inside it is clicked", async () => {
    await showBoard();
    fireEvent.click(within(card("one")).getByRole("link", { name: "#1" }));
    expect(selected()).toEqual([]);
  });

  it("toggles the peek of the selected card with Space", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    expect(press(" ")).toBe(false);
    expect(peeked()).toBeNull();
    expect(selected()).toEqual(["one"]);
    press(" ");
    expect(peeked()).toBe("o__r__1__1");
  });

  it("opens the selected card's lead terminal with Enter", async () => {
    const { router } = await showBoard();
    fireEvent.click(await screen.findByRole("article", { name: "first" }));
    press("Enter");
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t-w1"));
  });

  it("moves the selection down and up through the cards in column order with J and K, stopping at the ends", async () => {
    await showBoard();
    await screen.findByRole("article", { name: "first" });
    const order = articles().map((a) => a.getAttribute("aria-label"));
    expect(order[0]).toBe("issue 10");
    expect(order.at(-1)).toBe("three");
    press("j");
    expect(selected()).toEqual([order[0]]);
    for (const name of order.slice(1)) {
      press("j");
      expect(selected()).toEqual([name]);
    }
    press("j");
    expect(selected()).toEqual([order.at(-1)]);
    for (const name of order.slice(0, -1).reverse()) {
      press("k");
      expect(selected()).toEqual([name]);
    }
    press("k");
    expect(selected()).toEqual([order[0]]);
  });

  it("moves keyboard focus to the card J or K selects", async () => {
    await showBoard();
    await screen.findByRole("article", { name: "first" });
    const order = articles().map((a) => a.getAttribute("aria-label") ?? "");
    document.body.focus();
    expect(document.activeElement).toBe(document.body);
    press("j");
    expect(document.activeElement).toBe(card(order[0]));
    press("j", document.activeElement ?? document.body);
    expect(selected()).toEqual([order[1]]);
    expect(document.activeElement).toBe(card(order[1]));
    press("k", document.activeElement ?? document.body);
    expect(selected()).toEqual([order[0]]);
    expect(document.activeElement).toBe(card(order[0]));
  });

  it("moves the peek with the selection", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    press("j");
    expect(selected()).toEqual(["two"]);
    expect(peeked()).toBe("o__r__2__1");
  });

  it("counts only the cards shown when J moves past a cut column", async () => {
    const many = Array.from({ length: 17 }, (_, i) => ready(10 + i));
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: many }) } }));
    for (let i = 0; i < 15; i++) press("j");
    expect(selected()).toEqual(["issue 24"]);
    press("j");
    expect(selected()).toEqual(["one"]);
  });

  it("counts the cards a column shows once opened when J moves through it", async () => {
    const many = Array.from({ length: 17 }, (_, i) => ready(10 + i));
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: many }) } }));
    fireEvent.click(screen.getByRole("button", { name: "2 more ready" }));
    for (let i = 0; i < 16; i++) press("j");
    expect(selected()).toEqual(["issue 25"]);
    press("j");
    expect(selected()).toEqual(["issue 26"]);
    press("j");
    expect(selected()).toEqual(["one"]);
  });

  describe("Up next queue", () => {
    const queued = { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: [ready(10), ready(11), { ...ready(12), postponed: true }, ready(13, [10])] }) };
    const walk = (steps: number) => {
      const seen: (string | null)[] = [];
      for (let i = 0; i < steps; i++) {
        press("j");
        seen.push(selected()[0] ?? null);
      }
      return seen;
    };
    const toggle = (group: string) => fireEvent.click(within(screen.getByRole("group", { name: group })).getByRole("button"));

    it("moves J through the Next card and the Then rows and skips the hidden groups", async () => {
      await showFlow(fleet({ factory: queued }));
      expect(walk(3)).toEqual(["issue 10", "issue 11", "one"]);
      press("k");
      expect(selected()).toEqual(["issue 11"]);
    });

    it("moves J and K through the rows of a group once it is shown", async () => {
      await showFlow(fleet({ factory: queued }));
      toggle("Postponed");
      expect(walk(4)).toEqual(["issue 10", "issue 11", "issue 12", "one"]);
      toggle("Waiting on another issue");
      press("k");
      expect(selected()).toEqual(["issue 13"]);
      press("k");
      expect(selected()).toEqual(["issue 12"]);
    });
  });

  it.each(["checkbox", "radio"])("leaves Space and Enter to a focused %s, and still takes J", async (type) => {
    await showBoard();
    fireEvent.click(card("one"));
    const input = document.createElement("input");
    input.type = type;
    document.body.append(input);
    expect(press(" ", input)).toBe(true);
    expect(press("Enter", input)).toBe(true);
    expect(peeked()).toBe("o__r__1__1");
    press("j", input);
    expect(selected()).toEqual(["two"]);
    input.remove();
  });

  it("ignores the keys in a dialog", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    const inside = document.createElement("button");
    dialog.append(inside);
    document.body.append(dialog);
    press(" ", inside);
    press("j", inside);
    press("Enter", inside);
    expect(peeked()).toBe("o__r__1__1");
    expect(selected()).toEqual(["one"]);
    dialog.remove();
  });

  it("ignores the keys in an open menu", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    const menu = document.createElement("div");
    menu.setAttribute("role", "menu");
    const item = document.createElement("div");
    item.setAttribute("role", "menuitem");
    menu.append(item);
    document.body.append(menu);
    press("j", item);
    expect(selected()).toEqual(["one"]);
    press(" ", item);
    expect(peeked()).toBe("o__r__1__1");
    menu.remove();
  });

  it("ignores the keys in a terminal", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    const xterm = document.createElement("div");
    xterm.className = "xterm";
    const helper = document.createElement("textarea");
    const screenRows = document.createElement("div");
    xterm.append(helper, screenRows);
    document.body.append(xterm);
    for (const target of [helper, screenRows]) {
      expect(press(" ", target)).toBe(true);
      expect(press("j", target)).toBe(true);
      expect(press("Enter", target)).toBe(true);
    }
    expect(peeked()).toBe("o__r__1__1");
    expect(selected()).toEqual(["one"]);
    xterm.remove();
  });

  it("ignores the keys with a modifier", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    press(" ", document.body, { metaKey: true });
    press("j", document.body, { ctrlKey: true });
    press("j", document.body, { altKey: true });
    expect(peeked()).toBe("o__r__1__1");
    expect(selected()).toEqual(["one"]);
  });

  it("leaves Space and Enter to a link or button on the board", async () => {
    const stuck: AttentionItem = { id: "r1", kind: "run_stuck", project: null, machine: "m1", machine_name: "studio", what: "Run stuck: o/r#42", todo: "retry it", terminal: null, issue_url: null, pr_url: null, retryable: true };
    const { router } = await showBoard({ "/api/attention": () => json(200, { items: [stuck] }) });
    const retry = await within(screen.getByRole("region", { name: "Need you" })).findByRole("button", { name: "Retry" });
    fireEvent.click(card("one"));
    for (const control of [within(card("one")).getByRole("link", { name: /#\s?1/ }), retry]) {
      expect(press(" ", control)).toBe(true);
      expect(press("Enter", control)).toBe(true);
    }
    expect(peeked()).toBe("o__r__1__1");
    expect(selected()).toEqual(["one"]);
    expect(router.state.location.pathname).toBe("/");
  });

  it("keeps the selection when the peek closes", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    fireEvent.click(screen.getByRole("button", { name: "Close peek" }));
    expect(peeked()).toBeNull();
    expect(selected()).toEqual(["one"]);
  });

  it("hands focus back to the card when the peek's Close button shuts it", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    const close = screen.getByRole("button", { name: "Close peek" });
    close.focus();
    fireEvent.click(close);
    expect(peeked()).toBeNull();
    expect(document.activeElement).toBe(card("one"));
  });

  it("leaves focus where it is when the peek closes while focus is outside it", async () => {
    await showBoard();
    fireEvent.click(card("one"));
    const outside = within(card("two")).getAllByRole("button")[0];
    outside.focus();
    fireEvent.click(screen.getByRole("button", { name: "Close peek" }));
    expect(document.activeElement).toBe(outside);
  });

  it("drops the selection when its card leaves the board", async () => {
    const before = fleet({ factory, records }, { machines: [studio()] });
    const after = fleet({ factory: { p1: status("p1", { runs: [holding(2, ME, { title: "two" })] }) }, records }, { machines: [studio()] });
    function Leaving() {
      const [gone, setGone] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setGone(true)}>
            Run ends
          </button>
          {flowTree(gone ? after : before)}
        </>
      );
    }
    fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
    await renderApp(<Leaving />, "/");
    fireEvent.click(card("one"));
    expect(peeked()).toBe("o__r__1__1");
    fireEvent.click(screen.getByRole("button", { name: "Run ends" }));
    expect(selected()).toEqual([]);
    expect(peeked()).toBeNull();
    press(" ");
    expect(peeked()).toBeNull();
  });
});

describe("the peek of a card that leaves the board as its session ends", () => {
  beforeEach(() => {
    peekMode.real = true;
  });
  afterEach(() => {
    peekMode.real = false;
  });

  const gone = (id: string) => terminal(ME, `t-${id}`, id, "exited", { deleted: true, version: 2 });
  const held = (id: string, name: string) => [workspace(ME, id, name), terminal(ME, `t-${id}`, id), session(ME, `s-${id}`, id, `t-${id}`, "working")];
  const both = (first: WorkspaceView[], records: AnyRecord[]) => fleet({ records: [...records, ...held("w2", "second")] }, { machines: [machine(ME, "studio", { workspaces: [...first, manualView("w2", "second", "working")] })] });
  const working = both([manualView("w1", "first", "working")], held("w1", "first"));
  const ended = both([{ ...manualView("w1", "first"), sessions: [] }], [workspace(ME, "w1", "first"), gone("w1"), session(ME, "s-w1", "w1", "t-w1", "finished", { version: 2 })]);
  const archived = both([], [workspace(ME, "w1", "first", { deleted: true, version: 2 }), gone("w1")]);
  const ending = both([{ ...manualView("w1", "first"), sessions: [{ ...manualView("w1", "first").sessions[0], state: "finished" }] }], held("w1", "first"));
  let swap: (next: Partial<FleetViewValue>) => void = () => {};
  let client: QueryClient;
  function Moving() {
    const mine = useQueryClient();
    const [now, set] = useState(working);
    useEffect(() => {
      client = mine;
      swap = (next) => act(() => set(() => next));
    }, [mine]);
    return flowTree(now);
  }
  const open = async () => {
    fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
    await renderApp(<Moving />, "/");
    fireEvent.click(screen.getByRole("article", { name: "first" }));
    await screen.findByRole("complementary", { name: "Peek at first" });
  };
  const peek = () => screen.queryByRole("complementary", { name: "Peek at first" });

  it("keeps the peek open on the session's last screen, without the card's stage, until the person closes it", async () => {
    await open();
    expect(peek()!.querySelector("[data-stage-pill]")).not.toBeNull();
    swap(ending);
    swap(ended);
    expect(screen.queryByRole("article", { name: "first" })).toBeNull();
    expect(within(peek()!).getByTestId("kept-bar").textContent).toContain("Ended.");
    expect(peek()!.querySelector("[data-stage-pill]")).toBeNull();
    swap(archived);
    expect(within(peek()!).getByTestId("kept-bar")).toBeDefined();
    fireEvent.click(within(peek()!).getByRole("button", { name: "Close peek" }));
    expect(peek()).toBeNull();
  });

  it("closes on Space, as its foot says", async () => {
    await open();
    swap(ended);
    expect(peek()).not.toBeNull();
    expect(fireEvent.keyDown(document.body, { key: " " })).toBe(false);
    expect(peek()).toBeNull();
  });

  it("closes, with no last screen, when the card leaves while its session still runs", async () => {
    await open();
    const idle = [workspace(ME, "w1", "first"), terminal(ME, "t-w1", "w1"), session(ME, "s-w1", "w1", "t-w1", "idle", { version: 2 })];
    const quiet = both([manualView("w1", "first")], idle);
    swap(quiet);
    expect(peek()).not.toBeNull();
    expect(screen.queryByTestId("kept-bar")).toBeNull();
    const bars: Element[] = [];
    const seen = new MutationObserver((changes) => bars.push(...changes.flatMap((c) => [...c.addedNodes]).filter((n): n is Element => n instanceof Element && (n.matches("[data-testid=kept-bar]") || n.querySelector("[data-testid=kept-bar]") !== null))));
    seen.observe(document.body, { childList: true, subtree: true });
    swap({ ...quiet, state: { ...quiet.state!, settings: settings({ dismissed: ["workspace_idle:w1"] }) } });
    expect(screen.queryByRole("article", { name: "first" })).toBeNull();
    expect(peek()).toBeNull();
    await act(async () => {});
    seen.disconnect();
    expect(bars).toEqual([]);
  });

  it("goes to another card the person clicks", async () => {
    await open();
    swap(ended);
    expect(peek()).not.toBeNull();
    fireEvent.click(screen.getByRole("article", { name: "second" }));
    expect(await screen.findByRole("complementary", { name: "Peek at second" })).toBeDefined();
    expect(peek()).toBeNull();
  });

  it("follows the card when it comes back", async () => {
    await open();
    swap(ended);
    swap(both([{ ...manualView("w1", "first"), sessions: [{ ...manualView("w1", "first", "working").sessions[0], terminal: "t-again" }] }], [workspace(ME, "w1", "first"), terminal(ME, "t-again", "w1"), session(ME, "s-w1", "w1", "t-again", "working", { version: 3 })]));
    expect(within(peek()!).queryByTestId("kept-bar")).toBeNull();
    expect(peek()!.querySelector("[data-stage-pill]")).not.toBeNull();
  });

  it("closes when the person archived the workspace from this page", async () => {
    await open();
    act(() => void client.getMutationCache().build(client, { ...archiveOf("w1"), mutationFn: () => new Promise<null>(() => {}) }).execute(false));
    swap(archived);
    expect(peek()).toBeNull();
  });
});

describe("likely times in the peek", () => {
  beforeEach(() => {
    peekMode.real = true;
  });
  afterEach(() => {
    peekMode.real = false;
  });

  it("says when the stages ahead are likely, and what that rests on", async () => {
    const runs = [holding(1, ME, { title: "one", claimed_at: Date.now() - 10 * 60_000 })];
    await showFlow(fleet({ factory: { p1: { ...status("p1", { runs }), typical_build_minutes: 30, typical_ready_minutes: 50 } } }));
    fireEvent.click(screen.getByRole("article", { name: "one" }));
    const peek = await screen.findByRole("complementary", { name: "Peek at one" });
    const stages = within(within(peek).getByRole("list", { name: "Stages" })).getAllByRole("listitem").map((li) => li.textContent);
    expect(stages[2]).toContain("in ~20m");
    expect(stages[3]).toContain("in ~40m");
    expect(within(peek).getByText("demo usually takes 30m to a pull request and 50m to ready for merge")).toBeDefined();
  });
});

describe("Esc in select mode with a peek open", () => {
  beforeEach(() => {
    peekMode.real = true;
  });
  afterEach(() => {
    peekMode.real = false;
  });

  it("leaves select mode from a focused checkbox and keeps the peek, which the next Esc closes", async () => {
    const factory = { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: [ready(10)] }) };
    await showFlow(fleet({ factory }));
    fireEvent.contextMenu(screen.getByRole("article", { name: "issue 10" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Select…" }));
    const box = await screen.findByRole("checkbox", { name: "Select issue 10" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    fireEvent.click(screen.getByRole("article", { name: "one" }));
    await screen.findByRole("complementary", { name: "Peek at one" });
    act(() => box.focus());
    fireEvent.keyDown(box, { key: "Escape" });
    expect(screen.queryByRole("checkbox", { name: "Select issue 10" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "Peek at one" })).toBeDefined();
    fireEvent.keyDown(document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("complementary", { name: "Peek at one" })).toBeNull());
  });
});

describe("clicking a card whose peek is open", () => {
  beforeEach(() => {
    peekMode.real = true;
  });
  afterEach(() => {
    peekMode.real = false;
  });
  const LONG = "the gate failed again and printed its output. ".repeat(30).trim();
  const studio = () => machine(ME, "studio", { workspaces: [manualView("w1", "first", "working")] });
  const records = [workspace(ME, "w1", "first"), terminal(ME, "t-w1", "w1"), session(ME, "s-w1", "w1", "t-w1", "working")];
  const factory = {
    p1: status("p1", {
      runs: [holding(1, ME, { title: "one" }), holding(2, ME, { title: "two" })],
      held_up: [heldUp({ run: "o__r__5__1", title: "five", kind: "stuck", reason: LONG })],
      ready: [ready(10)],
    }),
  };
  const projects = settings({ projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }] });
  const card = (name: string) => screen.getByRole("article", { name });
  const selected = () => screen.getAllByRole("article").filter((a) => a.getAttribute("aria-current") === "true").map((a) => a.getAttribute("aria-label"));
  const peeks = () => screen.queryAllByRole("complementary", { name: /^Peek at / }).map((a) => a.getAttribute("aria-label"));
  const click = (target: Element, init: MouseEventInit = {}) => fireEvent.click(target, { detail: 1, ...init });
  const twice = (target: Element) => {
    click(target);
    click(target, { detail: 2 });
  };

  async function showBoard() {
    const shown = await showFlow(fleet({ factory, records, settings: projects }, { machines: [studio()] }));
    await screen.findByRole("article", { name: "first" });
    return shown;
  }

  it.each(["one", "five"])("closes the peek of %s, and the card stays selected with the keyboard on it", async (name) => {
    await showBoard();
    click(card(name));
    expect(peeks()).toEqual([`Peek at ${name}`]);
    expect(document.activeElement).not.toBe(card(name));
    click(card(name));
    expect(peeks()).toEqual([]);
    expect(selected()).toEqual([name]);
    expect(document.activeElement).toBe(card(name));
  });

  it("closes a workspace card's peek", async () => {
    peekMode.real = false;
    await showBoard();
    click(card("first"));
    expect(screen.getByRole("complementary", { name: "Peek" })).toBeDefined();
    click(card("first"));
    expect(screen.queryByRole("complementary", { name: "Peek" })).toBeNull();
    expect(selected()).toEqual(["first"]);
    expect(document.activeElement).toBe(card("first"));
  });

  it("shows another card's peek in the open drawer", async () => {
    await showBoard();
    click(card("one"));
    click(card("two"));
    expect(peeks()).toEqual(["Peek at two"]);
    expect(selected()).toEqual(["two"]);
    click(card("one"));
    expect(peeks()).toEqual(["Peek at one"]);
  });

  it.each([
    ["Esc", () => fireEvent.keyDown(document.body, { key: "Escape" })],
    ["the close button", () => fireEvent.click(screen.getByRole("button", { name: "Close peek" }))],
    ["a click", () => click(card("one"))],
  ])("opens the peek again on the next click after %s closed it", async (_, close) => {
    await showBoard();
    click(card("one"));
    close();
    await waitFor(() => expect(peeks()).toEqual([]));
    expect(selected()).toEqual(["one"]);
    click(card("one"));
    expect(peeks()).toEqual(["Peek at one"]);
  });

  it("leaves the peek open on a double-click that opened it", async () => {
    await showBoard();
    twice(card("one"));
    expect(peeks()).toEqual(["Peek at one"]);
    twice(card("two"));
    expect(peeks()).toEqual(["Peek at two"]);
  });

  it("leaves the peek closed on a double-click that closed it", async () => {
    await showBoard();
    click(card("one"));
    twice(card("one"));
    expect(peeks()).toEqual([]);
    expect(selected()).toEqual(["one"]);
  });

  it("does not count a double-click's second click when the board moved another card under it", async () => {
    await showBoard();
    click(card("one"));
    click(card("two"), { detail: 2 });
    expect(peeks()).toEqual(["Peek at one"]);
    expect(selected()).toEqual(["one"]);
  });

  it("neither opens nor closes the peek from a link, the project chip or the card menu", async () => {
    await showBoard();
    const controls = () => [within(card("one")).getByRole("link", { name: "#1" }), within(card("one")).getByRole("button", { name: "Filter by demo" }), within(card("one")).getByRole("button", { name: "Card actions" })];
    for (const control of controls()) click(control);
    expect(peeks()).toEqual([]);
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    click(card("one"));
    for (const control of controls()) click(control);
    expect(peeks()).toEqual(["Peek at one"]);
  });

  describe("a press on a card that dismisses an open card menu", () => {
    const byButton = (name: string) => fireEvent.pointerDown(within(card(name)).getByRole("button", { name: "Card actions" }), { button: 0, pointerType: "mouse" });
    const byRightClick = (name: string) => fireEvent.contextMenu(card(name));
    const press = (target: Element, init: MouseEventInit = {}) => {
      fireEvent.pointerDown(target, { button: 0, pointerType: "mouse" });
      fireEvent.pointerUp(target, { button: 0, pointerType: "mouse" });
      click(target, init);
    };
    const settle = () => act(() => new Promise((done) => setTimeout(done, 0)));
    const openMenu = async (open: (name: string) => void, name: string) => {
      open(name);
      expect(screen.getByRole("menu")).toBeDefined();
      await settle();
    };

    it.each([
      ["button", byButton],
      ["right-click", byRightClick],
    ])("leaves the open peek open after the %s menu, and the next click closes it", async (_, open) => {
      await showBoard();
      press(card("one"));
      expect(peeks()).toEqual(["Peek at one"]);
      await openMenu(open, "one");
      press(card("one"));
      expect(screen.queryByRole("menu")).toBeNull();
      expect(peeks()).toEqual(["Peek at one"]);
      press(card("one"));
      expect(peeks()).toEqual([]);
    });

    it.each([
      ["button", byButton],
      ["right-click", byRightClick],
    ])("leaves a closed peek closed after the %s menu, and the next click opens it", async (_, open) => {
      await showBoard();
      await openMenu(open, "one");
      press(card("one"));
      expect(screen.queryByRole("menu")).toBeNull();
      expect(peeks()).toEqual([]);
      press(card("one"));
      expect(peeks()).toEqual(["Peek at one"]);
    });

    it("leaves the open peek open when the menu is another card's", async () => {
      await showBoard();
      press(card("one"));
      await openMenu(byButton, "two");
      press(card("one"));
      expect(screen.queryByRole("menu")).toBeNull();
      expect(peeks()).toEqual(["Peek at one"]);
    });

    it("still opens the peek from Whole reason", async () => {
      await showBoard();
      await openMenu(byButton, "five");
      press(within(card("five")).getByRole("button", { name: "Whole reason" }));
      expect(peeks()).toEqual(["Peek at five"]);
    });
  });

  it("leaves the peek open from Whole reason, whether it was open or not", async () => {
    await showBoard();
    const whole = () => within(card("five")).getByRole("button", { name: "Whole reason" });
    click(whole());
    expect(peeks()).toEqual(["Peek at five"]);
    click(whole());
    expect(peeks()).toEqual(["Peek at five"]);
    click(card("one"));
    click(whole(), { detail: 2 });
    expect(peeks()).toEqual(["Peek at five"]);
  });

  it.each([["metaKey"], ["ctrlKey"]])("opens the lead terminal on %s-click with the peek open", async (key) => {
    peekMode.real = false;
    const { router } = await showBoard();
    click(card("first"));
    expect(screen.getByRole("complementary", { name: "Peek" })).toBeDefined();
    click(card("first"), { [key]: true });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t-w1"));
  });

  it("opens an Up next card's issue and leaves the open peek alone", async () => {
    const opened = vi.fn();
    vi.stubGlobal("open", opened);
    await showBoard();
    click(card("one"));
    click(card("issue 10"));
    click(card("issue 10"), { detail: 2 });
    expect(opened).toHaveBeenCalledTimes(2);
    expect(peeks()).toEqual(["Peek at one"]);
  });
});

describe("a long Need you reason", () => {
  beforeEach(() => {
    peekMode.real = true;
  });
  afterEach(() => {
    peekMode.real = false;
  });

  it("opens the card's peek from Whole reason, with the reason whole and unclamped there", async () => {
    const said = `${"the gate failed again and printed its output: api::machine_add::tests::a_listing_the_coordinator_cannot_read_is_reported_to_the_person ".repeat(30)}`.trim();
    const factory = { p1: status("p1", { held_up: [heldUp({ run: "o__r__5__1", title: "five", kind: "stuck", reason: said })] }) };
    await showFlow(fleet({ factory }));
    const card = await screen.findByRole("article", { name: "five" });
    expect(card.querySelector("[data-reason]")).toBeNull();
    expect((card.querySelector("[data-run-message] [data-run-text]") as HTMLElement).className.split(" ")).toContain("line-clamp-6");
    expect(screen.queryByRole("complementary")).toBeNull();
    fireEvent.click(within(card).getByRole("button", { name: "Whole reason" }));
    expect(card.getAttribute("aria-current")).toBe("true");
    const peek = await screen.findByRole("complementary", { name: "Peek at five" });
    expect(peek.querySelector("[data-reason]")).toBeNull();
    const box = peek.querySelector("[data-run-message]") as HTMLElement;
    expect(box.getAttribute("data-run-message")).toBe("stuck");
    const reason = box.querySelector("[data-run-text]") as HTMLElement;
    expect(reason.textContent).toBe(said.charAt(0).toUpperCase() + said.slice(1));
    expect(reason.className).not.toMatch(/line-clamp|truncate/);
  });
});

describe("director edit from the card", () => {
  beforeEach(() => {
    peekMode.real = true;
  });
  afterEach(() => {
    peekMode.real = false;
  });
  const ANSWER = "1. Keep the bill amounts.\n2. Yes, reseed the Late tab too.";
  const held = heldUp({ run: "o__r__5__1", title: "five", kind: "needs_info", reason: "Run asked 2 questions", draft: { kind: "needs_info", state: "drafted", answer: { text: ANSWER, citations: [] } } });
  const asking: AttentionItem = { id: "ask:o__r__5__1", kind: "run_needs_info", project: "p1", machine: ME, machine_name: "studio", what: "Run needs info: o/r#5", todo: "answer it", terminal: null, issue_url: "https://github.com/o/r/issues/5", pr_url: null, retryable: false };

  it("Edit on the card opens its peek with the answer in a focused text field, and takes card out of the address", async () => {
    const { router } = await showFlow(fleet({ factory: { p1: status("p1", { held_up: [held] }) } }), undefined, {}, { "/api/attention": () => json(200, { items: [asking] }) });
    const card = await screen.findByRole("article", { name: "five" });
    fireEvent.click(await within(card).findByRole("button", { name: "Edit" }));
    const peek = await screen.findByRole("complementary", { name: "Peek at five" });
    const field = await within(peek).findByRole("textbox", { name: "Edited answer" });
    expect((field as HTMLTextAreaElement).value).toBe(ANSWER);
    await waitFor(() => expect(document.activeElement).toBe(field));
    await waitFor(() => expect(router.state.location.search).toEqual({}));
  });

  it("keeps an answer typed in the peek when a click on its card closes it and the next click opens it", async () => {
    await showFlow(fleet({ factory: { p1: status("p1", { held_up: [held] }) } }), undefined, {}, { "/api/attention": () => json(200, { items: [asking] }) });
    const card = await screen.findByRole("article", { name: "five" });
    fireEvent.click(await within(card).findByRole("button", { name: "Edit" }));
    const peek = await screen.findByRole("complementary", { name: "Peek at five" });
    fireEvent.change(await within(peek).findByRole("textbox", { name: "Edited answer" }), { target: { value: "1. Drop them." } });
    fireEvent.click(card);
    await waitFor(() => expect(screen.queryByRole("complementary", { name: "Peek at five" })).toBeNull());
    fireEvent.click(card);
    const again = await screen.findByRole("complementary", { name: "Peek at five" });
    expect(within(again).getByRole<HTMLTextAreaElement>("textbox", { name: "Edited answer" }).value).toBe("1. Drop them.");
  });

  it("opens the peek again without the field once the edit was cancelled", async () => {
    await showFlow(fleet({ factory: { p1: status("p1", { held_up: [held] }) } }), undefined, {}, { "/api/attention": () => json(200, { items: [asking] }) });
    const card = await screen.findByRole("article", { name: "five" });
    fireEvent.click(await within(card).findByRole("button", { name: "Edit" }));
    const peek = await screen.findByRole("complementary", { name: "Peek at five" });
    fireEvent.click(await within(peek).findByRole("button", { name: "Cancel" }));
    fireEvent.click(within(peek).getByRole("button", { name: "Close peek" }));
    await waitFor(() => expect(screen.queryByRole("complementary", { name: "Peek at five" })).toBeNull());
    fireEvent.click(card);
    const again = await screen.findByRole("complementary", { name: "Peek at five" });
    expect(within(again).queryByRole("textbox", { name: "Edited answer" })).toBeNull();
  });
});

describe("a click on empty board space while Click away to close is on", () => {
  beforeEach(() => {
    peekMode.real = true;
    setExperiment("clickAway", true);
  });
  afterEach(() => {
    peekMode.real = false;
    forgetPicks();
    forgetExperiments();
    localStorage.clear();
  });
  const factory = { p1: status("p1", { runs: [holding(1, ME, { title: "one" }), holding(2, ME, { title: "two" })], ready: [ready(10)] }) };
  const findings = { "GET /api/factory/runs/o__r__5__1/findings": () => json(200, { findings: [{ id: "c1", text: "the c1 text", state: "open" }] }) };
  const ANSWER = "1. Keep the bill amounts.";
  const held = heldUp({ run: "o__r__5__1", title: "five", kind: "needs_info", reason: "Run asked 1 question", draft: { kind: "needs_info", state: "drafted", answer: { text: ANSWER, citations: [] } } });
  const peek = (name = "one") => screen.queryByRole("complementary", { name: `Peek at ${name}` });
  const card = (name: string) => screen.getByRole("article", { name });
  const column = (name = "Building") => screen.getByRole("region", { name });
  const scroller = () => document.querySelector<HTMLElement>("[data-board-scroll]")!;
  const press = (target: Element, over: PointerEventInit = {}) => fireEvent.pointerDown(target, { button: 0, isPrimary: true, clientX: 300, clientY: 400, ...over });
  const release = (target: Element, over: MouseEventInit = {}) => fireEvent.click(target, { button: 0, clientX: 300, clientY: 400, ...over });
  const click = (target: Element, over: PointerEventInit = {}) => {
    press(target, over);
    release(target, over);
  };

  async function showPeek() {
    const shown = await showFlow(fleet({ factory }));
    fireEvent.click(card("one"));
    await screen.findByRole("complementary", { name: "Peek at one" });
    return shown;
  }

  const asking: AttentionItem = { id: "ask:o__r__5__1", kind: "run_needs_info", project: "p1", machine: ME, machine_name: "studio", what: "Run needs info: o/r#5", todo: "answer it", terminal: null, issue_url: "https://github.com/o/r/issues/5", pr_url: null, retryable: false };

  async function showHeld(draft = true, item: HeldUp = draft ? held : { ...held, kind: "stuck", draft: undefined }, routes: Parameters<typeof showFlow>[3] = {}) {
    await showFlow(fleet({ factory: { p1: status("p1", { held_up: [item] }) } }), undefined, {}, { ...findings, "/api/attention": () => json(200, { items: draft ? [asking] : [] }), ...routes });
    fireEvent.click(await screen.findByRole("article", { name: "five" }));
    return screen.findByRole("complementary", { name: "Peek at five" });
  }

  it.each([
    ["the page background", scroller],
    ["a column, under its cards", () => column()],
    ["the space between the columns", () => column().parentElement!],
    ["an empty column", () => column("Gate")],
    ["a column's heading", () => within(column()).getByRole("heading", { level: 2 })],
  ])("closes the peek from %s, and keeps the card selected", async (_, place) => {
    const { router } = await showPeek();
    const at = router.state.location.href;
    click(place());
    expect(peek()).toBeNull();
    expect(card("one").getAttribute("aria-current")).toBe("true");
    expect(router.state.location.href).toBe(at);
  });

  it("leaves the peek open while the experiment is off, and follows the switch with no reload", async () => {
    setExperiment("clickAway", false);
    await showPeek();
    click(column());
    click(scroller());
    expect(peek()).not.toBeNull();
    act(() => setExperiment("clickAway", true));
    click(column());
    expect(peek()).toBeNull();
  });

  it("leaves the peek open on a click inside it", async () => {
    await showPeek();
    click(peek()!);
    click(within(peek()!).getByRole("heading", { level: 2 }));
    expect(peek()).not.toBeNull();
  });

  it("leaves a click on a card to the card", async () => {
    await showPeek();
    click(card("two"));
    expect(peek()).toBeNull();
    expect(await screen.findByRole("complementary", { name: "Peek at two" })).toBeDefined();
    expect(card("two").getAttribute("aria-current")).toBe("true");
  });

  it("leaves the peek open on any control in a column", async () => {
    await showPeek();
    const put = (html: string) => {
      const holder = document.createElement("div");
      holder.innerHTML = html;
      column().append(holder);
      return holder.querySelector("[data-hit]")!;
    };
    for (const html of [
      "<button type='button'><span data-hit>Do</span></button>",
      "<button type='button' disabled data-hit>Do</button>",
      "<a href='#x' data-hit>Go</a>",
      "<label data-hit>Name</label>",
      "<input data-hit>",
      "<textarea data-hit></textarea>",
      "<select data-hit></select>",
      "<details><summary data-hit>More</summary></details>",
      "<div role='button' data-hit>Do</div>",
      "<div role='switch' data-hit>Do</div>",
      "<div tabindex='0'><span data-hit>Do</span></div>",
      "<div contenteditable='true' data-hit>Do</div>",
      "<ul><li data-ended><span data-hit>Ended</span></li></ul>",
      "<p role='status' data-hit>Saved</p>",
      "<p role='alert' data-hit>Failed</p>",
    ]) {
      const target = put(html);
      press(target);
      release(target);
      expect(peek(), html).not.toBeNull();
    }
  });

  it("leaves the peek open on a card that ended in Recently viewed", async () => {
    localStorage.setItem(RECENT_KEY, JSON.stringify([{ key: "o__r__9__1", id: "p1#9", title: "was 9", viewedColumn: "building", project: "p1", issue: 9 }]));
    await showPeek();
    const ended = within(await screen.findByRole("region", { name: "Recently viewed" })).getByText("was 9");
    expect(ended.closest("[data-ended]")).not.toBeNull();
    click(ended);
    expect(peek()).not.toBeNull();
  });

  it("leaves the peek open on a click outside the board", async () => {
    await showPeek();
    const toast = document.createElement("div");
    document.body.append(toast);
    click(toast);
    click(document.body);
    click(document.querySelector("[data-flow]")!);
    toast.remove();
    expect(peek()).not.toBeNull();
  });

  it.each(["dialog", "alertdialog", "menu", "listbox"])("leaves the peek open on the click that dismisses a %s", async (role) => {
    await showPeek();
    const over = document.createElement("div");
    over.setAttribute("role", role);
    document.body.append(over);
    press(column());
    over.remove();
    release(column());
    expect(peek()).not.toBeNull();
    click(column());
    expect(peek()).toBeNull();
  });

  it("leaves the peek open on the click that dismisses a card's menu", async () => {
    await showPeek();
    fireEvent.contextMenu(card("issue 10"));
    await screen.findByRole("menu");
    press(column());
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    release(column());
    expect(peek()).not.toBeNull();
  });

  it("leaves the peek open on a drag that starts or ends inside it", async () => {
    await showPeek();
    press(peek()!);
    release(document.querySelector("[data-flow]")!);
    press(peek()!);
    release(column());
    press(column());
    release(document.querySelector("[data-flow]")!);
    press(column());
    release(peek()!);
    expect(peek()).not.toBeNull();
  });

  it("leaves the peek open when the pointer moved between press and release, and not for a shaky hand", async () => {
    await showPeek();
    press(column());
    release(column(), { clientX: 340 });
    press(column());
    release(column(), { clientY: 440 });
    expect(peek()).not.toBeNull();
    press(column());
    release(column(), { clientX: 302, clientY: 402 });
    expect(peek()).toBeNull();
  });

  it("leaves the peek open on a right-click, a middle click, and a click with a key held", async () => {
    await showPeek();
    for (const over of [{ button: 2 }, { button: 1 }, { shiftKey: true }, { ctrlKey: true }, { metaKey: true }, { altKey: true }]) {
      press(column(), over);
      if (over.button !== undefined) fireEvent(column(), new MouseEvent("auxclick", { bubbles: true, ...over }));
      else release(column(), over);
      expect(peek(), JSON.stringify(over)).not.toBeNull();
    }
  });

  it("leaves the peek open on a left click made while the right button is still down", async () => {
    await showPeek();
    press(column(), { button: 2 });
    release(column());
    expect(peek()).not.toBeNull();
  });

  it("leaves the peek open after a touch scroll, and on a click no pointer made", async () => {
    await showPeek();
    press(column());
    fireEvent.pointerCancel(column());
    release(column());
    release(column());
    expect(peek()).not.toBeNull();
  });

  it("leaves the peek open on a press of the board's scrollbar", async () => {
    await showPeek();
    const box = scroller();
    vi.spyOn(box, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 50, 1000, 600));
    Object.defineProperty(box, "clientWidth", { value: 985, configurable: true });
    Object.defineProperty(box, "clientHeight", { value: 585, configurable: true });
    click(box, { clientX: 990 });
    click(box, { clientY: 640 });
    expect(peek()).not.toBeNull();
    click(box, { clientX: 980, clientY: 630 });
    expect(peek()).toBeNull();
  });

  it("leaves the peek open while it holds an edit of the Director's draft, and not an edit that changed nothing", async () => {
    const panel = await showHeld();
    fireEvent.click(await within(panel).findByRole("button", { name: "Edit" }));
    const field = await within(panel).findByRole("textbox", { name: "Edited answer" });
    fireEvent.change(field, { target: { value: `${ANSWER} And the tab.` } });
    click(column());
    expect(peek("five")).not.toBeNull();
    fireEvent.change(field, { target: { value: "" } });
    click(column());
    expect(peek("five")).not.toBeNull();
    fireEvent.change(field, { target: { value: ANSWER } });
    click(column());
    expect(peek("five")).toBeNull();
  });

  it("leaves the peek open while it holds a Reason for council findings", async () => {
    const panel = await showHeld(false);
    const field = await within(panel).findByRole("textbox", { name: "Reason" });
    fireEvent.change(field, { target: { value: "known" } });
    click(column());
    expect(peek("five")).not.toBeNull();
    fireEvent.change(field, { target: { value: "  " } });
    click(column());
    expect(peek("five")).toBeNull();
  });

  it("leaves the peek open while a council finding is ticked", async () => {
    const panel = await showHeld(false);
    const finding = await within(panel).findByRole("checkbox", { name: /the c1 text/ });
    fireEvent.click(finding);
    click(column());
    expect(peek("five")).not.toBeNull();
    fireEvent.click(finding);
    click(column());
    expect(peek("five")).toBeNull();
  });

  it("leaves the peek open while it holds a Learning typed after an edited answer was sent", async () => {
    const panel = await showHeld(true, held, { "POST /api/attention/:id/send": () => new Response(null, { status: 204 }) });
    fireEvent.click(await within(panel).findByRole("button", { name: "Edit" }));
    fireEvent.change(await within(panel).findByRole("textbox", { name: "Edited answer" }), { target: { value: `${ANSWER} And the tab.` } });
    fireEvent.click(within(panel).getByRole("button", { name: "Send edited answer" }));
    const field = await within(panel).findByRole("textbox", { name: "Learning" });
    fireEvent.change(field, { target: { value: "Bills have a tab." } });
    click(column());
    expect(peek("five")).not.toBeNull();
    fireEvent.change(field, { target: { value: "" } });
    click(column());
    expect(peek("five")).toBeNull();
  });

  it.each([
    ["Other", "Other answer for f3"],
    ["Send it back with an instruction.", "Instruction for f3"],
  ])("leaves the peek open while the answer under %s to the Director's question holds text", async (choice, name) => {
    const questions = [{ id: "f3", question: "Is it acceptable?", choices: [{ kind: "settle" as const, text: "It is accepted." }, { kind: "fix" as const, text: "Send it back with an instruction." }] }];
    const told = { pr_url: "https://github.com/o/r/pull/9", decided: [], questions: questions.map((q) => ({ ...q, choices: q.choices.map((c) => ({ ...c, needs_text: c.kind === "fix" })) })) };
    const unsure = heldUp({ run: "o__r__5__1", title: "five", kind: "stuck", code: "arbiter-unsure", reason: "the Director is unsure", decision: { pr_url: told.pr_url, questions } });
    const panel = await showHeld(false, unsure, { "POST /api/factory/runs/o__r__5__1/decision": () => json(200, told) });
    fireEvent.click(await within(panel).findByRole("button", { name: choice }));
    const field = within(panel).getByRole("textbox", { name });
    fireEvent.change(field, { target: { value: "Keep one." } });
    click(column());
    expect(peek("five")).not.toBeNull();
    fireEvent.change(field, { target: { value: "" } });
    click(column());
    expect(peek("five")).toBeNull();
  });
});

describe("opening a card from the jump palette", () => {
  const studio = () => machine(ME, "studio", { workspaces: [manualView("w1", "first", "working")] });
  const records = [workspace(ME, "w1", "first"), terminal(ME, "t-w1", "w1"), session(ME, "s-w1", "w1", "t-w1", "working")];
  const factory = { p1: status("p1", { runs: [holding(1, ME, { title: "one" }), holding(2, ME, { title: "two" })] }) };
  const selected = () => screen.getAllByRole("article").filter((a) => a.getAttribute("aria-current") === "true").map((a) => a.getAttribute("aria-label"));
  const peeked = () => screen.queryByRole("complementary", { name: "Peek" })?.querySelector("span")?.textContent ?? null;

  async function showAt(path: string, routes: Parameters<typeof fakeDaemon>[0] = {}, statuses = factory) {
    fakeDaemon({ "GET /api/factory": () => json(200, overview()), ...routes });
    return renderApp(flowTree(fleet({ factory: statuses, records }, { machines: [studio()] })), path);
  }

  it("selects the card named by card=, opens its peek and takes card out of the address", async () => {
    const { router } = await showAt("/?card=o__r__2__1");
    expect(selected()).toEqual(["two"]);
    expect(peeked()).toBe("o__r__2__1");
    await waitFor(() => expect(router.state.location.search).toEqual({}));
    expect(router.state.location.pathname).toBe("/");
    expect(selected()).toEqual(["two"]);
  });

  it("selects a manual card the same way", async () => {
    await showAt("/?card=w1");
    expect(selected()).toEqual(["first"]);
    expect(peeked()).toBe("w1");
  });

  it("selects an alert card without a peek and without running its action", async () => {
    const offline: AttentionItem = { id: "i1", kind: "machine_offline", project: null, machine: "m2", machine_name: "trilogy-mac", what: "Machine offline: trilogy-mac", todo: "start it", terminal: null, issue_url: null, pr_url: null, retryable: false };
    const { router } = await showAt("/", { "/api/attention": () => json(200, { items: [offline] }) });
    await within(screen.getByRole("region", { name: "Need you" })).findByRole("article");
    await act(() => router.navigate({ to: "/", search: { card: "i1" } }));
    await waitFor(() => expect(router.state.location.search).toEqual({}));
    expect(selected()).toEqual(["Machine offline"]);
    expect(peeked()).toBeNull();
    expect(router.state.location.pathname).toBe("/");
  });

  it("opens the column when the card sits past its cutoff", async () => {
    const many = { p1: status("p1", { runs: [1, 2, 3, 4, 5, 6, 7, 8].map((n) => holding(n, ME, { title: `run ${n}` })) }) };
    await showAt("/?card=o__r__8__1", {}, many);
    const building = screen.getByRole("region", { name: "Building" });
    expect(within(building).getByRole("article", { name: "run 8" })).toBeDefined();
    expect(selected()).toEqual(["run 8"]);
    expect(peeked()).toBe("o__r__8__1");
  });

  it("selects the card named by card= without moving keyboard focus", async () => {
    const { router } = await showAt("/");
    const held = within(screen.getByRole("article", { name: "one" })).getAllByRole("button")[0];
    held.focus();
    expect(document.activeElement).toBe(held);
    await act(() => router.navigate({ to: "/", search: { card: "o__r__2__1" } }));
    await waitFor(() => expect(router.state.location.search).toEqual({}));
    expect(selected()).toEqual(["two"]);
    expect(document.activeElement).toBe(held);
  });

  it("waits for the live board while it draws what this browser remembered, so a card the memory lacks is still selected", async () => {
    function Waking() {
      const [live, setLive] = useState(false);
      const remembered = fleet({ records }, { machines: [studio()], remembering: true, stale: true });
      return (
        <>
          <button type="button" onClick={() => setLive(true)}>
            Live
          </button>
          {flowTree(live ? fleet({ factory, records }, { machines: [studio()] }) : remembered)}
        </>
      );
    }
    fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
    const { router } = await renderApp(<Waking />, "/?card=o__r__2__1");
    expect(selected()).toEqual([]);
    expect(router.state.location.search).toEqual({ card: "o__r__2__1" });

    fireEvent.click(screen.getByRole("button", { name: "Live" }));
    expect(selected()).toEqual(["two"]);
    expect(peeked()).toBe("o__r__2__1");
    await waitFor(() => expect(router.state.location.search).toEqual({}));
  });

  it("lands the keyboard on the board's first card when a card leaves while the keyboard is on nothing", async () => {
    function Leaving() {
      const [gone, setGone] = useState(false);
      const statuses = gone ? { p1: status("p1", { runs: [holding(1, ME, { title: "one" })] }) } : factory;
      return (
        <>
          <button type="button" onClick={() => setGone(true)}>
            Gone
          </button>
          {flowTree(fleet({ factory: statuses, records }, { machines: [studio()] }))}
        </>
      );
    }
    fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
    await renderApp(<Leaving />, "/");
    await screen.findByRole("article", { name: "two" });
    (document.activeElement as HTMLElement | null)?.blur();
    expect(document.activeElement).toBe(document.body);
    fireEvent.click(screen.getByRole("button", { name: "Gone" }));
    await waitFor(() => expect(screen.queryByRole("article", { name: "two" })).toBeNull());
    expect(document.activeElement?.tagName).toBe("ARTICLE");
    expect(document.activeElement).toBe(screen.getAllByRole("article")[0]);
  });

  it("leaves the keyboard where it is while a cold load still brings the board in, even as an alert turns into its run's card", async () => {
    const run = "o__r__7__1";
    const item: AttentionItem = { id: `run_stuck:${run}`, kind: "run_stuck", project: "p1", machine: ME, machine_name: "studio", what: "Run stuck: o/r#7", todo: "retry it", terminal: null, issue_url: null, pr_url: null, retryable: true };
    const on = settings({ project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } });
    function Loading() {
      const [loaded, setLoaded] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setLoaded(true)}>
            Loaded
          </button>
          {flowTree(fleet({ factory: loaded ? { p1: status("p1", { held_up: [heldUp({ run, title: "held run" })] }) } : {}, records, settings: on }, { machines: [studio()] }))}
        </>
      );
    }
    fakeDaemon({ "GET /api/factory": () => json(200, overview()), "/api/attention": () => json(200, { items: [item] }) });
    await renderApp(<Loading />, "/");
    await screen.findByRole("article", { name: /Run stuck/ });
    fireEvent.click(screen.getByRole("button", { name: "Loaded" }));
    await screen.findByRole("article", { name: "held run" });
    expect(screen.queryByRole("article", { name: /Run stuck/ })).toBeNull();
    expect(document.activeElement).toBe(document.body);
  });

  it("selects nothing for a key that is not on the board, and still takes card out of the address", async () => {
    const { router } = await showAt("/?card=nope");
    await waitFor(() => expect(router.state.location.search).toEqual({}));
    expect(selected()).toEqual([]);
    expect(peeked()).toBeNull();
  });
});

describe("flow board on a phone", () => {
  const NAMES = ["Need you", "Up next", "Building", "Gate", "Ready for merge"];
  const phone = () => vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  const wide = () => vi.stubGlobal("matchMedia", (q: string) => ({ matches: q === "(min-width: 768px)", addEventListener() {}, removeEventListener() {} }));
  const columns = () => screen.queryAllByRole("region").map((r) => r.getAttribute("aria-label") ?? "").filter((name) => NAMES.includes(name));
  const column = (name: string) => screen.getByRole("region", { name });
  const cards = (name: string) => within(column(name)).queryAllByRole("article");
  const stages = () => screen.getByRole("navigation", { name: "Stages" });
  const many = (from: number, count: number, blocked: number[] = []) => Array.from({ length: count }, (_, i) => ready(from + i, blocked));
  const filled = { p1: status("p1", { runs: [holding(1, ME, { title: "one" }), holding(6, ME, { title: "six", step: "pr-open" })], held_up: [heldUp({ run: "o__r__5__1", title: "five" })], ready: [ready(10)] }) };
  const after = (first: Element, second: Element) => (first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
  const pageOf = (name: string) => column(name).closest("[data-column]");
  const viewed = () => within(stages()).getAllByRole("button").filter((b) => b.getAttribute("aria-current") === "true").map((b) => b.getAttribute("aria-label")?.split(",")[0]);

  afterEach(() => {
    delete (Element.prototype as Partial<Element>).scrollIntoView;
  });

  it("orders the columns Need you, Ready for merge, Up next, Building, Gate", async () => {
    phone();
    const factory = { p1: { ...filled.p1, runs: [...filled.p1.runs, holding(3, ME, { title: "three", gating: true, holds_gate: true })] } };
    await showFlow(fleet({ factory }));
    expect(columns()).toEqual(["Need you", "Ready for merge", "Up next", "Building", "Gate"]);
  });

  it("keeps the desktop order at md and wider", async () => {
    wide();
    await showFlow(fleet({ factory: filled }));
    expect(columns()).toEqual(NAMES);
  });

  it("leaves out a column with no card and no notice", async () => {
    phone();
    await showFlow(fleet({ factory: busy }));
    expect(columns()).toEqual(["Building"]);
  });

  it("keeps Up next when it says it could not read the factory", async () => {
    phone();
    await showFlow(fleet({ factory: busy }), () => json(500, { error: "down" }));
    expect(within(await screen.findByRole("region", { name: "Up next" })).getByText("Could not read the factory")).toBeDefined();
    expect(cards("Up next")).toHaveLength(0);
  });

  describe("a stage whose column could not be read", () => {
    it("marks Up next with ! and scrolls to its notice when the factory could not be read", async () => {
      phone();
      const scrolled = vi.fn();
      Element.prototype.scrollIntoView = scrolled;
      await showFlow(fleet({ factory: busy }), () => json(500, { error: "down" }));
      await screen.findByText("Could not read the factory");
      const button = within(stages()).getByRole("button", { name: "Up next, could not read" }) as HTMLButtonElement;
      expect(button.disabled).toBe(false);
      expect(button.children[0].textContent).toBe("!");
      expect(button.children[0].className).toContain("text-(--flow-err)");
      expect(button.children[1].className).not.toContain("text-(--flow-dim)");
      fireEvent.click(button);
      expect(scrolled.mock.contexts).toEqual([pageOf("Up next")]);
      expect(viewed()).toEqual(["Up next"]);
    });

    it("marks Need you with ! and scrolls to its notice when what needs you could not be read", async () => {
      phone();
      const scrolled = vi.fn();
      Element.prototype.scrollIntoView = scrolled;
      await showFlow(fleet({ factory: busy }), undefined, {}, { "/api/attention": () => json(500, { error: "down" }) });
      await screen.findByText("Could not read what needs you");
      const button = within(stages()).getByRole("button", { name: "Need you, could not read" }) as HTMLButtonElement;
      expect(button.disabled).toBe(false);
      expect(button.children[0].textContent).toBe("!");
      expect(button.children[0].className).toContain("text-(--flow-err)");
      expect(button.children[1].className).not.toContain("text-(--flow-dim)");
      fireEvent.click(button);
      expect(scrolled.mock.contexts).toEqual([pageOf("Need you")]);
      expect(viewed()).toEqual(["Need you"]);
    });
  });

  it("keeps Need you when it says it could not read what needs you", async () => {
    phone();
    await showFlow(fleet({ factory: busy }), undefined, {}, { "/api/attention": () => json(500, { error: "down" }) });
    expect(within(await screen.findByRole("region", { name: "Need you" })).getByText("Could not read what needs you")).toBeDefined();
  });

  it("puts the Stages strip directly under Slots, with each column's count above its label", async () => {
    phone();
    await showFlow(fleet({ factory: filled }));
    expect(screen.getByRole("region", { name: "Slots" }).nextElementSibling).toBe(stages());
    const buttons = within(stages()).getAllByRole("button");
    expect(buttons.map((b) => b.getAttribute("aria-label"))).toEqual(["Need you, 1", "Merge, 1", "Up next, 1", "Building, 1", "Gate, 0"]);
    expect(buttons.map((b) => [...b.children].map((c) => c.textContent))).toEqual([
      ["1", "NEED YOU"],
      ["1", "MERGE"],
      ["1", "UP NEXT"],
      ["1", "BUILDING"],
      ["0", "GATE"],
    ]);
  });

  it("tones each stage's count, and dims and disables a stage with none", async () => {
    phone();
    await showFlow(fleet({ factory: filled }));
    const buttons = within(stages()).getAllByRole("button");
    const count = (b: HTMLElement) => b.children[0].className;
    const label = (b: HTMLElement) => b.children[1].className;
    expect(count(buttons[0])).toContain("text-(--flow-accent-text)");
    expect(count(buttons[1])).toContain("text-(--flow-ok)");
    for (const b of buttons.slice(2, 4)) expect(count(b)).toContain("text-(--flow-text)");
    expect(buttons.map((b) => (b as HTMLButtonElement).disabled)).toEqual([false, false, false, false, true]);
    expect(count(buttons[4])).toContain("text-(--flow-dim)");
    expect(label(buttons[4])).toContain("text-(--flow-dim)");
    expect(label(buttons[3])).not.toContain("text-(--flow-dim)");
  });

  it("scrolls each stage's column into view when its button is pressed", async () => {
    phone();
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = scrolled;
    await showFlow(fleet({ factory: filled }));
    const enabled = within(stages())
      .getAllByRole("button")
      .filter((b) => !(b as HTMLButtonElement).disabled);
    expect(enabled.map((b) => b.getAttribute("aria-label")?.split(",")[0])).toEqual(["Need you", "Merge", "Up next", "Building"]);
    for (const b of enabled) fireEvent.click(b);
    expect(scrolled.mock.contexts).toEqual(["Need you", "Ready for merge", "Up next", "Building"].map(pageOf));
  });

  it("renders no Stages strip and no blocked row at md and wider", async () => {
    wide();
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1)], ready: [ready(10), ready(11, [2])] }) } }));
    expect(screen.queryByRole("navigation", { name: "Stages" })).toBeNull();
    expect(screen.queryByRole("button", { name: /waiting on other issues/ })).toBeNull();
  });

  it("lists only unblocked cards in Up next, five at most, with a More row of the rest that are ready", async () => {
    phone();
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1)], ready: [...many(10, 8), ...many(30, 3, [2])] }) } }));
    expect(cards("Up next")).toHaveLength(5);
    const more = within(column("Up next")).getByRole("button", { name: "3 more ready" });
    fireEvent.click(more);
    expect(cards("Up next").map((c) => c.getAttribute("aria-label"))).toEqual(many(10, 8).map((r) => r.title));
  });

  it("keeps Up next, with no card and the blocked row, when every entry is blocked", async () => {
    phone();
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1)], ready: many(30, 2, [2]) }) } }));
    expect(columns()).toEqual(["Up next", "Building"]);
    expect(cards("Up next")).toHaveLength(0);
    expect(pageOf("Up next")?.contains(screen.getByRole("button", { name: "2 blocked, waiting on other issues" }))).toBe(true);
    expect((within(stages()).getByRole("button", { name: "Up next, 0" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("ends Up next with a dashed blocked row when an Up next card is blocked", async () => {
    phone();
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1)], ready: [ready(10), ...many(30, 3, [2])] }) } }));
    const row = screen.getByRole("button", { name: "3 blocked, waiting on other issues" });
    expect(within(row).getByText("3 blocked")).toBeDefined();
    expect(within(row).getByText("waiting on other issues")).toBeDefined();
    expect(row.className).toContain("outline-dashed");
    expect(pageOf("Up next")?.contains(row)).toBe(true);
    expect(after(column("Up next"), row)).toBe(true);
  });

  describe("the column in view", () => {
    const withGate = { p1: { ...filled.p1, runs: [...filled.p1.runs, holding(3, ME, { title: "three", gating: true, holds_gate: true })] } };
    const without = (...issues: number[]) => ({ p1: { ...withGate.p1, runs: withGate.p1.runs.filter((run) => !issues.some((issue) => run.run === `o__r__${issue}__1`)), held_up: issues.includes(5) ? [] : withGate.p1.held_up } });
    let turn: (over: Partial<FleetViewValue>) => void = () => {};
    function Turning({ first }: { first: Partial<FleetViewValue> }) {
      const [over, setOver] = useState(first);
      useEffect(() => {
        turn = setOver;
      }, []);
      return flowTree(over);
    }
    async function live(factory: FleetState["factory"], routes: Parameters<typeof fakeDaemon>[0] = {}, path = "/") {
      phone();
      fakeDaemon({ "GET /api/factory": () => json(200, overview()), ...routes });
      const shown = await renderApp(<Turning first={fleet({ factory })} />, path);
      return shown;
    }
    const read = () => act(() => new Promise((done) => setTimeout(done, 20)));

    it("opens on Ready for merge, then Need you, then Building, then the first column", async () => {
      await live(withGate);
      expect(viewed()).toEqual(["Merge"]);
      act(() => turn(fleet({ factory: without(6) })));
      act(() => forgetColumn());
      await waitFor(() => expect(viewed()).toEqual(["Need you"]));
      act(() => turn(fleet({ factory: without(6, 5) })));
      act(() => forgetColumn());
      await waitFor(() => expect(viewed()).toEqual(["Building"]));
      act(() => turn(fleet({ factory: without(6, 5, 1) })));
      act(() => forgetColumn());
      await waitFor(() => expect(viewed()).toEqual(["Up next"]));
    });

    it("waits for what needs you before it settles, and stays there when a better column fills later", async () => {
      let answer: (response: Response) => void = () => {};
      const held = new Promise<Response>((done) => (answer = done));
      await live(without(6, 5), { "/api/attention": () => held });
      expect(viewed()).toEqual(["Building"]);
      act(() => turn(fleet({ factory: without(6) })));
      expect(viewed()).toEqual(["Need you"]);
      await act(async () => answer(json(200, { items: [] })));
      await read();
      act(() => turn(fleet({ factory: withGate })));
      expect(viewed()).toEqual(["Need you"]);
    });

    it("shows the board after 2 s when a factory never answers, and does not move when a better column fills later", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        const shared = settings({ projects: [...settings().projects, { id: "p2", name: "silent", repo: "/tmp/silent.git" }], project_factory: { p2: { on: true } } as never });
        phone();
        fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
        await renderApp(<Turning first={fleet({ factory: without(6, 5), settings: shared })} />, "/");
        const hidden = () => document.querySelector("[data-columns]")!.classList.contains("invisible");
        expect(viewed()).toEqual(["Building"]);
        await act(() => vi.advanceTimersByTimeAsync(1000));
        expect(hidden()).toBe(true);
        await act(() => vi.advanceTimersByTimeAsync(1000));
        expect(hidden()).toBe(false);
        act(() => turn(fleet({ factory: withGate, settings: shared })));
        expect(viewed()).toEqual(["Building"]);
      } finally {
        vi.useRealTimers();
      }
    });

    it("lands on the nearest neighbour when the column in view goes, and stays there when it comes back", async () => {
      await live(withGate);
      await read();
      fireEvent.click(within(stages()).getByRole("button", { name: "Gate, 1" }));
      act(() => turn(fleet({ factory: without(3) })));
      await waitFor(() => expect(viewed()).toEqual(["Building"]));
      act(() => turn(fleet({ factory: withGate })));
      expect(viewed()).toEqual(["Building"]);
    });

    async function laidOut(steps: (at: { pager: () => HTMLElement; spot: (id: string) => number; slide: (to: number) => void; resize: (to: number) => void }) => Promise<void>) {
      let wide = 390;
      let resized = () => {};
      const pages = () => [...document.querySelectorAll<HTMLElement>("[data-column]")];
      const pager = () => document.querySelector<HTMLElement>("[data-columns]")!;
      const spot = (id: string) => pages().findIndex((one) => one.dataset.column === id) * (wide - 32);
      vi.stubGlobal(
        "ResizeObserver",
        class {
          constructor(told: () => void) {
            const before = resized;
            resized = () => {
              before();
              told();
            };
          }
          observe() {}
          unobserve() {}
          disconnect() {}
        },
      );
      const spies = [
        vi.spyOn(HTMLElement.prototype, "offsetLeft", "get").mockImplementation(function (this: HTMLElement) {
          return this.dataset.column === undefined ? 0 : spot(this.dataset.column) + 20;
        }),
        vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(() => wide - 40),
        vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(() => wide),
        vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, 0, wide, 700)),
      ];
      const slide = (to: number) => {
        pager().scrollLeft = to;
        fireEvent.scroll(pager());
      };
      const resize = (to: number) => {
        wide = to;
        act(() => resized());
      };
      try {
        await live(withGate);
        await read();
        await steps({ pager, spot, slide, resize });
      } finally {
        for (const spy of spies) spy.mockRestore();
      }
    }

    it("keeps the column in view, and how far it is scrolled across, when a column to its left goes and when the width changes", () =>
      laidOut(async ({ pager, spot, slide, resize }) => {
        slide(spot("building") + 10);
        expect(viewed()).toEqual(["Building"]);
        const was = spot("building");
        act(() => turn(fleet({ factory: without(5) })));
        await waitFor(() => expect(columns()).not.toContain("Need you"));
        expect(spot("building")).toBe(was - 358);
        expect(pager().scrollLeft).toBe(spot("building") + 10);
        resize(700);
        expect(spot("building")).toBe(1336);
        expect(pager().scrollLeft).toBe(1346);
        expect(viewed()).toEqual(["Building"]);
      }));

    it("stays on the stage pressed while the columns slide past others, and follows a scroll again once there", () =>
      laidOut(async ({ spot, slide }) => {
        fireEvent.click(within(stages()).getByRole("button", { name: "Gate, 1" }));
        slide(spot("building"));
        expect(viewed()).toEqual(["Gate"]);
        slide(spot("gate"));
        expect(viewed()).toEqual(["Gate"]);
        slide(spot("building"));
        expect(viewed()).toEqual(["Building"]);
      }));

    it("waits for the first read of a hand-made workspace's pull request before it settles", async () => {
      let answer: (response: Response) => void = () => {};
      const held = new Promise<Response>((done) => (answer = done));
      phone();
      fakeDaemon({ "GET /api/factory": () => json(200, overview()), "POST /api/workspaces/:id/pr": () => held });
      const machines = [machine(ME, "studio", { workspaces: [manualView("w1", "first")] })];
      const records = [workspace(ME, "w1", "first"), terminal(ME, "t-w1", "w1"), session(ME, "s-w1", "w1", "t-w1", "idle")];
      await renderApp(<Turning first={fleet({ factory: without(6), records }, { machines })} />);
      await read();
      expect(viewed()).toEqual(["Need you"]);
      await act(async () => answer(json(200, shipping())));
      await waitFor(() => expect(viewed()).toEqual(["Merge"]));
    });

    it.each([
      ["a finger", (pager: Element) => fireEvent.pointerDown(pager)],
      ["a wheel", (pager: Element) => fireEvent.wheel(pager)],
      ["a key", (pager: Element) => fireEvent.keyDown(pager, { key: "Tab" })],
    ])("stays on the remembered column %s touched, when the live board brings one it would open on", async (_, touch) => {
      phone();
      fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
      await renderApp(<Turning first={fleet({ factory: without(6) }, { remembering: true, stale: true })} />);
      expect(viewed()).toEqual(["Need you"]);
      touch(document.querySelector("[data-columns]")!);
      act(() => turn(fleet({ factory: withGate })));
      await waitFor(() => expect(columns()).toContain("Ready for merge"));
      await read();
      expect(viewed()).toEqual(["Need you"]);
    });

    it("moves an untouched remembered board to what the live one opens on, however long that takes", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        phone();
        fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
        await renderApp(<Turning first={fleet({ factory: without(6) }, { remembering: true, stale: true })} />);
        expect(viewed()).toEqual(["Need you"]);
        await act(() => vi.advanceTimersByTimeAsync(5000));
        act(() => turn(fleet({ factory: withGate })));
        expect(viewed()).toEqual(["Merge"]);
      } finally {
        vi.useRealTimers();
      }
    });

    it.each([
      ["scrolls the board down to its columns", undefined, 900],
      ["stays at the top while Slot by slot is open", "open", 0],
    ])("%s on a phone", async (_, slots, top) => {
      if (slots) localStorage.setItem("foundry.flow.slots", slots);
      const tall = vi.spyOn(Element.prototype, "scrollHeight", "get").mockImplementation(() => 900);
      try {
        await live(withGate);
        expect(document.querySelector("[data-board-scroll]")!.scrollTop).toBe(top);
      } finally {
        tall.mockRestore();
      }
    });

    it("goes back to the column once a lost connection is over", async () => {
      await live(withGate);
      await read();
      act(() => turn(fleet({ factory: undefined }, { stale: true })));
      act(() => turn(fleet({ factory: withGate })));
      expect(viewed()).toEqual(["Merge"]);
    });

    it("keeps the column after the board is left and opened again", async () => {
      const first = await live(withGate);
      await read();
      fireEvent.click(within(stages()).getByRole("button", { name: "Building, 1" }));
      first.unmount();
      await live(withGate);
      expect(viewed()).toEqual(["Building"]);
    });

    it("gives each column its own vertical place back when the board is opened again", async () => {
      const column = (id: string) => document.querySelector<HTMLElement>(`[data-column="${id}"]`)!;
      const first = await live(withGate);
      await read();
      column("building").scrollTop = 800;
      fireEvent.scroll(column("building"));
      first.unmount();
      await live(withGate);
      expect(column("building").scrollTop).toBe(800);
      expect(column("gate").scrollTop).toBe(0);
    });

    it("goes to the column of the card named by card=, over the one it was on", async () => {
      const { router } = await live(withGate);
      await read();
      const card = screen.getByRole("article", { name: "three" }).dataset.card;
      const scrolled = vi.fn();
      Element.prototype.scrollIntoView = scrolled;
      await act(() => router.navigate({ to: "/", search: { card } }));
      await waitFor(() => expect(viewed()).toEqual(["Gate"]));
      expect(scrolled.mock.contexts).toEqual([screen.getByRole("article", { name: "three" })]);
      expect(scrolled).toHaveBeenCalledWith({ behavior: "auto", block: "nearest", inline: "center" });
    });

    it("follows J to the column of the card it selects", async () => {
      await live(withGate);
      await read();
      fireEvent.keyDown(document.body, { key: "j" });
      expect(viewed()).toEqual(["Need you"]);
      fireEvent.keyDown(document.body, { key: "j" });
      expect(viewed()).toEqual(["Up next"]);
    });

    it("gives lost focus to a card of the column in view, not to the first card of the board", async () => {
      await live(withGate);
      await read();
      fireEvent.click(within(stages()).getByRole("button", { name: "Building, 1" }));
      act(() => (document.activeElement as HTMLElement | null)?.blur());
      act(() => turn(fleet({ factory: without(3) })));
      expect(document.activeElement).toBe(screen.getByRole("article", { name: "one" }));
      expect(viewed()).toEqual(["Building"]);
    });

    it("jumps instead of sliding under reduced motion", async () => {
      const scrolled = vi.fn();
      Element.prototype.scrollIntoView = scrolled;
      await live(withGate);
      await read();
      fireEvent.click(within(stages()).getByRole("button", { name: "Building, 1" }));
      expect(scrolled).toHaveBeenLastCalledWith({ behavior: "smooth", block: "nearest", inline: "center" });
      vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(prefers-reduced-motion: reduce)", addEventListener() {}, removeEventListener() {} }));
      fireEvent.click(within(stages()).getByRole("button", { name: "Gate, 1" }));
      expect(scrolled).toHaveBeenLastCalledWith({ behavior: "auto", block: "nearest", inline: "center" });
    });

    it("comes back from the Blocked view to Up next", async () => {
      await live({ p1: { ...withGate.p1, ready: [ready(10), ready(30, [2])] } });
      await read();
      expect(viewed()).toEqual(["Merge"]);
      fireEvent.click(screen.getByRole("button", { name: "1 blocked, waiting on other issues" }));
      fireEvent.click(await screen.findByRole("button", { name: "Back" }));
      await waitFor(() => expect(viewed()).toEqual(["Up next"]));
    });
  });

  it("renders no Stages strip above the launchpad", async () => {
    phone();
    await showFlow(fleet({}));
    expect(screen.getByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
    expect(screen.queryByRole("navigation", { name: "Stages" })).toBeNull();
  });

  it("draws the Postponed group and no Waiting group, and counts only the waiting entries in the blocked row", async () => {
    phone();
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1)], ready: [ready(10), { ...ready(11, [2]), postponed: true }, ...many(30, 2, [2])] }) } }));
    expect(within(column("Up next")).getByRole("group", { name: "Postponed" })).toBeDefined();
    expect(within(column("Up next")).queryByRole("group", { name: "Waiting on another issue" })).toBeNull();
    expect(screen.getByRole("button", { name: "2 blocked, waiting on other issues" })).toBeDefined();
  });

  it("counts the waiting entries the phone leaves out of Up next in the unlocks badge of the entry they wait on", async () => {
    phone();
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1)], ready: [ready(10), ready(11), ...many(30, 2, [10]), ready(32, [11])] }) } }));
    expect(within(within(column("Up next")).getByRole("article", { name: "issue 10" })).getByText("unlocks 2")).toBeDefined();
    expect(within(within(column("Up next")).getByRole("article", { name: "issue 11" })).getByText("unlocks 1")).toBeDefined();
  });

  it("renders no blocked row when nothing in Up next is blocked", async () => {
    phone();
    await showFlow(fleet({ factory: { p1: status("p1", { runs: [holding(1)], ready: [ready(10)] }) } }));
    expect(screen.queryByRole("button", { name: /waiting on other issues/ })).toBeNull();
  });

  describe("the blocked view", () => {
    const outside: FactoryWaiting = { ...ready(13), blocked_by: [{ repo: "o/other", number: 3 }] };
    const factory = { p1: status("p1", { runs: [holding(3, ME, { title: "three" })], ready: [ready(9), ready(10, [7]), ready(11, [3]), ready(12, [7]), outside] }) };
    const shared = settings({ projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }] });

    async function openBlocked() {
      phone();
      await showFlow(fleet({ factory, settings: shared }));
      fireEvent.click(screen.getByRole("button", { name: "4 blocked, waiting on other issues" }));
      await screen.findByRole("heading", { name: "Blocked" });
    }

    it("replaces Slots, Stages and the columns with Back, the Blocked heading and the count", async () => {
      await openBlocked();
      expect(screen.queryByRole("region", { name: "Slots" })).toBeNull();
      expect(screen.queryByRole("navigation", { name: "Stages" })).toBeNull();
      expect(columns()).toEqual([]);
      expect(screen.getByRole("button", { name: "Back" })).toBeDefined();
      const heading = screen.getByRole("heading", { name: "Blocked" });
      expect(heading.parentElement?.textContent).toContain("4");
    });

    it("groups the blocked cards by what they wait for: under way first, then what is not on the board, the most held back first", async () => {
      await openBlocked();
      const groups = screen.getAllByRole("group");
      expect(groups.map((g) => g.getAttribute("aria-label"))).toEqual(["After #3", "After #7", "After o/other#3"]);
      expect(within(groups[1]).getAllByRole("button").map((b) => b.textContent)).toEqual([expect.stringContaining("#10"), expect.stringContaining("#12")]);
      expect(within(groups[1]).getByText("AFTER")).toBeDefined();
      expect(within(groups[1]).getByText("#7")).toBeDefined();
      expect(within(groups[2]).getByText("o/other#3")).toBeDefined();
    });

    it("shows a blocker's own card and where it is, and a press on it goes to that card", async () => {
      await openBlocked();
      const blocker = within(screen.getByRole("region", { name: "UNDER WAY" })).getByRole("button", { name: /three/ });
      expect(blocker.textContent).toContain("Building");
      fireEvent.click(blocker);
      await waitFor(() => expect(screen.queryByRole("heading", { name: "Blocked" })).toBeNull());
      expect((await screen.findByRole("complementary", { name: "Peek" })).textContent).toContain("o__r__3__1");
    });

    it("shows each row's issue and title, and opens its issue like a card click", async () => {
      const opened = vi.fn();
      vi.stubGlobal("open", opened);
      await openBlocked();
      const row = screen.getByRole("button", { name: /issue 11/ });
      expect(row.textContent).toContain("#11");
      fireEvent.click(row);
      expect(opened).toHaveBeenCalledWith(expect.stringContaining("/issues/11"), "_blank", "noopener,noreferrer");
    });

    it("goes back to the board on Back, with focus on the blocked row it opened from", async () => {
      await openBlocked();
      fireEvent.click(screen.getByRole("button", { name: "Back" }));
      expect(await screen.findByRole("region", { name: "Slots" })).toBeDefined();
      expect(stages()).toBeDefined();
      expect(columns()).toEqual(["Up next", "Building"]);
      expect(document.activeElement).toBe(screen.getByRole("button", { name: /blocked, waiting on other issues/ }));
    });

    describe("browser history", () => {
      const heading = () => screen.queryByRole("heading", { name: "Blocked" });
      const blockedRow = () => screen.getByRole("button", { name: /blocked, waiting on other issues/ });
      const index = (router: { state: { location: { state: { __TSR_index: number } } } }) => router.state.location.state.__TSR_index;

      async function showBlockedAt(path: string, over: Partial<FleetViewValue> = fleet({ factory, settings: shared })) {
        fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
        return renderApp(flowTree(over), path);
      }

      it("moves to /?blocked=1 with one more history entry when the blocked row is pressed", async () => {
        phone();
        const { router } = await showFlow(fleet({ factory, settings: shared }));
        const before = router.history.length;
        fireEvent.click(blockedRow());
        await waitFor(() => expect(router.state.location.href).toBe("/?blocked=1"));
        expect(router.history.length).toBe(before + 1);
        expect(heading()).not.toBeNull();
      });

      it("opens with W", async () => {
        phone();
        const { router } = await showFlow(fleet({ factory, settings: shared }));
        fireEvent.keyDown(document.body, { key: "w" });
        await waitFor(() => expect(router.state.location.href).toBe("/?blocked=1"));
        expect(heading()).not.toBeNull();
      });

      it("closes the view when the router's history goes back, with focus on the blocked row", async () => {
        phone();
        const { router } = await showFlow(fleet({ factory, settings: shared }));
        fireEvent.click(blockedRow());
        expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
        act(() => router.history.back());
        await waitFor(() => expect(heading()).toBeNull());
        expect(router.state.location.href).toBe("/");
        expect(screen.getByRole("region", { name: "Slots" })).toBeDefined();
        expect(stages()).toBeDefined();
        expect(columns()).toEqual(["Up next", "Building"]);
        expect(document.activeElement).toBe(blockedRow());
      });

      it("takes the history back to the entry before the row was pressed on Back, adding none", async () => {
        phone();
        const { router } = await showFlow(fleet({ factory, settings: shared }));
        const was = index(router);
        fireEvent.click(blockedRow());
        expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
        const pushed = router.history.length;
        fireEvent.click(screen.getByRole("button", { name: "Back" }));
        await waitFor(() => expect(heading()).toBeNull());
        expect(router.state.location.href).toBe("/");
        expect(index(router)).toBe(was);
        expect(router.history.length).toBe(pushed);
        expect(document.activeElement).toBe(blockedRow());
      });

      it("goes back one history entry when Back is pressed twice before the location changes, and again once the view is reopened", async () => {
        phone();
        const { router } = await showFlow(fleet({ factory, settings: shared }));
        const was = index(router);
        fireEvent.click(blockedRow());
        expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
        const back = vi.spyOn(router.history, "back").mockImplementation(() => {});
        fireEvent.click(screen.getByRole("button", { name: "Back" }));
        fireEvent.click(screen.getByRole("button", { name: "Back" }));
        expect(back).toHaveBeenCalledTimes(1);
        back.mockRestore();
        act(() => router.history.back());
        await waitFor(() => expect(heading()).toBeNull());
        expect(index(router)).toBe(was);
        fireEvent.click(blockedRow());
        expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
        fireEvent.click(screen.getByRole("button", { name: "Back" }));
        await waitFor(() => expect(heading()).toBeNull());
        expect(router.state.location.href).toBe("/");
        expect(index(router)).toBe(was);
      });

      it("drops the param once when Back is pressed twice on a page loaded at /?blocked=1", async () => {
        phone();
        const { router } = await showBlockedAt("/?blocked=1");
        expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
        const replaced = vi.spyOn(router.history, "replace");
        fireEvent.click(screen.getByRole("button", { name: "Back" }));
        fireEvent.click(screen.getByRole("button", { name: "Back" }));
        await waitFor(() => expect(heading()).toBeNull());
        expect(replaced).toHaveBeenCalledTimes(1);
        expect(router.history.length).toBe(1);
      });

      it("opens the view on a page loaded at /?blocked=1, and its Back drops the param with a replace", async () => {
        phone();
        const { router } = await showBlockedAt("/?blocked=1");
        expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
        const was = index(router);
        fireEvent.click(screen.getByRole("button", { name: "Back" }));
        await waitFor(() => expect(heading()).toBeNull());
        expect(router.state.location.href).toBe("/");
        expect(index(router)).toBe(was);
        expect(router.history.length).toBe(1);
        expect(document.activeElement).toBe(blockedRow());
      });

      it("drops blocked=1 with a replace at md and wider", async () => {
        wide();
        const { router } = await showBlockedAt("/?blocked=1");
        await waitFor(() => expect(router.state.location.href).toBe("/"));
        expect(router.history.length).toBe(1);
        expect(heading()).toBeNull();
        expect(columns()).toEqual(NAMES);
      });

      it("drops blocked=1 with a replace when no Up next card is blocked", async () => {
        phone();
        const { router } = await showBlockedAt("/?blocked=1", fleet({ factory: { p1: status("p1", { runs: [holding(3)], ready: [ready(9)] }) }, settings: shared }));
        await waitFor(() => expect(router.state.location.href).toBe("/"));
        expect(router.history.length).toBe(1);
        expect(heading()).toBeNull();
      });

      function Arriving({ remembering = false }: { remembering?: boolean }) {
        const [arrived, setArrived] = useState(false);
        const on = { ...shared, project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" as const } } };
        const before = remembering ? fleet({ settings: on }, { remembering: true, stale: true }) : fleet({ factory: {}, settings: on });
        return (
          <>
            <button type="button" onClick={() => setArrived(true)}>
              Arrived
            </button>
            {flowTree(arrived ? fleet({ factory, settings: on }) : before)}
          </>
        );
      }

      it("keeps a loaded /?blocked=1 until the factory statuses arrive, then opens the view", async () => {
        phone();
        fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
        const { router } = await renderApp(<Arriving />, "/?blocked=1");
        await act(() => new Promise((r) => setTimeout(r, 20)));
        expect(router.state.location.href).toBe("/?blocked=1");
        expect(heading()).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: "Arrived" }));
        expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
        expect(router.state.location.href).toBe("/?blocked=1");
        expect(router.history.length).toBe(1);
      });

      it("keeps a loaded /?blocked=1 while the board draws what this browser remembered, then opens the view on the live board", async () => {
        phone();
        fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
        const { router } = await renderApp(<Arriving remembering />, "/?blocked=1");
        await act(() => new Promise((r) => setTimeout(r, 20)));
        expect(router.state.location.href).toBe("/?blocked=1");
        fireEvent.click(screen.getByRole("button", { name: "Arrived" }));
        expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
        expect(router.state.location.href).toBe("/?blocked=1");
        expect(router.history.length).toBe(1);
      });

      it("sets blocked=1 with a replace when card= names a blocked Up next card", async () => {
        phone();
        const { router } = await showBlockedAt("/?card=p1%2310");
        await waitFor(() => expect(router.state.location.href).toBe("/?blocked=1"));
        expect(router.history.length).toBe(1);
        expect(heading()).not.toBeNull();
      });

      it("drops blocked=1 with the card= replace when card= names another card while the view is open", async () => {
        phone();
        const { router } = await showFlow(fleet({ factory, settings: shared }));
        fireEvent.click(blockedRow());
        expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
        const pushed = router.history.length;
        await act(() => router.navigate({ to: "/", search: (s) => ({ ...s, card: "p1#9" }), replace: true }));
        await waitFor(() => expect(router.state.location.href).toBe("/"));
        expect(router.history.length).toBe(pushed);
        expect(heading()).toBeNull();
      });

      it("leaves focus off the blocked row when card= names another card while the view is open", async () => {
        phone();
        const { router } = await showFlow(fleet({ factory, settings: shared }));
        fireEvent.click(blockedRow());
        expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
        await act(() => router.navigate({ to: "/", search: (s) => ({ ...s, card: "p1#9" }), replace: true }));
        await waitFor(() => expect(router.state.location.href).toBe("/"));
        await act(() => new Promise((r) => setTimeout(r, 20)));
        expect(heading()).toBeNull();
        expect(document.activeElement).not.toBe(blockedRow());
      });
    });

    it("goes back to the board when the window widens to md, and stays there when it narrows again", async () => {
      let wideNow = false;
      const listeners = new Set<() => void>();
      vi.stubGlobal("matchMedia", (q: string) => ({
        get matches() {
          return wideNow && q === "(min-width: 768px)";
        },
        addEventListener: (_: string, listen: () => void) => listeners.add(listen),
        removeEventListener: (_: string, listen: () => void) => listeners.delete(listen),
      }));
      const resize = (to: boolean) => {
        wideNow = to;
        act(() => listeners.forEach((listen) => listen()));
      };
      const { router } = await showFlow(fleet({ factory, settings: shared }));
      fireEvent.click(screen.getByRole("button", { name: "4 blocked, waiting on other issues" }));
      expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
      resize(true);
      expect(screen.queryByRole("heading", { name: "Blocked" })).toBeNull();
      await waitFor(() => expect(router.state.location.href).toBe("/"));
      expect(screen.getByRole("region", { name: "Slots" })).toBeDefined();
      expect(columns()).toEqual(NAMES);
      resize(false);
      expect(screen.queryByRole("heading", { name: "Blocked" })).toBeNull();
      expect(columns()).toEqual(["Up next", "Building"]);
    });

    it("goes back to the board when no Up next card is blocked any more", async () => {
      phone();
      const freed = { p1: status("p1", { runs: [holding(3, ME, { title: "three" })], ready: [9, 10, 11, 12, 13].map((issue) => ready(issue)) }) };
      function Freeing() {
        const [done, setDone] = useState(false);
        return (
          <>
            <button type="button" onClick={() => setDone(true)}>
              Blockers merge
            </button>
            {flowTree(fleet({ factory: done ? freed : factory, settings: shared }))}
          </>
        );
      }
      fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
      await renderApp(<Freeing />, "/");
      fireEvent.click(screen.getByRole("button", { name: "4 blocked, waiting on other issues" }));
      expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
      fireEvent.click(screen.getByRole("button", { name: "Blockers merge" }));
      expect(screen.queryByRole("heading", { name: "Blocked" })).toBeNull();
      expect(screen.getByRole("region", { name: "Slots" })).toBeDefined();
      expect(stages()).toBeDefined();
      expect(columns()).toEqual(["Up next", "Building"]);
      expect(cards("Up next")).toHaveLength(5);
    });
  });

  describe("the top bar", () => {
    async function showBar(path = "/", machines = [machine(ME, "studio")]) {
      phone();
      await renderApp(
        withFleet(
          <Shell.Provider value={noShell}>
            <Bar />
          </Shell.Provider>,
          { machines },
        ),
        path,
      );
    }

    it("keeps Flow, Machines, Director and Settings on a terminal page, where no bottom bar is drawn", async () => {
      await showBar("/terminals/t1");
      for (const name of ["Flow", "Machines", "Director", "Settings"]) expect(screen.getByRole("link", { name }).className.split(" ")).not.toContain("max-md:hidden");
    });

    it("makes room for those four on a phone's terminal page by dropping Foundry, which leads where Flow does, and closing the gaps", async () => {
      await showBar("/terminals/t1");
      expect(screen.getByRole("link", { name: "Foundry" }).className.split(" ")).toContain("max-md:hidden");
      expect(screen.getByRole("navigation", { name: "Foundry" }).className.split(" ")).toContain("max-md:gap-3");
      expect(screen.getByRole("banner").className.split(" ")).toContain("max-md:gap-2");
    });

    it("hangs the offline and release dots off their links' corners below md, and keeps them in the row from md up", async () => {
      await showBar("/terminals/t1", [machine(ME, "studio", { sample: { version: "0.9.0", update_refused: null, update_ready: "v0.9.1" } }), machine("m2", "trilogy-mac", { status: "offline" })]);
      for (const name of ["Machines, 1 offline", "Settings, release waiting"]) {
        const dot = screen.getByRole("link", { name }).querySelector("[aria-hidden]")!.className.split(" ");
        expect(dot).toContain("max-md:absolute");
        expect(dot).not.toContain("absolute");
      }
    });

    it("hides Flow, Machines, Director and Settings below md, and keeps Foundry", async () => {
      await showBar();
      for (const name of ["Flow", "Machines", "Director", "Settings"]) expect(screen.getByRole("link", { name }).className.split(" ")).toContain("max-md:hidden");
      expect(screen.getByRole("link", { name: "Foundry" }).className.split(" ")).not.toContain("max-md:hidden");
    });

    it("makes Jump to and New task 38px squares, New task showing only its plus but keeping its name", async () => {
      await showBar();
      const jump = screen.getByRole("button", { name: "Jump to" });
      const task = screen.getByRole("button", { name: "New task" });
      for (const b of [jump, task]) expect(b.className.split(" ")).toContain("max-md:size-[38px]");
      expect(task.getAttribute("aria-label")).toBe("New task");
      expect(within(task).getByText("New task").className.split(" ")).toContain("max-md:hidden");
    });
  });

  describe("selection", () => {
    const board = { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: [ready(10), ready(11, [2]), ready(12)] }) };
    const picked = () => screen.queryAllByRole("article").filter((a) => a.getAttribute("aria-current") === "true").map((a) => a.getAttribute("aria-label"));
    const peeked = () => screen.queryByRole("complementary", { name: "Peek" });
    const press = (key: string) => fireEvent.keyDown(document.body, { key });

    async function ask(card: string) {
      fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
      const shown = await renderApp(flowTree(fleet({ factory: board })), "/");
      fireEvent.click(screen.getByRole("article", { name: "one" }));
      await act(() => shown.router.navigate({ to: "/", search: { card } }));
      await waitFor(() => expect(shown.router.state.location.search.card).toBeUndefined());
      return shown;
    }

    it("skips blocked Up next cards with J and K on a phone, keeping the column order", async () => {
      phone();
      await showFlow(fleet({ factory: board }));
      for (const name of ["issue 10", "issue 12", "one", "one"]) {
        press("j");
        expect(picked()).toEqual([name]);
      }
      for (const name of ["issue 12", "issue 10", "issue 10"]) {
        press("k");
        expect(picked()).toEqual([name]);
      }
    });

    it("moves keyboard focus to the card J selects on a phone, as on a desktop", async () => {
      phone();
      await showFlow(fleet({ factory: board }));
      document.body.focus();
      press("j");
      expect(picked()).toEqual(["issue 10"]);
      expect(document.activeElement).toBe(screen.getByRole("article", { name: "issue 10" }));
      press("j");
      expect(picked()).toEqual(["issue 12"]);
      expect(document.activeElement).toBe(screen.getByRole("article", { name: "issue 12" }));
    });

    it("steps onto blocked Up next cards with J and K at md and wider once the Waiting group is shown", async () => {
      wide();
      await showFlow(fleet({ factory: board }));
      for (const name of ["issue 10", "issue 12", "one"]) {
        press("j");
        expect(picked()).toEqual([name]);
      }
      fireEvent.click(within(screen.getByRole("group", { name: "Waiting on another issue" })).getByRole("button", { name: "Show" }));
      press("k");
      expect(picked()).toEqual(["issue 11"]);
      press("k");
      expect(picked()).toEqual(["issue 12"]);
    });

    it("opens the Blocked view with no card selected when card= names a blocked Up next card on a phone", async () => {
      phone();
      await ask("p1#11");
      expect(screen.getByRole("heading", { name: "Blocked" })).toBeDefined();
      expect(screen.getByRole("button", { name: /issue 11/ })).toBeDefined();
      expect(peeked()).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Back" }));
      await waitFor(() => expect(columns()).toEqual(["Up next", "Building"]));
      expect(picked()).toEqual([]);
      press("j");
      expect(picked()).toEqual(["issue 10"]);
    });

    it("selects an unblocked Up next card named by card= on a phone, with no Blocked view", async () => {
      phone();
      await ask("p1#12");
      expect(screen.queryByRole("heading", { name: "Blocked" })).toBeNull();
      expect(picked()).toEqual(["issue 12"]);
    });

    it("selects a blocked Up next card named by card= at md and wider, with no Blocked view", async () => {
      wide();
      await ask("p1#11");
      expect(screen.queryByRole("heading", { name: "Blocked" })).toBeNull();
      expect(picked()).toEqual(["issue 11"]);
      expect(within(screen.getByRole("group", { name: "Waiting on another issue" })).getByRole("button", { name: "Hide" })).toBeDefined();
    });

    it("ignores J, K, Space and Enter while the Blocked view is open on a phone", async () => {
      phone();
      const studio = machine(ME, "studio", { workspaces: [manualView("w1", "first", "working")] });
      const records = [workspace(ME, "w1", "first"), terminal(ME, "t-w1", "w1"), session(ME, "s-w1", "w1", "t-w1", "working")];
      const { router } = await showFlow(fleet({ factory: board, records }, { machines: [studio] }));
      fireEvent.click(await screen.findByRole("article", { name: "first" }));
      press(" ");
      expect(picked()).toEqual(["first"]);
      expect(peeked()).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "1 blocked, waiting on other issues" }));
      expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
      press("k");
      press("j");
      press(" ");
      press("Enter");
      await new Promise((r) => setTimeout(r, 20));
      expect(router.state.location.pathname).toBe("/");
      expect(peeked()).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Back" }));
      await waitFor(() => expect(screen.queryByRole("heading", { name: "Blocked" })).toBeNull());
      expect(picked()).toEqual(["first"]);
      expect(peeked()).toBeNull();
    });

    it("shuts the Blocked view when card= names an unblocked card while it is open on a phone", async () => {
      phone();
      fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
      const shown = await renderApp(flowTree(fleet({ factory: board })), "/");
      fireEvent.click(screen.getByRole("button", { name: "1 blocked, waiting on other issues" }));
      expect(await screen.findByRole("heading", { name: "Blocked" })).toBeDefined();
      await act(() => shown.router.navigate({ to: "/", search: { card: "p1#12" } }));
      await waitFor(() => expect(shown.router.state.location.search).toEqual({}));
      expect(screen.queryByRole("heading", { name: "Blocked" })).toBeNull();
      expect(picked()).toEqual(["issue 12"]);
    });

    describe("card= to an entry of a hidden Up next group", () => {
      const grouped = {
        p1: status("p1", {
          runs: [holding(1, ME, { title: "one" })],
          ready: [ready(10), ready(11, [2]), { ...ready(12), postponed: true }, { ...ready(13, [2]), postponed: true }, { ...ready(14), postponed: true }, ready(15, [2])],
        }),
      };
      const showButton = (group: string) => within(screen.getByRole("group", { name: group })).getByRole("button");

      async function open() {
        fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
        const shown = await renderApp(flowTree(fleet({ factory: grouped })), "/");
        const name = async (card: string) => {
          await act(() => shown.router.navigate({ to: "/", search: { card } }));
          await waitFor(() => expect(shown.router.state.location.search.card).toBeUndefined());
        };
        return name;
      }

      it("shows the Postponed group and selects a postponed entry at md and wider", async () => {
        wide();
        const name = await open();
        await name("p1#12");
        expect(picked()).toEqual(["issue 12"]);
        expect(showButton("Postponed").textContent).toBe("Hide");
      });

      it("shows the Postponed group again for a second postponed entry after it was hidden", async () => {
        wide();
        const name = await open();
        await name("p1#12");
        fireEvent.click(showButton("Postponed"));
        expect(showButton("Postponed").textContent).toBe("Show");
        await name("p1#14");
        await waitFor(() => expect(showButton("Postponed").textContent).toBe("Hide"));
        expect(picked()).toEqual(["issue 14"]);
      });

      it("shows the Waiting group again for a second waiting entry after it was hidden", async () => {
        wide();
        const name = await open();
        await name("p1#11");
        fireEvent.click(showButton("Waiting on another issue"));
        expect(showButton("Waiting on another issue").textContent).toBe("Show");
        await name("p1#15");
        await waitFor(() => expect(showButton("Waiting on another issue").textContent).toBe("Hide"));
        expect(picked()).toEqual(["issue 15"]);
      });

      it("selects a postponed entry that is also blocked on a phone, with no Blocked view", async () => {
        phone();
        const name = await open();
        await name("p1#13");
        expect(screen.queryByRole("heading", { name: "Blocked" })).toBeNull();
        expect(picked()).toEqual(["issue 13"]);
        expect(showButton("Postponed").textContent).toBe("Hide");
      });
    });
  });
});

describe("flow filter", () => {
  const KEY = "foundry.flow.filter";
  const shared = settings({
    projects: [
      { id: "p1", name: "demo", repo: "https://github.com/o/r" },
      { id: "p2", name: "two", repo: "https://github.com/o/s" },
    ],
  });
  const machines = () => [
    machine(ME, "studio", { workspaces: [manualView("w1", "first", "working"), manualView("w2", "fac", "working", { factory: { run: "o__r__1__1" } })] }),
    machine(OTHER, "foundry-mini", { workspaces: [manualView("w3", "third", "working", { project: "two", projectId: "p2" })] }),
  ];
  const records = [
    workspace(ME, "w1", "first"),
    terminal(ME, "t-w1", "w1"),
    session(ME, "s-w1", "w1", "t-w1", "working"),
    workspace(ME, "w2", "fac"),
    terminal(ME, "t-w2", "w2"),
    session(ME, "s-w2", "w2", "t-w2", "working"),
    workspace(OTHER, "w3", "third", { project: "p2" }),
    terminal(OTHER, "t-w3", "w3"),
    session(OTHER, "s-w3", "w3", "t-w3", "working"),
  ];
  const factory = { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: [ready(10), ready(11)] }) };
  const view = (over: Partial<FleetState> = {}) => fleet({ factory, records, settings: shared, held: { [ME]: bot, [OTHER]: bot }, ...over }, { machines: machines() });
  const names = () => screen.queryAllByRole("article").map((a) => a.getAttribute("aria-label"));
  const row = () => screen.queryByRole("region", { name: "Filter" });
  const stored = () => JSON.parse(localStorage.getItem(KEY) ?? "null") as unknown;
  const list = () => screen.getByRole("list", { name: "Machines" });
  const chip = (card: string, project: string) => within(screen.getByRole("article", { name: card })).getByRole("button", { name: `Filter by ${project}` });
  const picked = () => screen.queryAllByRole("article").filter((a) => a.getAttribute("aria-current") === "true").map((a) => a.getAttribute("aria-label"));
  const peeked = () => screen.queryByRole("complementary", { name: "Peek" });
  const wide = () => vi.stubGlobal("matchMedia", (q: string) => ({ matches: q === "(min-width: 768px)", addEventListener() {}, removeEventListener() {} }));
  const phone = () => vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  const select = (name: string) => within(row() as HTMLElement).getByRole<HTMLSelectElement>("combobox", { name });
  const projectSelect = () => select("Filter by project");
  const machineSelect = () => select("Filter by machine");
  const shown = (field: HTMLSelectElement) => field.selectedOptions[0]?.textContent;
  const clearButton = () => within(row() as HTMLElement).queryByRole("button", { name: "Clear" });

  it("shows every card, and the Filter row with both selects on All and no Clear, while the filter is off", async () => {
    await showFlow(view());
    expect(row()).not.toBeNull();
    expect(shown(projectSelect())).toBe("All projects");
    expect(shown(machineSelect())).toBe("All machines");
    expect(clearButton()).toBeNull();
    expect(names()).toEqual(expect.arrayContaining(["issue 10", "issue 11", "first", "one", "third"]));
  });

  it("filters to a card's project from its chip, without selecting the card, and back off again", async () => {
    await showFlow(view());
    const first = chip("first", "demo");
    expect(first.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(first);
    expect(stored()).toEqual({ project: "p1" });
    expect(chip("first", "demo").getAttribute("aria-pressed")).toBe("true");
    expect(names()).not.toContain("third");
    expect(names()).toEqual(expect.arrayContaining(["issue 10", "first", "one"]));
    expect(picked()).toEqual([]);
    expect(peeked()).toBeNull();
    expect(shown(projectSelect())).toBe("demo");
    fireEvent.click(chip("one", "demo"));
    expect(stored()).toBeNull();
    expect(shown(projectSelect())).toBe("All projects");
    expect(clearButton()).toBeNull();
    expect(names()).toContain("third");
  });

  it("puts the keyboard back on the chip that set the filter when Clear turns it off", async () => {
    await showFlow(view());
    const first = chip("first", "demo");
    first.focus();
    fireEvent.click(first);
    const clear = within(row() as HTMLElement).getByRole("button", { name: "Clear" });
    clear.focus();
    fireEvent.click(clear);
    expect(clearButton()).toBeNull();
    expect(document.activeElement).toBe(chip("first", "demo"));
  });

  it("puts the keyboard on the first card when Clear turns off a filter the board opened with", async () => {
    localStorage.setItem(KEY, JSON.stringify({ project: "p1" }));
    await showFlow(view());
    (document.activeElement as HTMLElement | null)?.blur();
    const clear = within(row() as HTMLElement).getByRole("button", { name: "Clear" });
    clear.focus();
    fireEvent.click(clear);
    expect(clearButton()).toBeNull();
    expect(document.activeElement).toBe(screen.getAllByRole("article")[0]);
  });

  it("filters to a machine from its button in the Slots strip, and back off again", async () => {
    await showFlow(view());
    const items = within(list()).getAllByRole("listitem");
    const mini = within(list()).getByRole("button", { name: "Filter by foundry-mini" });
    expect(items[1].firstElementChild).toBe(mini);
    expect(mini.textContent).toBe("mini");
    expect(mini.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(mini);
    expect(stored()).toEqual({ machine: OTHER });
    expect(mini.getAttribute("aria-pressed")).toBe("true");
    expect(within(list()).getByRole("button", { name: "Filter by studio" }).getAttribute("aria-pressed")).toBe("false");
    expect(names()).toEqual(["third"]);
    expect(shown(machineSelect())).toBe("foundry-mini");
    fireEvent.click(within(list()).getByRole("button", { name: "Filter by studio" }));
    expect(stored()).toEqual({ machine: ME });
    expect(names().sort()).toEqual(["first", "one"]);
    fireEvent.click(within(list()).getByRole("button", { name: "Filter by studio" }));
    expect(stored()).toBeNull();
    expect(shown(machineSelect())).toBe("All machines");
    expect(clearButton()).toBeNull();
  });

  it("shows a pressed machine's name in flow-text and an unpressed one in flow-dim, with a pointer and the board's own focus outline", async () => {
    await showFlow(view());
    const mini = within(list()).getByRole("button", { name: "Filter by foundry-mini" });
    const label = within(mini).getByText("mini");
    expect(label.className).toContain("text-(--flow-dim)");
    for (const c of ["cursor-pointer", "flex", "items-center", "gap-1.25"]) expect(mini.className).toContain(c);
    expect(mini.className).not.toMatch(/focus|ring-|outline-/);
    fireEvent.click(chip("first", "demo"));
    expect(within(row() as HTMLElement).getByRole("button", { name: "Clear" }).className).not.toMatch(/focus|ring-|outline-/);
    fireEvent.click(mini);
    expect(label.className).toContain("text-(--flow-text)");
    expect(label.className).not.toContain("text-(--flow-dim)");
  });

  it("makes a paused or offline machine a button too, and never the vims item", async () => {
    const host = settings({ ...shared, project_host: { p1: { on: true } } as never });
    const offline = [machine(ME, "studio"), machine(OTHER, "foundry-mini", { status: "offline" })];
    await showFlow(fleet({ factory, settings: host, held: {} }, { machines: offline }));
    expect(within(list()).getByRole("button", { name: "Filter by studio" }).textContent).toContain("paused");
    expect(within(list()).getByRole("button", { name: "Filter by foundry-mini" }).textContent).toContain("offline");
    const items = within(list()).getAllByRole("listitem");
    expect(items.at(-1)?.textContent).toBe("vims");
    expect(within(items.at(-1) as HTMLElement).queryByRole("button")).toBeNull();
  });

  it("shows both halves in their selects, and Clear, 12 px flow-muted text, turns both off", async () => {
    localStorage.setItem(KEY, JSON.stringify({ project: "p1", machine: ME }));
    await showFlow(view());
    expect(shown(projectSelect())).toBe("demo");
    expect(shown(machineSelect())).toBe("studio");
    expect(names().sort()).toEqual(["first", "one"]);
    const clear = clearButton() as HTMLElement;
    for (const c of ["text-xs", "text-(--flow-muted)", "hover:underline", "cursor-pointer"]) expect(clear.className).toContain(c);
    fireEvent.click(clear);
    expect(stored()).toBeNull();
    expect(shown(projectSelect())).toBe("All projects");
    expect(shown(machineSelect())).toBe("All machines");
    expect(clearButton()).toBeNull();
    expect(names()).toContain("third");
  });

  it("puts the selects at the end of the Slots strip on desktop, after the machines, with the filter on", async () => {
    wide();
    localStorage.setItem(KEY, JSON.stringify({ machine: OTHER }));
    await showFlow(view());
    const region = row() as HTMLElement;
    expect(strip().contains(region)).toBe(true);
    expect(list().compareDocumentPosition(region) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(strip().nextElementSibling?.contains(screen.getByRole("region", { name: "Building" }))).toBe(true);
    expect(region.className).not.toContain("px-6");
  });

  it("puts the row directly above the columns on a phone, in the phone padding", async () => {
    phone();
    localStorage.setItem(KEY, JSON.stringify({ project: "p1" }));
    await showFlow(view());
    const region = row() as HTMLElement;
    expect(region.nextElementSibling?.contains(screen.getByRole("region", { name: "Building" }))).toBe(true);
    expect(region.previousElementSibling).toBe(screen.getByRole("navigation", { name: "Stages" }));
    expect(region.className).toContain("max-md:px-4");
  });

  it("keeps the row when the filter hides every card", async () => {
    localStorage.setItem(KEY, JSON.stringify({ machine: OTHER }));
    await showFlow(fleet({ factory, settings: shared, held: { [ME]: bot, [OTHER]: bot } }, { machines: machines().map((m) => ({ ...m, workspaces: [] })) }));
    expect(names()).toEqual([]);
    expect(shown(machineSelect())).toBe("foundry-mini");
  });

  it("draws no row on the launchpad", async () => {
    localStorage.setItem(KEY, JSON.stringify({ project: "p1" }));
    await showFlow(fleet({ settings: shared }, { machines: [machine(ME, "studio")] }));
    expect(screen.getByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
    expect(row()).toBeNull();
    expect(stored()).toEqual({ project: "p1" });
  });

  it("drops an id that no longer exists, so the board is not filtered to nothing", async () => {
    localStorage.setItem(KEY, JSON.stringify({ project: "gone", machine: "gone" }));
    await showFlow(view());
    expect(shown(projectSelect())).toBe("All projects");
    expect(shown(machineSelect())).toBe("All machines");
    expect(clearButton()).toBeNull();
    expect(names()).toContain("third");
    await waitFor(() => expect(stored()).toBeNull());
  });

  it("counts the filtered cards in the column headers and the More rows", async () => {
    const many = { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: Array.from({ length: 17 }, (_, at) => ready(10 + at)) }) };
    await showFlow(view({ factory: many }));
    const next = screen.getByRole("region", { name: "Up next" });
    expect(within(next).getByRole("button", { name: "2 more ready" })).toBeDefined();
    expect(within(next).getByText("17")).toBeDefined();
    fireEvent.click(within(list()).getByRole("button", { name: "Filter by studio" }));
    expect(within(next).queryAllByRole("article")).toHaveLength(0);
    expect(within(next).queryByRole("button", { name: /more/ })).toBeNull();
    expect(within(next).getByText("0")).toBeDefined();
  });

  it("moves J and K through the filtered cards only", async () => {
    localStorage.setItem(KEY, JSON.stringify({ project: "p2" }));
    await showFlow(view());
    expect(names()).toEqual(["third"]);
    for (const key of ["j", "j", "k"]) {
      fireEvent.keyDown(document.body, { key });
      expect(picked()).toEqual(["third"]);
    }
  });

  it("drops the selection and closes the peek of a card the filter hides", async () => {
    await showFlow(view());
    fireEvent.click(screen.getByRole("article", { name: "first" }));
    expect(peeked()).not.toBeNull();
    fireEvent.click(within(list()).getByRole("button", { name: "Filter by foundry-mini" }));
    expect(peeked()).toBeNull();
    fireEvent.click(within(list()).getByRole("button", { name: "Filter by foundry-mini" }));
    expect(picked()).toEqual([]);
  });

  it("counts every card on the Flow link while the board is filtered", async () => {
    const offline: AttentionItem = { id: "i1", kind: "machine_offline", project: null, machine: OTHER, machine_name: "foundry-mini", what: "Machine offline: foundry-mini", todo: "start it", terminal: null, issue_url: null, pr_url: null, retryable: false };
    const stuck: AttentionItem = { id: "i2", kind: "machine_offline", machine: ME, machine_name: "studio", what: "Machine offline: studio", todo: "start it", terminal: null, issue_url: null, pr_url: null, retryable: false, project: "p1" };
    localStorage.setItem(KEY, JSON.stringify({ project: "p2" }));
    fakeDaemon({ "GET /api/factory": () => json(200, overview()), "/api/attention": () => json(200, { items: [offline, stuck] }) });
    await renderApp(
      withFleet(
        withBoard(
          <Shell.Provider value={noShell}>
            <Bar />
            <FlowRoute />
          </Shell.Provider>,
        ),
        view(),
      ),
      "/",
    );
    expect(await screen.findByRole("link", { name: "Flow, 2 need you" })).toBeDefined();
    expect(within(screen.getByRole("region", { name: "Need you" })).getAllByRole("article").map((a) => a.getAttribute("aria-label"))).toEqual(["Machine offline"]);
  });

  it("counts the filtered cards in the phone's Stages strip and blocked row", async () => {
    phone();
    const waiting = { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: [ready(10), ready(11, [3])] }) };
    await showFlow(view({ factory: waiting }));
    expect(screen.getByRole("button", { name: "1 blocked, waiting on other issues" })).toBeDefined();
    fireEvent.click(chip("third", "two"));
    const stages = screen.getByRole("navigation", { name: "Stages" });
    expect(within(stages).getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual(["Need you, 0", "Merge, 0", "Up next, 0", "Building, 1", "Gate, 0"]);
    expect(screen.queryByRole("button", { name: /blocked, waiting/ })).toBeNull();
  });

  it("shows only the filtered cards in the phone's blocked view, which has no row, and brings the row back on Back", async () => {
    phone();
    localStorage.setItem(KEY, JSON.stringify({ project: "p1" }));
    const waiting = { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: [ready(10, [3]), ready(11, [3])] }), p2: status("p2", { ready: [ready(20, [4])] }) };
    await showFlow(view({ factory: waiting }));
    expect(shown(projectSelect())).toBe("demo");
    fireEvent.click(screen.getByRole("button", { name: "2 blocked, waiting on other issues" }));
    await screen.findByRole("heading", { name: "Blocked" });
    expect(row()).toBeNull();
    const listed = screen.getAllByRole("group").flatMap((g) => within(g).getAllByRole("button").map((b) => b.textContent ?? ""));
    expect(listed).toEqual([expect.stringContaining("#10"), expect.stringContaining("#11")]);
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    await waitFor(() => expect(row()).not.toBeNull());
    expect(shown(projectSelect())).toBe("demo");
  });

  it("turns the filter off to select a card it hides, named by card=", async () => {
    localStorage.setItem(KEY, JSON.stringify({ machine: OTHER }));
    fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
    const { router } = await renderApp(flowTree(view()), "/?card=o__r__1__1");
    await waitFor(() => expect(router.state.location.search).toEqual({}));
    expect(stored()).toBeNull();
    expect(shown(projectSelect())).toBe("All projects");
    expect(shown(machineSelect())).toBe("All machines");
    expect(clearButton()).toBeNull();
    expect(picked()).toEqual(["one"]);
    expect(peeked()?.textContent).toContain("o__r__1__1");
  });

  it("keeps the filter for a card= it shows", async () => {
    localStorage.setItem(KEY, JSON.stringify({ machine: ME }));
    fakeDaemon({ "GET /api/factory": () => json(200, overview()) });
    const { router } = await renderApp(flowTree(view()), "/?card=o__r__1__1");
    await waitFor(() => expect(router.state.location.search).toEqual({}));
    expect(stored()).toEqual({ machine: ME });
    expect(picked()).toEqual(["one"]);
  });

  describe("the filter control", () => {
    const options = (field: HTMLSelectElement) => [...field.options].map((option) => option.textContent);

    it("offers All projects then every project in Settings order, and All machines then every machine in the Slots strip's order by full name, with no vims", async () => {
      const host = settings({ ...shared, project_host: { p1: { on: true } } as never });
      await showFlow(view({ settings: host }));
      expect(options(projectSelect())).toEqual(["All projects", "demo", "two"]);
      expect(options(machineSelect())).toEqual(["All machines", "studio", "foundry-mini"]);
      expect(within(list()).getAllByRole("listitem").at(-1)?.textContent).toBe("vims");
      const strip = within(list()).getAllByRole("button").map((b) => b.getAttribute("aria-label")?.replace("Filter by ", ""));
      expect(options(machineSelect()).slice(1)).toEqual(strip);
      for (const field of [projectSelect(), machineSelect()]) expect(field.tagName).toBe("SELECT");
    });

    it("writes the chosen project and machine to the stored filter, and each All turns only its half off", async () => {
      await showFlow(view());
      fireEvent.change(projectSelect(), { target: { value: projectSelect().options[2].value } });
      expect(stored()).toEqual({ project: "p2" });
      expect(names()).toEqual(["third"]);
      fireEvent.change(machineSelect(), { target: { value: machineSelect().options[2].value } });
      expect(stored()).toEqual({ project: "p2", machine: OTHER });
      expect(shown(projectSelect())).toBe("two");
      expect(shown(machineSelect())).toBe("foundry-mini");
      expect(within(list()).getByRole("button", { name: "Filter by foundry-mini" }).getAttribute("aria-pressed")).toBe("true");
      fireEvent.change(projectSelect(), { target: { value: projectSelect().options[0].value } });
      expect(stored()).toEqual({ machine: OTHER });
      expect(shown(projectSelect())).toBe("All projects");
      fireEvent.change(machineSelect(), { target: { value: machineSelect().options[0].value } });
      expect(stored()).toBeNull();
      expect(shown(machineSelect())).toBe("All machines");
      expect(names()).toContain("first");
    });

    it("shows a choice set through filter.ts from elsewhere at once", async () => {
      await showFlow(view());
      act(() => setFlowFilter({ project: "p1" }));
      expect(shown(projectSelect())).toBe("demo");
      act(() => toggleMachine(OTHER));
      expect(shown(machineSelect())).toBe("foundry-mini");
      expect(shown(projectSelect())).toBe("demo");
      act(() => setFlowFilter({}));
      expect(shown(projectSelect())).toBe("All projects");
      expect(shown(machineSelect())).toBe("All machines");
    });

    it("holds Clear directly after the machine select only while a half is on, and Clear turns both off", async () => {
      await showFlow(view());
      expect(clearButton()).toBeNull();
      fireEvent.change(machineSelect(), { target: { value: machineSelect().options[1].value } });
      const clear = clearButton() as HTMLElement;
      expect(clear.previousElementSibling?.contains(machineSelect())).toBe(true);
      expect(clear.previousElementSibling?.previousElementSibling?.contains(projectSelect())).toBe(true);
      expect(clear.nextElementSibling).toBeNull();
      fireEvent.change(projectSelect(), { target: { value: projectSelect().options[1].value } });
      fireEvent.click(clearButton() as HTMLElement);
      expect(stored()).toBeNull();
      expect(clearButton()).toBeNull();
      expect(shown(projectSelect())).toBe("All projects");
      expect(shown(machineSelect())).toBe("All machines");
    });

    it("renders no Showing sentence, filter on or off", async () => {
      await showFlow(view());
      expect(document.body.textContent).not.toContain("Showing");
      fireEvent.click(chip("first", "demo"));
      fireEvent.click(within(list()).getByRole("button", { name: "Filter by studio" }));
      expect(document.body.textContent).not.toContain("Showing");
    });

    it("draws no row on the launchpad with the filter off", async () => {
      await showFlow(fleet({ settings: shared }, { machines: [machine(ME, "studio")] }));
      expect(screen.getByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
      expect(row()).toBeNull();
    });

    it("draws no row in the phone's Blocked view with the filter off, and brings it back on Back", async () => {
      phone();
      const waiting = { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: [ready(10, [3])] }) };
      await showFlow(view({ factory: waiting }));
      expect(row()).not.toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "1 blocked, waiting on other issues" }));
      await screen.findByRole("heading", { name: "Blocked" });
      expect(row()).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Back" }));
      await waitFor(() => expect(row()).not.toBeNull());
      expect(shown(projectSelect())).toBe("All projects");
    });

    it("puts the selects with the filter off at the end of the Slots strip on desktop, with no row padding of their own", async () => {
      wide();
      await showFlow(view());
      const region = row() as HTMLElement;
      expect(strip().contains(region)).toBe(true);
      expect(strip().nextElementSibling?.contains(screen.getByRole("region", { name: "Building" }))).toBe(true);
      const classes = region.className.split(/\s+/);
      for (const c of ["flex", "items-center", "gap-2", "max-md:px-4", "max-md:pt-4"]) expect(classes).toContain(c);
      for (const c of ["px-6", "pt-4.5"]) expect(classes).not.toContain(c);
    });

    it("styles each select as the frame's closed select: 160 px on desktop, half the row and 44 px of 16 px text on a phone, with no native look", async () => {
      await showFlow(view());
      for (const field of [projectSelect(), machineSelect()]) {
        for (const c of ["appearance-none", "bg-(--flow-card)", "rounded-md", "h-7", "text-xs", "font-flow", "text-ellipsis", "max-md:h-11", "max-md:text-base", "max-md:rounded-lg"]) expect(field.className).toContain(c);
        expect(field.className).toContain("not-focus-visible:outline-(--flow-border)");
        expect(field.className).not.toMatch(/focus:outline-none|focus-visible:ring/);
        expect(field.className).not.toContain("color-scheme");
        const box = field.parentElement as HTMLElement;
        for (const c of ["md:w-40", "max-md:flex-1", "max-md:min-w-0"]) expect(box.className).toContain(c);
        expect(box.querySelector("svg")?.getAttribute("viewBox")).toBe("0 0 14 14");
        expect(box.querySelector("svg")?.getAttribute("class")).toContain("pointer-events-none");
      }
    });

    it("shows All in flow-muted and a chosen name in flow-text", async () => {
      await showFlow(view());
      expect(projectSelect().className).toContain("text-(--flow-muted)");
      expect(projectSelect().className).not.toContain("text-(--flow-text)");
      fireEvent.change(projectSelect(), { target: { value: projectSelect().options[1].value } });
      expect(projectSelect().className).toContain("text-(--flow-text)");
      expect(projectSelect().className).not.toContain("text-(--flow-muted)");
      expect(machineSelect().className).toContain("text-(--flow-muted)");
    });

    it("gives Clear the row's height, 44 px on a phone", async () => {
      localStorage.setItem(KEY, JSON.stringify({ project: "p1" }));
      await showFlow(view());
      const clear = clearButton() as HTMLElement;
      for (const c of ["h-7", "px-1", "shrink-0", "max-md:h-11", "max-md:text-base"]) expect(clear.className).toContain(c);
    });
  });

  describe("the selects on the Slots line", () => {
    const regions = () => screen.queryAllByRole("region", { name: "Filter" });
    const follows = (a: Node, b: Node) => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;

    it("renders region Filter inside region Slots, after list Machines and outside it, at desktop width", async () => {
      wide();
      await showFlow(view());
      const region = row() as HTMLElement;
      expect(strip().contains(region)).toBe(true);
      expect(list().contains(region)).toBe(false);
      expect(follows(list(), region)).toBe(true);
    });

    it("draws no filter row between the Slots strip and the columns at desktop width", async () => {
      wide();
      localStorage.setItem(KEY, JSON.stringify({ project: "p1" }));
      await showFlow(view());
      const columns = strip().nextElementSibling as HTMLElement;
      expect(columns.contains(screen.getByRole("region", { name: "Need you" }))).toBe(true);
      expect(columns.contains(row())).toBe(false);
    });

    it("puts the machines and the selects in one group at the strip's end, 14 px apart, hidden with the machines on a phone", async () => {
      wide();
      await showFlow(view());
      const end = list().parentElement as HTMLElement;
      expect(end.parentElement).toBe(strip());
      expect(end.lastElementChild).toBe(row());
      for (const c of ["flex", "flex-wrap", "items-center", "gap-x-3.5", "max-md:hidden"]) expect(end.className.split(/\s+/)).toContain(c);
    });

    it("keeps the Slots strip 48 px with the 28 px selects in it on desktop", async () => {
      wide();
      await showFlow(view());
      const classes = strip().className.split(/\s+/);
      for (const c of ["min-h-12", "py-[9.5px]", "flex-wrap", "max-md:py-[11px]"]) expect(classes).toContain(c);
      expect(classes).not.toContain("py-[13.5px]");
    });

    it("keeps the selects in the strip when the filter hides every card at desktop width", async () => {
      wide();
      localStorage.setItem(KEY, JSON.stringify({ machine: OTHER }));
      await showFlow(fleet({ factory, settings: shared, held: { [ME]: bot, [OTHER]: bot } }, { machines: machines().map((m) => ({ ...m, workspaces: [] })) }));
      expect(names()).toEqual([]);
      expect(strip().contains(row())).toBe(true);
    });

    it("renders region Slots and no region Filter on the launchpad at desktop width", async () => {
      wide();
      localStorage.setItem(KEY, JSON.stringify({ project: "p1" }));
      await showFlow(fleet({ settings: shared }, { machines: [machine(ME, "studio")] }));
      expect(screen.getByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
      expect(strip()).toBeDefined();
      expect(regions()).toEqual([]);
    });

    it("renders region Filter outside region Slots and right after navigation Stages at phone width", async () => {
      phone();
      await showFlow(view());
      const region = row() as HTMLElement;
      expect(strip().contains(region)).toBe(false);
      expect(region.previousElementSibling).toBe(screen.getByRole("navigation", { name: "Stages" }));
    });

    it("holds exactly one region Filter at desktop width, filter off and on", async () => {
      wide();
      await showFlow(view());
      expect(regions()).toHaveLength(1);
      fireEvent.click(chip("first", "demo"));
      expect(regions()).toHaveLength(1);
    });

    it("holds exactly one region Filter at phone width, filter off and on", async () => {
      phone();
      await showFlow(view());
      expect(regions()).toHaveLength(1);
      fireEvent.click(chip("first", "demo"));
      expect(regions()).toHaveLength(1);
    });
  });
});

describe("the merge queue at the head of Ready for merge", () => {
  const phone = () => vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  const RED = "main is red: lint";
  const stopped = "Stopped: lint did not run on a foundry-queue/ branch.";
  const two = settings({ projects: [{ id: "p1", name: "demo", repo: "/tmp/demo.git" }, { id: "p2", name: "other", repo: "/tmp/other.git" }] });
  const withQueue = (project: string, queue: FactoryStatus["queue"], runs: LiveRun[] = []): FactoryStatus => ({ ...status(project, { runs }), queue });
  const merge = () => screen.getByRole("region", { name: "Ready for merge" });
  const said = (root: Element) => [...root.querySelectorAll("[data-queue-head] > div")].map((row) => row.textContent);

  afterEach(() => setFlowFilter({}));

  it("shows the line above the cards, in that column only", async () => {
    await showFlow(fleet({ factory: { p1: withQueue("p1", { line: RED }, [holding(6, ME, { title: "six", step: "pr-open" })]) } }));
    expect(said(document.body)).toEqual([RED]);
    const line = within(merge()).getByText(RED);
    expect(line.compareDocumentPosition(within(merge()).getByRole("article")) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);
  });

  it("shows nothing while the queue is off", async () => {
    await showFlow(fleet({ factory: busy }));
    expect(document.querySelector("[data-queue-head]")).toBeNull();
  });

  it("names each line's project with two on the board, and drops the name when the filter leaves one", async () => {
    await showFlow(fleet({ settings: two, factory: { p1: withQueue("p1", { line: RED }, [holding(1)]), p2: withQueue("p2", { line: stopped, try_again: true }) } }));
    expect(said(merge())).toEqual([`demo: ${RED}`, `other: ${stopped}Try again`]);
    act(() => setFlowFilter({ project: "p2" }));
    expect(said(merge())).toEqual([`${stopped}Try again`]);
  });

  it("tries again from the column", async () => {
    let tried = 0;
    await showFlow(fleet({ factory: { p1: withQueue("p1", { line: stopped, try_again: true }, [holding(1)]) } }), undefined, {}, {
      "POST /api/projects/p1/merge-queue/try-again": () => {
        tried += 1;
        return json(200, {});
      },
    });
    fireEvent.click(within(merge()).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(tried).toBe(1));
  });

  it("keeps the column on a phone with no card in it, and its stage a count that opens it", async () => {
    phone();
    await showFlow(fleet({ factory: { p1: withQueue("p1", { line: stopped, try_again: true }, [holding(1)]) } }));
    expect(said(merge())).toEqual([`${stopped}Try again`]);
    const stage = within(screen.getByRole("navigation", { name: "Stages" })).getByRole<HTMLButtonElement>("button", { name: "Merge, 0" });
    expect(stage.disabled).toBe(false);
    expect(stage.children[0].textContent).toBe("0");
  });
});

describe("a held run's card while a session a person started works in its workspace", () => {
  const RUN = "o__r__12__1";
  const SETTINGS = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] });
  const REASON = "the build failed three times";
  const said = { p1: status("p1", { held_up: [heldUp({ run: RUN, kind: "stuck", title: "Fix the login", reason: REASON, workspaces: ["w1"], sessions: ["s1"], approved_at: "2026-09-26T15:10:30Z", retryable: true })] }) };
  const stuck: AttentionItem = { id: `run_stuck:${RUN}`, kind: "run_stuck", project: "p1", machine: ME, machine_name: "studio", what: `issue 12 is stuck: ${REASON}`, todo: "Retry it", terminal: null, issue_url: null, pr_url: null, retryable: true };
  const build = session(ME, "s1", "w1", "t1", "failed", { version: 5, since: Date.now() - 60_000 });
  const ended = { ...build, body: { ...build.body, run: RUN, conversation: "c1" } } as AnyRecord;
  const records = (state: "working" | "idle", version: number): AnyRecord[] => [
    sample(ME, 1),
    workspace(ME, "w1", "fac/12-1"),
    terminal(ME, "t1", "w1", "exited", { deleted: true, version: 3 }),
    ended,
    terminal(ME, "t2", "w1"),
    session(ME, "s2", "w1", "t2", state, { version }),
  ];

  it("is in Building with its working session and no stuck reason or buttons, and in Need you with both once that session is idle", async () => {
    fakeDaemon({ "GET /api/factory": () => json(200, overview()), "/api/attention": () => json(200, { items: [stuck] }) });
    let put: (next: AnyRecord[]) => void = () => {};
    function Page() {
      const [now, setNow] = useState(records("working", 9));
      useEffect(() => {
        put = setNow;
      }, []);
      const state: FleetState = { ...emptyState, synced: true, settings: SETTINGS, held: { [ME]: bot }, factory: said, records: now };
      return withFleet(
        withBoard(
          <Shell.Provider value={noShell}>
            <Bar />
            <FlowRoute />
          </Shell.Provider>,
        ),
        { state, sent: state, here: ME, machines: withFactory(fleetOf(now, SETTINGS, {}, [ME]), said) },
      );
    }
    await renderApp(<Page />, "/");

    const building = within(await within(screen.getByRole("region", { name: "Building" })).findByRole("article"));
    expect(building.getByRole("heading", { name: "Fix the login" })).toBeDefined();
    expect(building.getByText("Working")).toBeDefined();
    expect(building.queryByText(/stuck/i)).toBeNull();
    expect(building.queryByText(new RegExp(REASON, "i"))).toBeNull();
    expect(building.queryByRole("button", { name: /^(Retry|Resume)/ })).toBeNull();
    expect(within(screen.getByRole("region", { name: "Need you" })).queryByRole("article")).toBeNull();
    expect(screen.getByRole("link", { name: "Flow" })).toBeDefined();

    act(() => put(records("idle", 10)));
    const need = within(await within(screen.getByRole("region", { name: "Need you" })).findByRole("article"));
    expect(need.getByText(new RegExp(REASON, "i"))).toBeDefined();
    expect(need.getByRole("button", { name: /^Retry/ })).toBeDefined();
    expect(need.getByRole("button", { name: /^Resume/ })).toBeDefined();
    expect(within(screen.getByRole("region", { name: "Building" })).queryByRole("article")).toBeNull();
    expect(screen.getByRole("link", { name: "Flow, 1 needs you" })).toBeDefined();
  });
});

describe("dismissed Need you cards", () => {
  const alert = (id: string, project: string | null, what: string): AttentionItem => ({ id, kind: "factory_idle", project, machine: "m1", machine_name: "studio", what, todo: "Set a login", terminal: null, issue_url: null, pr_url: null, retryable: false });
  const DEMO = alert("factory_idle:p1", "p1", "demo factory is idle: no login to act as");
  const OTHER_ONE = alert("foreign_claim:p1__7", "p1", "Issue 7 is claimed elsewhere: release it");
  const none = () => new Response(null, { status: 204 });
  const showDismissed = (dismissed: string[], answer: object) =>
    showFlow(fleet({ factory: busy, settings: settings({ dismissed }) }), undefined, {}, { "/api/attention": () => json(200, answer), "POST /api/attention/:id/restore": none });
  const need = () => screen.getByRole("region", { name: "Need you" });

  it("leaves a dismissed card out of the column and its count, and keeps the other alert", async () => {
    await showDismissed([DEMO.id], { items: [OTHER_ONE], dismissed: [DEMO] });
    expect(await within(need()).findByRole("heading", { name: "Issue 7 is claimed elsewhere" })).toBeDefined();
    expect(within(need()).getAllByRole("article").length).toBe(1);
    expect(within(need()).getByRole("button", { name: "Dismissed (1)" }).getAttribute("aria-expanded")).toBe("false");
    expect(within(need()).queryByText("demo factory is idle")).toBeNull();
  });

  it("lists the dismissed cards behind the toggle, and Restore posts the card's restore", async () => {
    const { daemon } = await showDismissed([DEMO.id], { items: [], dismissed: [DEMO] });
    fireEvent.click(await within(need()).findByRole("button", { name: "Dismissed (1)" }));
    const list = within(need()).getByRole("list", { name: "Dismissed" });
    expect(within(list).getByText("demo factory is idle")).toBeDefined();
    expect(within(list).getByText("no login to act as")).toBeDefined();
    fireEvent.click(within(list).getByRole("button", { name: "Restore demo factory is idle" }));
    await waitFor(() => expect(daemon.reads.filter((c) => c.method === "POST").map((c) => decodeURIComponent(c.url))).toEqual([`/api/attention/${DEMO.id}/restore`]));
  });

  it("draws Restore as the board draws its other buttons", async () => {
    await showDismissed([DEMO.id], { items: [], dismissed: [DEMO] });
    fireEvent.click(await within(need()).findByRole("button", { name: "Dismissed (1)" }));
    const classes = within(need()).getByRole("button", { name: "Restore demo factory is idle" }).className.split(" ");
    expect(classes).toEqual(expect.arrayContaining(look(false).split(" ")));
    expect(within(need()).getByRole("list", { name: "Dismissed" }).outerHTML).not.toMatch(/neutral-|--set-/);
  });

  it("keeps Need you on a phone while its only card is dismissed, so it can be restored", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
    await showDismissed([DEMO.id], { items: [], dismissed: [DEMO] });
    expect(await within(await screen.findByRole("region", { name: "Need you" })).findByRole("button", { name: "Dismissed (1)" })).toBeDefined();
    const stage = within(screen.getByRole("navigation", { name: "Stages" })).getByRole<HTMLButtonElement>("button", { name: /^Need you/ });
    expect(stage.disabled).toBe(false);
  });

  it("shows no toggle when nothing is dismissed", async () => {
    await showDismissed([], { items: [DEMO], dismissed: [] });
    expect(await within(need()).findByRole("heading", { name: "demo factory is idle" })).toBeDefined();
    expect(within(need()).queryByRole("button", { name: /^Dismissed/ })).toBeNull();
  });
});

describe("the recently viewed strip on Flow", () => {
  const runs = [holding(1, ME, { title: "one" }), holding(2, ME, { title: "two" }), holding(3, ME, { title: "three" })];
  const board = (over: Partial<FleetState> = {}) => fleet({ factory: { p1: status("p1", { runs, ready: [ready(10)] }) }, ...over });
  const recent = () => screen.queryByRole("region", { name: "Recently viewed" });
  const pills = () => (recent() === null ? [] : within(recent()!).queryAllByRole("listitem").map((pill) => pill.textContent?.replace(/\s+/g, " ").trim()));
  const pill = (name: string) => within(recent()!).getByRole("button", { name: new RegExp(name) });
  const card = (name: string) => screen.getByRole("article", { name });
  const peek = () => screen.queryByRole("complementary", { name: "Peek" });
  const peeked = () => peek()?.querySelector("span")?.textContent;
  const press = (key: string) => fireEvent.keyDown(document.body, { key });
  const saw = (...issues: number[]) => {
    const entries = issues.map((issue) => ({ key: `o__r__${issue}__1`, id: `p1#${issue}`, title: `was ${issue}`, viewedColumn: "building", project: "p1", issue }));
    localStorage.setItem(RECENT_KEY, JSON.stringify(entries));
  };
  const kept = () => (JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]") as { id: string }[]).map((entry) => entry.id);
  const ONE = "#1 one Building";
  const TWO = "#2 two Building";
  const THREE = "#3 three Building";

  it("shows no strip before a card is viewed", async () => {
    await showFlow(board());
    expect(recent()).toBeNull();
  });

  it("puts a card picked on the board first at once, and sits between the slots and the columns", async () => {
    await showFlow(board());
    fireEvent.click(card("one"));
    fireEvent.click(card("two"));
    expect(pills()).toEqual([TWO, ONE]);
    fireEvent.click(card("one"));
    expect(pills()).toEqual([ONE, TWO]);
    expect(strip().compareDocumentPosition(recent()!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(recent()!.compareDocumentPosition(screen.getByRole("region", { name: "Need you" })) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("stays hidden while the peek shows the only card viewed, then shows that card once the peek closes", async () => {
    await showFlow(board());
    fireEvent.click(card("one"));
    expect(peeked()).toBe("o__r__1__1");
    expect(kept()).toEqual(["p1#1"]);
    expect(recent()).toBeNull();
    fireEvent.click(within(peek()!).getByRole("button", { name: "Close peek" }));
    expect(peek()).toBeNull();
    expect(pills()).toEqual([ONE]);
  });

  it("shows while the peek is open once a second card was viewed", async () => {
    saw(1);
    await showFlow(board());
    fireEvent.click(card("two"));
    expect(peeked()).toBe("o__r__2__1");
    expect(pills()).toEqual([TWO, ONE]);
    expect(pill("two").getAttribute("aria-current")).toBe("true");
  });

  it("stays hidden while One by one shows the only card viewed, then shows that card once it closes", async () => {
    await showFlow(board({ factory: { p1: status("p1", { runs, held_up: [heldUp({ run: "o__r__7__1", title: "held 7", reason: "why" })] }) } }));
    fireEvent.click(screen.getByRole("button", { name: "Go through what needs you, one by one" }));
    expect(kept()).toEqual(["p1#7"]);
    expect(screen.queryByRole("region", { name: "Recently viewed", hidden: true })).toBeNull();
    fireEvent.keyDown(screen.getByRole("dialog", { name: "NEED YOU" }), { key: "Escape" });
    await waitFor(() => expect(pills()).toEqual(["#7 held 7 Need you"]));
  });

  it("records a ready card whose issue a click opens", async () => {
    vi.stubGlobal("open", vi.fn());
    await showFlow(board({ settings: settings({ projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }] }) }));
    fireEvent.click(card("issue 10"));
    expect(pills()).toEqual(["#10 issue 10 Up next"]);
  });

  it("records nothing while j and k only step, then the card Space opens", async () => {
    await showFlow(board());
    press("j");
    press("j");
    expect(recent()).toBeNull();
    press("j");
    expect(kept()).toEqual([]);
    press(" ");
    expect(peek()).not.toBeNull();
    expect(kept()).toEqual(["p1#2"]);
    press(" ");
    expect(pills()).toEqual([TWO]);
  });

  it("records the card j reached with the peek open once Space closes it", async () => {
    await showFlow(board());
    fireEvent.click(card("one"));
    press("j");
    expect(peeked()).toBe("o__r__2__1");
    expect(pills()).toEqual([ONE]);
    press(" ");
    expect(peek()).toBeNull();
    expect(pills()).toEqual([TWO, ONE]);
  });

  it("records each card the walk through Need you shows, after the one the peek showed", async () => {
    saw(3, 2, 1);
    const held = (issue: number) => heldUp({ run: `o__r__${issue}__1`, title: `held ${issue}`, reason: "why" });
    await showFlow(board({ factory: { p1: status("p1", { runs, held_up: [held(7), held(8)] }) } }));
    fireEvent.click(pill("one"));
    await waitFor(() => expect(peeked()).toBe("o__r__1__1"));
    fireEvent.click(screen.getByRole("button", { name: "Go through what needs you, one by one" }));
    expect(kept()).toEqual(["p1#7", "p1#1", "p1#3", "p1#2"]);
    fireEvent.keyDown(screen.getByRole("dialog", { name: "NEED YOU" }), { key: "j" });
    expect(kept()).toEqual(["p1#8", "p1#7", "p1#1", "p1#3", "p1#2"]);
  });

  it("records the card named by card=", async () => {
    saw(1);
    const { router } = await showFlow(board());
    act(() => void router.navigate({ to: "/", search: { card: "o__r__2__1" } }));
    await waitFor(() => expect(peeked()).toBe("o__r__2__1"));
    expect(pills()).toEqual([TWO, ONE]);
  });

  it("selects, focuses and peeks a clicked pill's card, and keeps the order until the peek closes", async () => {
    saw(3, 2, 1);
    const { router } = await showFlow(board());
    fireEvent.click(pill("one"));
    await waitFor(() => expect(peeked()).toBe("o__r__1__1"));
    expect(card("one").getAttribute("aria-current")).toBe("true");
    expect(document.activeElement).toBe(card("one"));
    expect(pill("one").getAttribute("aria-current")).toBe("true");
    fireEvent.click(pill("two"));
    await waitFor(() => expect(peeked()).toBe("o__r__2__1"));
    expect(pills()).toEqual([THREE, TWO, ONE]);
    expect(router.state.location.search).toEqual({});
    fireEvent.click(within(peek()!).getByRole("button", { name: "Close peek" }));
    expect(peek()).toBeNull();
    expect(pills()).toEqual([TWO, THREE, ONE]);
  });

  it("leaves a browsed pill where it is when another card is picked on the board", async () => {
    saw(3, 2, 1);
    await showFlow(board());
    fireEvent.click(pill("one"));
    await waitFor(() => expect(peeked()).toBe("o__r__1__1"));
    fireEvent.click(card("two"));
    expect(pills()).toEqual([TWO, THREE, ONE]);
  });

  describe("opening a terminal", () => {
    const manual = () => board({ records: [workspace(ME, "w1", "first"), terminal(ME, "t-w1", "w1"), session(ME, "s-w1", "w1", "t-w1", "working")] });
    const show = () => showFlow({ ...manual(), machines: [machine(ME, "studio", { workspaces: [manualView("w1", "first", "working")] })] });
    const saveManual = () => {
      saw(3);
      const [three] = JSON.parse(localStorage.getItem(RECENT_KEY)!) as unknown[];
      localStorage.setItem(RECENT_KEY, JSON.stringify([three, { key: "w1", id: "w1", title: "first", viewedColumn: "building" }]));
    };

    it.each([["metaKey"], ["ctrlKey"]])("promotes a pill and opens its lead terminal on %s-click", async (key) => {
      saveManual();
      const { router } = await show();
      fireEvent.click(pill("first"), { [key]: true });
      expect(kept()).toEqual(["w1", "p1#3"]);
      await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t-w1"));
    });

    it("promotes the browsed pill when Enter opens its lead terminal", async () => {
      saveManual();
      const { router } = await show();
      fireEvent.click(pill("first"));
      await waitFor(() => expect(peek()).not.toBeNull());
      expect(kept()).toEqual(["p1#3", "w1"]);
      press("Enter");
      await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t-w1"));
      expect(kept()).toEqual(["w1", "p1#3"]);
    });
  });

  it("opens the cut column and lifts the filter that hides a clicked pill's card", async () => {
    const many = Array.from({ length: 8 }, (_, i) => holding(i + 1, ME, { title: `job ${i + 1}` }));
    saw(8);
    setFlowFilter({ machine: OTHER });
    await showFlow({ ...board({ factory: { p1: status("p1", { runs: many }) } }), machines: [machine(ME, "studio"), machine(OTHER, "mini")] });
    expect(screen.queryByRole("article", { name: "job 8" })).toBeNull();
    fireEvent.click(pill("job 8"));
    await waitFor(() => expect(document.activeElement).toBe(card("job 8")));
    expect(peeked()).toBe("o__r__8__1");
    expect(screen.getByLabelText<HTMLSelectElement>("Filter by machine").value).toBe("");
  });

  it("keeps the peek and the selection on a card whose key changes as it moves, and says where it moved from", async () => {
    saw(2);
    const setView = await showLive(board());
    fireEvent.click(card("one"));
    const shown = peek();
    act(() => setView(board({ factory: { p1: status("p1", { runs: runs.slice(1), held_up: [heldUp({ run: "o__r__1__2", title: "one", reason: "why" })] }) } })));
    expect(peek()).toBe(shown);
    expect(peeked()).toBe("o__r__1__2");
    expect(card("one").getAttribute("aria-current")).toBe("true");
    expect(within(screen.getByRole("region", { name: "Need you" })).getByRole("article", { name: "one" })).toBeDefined();
    expect(pills()).toEqual(["#1 one Need you from Building", TWO]);
    fireEvent.click(within(peek()!).getByRole("button", { name: "Close peek" }));
    expect(document.activeElement).toBe(card("one"));
    expect(pills()).toEqual(["#1 one Need you", TWO]);
  });

  it("closes the peek from a click on its card after the card's key changed", async () => {
    const setView = await showLive(board());
    fireEvent.click(card("one"));
    act(() => setView(board({ factory: { p1: status("p1", { runs: runs.slice(1), held_up: [heldUp({ run: "o__r__1__2", title: "one", reason: "why" })] }) } })));
    expect(peeked()).toBe("o__r__1__2");
    fireEvent.click(card("one"));
    expect(peek()).toBeNull();
    expect(card("one").getAttribute("aria-current")).toBe("true");
    expect(document.activeElement).toBe(card("one"));
  });

  it("closes the peek and keeps the selection when the card goes back to Up next, and leaves it closed on the next claim", async () => {
    const setView = await showLive(board());
    fireEvent.click(card("one"));
    expect(peek()).not.toBeNull();
    const back = { ...ready(1), title: "one" };
    act(() => setView(board({ factory: { p1: status("p1", { runs: runs.slice(1), ready: [back] }) } })));
    expect(peek()).toBeNull();
    expect(card("one").getAttribute("aria-current")).toBe("true");
    const again = holding(1, ME, { run: "o__r__1__2", title: "one" });
    act(() => setView(board({ factory: { p1: status("p1", { runs: [again, ...runs.slice(1)] }) } })));
    expect(card("one").getAttribute("aria-current")).toBe("true");
    expect(peek()).toBeNull();
    press(" ");
    expect(peeked()).toBe("o__r__1__2");
  });

  it.each([
    { key: "j", from: "held 7", first: 7, to: "one", second: 1 },
    { key: "k", from: "one", first: 1, to: "held 7", second: 7 },
  ])("hides the peek on an Up next card $key steps onto, shows it again on the next card that has one, and records that card once it closes", async ({ key, from, first, to, second }) => {
    const held = heldUp({ run: "o__r__7__1", title: "held 7", reason: "why" });
    await showFlow(board({ factory: { p1: status("p1", { runs, ready: [ready(10)], held_up: [held] }) } }));
    fireEvent.click(card(from));
    expect(peeked()).toBe(`o__r__${first}__1`);
    press(key);
    expect(card("issue 10").getAttribute("aria-current")).toBe("true");
    expect(peek()).toBeNull();
    press(key);
    expect(card(to).getAttribute("aria-current")).toBe("true");
    expect(peeked()).toBe(`o__r__${second}__1`);
    expect(kept()).toEqual([`p1#${first}`]);
    press(" ");
    expect(peek()).toBeNull();
    expect(kept()).toEqual([`p1#${second}`, `p1#${first}`]);
  });

  it("opens no peek when the Up next card k stepped onto is claimed, until Space asks for it", async () => {
    const setView = await showLive(board());
    fireEvent.click(card("one"));
    press("k");
    expect(card("issue 10").getAttribute("aria-current")).toBe("true");
    act(() => setView(board({ factory: { p1: status("p1", { runs: [...runs, holding(10, ME, { title: "issue 10" })] }) } })));
    expect(card("issue 10").getAttribute("aria-current")).toBe("true");
    expect(peek()).toBeNull();
    press(" ");
    expect(peeked()).toBe("o__r__10__1");
  });

  describe("while something the board is drawn from is still on its way", () => {
    const waiting: AttentionItem = { id: "a1", kind: "session_waiting", project: "p1", machine: ME, machine_name: "studio", what: "Asks", todo: "answer", terminal: "t-w1", issue_url: null, pr_url: null, retryable: false };
    const attention = () => json(200, { items: [waiting] });
    const machines = [machine(ME, "studio", { workspaces: [manualView("w1", "first")] })];
    const records = [workspace(ME, "w1", "first"), terminal(ME, "t-w1", "w1"), session(ME, "s-w1", "w1", "t-w1", "idle")];
    const attentionIn = () => screen.findByText("Asks");
    function hold(answer: () => Response) {
      let release = () => {};
      const held = new Promise<Response>((done) => (release = () => done(answer())));
      return { route: () => held, release: () => act(async () => release()) };
    }

    it("shows no Gone pill until every watched project's factory state is in, then shows it", async () => {
      saw(1, 9);
      const offline: AttentionItem = { id: "i1", kind: "machine_offline", project: null, machine: "m2", machine_name: "trilogy-mac", what: "Machine offline: trilogy-mac", todo: "start it", terminal: null, issue_url: null, pr_url: null, retryable: false };
      const on = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" as const };
      const projects = ["p1", "p2"].map((id) => ({ id, name: id, repo: `https://github.com/o/${id}` }));
      const watched = settings({ projects, project_factory: { p1: on, p2: on } });
      const p1 = status("p1", { runs });
      const setView = await showLive(board({ factory: { p1 }, settings: watched }), { "/api/attention": () => json(200, { items: [offline] }) });
      await within(screen.getByRole("region", { name: "Need you" })).findByRole("article");
      expect(pills()).toEqual([ONE]);
      act(() => setView(board({ factory: { p1, p2: status("p2") }, settings: watched })));
      expect(pills()).toEqual([ONE, "#9 was 9 Gone"]);
    });

    it("shows no Gone pill before the attention list is read, then shows it", async () => {
      saw(1, 9);
      const read = hold(attention);
      await showFlow(board(), undefined, {}, { "/api/attention": read.route });
      await act(async () => {});
      expect(pills()).toEqual([ONE]);
      await read.release();
      await waitFor(() => expect(pills()).toEqual([ONE, "#9 was 9 Gone"]));
    });

    it("shows no Gone pill while a manual workspace's pull request is being read, then shows it", async () => {
      saw(1, 9);
      const read = hold(() => json(200, shipping()));
      await showFlow({ ...board({ records }), machines }, undefined, {}, { "/api/attention": attention, "POST /api/workspaces/:id/pr": read.route });
      await attentionIn();
      expect(pills()).toEqual([ONE]);
      await read.release();
      await waitFor(() => expect(pills()).toEqual([ONE, "#9 was 9 Gone"]));
    });

    it("shows no Gone pill for a card this browser's remembered board lacks, then its live pill", async () => {
      saw(1, 9);
      const drawn = { ...board({ records }), machines };
      const setView = await showLive({ ...drawn, remembering: true, stale: true }, { "/api/attention": attention, "POST /api/workspaces/:id/pr": () => json(200, shipping()) });
      await attentionIn();
      expect(pills()).toEqual([ONE]);
      act(() => setView({ ...board({ records, factory: { p1: status("p1", { runs: [...runs, holding(9, ME, { title: "nine" })] }) } }), machines }));
      expect(pills()).toEqual([ONE, "#9 nine Building"]);
    });
  });

  it("moves focus to the board when Clear or a dismissed pill takes it away", async () => {
    saw(1, 9);
    await showFlow(board());
    await waitFor(() => expect(pills()).toEqual([ONE, "#9 was 9 Gone"]));
    fireEvent.click(within(recent()!).getByRole("button", { name: "Dismiss was 9 from recently viewed" }));
    expect(pills()).toEqual([ONE]);
    expect(document.activeElement?.tagName).toBe("ARTICLE");
    fireEvent.click(within(recent()!).getByRole("button", { name: "Clear recently viewed" }));
    expect(recent()).toBeNull();
    expect(document.activeElement?.tagName).toBe("ARTICLE");
  });

  it("gives way to the Blocked view a pill opens on a phone, and has that card first when it is back", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query, addEventListener: () => {}, removeEventListener: () => {} }));
    localStorage.setItem(RECENT_KEY, JSON.stringify([1, 11].map((issue) => ({ key: issue === 1 ? "o__r__1__1" : "p1#11", id: `p1#${issue}`, title: "", viewedColumn: issue === 1 ? "building" : "next", project: "p1", issue }))));
    await showFlow(board({ factory: { p1: status("p1", { runs, ready: [ready(11, [1])] }) } }));
    expect(pills()).toEqual([ONE, "#11 issue 11 Up next"]);
    fireEvent.click(pill("issue 11"));
    await waitFor(() => expect(screen.getByRole("heading", { name: "Blocked" })).toBeDefined());
    expect(recent()).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    await waitFor(() => expect(pills()).toEqual(["#11 issue 11 Up next", ONE]));
  });

  it("is hidden on the launchpad", async () => {
    saw(9);
    await showFlow(fleet({}));
    expect(launchpads.seen.length).toBeGreaterThan(0);
    expect(recent()).toBeNull();
  });
});

describe("the Labs settings link at the foot of Up next", () => {
  const upNext = () => screen.getByRole("region", { name: "Up next" });
  const link = () => within(upNext()).queryByRole("link", { name: "Labs settings" });

  it("is there only while the experiment is on, last in the column", async () => {
    await showFlow(fleet({ factory: { p1: status("p1", { ready: [ready(1), ready(2, [1])] }) } }));
    expect(link()).toBeNull();
    act(() => setExperiment("unlocks", true));
    expect(link()?.getAttribute("href")).toBe("/settings/labs");
    expect(link()?.querySelector("svg")).not.toBeNull();
    expect(link()?.parentElement?.lastElementChild).toBe(link());
    expect(within(upNext()).getByRole("list", { name: "Unlocked by #1" }).textContent).toBe("#2issue 2");
  });

  it("is there under an empty queue, on a desktop and on a phone, where Up next otherwise has no page", async () => {
    setExperiment("unlocks", true);
    await showFlow(fleet({ factory: busy }));
    expect(link()).not.toBeNull();
    cleanup();
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
    await showFlow(fleet({ factory: busy }));
    expect(screen.getAllByRole("link", { name: "Labs settings" })).toHaveLength(1);
  });

  it("comes after the blocked row on a phone, only while the experiment is on", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
    await showFlow(fleet({ factory: { p1: status("p1", { ready: [ready(1), ready(2, [1])] }) } }));
    expect(screen.queryByRole("link", { name: "Labs settings" })).toBeNull();
    act(() => setExperiment("unlocks", true));
    const blocked = screen.getByRole("button", { name: "1 blocked, waiting on other issues" });
    const [labs, ...others] = screen.getAllByRole("link", { name: "Labs settings" });
    expect(others).toEqual([]);
    expect(blocked.nextElementSibling).toBe(labs);
  });

  it("asks the daemon for nothing more", async () => {
    const asked = async () => {
      const { daemon } = await showFlow(fleet({ factory: { p1: status("p1", { ready: [ready(1), ready(2, [1])] }) } }));
      await act(async () => {});
      const paths = daemon.reads.map(({ method, url }) => `${method} ${url}`);
      cleanup();
      return paths;
    };
    const off = await asked();
    setExperiment("unlocks", true);
    expect(await asked()).toEqual(off);
  });
});

describe("the names under a blocker outside Up next", () => {
  const two = settings({
    projects: [
      { id: "p1", name: "demo", repo: "https://github.com/o/r" },
      { id: "p2", name: "two", repo: "https://github.com/o/s" },
    ],
  });
  const waits = (issue: number, ...after: number[]) => ready(issue, after);
  const column = (name: string) => screen.getByRole("region", { name });
  const named = (card: HTMLElement) => within(card).queryByRole("list", { name: "Unlocked by #1" })?.textContent;
  const started = (waiting: FactoryWaiting[]) => fleet({ factory: { p1: status("p1", { runs: [holding(1, ME, { title: "one" })], ready: waiting }) }, settings: two });

  it("are there only while the experiment is on, and ask the daemon for nothing more", async () => {
    const asked = async () => {
      const { daemon } = await showFlow(started([waits(2, 1), waits(3, 1, 9)]));
      await act(async () => {});
      const shown = named(column("Building"));
      const pill = within(column("Building")).queryByText("unlocks 2") !== null;
      const paths = daemon.reads.map(({ method, url }) => `${method} ${url}`);
      cleanup();
      return { shown, pill, paths };
    };
    const off = await asked();
    expect(off).toMatchObject({ shown: undefined, pill: false });
    setExperiment("unlocks", true);
    expect(await asked()).toEqual({ shown: "#2issue 2#3issue 3still after #9", pill: true, paths: off.paths });
  });

  it("stay on a card that is shown when the filter hides the issues that wait", async () => {
    setExperiment("unlocks", true);
    setFlowFilter({ machine: ME });
    await showFlow(started([waits(2, 1)]));
    expect(within(column("Up next")).queryByText("issue 2")).toBeNull();
    expect(named(column("Building"))).toBe("#2issue 2");
  });

  it("move with a blocker that starts, and go when nothing waits on it any more", async () => {
    setExperiment("unlocks", true);
    const setView = await showLive(fleet({ factory: { p1: status("p1", { ready: [ready(7), ready(1), waits(2, 1)] }) }, settings: two }));
    expect(named(column("Up next"))).toBe("#2issue 2");
    act(() => setView(started([ready(7), waits(2, 1)])));
    expect(named(column("Up next"))).toBeUndefined();
    expect(named(column("Building"))).toBe("#2issue 2");
    act(() => setView(started([ready(7), ready(2)])));
    expect(named(column("Building"))).toBeUndefined();
    expect(within(column("Building")).queryByText(/^unlocks/)).toBeNull();
  });

  it("neither select the card nor open its peek on a press, and the rest of the card does", async () => {
    setExperiment("unlocks", true);
    vi.stubGlobal("matchMedia", (q: string) => ({ matches: q === "(min-width: 768px)", addEventListener() {}, removeEventListener() {} }));
    await showFlow(started([waits(2, 1)]));
    const card = () => screen.getByRole("article", { name: "one" });
    fireEvent.click(within(card()).getByText("issue 2"));
    expect(card().getAttribute("aria-current")).toBeNull();
    expect(screen.queryByRole("complementary", { name: "Peek" })).toBeNull();
    fireEvent.click(within(card()).getByRole("heading", { level: 3 }));
    await waitFor(() => expect(screen.getByRole("complementary", { name: "Peek" })).toBeDefined());
  });
});
