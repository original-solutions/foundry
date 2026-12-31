import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useContext, useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FactoryStatus, LiveRun, Project } from "../api";
import { emptyState, type FleetState, type MachineView, type WorkspaceView } from "../fleet";
import { FleetViewContext, type FleetViewValue } from "../FleetView";
import { Shell, type ShellValue } from "../pages";
import { factoryStatus, heldUp, liveRun, ME, session, settings, waitingIssue } from "../test-fixtures";
import { FakeSocket, fakeDaemon, json, renderApp, type Routes, withFleet } from "../test-utils";
import { changesNow, lookAt, LOOK_KEY } from "./changes";
import { ChangesDock } from "./ChangesDock";
import { setFlowFilter } from "./filter";
import { FlowRoute } from "./FlowPage";
import { FlowBoardContext, useFlowBoard } from "./useFlowBoard";

const shell: ShellValue = {
  openJump: () => {},
  openKeys: () => {},
  openCreate: () => {},
  openSchedule: () => {},
  openChanges: () => {},
  openSteps: () => {},
  started: () => {},
  notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
};

vi.mock("./FlowPeek", () => ({ FlowPeek: ({ card }: { card: { key: string } }) => <aside aria-label="Peek">{card.key}</aside> }));

const run = (issue: number, extra: Partial<LiveRun> = {}): LiveRun => liveRun({ run: `o__r__${issue}__1`, title: `issue ${issue}`, machine: ME, step: "building", ...extra });
const PR = "https://github.com/o/r/pull/7";
const merging = (issue: number) => run(issue, { step: "pr-open", pr_url: PR });

const status = (parts: Partial<FactoryStatus>): Record<string, FactoryStatus> => ({ p1: { ...factoryStatus("p1", {}).p1, ...parts } });

function Page() {
  const board = useFlowBoard();
  return (
    <FlowBoardContext.Provider value={board}>
      <FlowRoute />
      <ChangesDock board={board} settle={20} />
    </FlowBoardContext.Provider>
  );
}

const view = (factory: Record<string, FactoryStatus>, over: Partial<FleetViewValue> = {}): Partial<FleetViewValue> => {
  const state: FleetState = { ...emptyState, synced: true, settings: settings(), factory };
  return { state, sent: state, machines: [{ id: ME, name: "studio", listed: true, status: "online", sample: null, workspaces: [] }], here: ME, ...over };
};

const GITHUB: Project[] = [{ id: "p1", name: "demo", repo: "https://github.com/o/r.git" }];
const among = (projects: Project[], factory: Record<string, FactoryStatus>): Partial<FleetViewValue> => {
  const state: FleetState = { ...emptyState, synced: true, settings: settings({ projects }), factory };
  return { state, sent: state };
};

let shownView: Partial<FleetViewValue> = {};
let redraw = () => {};

function send(factory: Record<string, FactoryStatus>, over?: Partial<FleetViewValue>) {
  act(() => {
    shownView = view(factory, over);
    redraw();
  });
}

const watch = (listener: () => void) => {
  redraw = listener;
  return () => {};
};

function Fleet() {
  const base = useContext(FleetViewContext)!;
  const value = useSyncExternalStore(watch, () => shownView);
  return (
    <FleetViewContext.Provider value={{ ...base, ...value }}>
      <Page />
    </FleetViewContext.Provider>
  );
}

async function show(factory: Record<string, FactoryStatus>, { routes = {}, over, looks = true }: { routes?: Routes; over?: Partial<FleetViewValue>; looks?: boolean } = {}) {
  fakeDaemon({ ...routes, "GET /api/factory": () => json(200, { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 4, max_gates: 3, model: "opus", effort: "high" }, projects: [] }) });
  shownView = view(factory, over);
  const shown = await renderApp(
    withFleet(
      <Shell.Provider value={shell}>
        <Fleet />
      </Shell.Provider>,
      {},
    ),
  );
  if (looks) await waitFor(() => expect(localStorage.getItem(LOOK_KEY)).not.toBeNull(), { timeout: 5000 });
  return shown;
}

