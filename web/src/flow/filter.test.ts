import { act, renderHook } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AttentionItem } from "../attention/attention";
import { emptyState, type MachineView, type WorkspaceView } from "../fleet";
import { FleetViewContext, type FleetViewValue } from "../FleetView";
import { heldUp, liveRun, ME, OTHER, settings } from "../test-fixtures";
import { clearFlowFilter, FILTER_KEY, filterBoard, matches, setFlowFilter, toggleMachine, toggleProject, useFlowFilter } from "./filter";
import { COLUMNS, type FlowBoard, type FlowCard, type FlowSession } from "./place";

const machine = (id: string, name: string): MachineView => ({ id, name, listed: true, status: "online", sample: null, workspaces: [] });
const STUDIO = machine(ME, "studio");
const MINI = machine(OTHER, "mini");

const view = (id: string): WorkspaceView => ({ id, name: id, branch: id, base: "abc1234", project: "demo", projectId: "p1", sessions: [], shells: [] });

function item(id: string, extra: Partial<AttentionItem> = {}): AttentionItem {
  return { id, kind: "machine_offline", project: null, machine: ME, machine_name: "studio", what: id, todo: "", terminal: null, issue_url: null, pr_url: null, retryable: false, ...extra };
}

function card(kind: FlowCard["kind"], extra: Partial<FlowCard> = {}): FlowCard {
  return { key: `${kind}-${extra.project ?? "none"}`, kind, column: "need", title: kind, workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra };
}

const onWorkspace = (kind: FlowCard["kind"], at: MachineView, project = "p1") => card(kind, { project, workspaces: [{ workspace: view("w1"), machine: at }] });
const onTerminal = (kind: FlowCard["kind"], at: MachineView, project = "p1") =>
  card(kind, { project, terminals: [{ kind: "shell", terminal: "t1", state: "running", exitCode: null, machine: at, workspace: "w1" }] });

describe("flow filter matching", () => {
  const run = onWorkspace("run", STUDIO);
  const manual = onTerminal("manual", MINI, "p2");
  const projectAlert = card("alert", { project: "p1", items: [item("a1", { machine: OTHER, project: "p1" })] });
  const fleetAlert = card("alert", { items: [item("a2", { machine: ME })] });
  const ready = card("ready", { project: "p1", column: "next" });

  it("shows every card with both halves off", () => {
    for (const each of [run, manual, projectAlert, fleetAlert, ready]) expect(matches(each, {})).toBe(true);
  });

  it.each([
    ["run of the project", run, true],
    ["manual card of another project", manual, false],
    ["alert of the project", projectAlert, true],
    ["alert with no project", fleetAlert, true],
    ["ready issue of the project", ready, true],
  ])("project half alone: %s", (_, each, shown) => {
    expect(matches(each, { project: "p1" })).toBe(shown);
  });

  it.each([
    ["run with a workspace on the machine", run, ME, true],
    ["run with a workspace on another machine", run, OTHER, false],
    ["manual card with a terminal on the machine", manual, OTHER, true],
    ["manual card with a terminal on another machine", manual, ME, false],
    ["alert whose item is on the machine", projectAlert, OTHER, true],
    ["alert whose item is on another machine", projectAlert, ME, false],
    ["fleet alert on the machine", fleetAlert, ME, true],
    ["ready issue, which has no machine", ready, ME, false],
  ])("machine half alone: %s", (_, each, chosen, shown) => {
    expect(matches(each, { machine: chosen })).toBe(shown);
  });

  it("counts the machine a run is claimed on before its workspace shows up, as the Slots strip does", () => {
    const claimed = card("run", { project: "p1", run: { item: liveRun({ machine: OTHER, holds_slot: true }) } });
    expect(matches(claimed, { machine: OTHER })).toBe(true);
    expect(matches(claimed, { machine: ME })).toBe(false);
  });

  it("counts a held run's machine, and not the machine of a run on a Vims host", () => {
    const held = card("run", { project: "p1", run: { item: heldUp({ machine: OTHER }), held: "stuck" } });
    const unplaced = card("run", { project: "p1", run: { item: heldUp({ machine: null }), held: "stuck" } });
    const hosted = card("run", { project: "p1", run: { item: liveRun({ machine: OTHER, host: { kind: "vims", workspace: "vm-1", unreachable: false } }) } });
    expect(matches(held, { machine: OTHER })).toBe(true);
    expect(matches(unplaced, { machine: OTHER })).toBe(false);
    expect(matches(hosted, { machine: OTHER })).toBe(false);
  });

  it("counts the machine a shadow council on a run's card works on", () => {
    const seat: FlowSession = { kind: "session", terminal: "t9", session: "s9", state: "working", machine: MINI, workspace: "x1", seat: "intent" };
    const both = { ...run, shadows: [{ number: 1, workspace: "x1", seats: [seat], top: seat }] };
    expect(matches(both, { machine: OTHER })).toBe(true);
    expect(matches(both, { machine: ME })).toBe(true);
    expect(matches(both, { machine: "elsewhere" })).toBe(false);
  });

  it("shows a card with no machine only while the machine half is off", () => {
    const bare = card("run", { project: "p1" });
    expect(matches(bare, { project: "p1" })).toBe(true);
    expect(matches(bare, { machine: ME })).toBe(false);
  });

  it.each([
    ["run on the project and machine", run, true],
    ["run on the project, other machine", onWorkspace("run", MINI), false],
    ["run on the machine, other project", onWorkspace("run", STUDIO, "p2"), false],
    ["alert with no project on the machine", fleetAlert, true],
    ["ready issue of the project", ready, false],
  ])("both halves: %s", (_, each, shown) => {
    expect(matches(each, { project: "p1", machine: ME })).toBe(shown);
  });

  it("filters every column of a board and keeps its off-board list", () => {
    const board: FlowBoard = { columns: { need: [projectAlert, fleetAlert], next: [ready], building: [run], gate: [], merge: [manual] }, offBoard: ["x"] };
    const shown = filterBoard(board, { machine: ME });
    expect(COLUMNS.flatMap((id) => shown.columns[id])).toEqual([fleetAlert, run]);
    expect(shown.offBoard).toEqual(["x"]);
    expect(filterBoard(board, {})).toBe(board);
  });

  it("filters the dismissed cards as it does the columns", () => {
    const board: FlowBoard = { columns: { need: [], next: [], building: [], gate: [], merge: [] }, offBoard: [], dismissed: [projectAlert, fleetAlert] };
    expect(filterBoard(board, { machine: ME }).dismissed).toEqual([fleetAlert]);
  });
});