const dock = () => screen.findByRole("region", { name: "Changes since you looked" }, { timeout: 5000 });
const noDock = () => expect(screen.queryByRole("region", { name: "Changes since you looked" })).toBeNull();
const article = (name: string) => screen.getByRole("article", { name });

beforeEach(() => {
  localStorage.clear();
  FakeSocket.install();
});

afterEach(() => {
  act(() => {
    lookAt(changesNow().changes.map((one) => one.id), Date.now(), true);
    setFlowFilter({});
  });
  vi.unstubAllGlobals();
});

describe("changes since you looked", () => {
  it("says nothing on a first visit, then counts what moved and flags the cards with where they came from", async () => {
    await show(status({ runs: [run(1), merging(2)], ready: [waitingIssue({ issue: 3, title: "issue 3" })] }));
    noDock();
    send(status({ runs: [merging(1)], ready: [waitingIssue({ issue: 3, title: "issue 3" }), waitingIssue({ issue: 4, title: "issue 4" })], finished: [{ run: "o__r__2__1", title: "issue 2", outcome: "pr-open", pr_end: "merged", pr_url: PR }] }));
    expect(within(await dock()).getByRole("button", { name: "3 changes since you looked: 1 ready for merge, 1 merged, 1 up next" })).toBeDefined();
    expect(within(article("issue 1")).getByText("from Building")).toBeDefined();
    expect(within(article("issue 4")).getByText("new")).toBeDefined();
    expect(article("issue 3").querySelector("[data-change]")).toBeNull();
  });

  it("lists each change under what became of it, with a button for what is on the board and a GitHub link for what left it", async () => {
    await show(status({ runs: [run(1), merging(2)] }));
    const after = status({ runs: [merging(1)] });
    send(after, among(GITHUB, after));
    const bar = await dock();
    fireEvent.click(within(bar).getByRole("button", { name: /^2 changes/ }));
    expect(within(bar).getAllByRole("heading").map((h) => h.textContent)).toEqual(["READY FOR MERGE1", "LEFT THE BOARD1"]);
    expect(within(bar).getByRole("button", { name: /^DE.*issue 1/ })).toBeDefined();
    expect(within(bar).getByText("issue 2").closest("button")).toBeNull();
    expect(within(bar).getByRole("link", { name: /^DE.*issue 2/ }).getAttribute("href")).toBe("https://github.com/o/r/issues/2");
    fireEvent.keyDown(within(bar).getByText("issue 2"), { key: "Escape" });
    expect(within(bar).queryByRole("heading")).toBeNull();
    expect(document.activeElement).toBe(within(bar).getByRole("button", { name: /^2 changes/ }));
  });

  it("walks the changed cards with N, opening and clearing each", async () => {
    await show(status({ runs: [run(1), run(2)] }));
    send(status({ runs: [merging(1), merging(2)] }));
    await dock();
    fireEvent.keyDown(document.body, { key: "n" });
    await waitFor(() => expect(screen.getByRole("complementary", { name: "Peek" }).textContent).toBe("o__r__1__1"));
    await waitFor(() => expect(document.activeElement).toBe(article("issue 1")));
    expect(within(await dock()).getByRole("button", { name: /^1 change since/ })).toBeDefined();
    expect(within(article("issue 1")).getByText("from Building").className).toContain("text-(--flow-muted)");
    fireEvent.keyDown(document.body, { key: "n" });
    await waitFor(() => expect(screen.getByRole("complementary", { name: "Peek" }).textContent).toBe("o__r__2__1"));
    await waitFor(noDock);
  });

  it("clears a card's change when its peek opens, and all of them with Mark all seen", async () => {
    await show(status({ runs: [run(1), run(2), run(3)] }));
    send(status({ runs: [merging(1), merging(2), merging(3)] }));
    const bar = await dock();
    fireEvent.click(article("issue 2"));
    await waitFor(() => expect(within(bar).getByRole("button", { name: /^2 changes/ })).toBeDefined());
    fireEvent.click(within(bar).getByRole("button", { name: "Mark all seen" }));
    await waitFor(noDock);
    expect(document.querySelector("[data-change]")).toBeNull();
  });

  it("clears a card's change when One by one shows it, its terminal opens or its issue does", async () => {
    vi.stubGlobal("open", vi.fn());
    const mine: WorkspaceView = { id: "w9", name: "mine", branch: "mine", base: "main", project: "demo", projectId: "p1", sessions: [{ id: "s9", model: "opus", name: "claude", state: "working", terminal: "t9" }], shells: [] };
    const machines: MachineView[] = [{ id: ME, name: "studio", listed: true, status: "online", sample: null, workspaces: [mine] }];
    const ready = [waitingIssue({ issue: 3, title: "issue 3", run: "o__r__3__1" })];
    await show(status({ runs: [run(1)] }));
    send(status({ held_up: [heldUp({ run: "o__r__1__1", title: "issue 1" })], ready }), { machines });
    const left = (label: RegExp) => waitFor(() => expect(screen.getByRole("button", { name: label })).toBeDefined());
    await dock();
    await left(/^3 changes since/);
    fireEvent.keyDown(document.body, { key: "a" });
    expect(screen.getByRole("dialog", { name: "NEED YOU" })).toBeDefined();
    fireEvent.keyDown(screen.getByRole("dialog", { name: "NEED YOU" }), { key: "Escape" });
    await left(/^2 changes since you looked: 1 building, 1 up next/);
    fireEvent.click(article("issue 3"));
    await left(/^1 change since you looked: 1 building/);
    fireEvent.click(article("mine"), { metaKey: true });
    await waitFor(noDock);
  });

  it("clears a card's change when a link on the card opens its terminal or its issue", async () => {
    const quiet: WorkspaceView = { id: "w9", name: "mine", branch: "mine", base: "main", project: "demo", projectId: "p1", sessions: [{ id: "s9", model: "opus", name: "claude", state: "idle", terminal: "t9" }], shells: [] };
    const machines: MachineView[] = [{ id: ME, name: "studio", listed: true, status: "online", sample: null, workspaces: [quiet] }];
    await show(status({ runs: [run(1)] }));
    send(status({ runs: [merging(1), run(2)] }), { machines });
    const bar = await dock();
    expect(within(bar).getByRole("button", { name: /^3 changes/ })).toBeDefined();
    vi.stubGlobal("open", vi.fn());
    fireEvent.contextMenu(article("issue 2"));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Open #2 on GitHub" }));
    await waitFor(() => expect(within(bar).getByRole("button", { name: /^2 changes/ })).toBeDefined());
    fireEvent.click(within(article("issue 1")).getByRole("link", { name: "#1" }));
    await waitFor(() => expect(within(bar).getByRole("button", { name: /^1 change since you looked: 1 needs you/ })).toBeDefined());
    fireEvent.click(within(article("mine")).getByRole("link", { name: "Open" }));
    await waitFor(noDock);
  });

  it("keeps a card's change when Enter finds no terminal to open", async () => {
    await show(status({ runs: [run(1)] }));
    send(status({ runs: [run(1)], ready: [waitingIssue({ issue: 3, title: "issue 3" })] }));
    await dock();
    fireEvent.keyDown(document.body, { key: "j" });
    expect(document.activeElement).toBe(article("issue 3"));
    fireEvent.keyDown(article("issue 3"), { key: "Enter" });
    fireEvent.click(article("issue 3"), { metaKey: true });
    await act(() => new Promise((go) => setTimeout(go, 20)));
    expect(screen.getByRole("button", { name: /^1 change since/ })).toBeDefined();
  });

  it("clears an entry's change when What holds work back opens its issue", async () => {
    vi.stubGlobal("open", vi.fn());
    await show(status({ runs: [run(1)] }));
    send(status({ runs: [run(1)], ready: [waitingIssue({ issue: 3, title: "issue 3", run: "o__r__3__1", blocked_by: [{ number: 1 }] })] }));
    await dock();
    fireEvent.keyDown(document.body, { key: "w" });
    fireEvent.click(within(screen.getByRole("dialog", { name: "WHAT HOLDS WORK BACK" })).getByRole("button", { name: /issue 3/ }));
    expect(window.open).toHaveBeenCalled();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await waitFor(noDock);
  });

  it("opens and closes the list with C, and leaves C alone with a modifier or in a field", async () => {
    await show(status({ runs: [run(1)] }));
    send(status({ runs: [merging(1)] }));
    const bar = await dock();
    fireEvent.keyDown(document.body, { key: "c", metaKey: true });
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Filter by project" }), { key: "c" });
    expect(within(bar).queryByRole("heading")).toBeNull();
    fireEvent.keyDown(document.body, { key: "c" });
    expect(within(bar).getByRole("heading")).toBeDefined();
    fireEvent.keyDown(document.body, { key: "c" });
    expect(within(bar).queryByRole("heading")).toBeNull();
    fireEvent.keyDown(document.body, { key: "c" });
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(within(bar).queryByRole("heading")).toBeNull();
  });

  it("counts only what the filter shows, and marks only that seen", async () => {
    await show(status({ runs: [run(1)] }));
    act(() => setFlowFilter({ machine: ME }));
    send(status({ runs: [merging(1)], ready: [waitingIssue({ issue: 4, title: "issue 4" })] }));
    expect(within(await dock()).getByRole("button", { name: "1 change since you looked: 1 ready for merge" })).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Mark all seen" }));
    await waitFor(noDock);
    act(() => setFlowFilter({}));
    expect(within(await dock()).getByRole("button", { name: "1 change since you looked: 1 up next" })).toBeDefined();
  });

  it("counts a card that left the board only under its own project's filter", async () => {
    const both = (...runs: LiveRun[][]) => ({ ...status({ runs: runs[0] }), p2: { ...factoryStatus("p2", {}).p2, runs: runs[1] } });
    const theirs = liveRun({ run: "o__s__9__1", title: "issue 9", machine: ME, step: "pr-open", pr_url: "https://github.com/o/s/pull/9" });
    await show(both([merging(1)], [theirs]));
    act(() => setFlowFilter({ project: "p1" }));
    send(both([], []));
    expect(within(await dock()).getByRole("button", { name: /^1 change since/ })).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Mark all seen" }));
    await waitFor(noDock);
    act(() => setFlowFilter({}));
    const bar = await dock();
    fireEvent.click(within(bar).getByRole("button", { name: /^1 change since/ }));
    expect(within(bar).getByText("issue 9")).toBeDefined();
  });

  it("does not take a board it cannot trust for a change", async () => {
    await show(status({ runs: [run(1)] }));
    vi.useFakeTimers();
    try {
      send(status({ runs: [] }), { stale: true });
      act(() => vi.advanceTimersByTime(10_000));
      noDock();
      send(status({ runs: [merging(1)] }));
      act(() => vi.advanceTimersByTime(10_000));
      expect(screen.getByRole("region", { name: "Changes since you looked" })).toBeDefined();
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not say a dead run is running again when its machine goes offline", async () => {
    const lost = () => status({ runs: [run(1, { sessions: ["s1"], holds_slot: true })] });
    const seen = (state: "finished" | "unreachable" | "working", machine: "online" | "offline"): Partial<FleetViewValue> => {
      const fleet: FleetState = { ...emptyState, synced: true, settings: settings(), factory: lost(), records: [session(ME, "s1", "w1", "t1", state)] };
      return { state: fleet, sent: fleet, machines: [{ id: ME, name: "studio", listed: true, status: machine, sample: null, workspaces: [] }] };
    };
    await show({}, { over: seen("finished", "online") });
    expect(Object.values(JSON.parse(localStorage.getItem(LOOK_KEY)!).cards)).toEqual([expect.objectContaining({ place: "dead" })]);
    send({}, seen("unreachable", "offline"));
    await act(() => new Promise((go) => setTimeout(go, 200)));
    noDock();
    expect(document.querySelector("[data-change]")).toBeNull();
    send({}, seen("working", "online"));
    await dock();
    expect(within(article("issue 1")).getByText("running again")).toBeDefined();
  });

  describe("a line for an issue that left the board", () => {
    const line = (bar: HTMLElement, title: string) => within(bar).getByText(title).closest("li")!.firstElementChild!;
    const openList = async () => {
      const bar = await dock();
      fireEvent.click(within(bar).getByRole("button", { name: /since you looked/ }));
      return bar;
    };
    const leaves = async (before: Record<string, FactoryStatus>, after: Record<string, FactoryStatus>, projects = GITHUB) => {
      const shown = await show(before, { over: among(projects, before) });
      send(after, among(projects, after));
      return { ...shown, bar: await openList() };
    };
    const ended = (issue: number, pr_end: "merged" | "closed") => ({ run: `o__r__${issue}__1`, title: `issue ${issue}`, outcome: "pr-open", pr_end, pr_url: PR }) as const;

    it.each([
      ["LEFT THE BOARD1", []],
      ["MERGED1", [ended(2, "merged")]],
      ["PULL REQUEST CLOSED1", [ended(2, "closed")]],
    ])("links its whole line to the issue on GitHub under %s", async (heading, finished) => {
      const { bar } = await leaves(status({ runs: [merging(2)] }), status({ runs: [], finished }));
      expect(within(bar).getByRole("heading").textContent).toBe(heading);
      const link = line(bar, "issue 2");
      expect(link.tagName).toBe("A");
      expect(link.getAttribute("href")).toBe("https://github.com/o/r/issues/2");
      expect(link.getAttribute("target")).toBe("_blank");
      expect(link.getAttribute("rel")).toBe("noreferrer");
      expect(link.textContent).toMatch(/^DE#2issue 2\S/);
    });

    it("links each line to its own project's repo, and looks like the lines that are buttons", async () => {
      const both = (mine: LiveRun[], theirs: LiveRun[]) => ({ ...status({ runs: mine }), p2: { ...factoryStatus("p2", {}).p2, runs: theirs } });
      const nine = liveRun({ run: "o__s__9__1", title: "issue 9", machine: ME, step: "pr-open", pr_url: "https://github.com/o/s/pull/9" });
      const { bar } = await leaves(both([run(1), merging(2)], [nine]), both([merging(1)], []), [...GITHUB, { id: "p2", name: "shop", repo: "git@github.com:o/s.git" }]);
      expect(line(bar, "issue 2").getAttribute("href")).toBe("https://github.com/o/r/issues/2");
      expect(line(bar, "issue 9").getAttribute("href")).toBe("https://github.com/o/s/issues/9");
      expect(line(bar, "issue 1").tagName).toBe("BUTTON");
      expect(line(bar, "issue 2").className).toBe(line(bar, "issue 1").className);
      expect(line(bar, "issue 2").className).toContain("cursor-pointer hover:bg-(--flow-raised)");
    });

    it.each([
      ["a click", (link: Element) => fireEvent.click(link)],
      ["a middle click", (link: Element) => fireEvent(link, new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 1 }))],
    ])("marks only its own change seen on %s, and leaves the list open and the board as it was", async (_, press) => {
      const { bar, router } = await leaves(status({ runs: [run(1), merging(2), merging(3), run(4)] }), status({ runs: [merging(1), run(4)] }));
      fireEvent.click(article("issue 4"));
      await waitFor(() => expect(screen.getByRole("complementary", { name: "Peek" }).textContent).toBe("o__r__4__1"));
      const at = router.state.location.href;
      press(line(bar, "issue 2"));
      expect(within(bar).getByRole("button", { name: "2 changes since you looked: 1 ready for merge, 1 left the board" })).toBeDefined();
      expect(within(bar).queryByText("issue 2")).toBeNull();
      expect(line(bar, "issue 3").tagName).toBe("A");
      expect(line(bar, "issue 1").tagName).toBe("BUTTON");
      expect(router.state.location.href).toBe(at);
      expect(screen.getByRole("complementary", { name: "Peek" }).textContent).toBe("o__r__4__1");
      expect(article("issue 4").getAttribute("aria-current")).toBe("true");
      press(line(bar, "issue 3"));
      expect(within(bar).getByRole("button", { name: /^1 change since/ })).toBeDefined();
    });

    it("keeps the change when the right button is pressed on it", async () => {
      const { bar } = await leaves(status({ runs: [merging(2), merging(3)] }), status({ runs: [] }));
      fireEvent(line(bar, "issue 2"), new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 2 }));
      expect(within(bar).getByRole("button", { name: /^2 changes since/ })).toBeDefined();
      expect(line(bar, "issue 2").tagName).toBe("A");
    });

    it("selects the card and opens its peek from a line still on the board", async () => {
      const { bar } = await leaves(status({ runs: [run(1), merging(2)] }), status({ runs: [merging(1)] }));
      fireEvent.click(line(bar, "issue 1"));
      await waitFor(() => expect(screen.getByRole("complementary", { name: "Peek" }).textContent).toBe("o__r__1__1"));
      expect(within(bar).getByRole("button", { name: /^1 change since/ })).toBeDefined();
    });

    it.each([
      ["whose project has no GitHub repo", [{ id: "p1", name: "demo", repo: "/tmp/demo.git" }]],
      ["whose project is gone", []],
    ])("stays plain text for one %s", async (_, projects: Project[]) => {
      await show(status({ runs: [merging(2)] }), { over: among(GITHUB, status({ runs: [merging(2)] })) });
      send(status({ runs: [] }), among(projects, status({ runs: [] })));
      const plain = line(await openList(), "issue 2");
      expect(plain.tagName).toBe("DIV");
      expect(plain.className).not.toMatch(/cursor-pointer|hover:/);
    });

    it("stays plain text for a card with no issue number", async () => {
      const mine: WorkspaceView = { id: "w9", name: "mine", branch: "mine", base: "main", project: "demo", projectId: "p1", sessions: [{ id: "s9", model: "opus", name: "claude", state: "working", terminal: "t9" }], shells: [] };
      const machines: MachineView[] = [{ id: ME, name: "studio", listed: true, status: "online", sample: null, workspaces: [mine] }];
      const factory = status({ runs: [] });
      await show(factory, { over: { ...among(GITHUB, factory), machines } });
      send(factory, among(GITHUB, factory));
      const plain = line(await openList(), "mine");
      expect(plain.tagName).toBe("DIV");
      expect(plain.className).not.toMatch(/cursor-pointer|hover:/);
    });

    it("is passed over by Next and N, which are for cards on the board", async () => {
      const { bar } = await leaves(status({ runs: [run(1), merging(2)] }), status({ runs: [merging(1)], finished: [ended(2, "merged")] }));
      expect(within(bar).getByRole("button", { name: "Next change: issue 1" })).toBeDefined();
      fireEvent.keyDown(document.body, { key: "n" });
      await waitFor(() => expect(screen.getByRole("complementary", { name: "Peek" }).textContent).toBe("o__r__1__1"));
      expect(within(bar).getByRole("button", { name: "1 change since you looked: 1 merged" })).toBeDefined();
      expect(within(bar).queryByRole("button", { name: /^Next change/ })).toBeNull();
      fireEvent.keyDown(document.body, { key: "n" });
      expect(within(bar).getByRole("button", { name: "1 change since you looked: 1 merged" })).toBeDefined();
      expect(line(bar, "issue 2").tagName).toBe("A");
    });
  });

  describe("on a cold load", () => {
    const LOOK = JSON.stringify({ at: 1, cards: { "p1#1": { place: "building", title: "issue 1", issue: 1, project: "p1", key: "o__r__1__1", factory: true } } });
    const on = (over: Partial<FleetState> = {}): Partial<FleetViewValue> => {
      const state: FleetState = { ...emptyState, synced: true, settings: settings({ project_factory: { p1: { on: true } } as never }), factory: {}, ...over };
      return { state, sent: state };
    };
    const quiet = async () => {
      await act(() => new Promise((go) => setTimeout(go, 200)));
      noDock();
      expect(localStorage.getItem(LOOK_KEY)).toBe(LOOK);
    };
    const held = () => {
      let answer: (response: Response) => void = () => {};
      const reply = new Promise<Response>((go) => (answer = go));
      return { reply: () => reply, answer: (response: Response) => act(async () => answer(response)) };
    };

    beforeEach(() => localStorage.setItem(LOOK_KEY, LOOK));

    it("waits for a factory that is on, then finds nothing changed", async () => {
      await show({}, { over: on(), looks: false });
      await quiet();
      send({}, on({ factory: status({ runs: [run(1)] }) }));
      await act(() => new Promise((go) => setTimeout(go, 200)));
      noDock();
      expect(JSON.parse(localStorage.getItem(LOOK_KEY)!).cards).toEqual(JSON.parse(LOOK).cards);
      send({}, on({ factory: status({ runs: [merging(1)] }) }));
      await dock();
    });

    const standIn = () => status({ holds: false, not_holding: { kind: "held_by", machine: "machine-9", generation: 4 } });
    const placesKept = () => expect(JSON.parse(localStorage.getItem(LOOK_KEY)!).cards).toEqual(JSON.parse(LOOK).cards);

    it("does not take a stand-in's word that the runs are gone, and compares once the holder answers", async () => {
      await show({}, { over: on({ factory: standIn() }), looks: false });
      await act(() => new Promise((go) => setTimeout(go, 200)));
      noDock();
      placesKept();
      send({}, on({ factory: status({ runs: [run(1)] }) }));
      await act(() => new Promise((go) => setTimeout(go, 200)));
      noDock();
      send({}, on({ factory: standIn() }));
      await act(() => new Promise((go) => setTimeout(go, 200)));
      noDock();
      placesKept();
      send({}, on({ factory: status({ runs: [] }) }));
      expect((await dock()).textContent).toContain("1 change");
    });

    it.each([
      ["cannot read the lease", { not_holding: null, idle: "the lease ref could not be read" }],
      ["has no token", { not_holding: { kind: "no_token", login: "me" } as const }],
    ])("keeps the last look while the machine that answers %s", async (_, why) => {
      await show({}, { over: on({ factory: status({ holds: false, ...why }) }), looks: false });
      await act(() => new Promise((go) => setTimeout(go, 200)));
      noDock();
      placesKept();
      send({}, on({ factory: status({ runs: [] }) }));
      expect((await dock()).textContent).toContain("1 change");
    });

    it("keeps the last look of a project whose only switch is its Vims one", async () => {
      const vims = settings({ project_host: { p1: { on: true, paused: false, login: "bot", kind: "vims", template: "t", gate_template: "g" } } });
      await show({}, { over: on({ settings: vims }), looks: false });
      await quiet();
      send({}, on({ settings: vims, factory: standIn() }));
      await act(() => new Promise((go) => setTimeout(go, 200)));
      noDock();
      placesKept();
    });

    it("waits for what needs you", async () => {
      const attention = held();
      await show({}, { routes: { "/api/attention": attention.reply }, over: on({ factory: status({ runs: [merging(1)] }) }), looks: false });
      await quiet();
      await attention.answer(json(200, { items: [] }));
      await dock();
    });

    it("waits for the first read of a hand-made workspace's pull request", async () => {
      const pr = held();
      const mine: WorkspaceView = { id: "w9", name: "mine", branch: "mine", base: "main", project: "demo", projectId: "p1", sessions: [], shells: [] };
      const machines: MachineView[] = [{ id: ME, name: "studio", listed: true, status: "online", sample: null, workspaces: [mine] }];
      await show({}, { routes: { "/api/workspaces/:id/pr": pr.reply }, over: { ...on({ factory: status({ runs: [merging(1)] }) }), machines }, looks: false });
      await quiet();
      await pr.answer(json(200, { branch: "b", pushed: true, unpushed: 0, unreachable: false, pr: null }));
      await dock();
    });
  });
});