describe("flow filter state", () => {
  beforeEach(() => {
    localStorage.clear();
    clearFlowFilter();
  });

  const fleet = (synced: boolean, machines: MachineView[] = [STUDIO, MINI]): FleetViewValue =>
    ({
      state: { ...emptyState, synced, settings: settings({ projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }] }) },
      machines,
    }) as FleetViewValue;

  const hook = (value: FleetViewValue | undefined) =>
    renderHook(() => useFlowFilter(), { wrapper: ({ children }: { children: ReactNode }) => createElement(FleetViewContext.Provider, { value }, children) });

  it("keeps the filter under its storage key and tells every reader at once", () => {
    const one = hook(fleet(true));
    const two = hook(fleet(true));
    act(() => setFlowFilter({ project: "p1", machine: ME }));
    expect(JSON.parse(localStorage.getItem(FILTER_KEY) ?? "null")).toEqual({ project: "p1", machine: ME });
    expect(one.result.current).toEqual({ project: "p1", machine: ME });
    expect(two.result.current).toEqual({ project: "p1", machine: ME });
    act(() => clearFlowFilter());
    expect(localStorage.getItem(FILTER_KEY)).toBeNull();
    expect(one.result.current).toEqual({});
  });

  it("reads a filter stored before the page loaded", () => {
    localStorage.setItem(FILTER_KEY, JSON.stringify({ machine: OTHER }));
    expect(hook(fleet(true)).result.current).toEqual({ machine: OTHER });
  });

  it("toggles each half on and off", () => {
    const one = hook(fleet(true));
    act(() => toggleProject("p1"));
    act(() => toggleMachine(ME));
    expect(one.result.current).toEqual({ project: "p1", machine: ME });
    act(() => toggleMachine(OTHER));
    expect(one.result.current).toEqual({ project: "p1", machine: OTHER });
    act(() => toggleProject("p1"));
    expect(one.result.current).toEqual({ machine: OTHER });
  });

  it("drops a project id that is not in Settings once synced, and keeps the machine half", () => {
    localStorage.setItem(FILTER_KEY, JSON.stringify({ project: "gone", machine: ME }));
    expect(hook(fleet(true)).result.current).toEqual({ machine: ME });
    expect(JSON.parse(localStorage.getItem(FILTER_KEY) ?? "null")).toEqual({ machine: ME });
  });

  it("drops a machine id the fleet does not have once synced", () => {
    localStorage.setItem(FILTER_KEY, JSON.stringify({ machine: "gone" }));
    expect(hook(fleet(true, [STUDIO])).result.current).toEqual({});
    expect(localStorage.getItem(FILTER_KEY)).toBeNull();
  });

  it("keeps an unknown id stored until the fleet is synced", () => {
    localStorage.setItem(FILTER_KEY, JSON.stringify({ project: "later", machine: "later" }));
    hook(fleet(false, []));
    expect(JSON.parse(localStorage.getItem(FILTER_KEY) ?? "null")).toEqual({ project: "later", machine: "later" });
  });

  describe("when storage refuses the write", () => {
    afterEach(() => vi.restoreAllMocks());

    it("keeps the filter in memory for every reader, and clears it", () => {
      const one = hook(fleet(true));
      vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
        throw new Error("full");
      });
      act(() => setFlowFilter({ project: "p1", machine: ME }));
      expect(localStorage.getItem(FILTER_KEY)).toBeNull();
      expect(one.result.current).toEqual({ project: "p1", machine: ME });
      act(() => toggleMachine(ME));
      expect(one.result.current).toEqual({ project: "p1" });
      act(() => clearFlowFilter());
      expect(one.result.current).toEqual({});
    });
  });

  it("ignores a stored value that is not a filter", () => {
    localStorage.setItem(FILTER_KEY, "not json");
    expect(hook(fleet(true)).result.current).toEqual({});
    localStorage.setItem(FILTER_KEY, JSON.stringify({ project: 3, machine: [] }));
    expect(hook(undefined).result.current).toEqual({});
  });
});
