import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { Terminal, type ILink, type ILinkProvider } from "@xterm/xterm";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { AWAY_KEY, AWAY_MS } from "./absence";
import { machineQuery, type AnyRecord, type Briefs, type Changes, type FactoryStatus, type HostSession, type UiMessage } from "./api";
import { router, routeTree } from "./App";
import { button, dangerButton, pressed, viewLook } from "./Modal";
import { keep, KEEP_AFTER, recall } from "./memory";
import { nextSteps } from "./next";
import { liveRun, ME, onCommit, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { NOTIFY_KEY } from "./notify";
import { preloadPages } from "./pages";
import { ABSENT_AFTER } from "./panes";
import type { AttentionItem } from "./attention/attention";
import { STORAGE_SINCE } from "./generated/limits";
import type { Digest, DirectorThreadList, FactoryOverview, MachineList, Placement, PlacementPreview } from "./generated/rest";
import { Backoff } from "./socket";
import { fakeDaemon, FakeSocket, json, mockFetch, type Call, type FakeDaemon, type Routes } from "./test-utils";

const xtermScreen = vi.hoisted(() => ({ text: "cargo test: 1 error", links: null as ILinkProvider | null }));

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols = 80;
    rows = 24;
    options: Record<string, unknown> = {};
    attachCustomKeyEventHandler() {}
    attachCustomWheelEventHandler() {}
    loadAddon() {}
    open() {}
    focus() {}
    reset() {}
    resize() {}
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
    buffer = {
      active: {
        length: 1,
        viewportY: 0,
        baseY: 0,
        cursorY: 0,
        getLine: () => ({
          isWrapped: false,
          translateToString: () => xtermScreen.text,
          length: xtermScreen.text.length,
          getCell: (x: number) => ({ getChars: () => xtermScreen.text[x], getWidth: () => 1 }),
        }),
      },
    };
    registerLinkProvider(provider: ILinkProvider) {
      xtermScreen.links = provider;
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
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} proposeDimensions() { return undefined; } } }));

type Answer = Response | Promise<Response>;

function daemonActions(routes: Routes = {}, ...answers: Answer[]): FakeDaemon {
  return fakeDaemon(
    {
      "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes),
      "/api/machines": () => json(200, { me: ME, machines: [] } satisfies MachineList),
      "GET /api/factory": () => json(200, { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high" }, projects: [] } satisfies FactoryOverview),
      ...routes,
    },
    ...answers,
  );
}

const mockActions = (...answers: Answer[]): Call[] => daemonActions({}, ...answers).calls;

const alertsAre = (...items: AttentionItem[]): Routes => ({ "/api/attention": () => json(200, { items }) });
const waitingAre = (...requests: Placement[]): Routes => ({ "/api/placements": () => json(200, { requests }) });
const factoryIs = (overview: FactoryOverview): Routes => ({ "GET /api/factory": () => json(200, overview) });
const readsOf = (reads: Call[], path: string) => reads.filter((read) => read.url.endsWith(path));

const sockets = (path: string) => FakeSocket.all.filter((s) => s.url.split("?")[0].endsWith(path));

beforeAll(preloadPages);

beforeEach(() => {
  localStorage.clear();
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

describe("App", () => {
  it("gives the pane its terminal's state from the events socket, so an exited one is not tried again", async () => {
    window.history.pushState({}, "", "/terminals/t1");
    await router.load();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );

    const events = sockets("/api/events")[0];
    const state: UiMessage = {
      type: "state",
      protocol: 1,
      records: [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "exited", { exit_code: 0 })],
      settings: settings(),
    };
    act(() => events.open());
    act(() => events.deliver(JSON.stringify(state)));
    const pane = sockets("/api/terminals/t1")[0];
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      act(() => pane.end(1006));
      await act(() => vi.advanceTimersByTimeAsync(new Backoff().next() + 1));

      expect(sockets("/api/terminals/t1")).toHaveLength(1);
      expect(screen.getByText(/no longer running/i)).toBeDefined();
    } finally {
      vi.useRealTimers();
    }
  });

  async function open(path: string, records: UiMessage & { type: "state" }, me: string | null = ME) {
    const fresh = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: [path] }) });
    await fresh.load();
    const client = new QueryClient();
    if (me !== null) client.setQueryData(machineQuery.queryKey, me);
    render(
      <QueryClientProvider client={client}>
        <RouterProvider router={fresh} />
      </QueryClientProvider>,
    );
    const events = sockets("/api/events").at(-1)!;
    act(() => events.open());
    act(() => events.deliver(JSON.stringify(records)));
    return fresh;
  }

  const live: UiMessage & { type: "state" } = {
    type: "state",
    protocol: 1,
    records: [
      sample(ME, 1),
      workspace(ME, "w1", "fix login"),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "working", { model: "sonnet" }),
      terminal(ME, "t2", "w1", "running"),
    ],
    settings: settings(),
  };

  const diskLow = {
    id: "disk_low:" + ME,
    kind: "disk_low",
    project: null,
    machine: ME,
    machine_name: "this-mac",
    what: "this-mac has 2 GB of disk free",
    todo: "Free some disk, or archive workspaces you are done with",
    terminal: null,
    issue_url: null,
    pr_url: null,
    retryable: false,
  };
  const held = {
    id: "r1",
    project: "p1",
    name: "docs",
    state: "waiting",
    waiting_since: Date.now(),
    reasons: ["laptop: offline"],
    error: null,
  } satisfies Placement;

  const screens = [
    ["a wide screen", () => vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(min-width: 768px)" }))],
    ["a narrow screen", () => vi.stubGlobal("matchMedia", () => ({ matches: false }))],
    ["no matchMedia", () => {}],
  ] as const;

  const chip = (name: RegExp) => screen.queryByRole("link", { name });

  for (const [screenIs, size] of screens) {
    for (const path of ["/terminals/t1", "/", "/machines", "/settings"]) {
      it(`with ${screenIs} on ${path}, puts neither the fleet alerts nor the waiting list in the strip`, async () => {
        size();
        const { reads } = daemonActions({ ...alertsAre(diskLow), ...waitingAre(held) });
        await open(path, live);
        await waitFor(() => expect(readsOf(reads, "/api/attention").length).toBeGreaterThan(0));
        await act(() => new Promise((resolve) => setTimeout(resolve, 100)));
        expect(screen.queryByRole("region", { name: "Needs attention" })).toBeNull();
        expect(screen.queryByRole("region", { name: "Fleet alerts" })).toBeNull();
        if (path !== "/") expect(screen.queryByRole("region", { name: "Waiting for a machine" })).toBeNull();
        expect(chip(/^\d+ alerts?$|^Alerts unread$/)).toBeNull();
        expect(document.querySelector("main > .empty\\:hidden")).toBeNull();
      });
    }
  }

  it("says the daemon cannot be reached, instead of showing an empty fleet, when no state ever arrives", async () => {
    mockActions();
    const fresh = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ["/"] }) });
    await fresh.load();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <RouterProvider router={fresh} />
      </QueryClientProvider>,
    );
    expect(screen.queryByRole("heading", { name: "Can't reach the daemon" })).toBeNull();

    act(() => sockets("/api/events")[0].end(1006));

    expect(screen.getByRole("heading", { name: "Can't reach the daemon" })).toBeDefined();
    expect(screen.queryByText(/0 workspaces/)).toBeNull();
    expect(screen.queryByRole("button", { name: "New task" })).toBeNull();
  });

  it("greys the last state it was sent and says the daemon was lost, until it sends again", async () => {
    mockActions();
    await open("/", live);
    expect(screen.queryByRole("status")).toBeNull();

    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      act(() => sockets("/api/events").at(-1)!.end(1006));

      expect(screen.getByRole("status").textContent).toContain("Lost the daemon");
      expect(screen.getAllByText("fix login").length).toBeGreaterThan(0);
      expect(document.querySelector("[data-stale]")).not.toBeNull();

      await act(() => vi.advanceTimersByTimeAsync(new Backoff().next()));
      const again = sockets("/api/events").at(-1)!;
      act(() => again.open());
      act(() => again.deliver(JSON.stringify(live)));

      expect(document.querySelector("[data-stale]")).toBeNull();
      expect(screen.getByRole("status").textContent).toContain("Back after");
    } finally {
      vi.useRealTimers();
    }
  });

  it("leaves the page of a terminal closed while the daemon was lost, once the state it sends again has no record of it", async () => {
    mockActions();
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const router = await open("/terminals/t2", live);
      const without = { ...live, records: live.records.filter((r) => r.kind !== "terminal" || r.body.id !== "t2") };
      act(() => sockets("/api/events").at(-1)!.end(1006));
      await act(() => vi.advanceTimersByTimeAsync(new Backoff().next()));
      const again = sockets("/api/events").at(-1)!;
      act(() => again.open());
      act(() => again.deliver(JSON.stringify(without)));
      await act(() => vi.advanceTimersByTimeAsync(ABSENT_AFTER));
      await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
      expect(screen.queryByTestId("pane-t2")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("stays on the page of a terminal the last state did not hold while the daemon is lost", async () => {
    mockActions();
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const router = await open("/terminals/t2", live);
      const without = { ...live, records: live.records.filter((r) => r.kind !== "terminal" || r.body.id !== "t2") };
      const events = sockets("/api/events").at(-1)!;
      act(() => events.deliver(JSON.stringify(without)));
      act(() => events.end(1006));
      await act(() => vi.advanceTimersByTimeAsync(ABSENT_AFTER * 2));
      expect(router.state.location.pathname).toBe("/terminals/t2");
    } finally {
      vi.useRealTimers();
    }
  });

  it("gives a terminal with no session the command box, numbered gates included, and a session's terminal the message box", async () => {
    mockActions();
    const gates = { ...live, records: [...live.records, workspace(ME, "w9", "fac/22-1-g2"), terminal(ME, "t9", "w9", "running"), terminal(ME, "t10", "w9", "running", { version: 2 })] };
    await open("/terminals/t9", gates);
    expect(screen.getByRole("textbox", { name: "Message gate 1" }).getAttribute("placeholder")).toBe("Type a command…");
    cleanup();
    await open("/terminals/t1", gates);
    expect(screen.getByRole("textbox", { name: "Message sonnet" }).getAttribute("placeholder")).toBe("Message sonnet…");
  });

  it("shows an open terminal its card's live stage, records the card, and takes you back to it on Flow", async () => {
    mockActions();
    const router = await open("/terminals/t1", live);
    const pill = await within(screen.getByRole("banner", { name: "Open terminal" })).findByRole("link", { name: "Building" });
    expect(pill.getAttribute("href")).toBe("/?card=w1");
    expect(JSON.parse(localStorage.getItem("foundry.flow.recent") ?? "[]")).toMatchObject([{ id: "w1", viewedColumn: "building" }]);

    fireEvent.click(pill);
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    const peek = await screen.findByRole("complementary", { name: /^Peek at / });
    expect(screen.queryByRole("region", { name: "Recently viewed" })).toBeNull();
    fireEvent.click(within(peek).getByRole("button", { name: "Close peek" }));
    expect(within(screen.getByRole("region", { name: "Recently viewed" })).getAllByRole("listitem")).toHaveLength(1);
  });

  it("greys the phone bar with the rest of the fleet while the daemon is lost", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false }));
    mockActions();
    await open("/", live);
    expect(screen.getByRole("navigation", { name: "Home" }).closest("[data-stale]")).toBeNull();

    act(() => sockets("/api/events").at(-1)!.end(1006));

    const bar = screen.getByRole("navigation", { name: "Home" });
    expect(bar.hasAttribute("data-stale")).toBe(true);
    for (let up = bar.parentElement; up && up.tagName !== "MAIN"; up = up.parentElement) expect(up.className.split(" ")).not.toContain("contents");
  });

  it("never moves an open terminal when the connection line comes and goes, and greys the fleet around it but not its screen", async () => {
    mockActions();
    await open("/terminals/t1", live);
    const pane = screen.getByTestId("pane-t1");
    const layout = () => {
      const levels: Element[][] = [];
      for (let at: Element | null = pane; at?.parentElement; at = at.parentElement) levels.push([...at.parentElement.children]);
      return levels;
    };
    const steady = layout();
    const unmoved = () => layout().every((level, i) => level.length === steady[i].length && level.every((element, j) => element === steady[i][j]));

    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      act(() => sockets("/api/events").at(-1)!.end(1006));
      expect(screen.getByRole("status").textContent).toContain("Lost the daemon");
      expect(unmoved()).toBe(true);
      expect(screen.getByRole("button", { name: "New task" }).closest("[data-stale]")).not.toBeNull();
      expect(screen.getByLabelText("Open terminal").closest("[data-stale]")).not.toBeNull();
      expect(pane.closest("[data-stale]")).toBeNull();

      await act(() => vi.advanceTimersByTimeAsync(new Backoff().next()));
      const again = sockets("/api/events").at(-1)!;
      act(() => again.open());
      act(() => again.deliver(JSON.stringify(live)));
      expect(screen.getByRole("status").textContent).toContain("Back after");
      expect(unmoved()).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  async function before(path: string) {
    const fresh = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: [path] }) });
    await fresh.load();
    const client = new QueryClient();
    client.setQueryData(machineQuery.queryKey, ME);
    render(
      <QueryClientProvider client={client}>
        <RouterProvider router={fresh} />
      </QueryClientProvider>,
    );
    return sockets("/api/events").at(-1)!;
  }

  it("paints the fleet this browser last saw at once, greyed, before the daemon answers, and goes live when it does", async () => {
    mockActions();
    keep({ records: live.records, settings: live.settings, synced: true, held: {}, capabilities: {} }, Date.now() - 180_000);
    const events = await before("/");

    expect(screen.getAllByText("fix login").length).toBeGreaterThan(0);
    expect(screen.getByRole("button", { name: "New task" })).toBeDefined();
    expect(document.querySelector("[data-stale]")).not.toBeNull();

    act(() => events.open());
    act(() => events.deliver(JSON.stringify({ ...live, records: [...live.records, workspace(ME, "w2", "add search"), terminal(ME, "t5", "w2", "running"), session(ME, "s5", "w2", "t5", "working")] })));

    expect(document.querySelector("[data-stale]")).toBeNull();
    expect(screen.getAllByText("add search").length).toBeGreaterThan(0);
  });

  it("with a remembered fleet and a daemon that does not answer, keeps it frozen under a line that says so, instead of the empty page", async () => {
    mockActions();
    keep({ records: live.records, settings: live.settings, synced: true, held: {}, capabilities: {} }, Date.now() - 180_000);
    const events = await before("/");

    act(() => events.end(1006));

    expect(screen.queryByRole("heading", { name: "Can't reach the daemon" })).toBeNull();
    const line = screen.getByRole("status");
    expect(line.textContent).toContain("Can't reach the daemon");
    expect(line.textContent).toContain("last saw 3 min ago");
    expect(screen.getAllByText("fix login").length).toBeGreaterThan(0);
    expect(document.querySelector("[data-stale]")).not.toBeNull();
  });

  it("keeps the live fleet in this browser for the next load, never a frozen one", async () => {
    mockActions();
    await open("/", live);
    await act(() => new Promise((resolve) => setTimeout(resolve, KEEP_AFTER + 50)));
    expect(recall()?.records).toEqual(live.records);

    localStorage.clear();
    act(() => sockets("/api/events").at(-1)!.end(1006));
    await act(() => new Promise((resolve) => setTimeout(resolve, KEEP_AFTER + 50)));
    expect(recall()).toBeUndefined();
  });

  it("heads the open terminal with one bar: its workspace and machine, then its terminals as tabs, the open one with its state", async () => {
    await open("/terminals/t1", live);

    const header = screen.getByLabelText("Open terminal");
    expect(within(header).getByText("fix login")).toBeDefined();
    expect(within(header).getByText("studio")).toBeDefined();
    expect(screen.getAllByRole("tablist")).toEqual([within(header).getByRole("tablist", { name: "Terminals in fix login" })]);
    const openTab = within(header).getByRole("tab", { selected: true });
    expect(openTab.textContent).toMatch(/^sonnet/);
    expect(within(openTab).getByText("Working")).toBeDefined();
    expect(within(header).getAllByText("sonnet")).toHaveLength(1);
    expect(within(header).getAllByText("Working")).toHaveLength(1);
    expect(within(header).getByRole("button", { name: "Jump to" }).className).toMatch(/(^| )md:hidden( |$)/);
  });

  it("gives the header's Changes and Steps buttons the shared button look, Steps with its pressed look", async () => {
    mockActions(json(200, { steps: [] }));
    await open("/terminals/t1", live);
    const header = screen.getByLabelText("Open terminal");
    const missing = (el: Element, look: string) => look.split(" ").filter((c) => !el.classList.contains(c));
    const steps = within(header).getByRole("button", { name: "Steps" });
    expect(missing(within(header).getByRole("button", { name: /changes/i }), button)).toEqual([]);
    expect(missing(steps, `${button} ${pressed}`)).toEqual([]);
    fireEvent.click(steps);
    expect(steps.getAttribute("aria-pressed")).toBe("true");
    expect(missing(steps, `${button} ${pressed}`)).toEqual([]);
  });

  it("names the open session by its first prompt on its tab in the header", async () => {
    daemonActions({ "/api/briefs": () => json(200, { s1: { title: "fix the login bug", now: { kind: "tool", tool: "Edit", text: "Edit src/login.ts" } } } satisfies Briefs) });
    await open("/terminals/t1", live);

    const header = screen.getByLabelText("Open terminal");
    expect(await within(header).findByRole("tab", { name: /fix the login bug/, selected: true })).toBeDefined();
  });

  it("titles the tab with the fleet's state, tells of a finished turn once, on the desktop, and its click opens the session", async () => {
    const shown: { title: string; onclick: (() => void) | null; close: () => void }[] = [];
    vi.stubGlobal(
      "Notification",
      class {
        static permission = "granted";
        onclick: (() => void) | null = null;
        close() {}
        constructor(readonly title: string) {
          shown.push(this);
        }
      },
    );
    vi.spyOn(window, "focus").mockImplementation(() => {});
    localStorage.setItem("foundry.alerts", "on");
    mockActions();
    const fresh = await open("/", live);
    expect(document.title).toBe("Foundry · 1 working");
    expect(screen.queryByRole("link", { name: "Notifications" })).toBeNull();

    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "idle", { model: "sonnet", version: 2 }) })));
    expect(document.title).toBe("Foundry");
    expect(shown.map((n) => n.title)).toEqual(["fix login"]);
    expect(screen.queryByRole("region", { name: "News from your sessions" })).toBeNull();
    act(() => shown[0].onclick?.());
    await waitFor(() => expect(fresh.state.location.pathname).toBe("/terminals/t1"));
    vi.restoreAllMocks();
  });

  it("has no sidebar, no rail and no drawer: no Workspaces navigation, no Collapse or Expand sidebar", async () => {
    await open("/terminals/t1", live);
    expect(screen.queryByRole("navigation", { name: "Workspaces" })).toBeNull();
    expect(document.getElementById("sidebar")).toBeNull();
    for (const name of ["Collapse sidebar", "Expand sidebar", "Close workspaces", "Workspaces"]) expect(screen.queryByRole("button", { name })).toBeNull();
    expect(localStorage.getItem("foundry.rail")).toBeNull();
  });

  const asking: UiMessage & { type: "state" } = {
    ...live,
    records: [
      sample(ME, 1),
      workspace(ME, "w1", "fix login"),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "waiting_for_you", { model: "sonnet" }),
      workspace(ME, "w2", "tidy cart"),
      terminal(ME, "t3", "w2", "running"),
      session(ME, "s3", "w2", "t3", "waiting_for_you"),
      workspace(ME, "w3", "busy"),
      terminal(ME, "t4", "w3", "running"),
      session(ME, "s4", "w3", "t4", "working"),
    ],
  };

  it("takes Cmd+J from the board to the first that needs you, and offers nothing when only the open terminal does", async () => {
    mockActions();
    const router = await open("/", asking);
    fireEvent.keyDown(window, { key: "j", metaKey: true });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));

    act(() => {
      sockets("/api/events")
        .at(-1)!
        .deliver(JSON.stringify({ ...asking, records: asking.records.map((r) => (r.kind === "session" && r.body.id === "s3" ? { ...r, version: 2, body: { ...r.body, state: "idle" } } : r)) }));
    });
    expect(screen.queryByRole("link", { name: /^Next that needs you/ })).toBeNull();
  });

  it("leaves a dismissed session out of the tab's title and of Cmd+J", async () => {
    mockActions();
    const router = await open("/", { ...asking, settings: settings({ dismissed: ["session_waiting:s1"] }) });
    await waitFor(() => expect(document.title).toBe("(1) Foundry · 1 needs you"));
    fireEvent.keyDown(window, { key: "j", metaKey: true });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t3"));
  });

  describe("nothing next", () => {
    it("says so on Cmd+J when nothing needs you, and keeps the key from the browser (Chrome's would open Downloads)", async () => {
      mockActions();
      const router = await open("/machines", live);
      const key = new KeyboardEvent("keydown", { key: "j", metaKey: true, bubbles: true, cancelable: true });
      act(() => void window.dispatchEvent(key));
      expect(key.defaultPrevented).toBe(true);
      const said = await screen.findByText("No terminal needs you");
      expect(said.getAttribute("role")).toBe("status");
      expect(document.querySelector("main")!.contains(said)).toBe(true);
      expect(router.state.location.pathname).toBe("/machines");
    });

    it("keeps Ctrl+J from the browser off the terminal when nothing needs you", async () => {
      mockActions();
      await open("/settings", live);
      const key = new KeyboardEvent("keydown", { key: "j", ctrlKey: true, bubbles: true, cancelable: true });
      act(() => void window.dispatchEvent(key));
      expect(key.defaultPrevented).toBe(true);
      expect((await screen.findByText("No terminal needs you")).getAttribute("role")).toBe("status");
    });

    it("says nothing else needs you on Cmd+J from the only terminal that does, floats the line over the pane, and takes it away after 2.5 s", async () => {
      mockActions();
      const onlyMe = { ...asking, records: asking.records.map((r) => (r.kind === "session" && r.body.id === "s3" ? { ...r, body: { ...r.body, state: "idle" as const } } : r)) };
      const router = await open("/terminals/t1", onlyMe);
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        fireEvent.keyDown(window, { key: "j", metaKey: true });
        const said = await screen.findByText("No other terminal needs you");
        expect(said.getAttribute("role")).toBe("status");
        expect(said.parentElement!.className).toMatch(/\babsolute\b/);
        expect(screen.queryByText("No terminal needs you")).toBeNull();
        expect(router.state.location.pathname).toBe("/terminals/t1");
        act(() => void vi.advanceTimersByTime(2400));
        expect(screen.getByText("No other terminal needs you")).toBeDefined();
        act(() => void vi.advanceTimersByTime(200));
        expect(screen.queryByText("No other terminal needs you")).toBeNull();
      } finally {
        vi.useRealTimers();
      }
    });
  });

  describe("waiting for a machine", () => {
    it("floats the waiting list over the Flow page, where a request can be cancelled", async () => {
      const { calls } = daemonActions(waitingAre(held));
      await open("/", live);
      const waiting = await screen.findByRole("region", { name: "Waiting for a machine" });
      expect(waiting.parentElement!.className).toMatch(/\babsolute\b/);
      expect(within(waiting).getByText("laptop: offline")).toBeDefined();
      fireEvent.click(within(waiting).getByRole("button", { name: "Cancel docs" }));
      await waitFor(() => expect(calls.some((c) => c.method === "POST" && c.url.endsWith("/api/placements/r1/cancel"))).toBe(true));
    });

    it("floats the waiting list over the Flow page an old /factory link lands on", async () => {
      const { calls } = daemonActions(waitingAre(held));
      const router = await open("/factory", live);
      expect(router.state.location.pathname).toBe("/factory");
      const waiting = await screen.findByRole("region", { name: "Waiting for a machine" });
      fireEvent.click(within(waiting).getByRole("button", { name: "Cancel docs" }));
      await waitFor(() => expect(calls.some((c) => c.method === "POST" && c.url.endsWith("/api/placements/r1/cancel"))).toBe(true));
    });

    it("marks Flow as the palette's current view on a path no route knows, a near-miss of /settings included", async () => {
      await open("/settingsx", live);
      fireEvent.keyDown(window, { key: "k", metaKey: true });
      const views = within(await screen.findByRole("dialog", { name: "Jump to" })).getByRole("navigation", { name: "Views" });
      expect(within(views).getByRole("button", { name: "Flow" }).getAttribute("aria-current")).toBe("page");
      expect(within(views).getByRole("button", { name: "Settings" }).getAttribute("aria-current")).toBeNull();
    });

    it("lets a failed request be dismissed from the Flow page", async () => {
      const { calls } = daemonActions(waitingAre({ ...held, state: "failed", error: "no machine has docs" }));
      await open("/", live);
      const waiting = await screen.findByRole("region", { name: "Waiting for a machine" });
      expect(within(waiting).getByText("no machine has docs")).toBeDefined();
      fireEvent.click(within(waiting).getByRole("button", { name: "Dismiss docs" }));
      await waitFor(() => expect(calls.some((c) => c.method === "POST" && c.url.endsWith("/api/placements/r1/cancel"))).toBe(true));
    });
  });

  it("opens the jump palette on Cmd+K, filters as you type and opens the pick with Enter", async () => {
    const router = await open("/", live);
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");
    expect(within(within(dialog).getByRole("listbox")).getAllByRole("option").map((o) => o.textContent)).toEqual(
      expect.arrayContaining([expect.stringContaining("fix login / sonnet"), expect.stringContaining("fix login / shell"), expect.stringContaining("New shell in fix login")]),
    );

    fireEvent.change(input, { target: { value: "login shell" } });
    expect(within(within(dialog).getByRole("listbox")).getAllByRole("option").map((o) => o.textContent)).toEqual([
      expect.stringContaining("fix login / shell"),
      expect.stringContaining("New shell in fix login"),
      expect.stringContaining("New task “login shell”"),
    ]);
    expect(within(within(dialog).getByRole("listbox")).getAllByRole("option")[0].getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(input, { key: "Enter" });

    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByText("shell", { selector: "header *" })).toBeDefined();
  });

  it("finds a setting from the jump palette with the value the app holds: the factory's once its page was opened, a machine's limit, and Enter opens the page at that field", async () => {
    daemonActions();
    const limits = { [ME]: { max_sessions: 4, max_load_per_core: 2, min_free_disk: 5e9 } };
    const router = await open("/settings/factory", { ...live, settings: settings({ limits }) });
    await screen.findByRole("spinbutton", { name: "Poll seconds" });

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");
    const options = () => within(within(dialog).getByRole("listbox")).getAllByRole("option");

    fireEvent.change(input, { target: { value: "max sessions" } });
    const limit = options().find((o) => o.textContent?.includes("Machines › studio"));
    expect(limit?.textContent).toContain("Max sessions");
    expect(limit?.textContent).toContain("4");

    fireEvent.change(input, { target: { value: "look for issues" } });
    const poll = options()[0];
    expect(poll.textContent).toContain("Look for issues every");
    expect(poll.textContent).toContain("Factory");
    expect(poll.textContent).toContain("30 s");
    expect(poll.getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(input, { key: "Enter" });

    await waitFor(() => expect(router.state.location.hash).toBe("poll_seconds"));
    expect(router.state.location.pathname).toBe("/settings/factory");
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("spinbutton", { name: "Poll seconds" })));
  });

  it("finds the Director's modes and AI accounts' defaults from the jump palette with the values the fleet holds", async () => {
    daemonActions();
    const director = { paused: false, needs_info: "draft" as const, stuck_retry: "off" as const, disputed_finding: "rule" as const, answers_per_issue: 2 };
    const accounts = { defaults: { provider: "claude", model: "sonnet", effort: "medium" } };
    await open("/settings/factory", { ...live, settings: settings({ director, accounts }) });
    await screen.findByRole("spinbutton", { name: "Poll seconds" });

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");
    const options = () => within(within(dialog).getByRole("listbox")).getAllByRole("option");

    fireEvent.change(input, { target: { value: "disputed finding" } });
    const disputed = options().find((o) => o.textContent?.includes("Disputed finding"));
    expect(disputed?.textContent).toContain("Director");
    expect(disputed?.textContent).toContain("Rule");

    fireEvent.change(input, { target: { value: "effort" } });
    const effort = options().find((o) => o.textContent?.includes("AI accounts"));
    expect(effort?.textContent).toContain("medium");
  });

  it("finds Detailed sessions from the jump palette with the fleet's value, and Enter opens Labs at its switch", async () => {
    const router = await open("/", { ...live, settings: settings({ detailed_sessions: true }) });
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");
    fireEvent.change(input, { target: { value: "Detailed" } });
    const [first] = within(within(dialog).getByRole("listbox")).getAllByRole("option");
    expect(first?.textContent).toContain("Detailed sessions");
    expect(first?.textContent).toContain("Labs");
    expect(first?.textContent).toMatch(/On$/);
    fireEvent.keyDown(input, { key: "Enter" });
    const toggle = await screen.findByRole<HTMLInputElement>("switch", { name: "Detailed sessions" });
    expect(`${router.state.location.pathname}#${router.state.location.hash}`).toBe("/settings/labs#detailed-sessions");
    expect(toggle.checked).toBe(true);
    await waitFor(() => expect(document.activeElement).toBe(toggle));
  });

  describe("a new task from the jump palette", () => {
    const projects = [
      { id: "p1", name: "demo", repo: "/tmp/demo.git" },
      { id: "p2", name: "storefront", repo: "/tmp/shop.git" },
    ];
    const twoProjects = {
      ...live,
      records: [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), workspace(ME, "w2", "shop cart", { project: "p2" }), terminal(ME, "t3", "w2", "running")],
      settings: settings({ projects }),
    };
    const taskBox = async () => {
      const box = await screen.findByRole("dialog", { name: "New task" });
      return { task: (within(box).getByLabelText("What should Claude work on?") as HTMLTextAreaElement).value, checked: within(box).getByRole("radio", { checked: true }) };
    };

    it("opens the task box set to the project named first, with that word left out of the task", async () => {
      daemonActions();
      await open("/", twoProjects);
      fireEvent.keyDown(window, { key: "k", metaKey: true });
      const input = within(await screen.findByRole("dialog", { name: "Jump to" })).getByRole("combobox");
      fireEvent.change(input, { target: { value: "storefront add a dark mode toggle" } });
      fireEvent.keyDown(input, { key: "Enter" });

      const { task, checked } = await taskBox();
      expect(task).toBe("add a dark mode toggle");
      expect(checked).toBe(screen.getByRole("radio", { name: "storefront" }));
    });

    it("opens the task box empty in the open terminal's project on Cmd+Enter with nothing typed", async () => {
      daemonActions();
      await open("/terminals/t3", twoProjects);
      fireEvent.keyDown(window, { key: "k", metaKey: true });
      const input = within(await screen.findByRole("dialog", { name: "Jump to" })).getByRole("combobox");
      fireEvent.keyDown(input, { key: "Enter", metaKey: true });

      const { task, checked } = await taskBox();
      expect(task).toBe("");
      expect(checked).toBe(screen.getByRole("radio", { name: "storefront" }));
    });
  });

  it("puts the keyboard back on the Jump to anything button when Esc closes the palette it opened", async () => {
    await open("/", live);
    const jump = screen.getAllByRole("button", { name: "Jump to" }).find((b) => b.textContent?.includes("Jump to anything"))!;
    jump.focus();
    fireEvent.click(jump);
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.keyDown(within(dialog).getByRole("combobox"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(jump));
  });

  it("moves the pick with the arrow keys and says when nothing matches", async () => {
    const router = await open("/", live);
    fireEvent.click(screen.getByRole("button", { name: "Jump to" }));
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");

    const options = within(within(dialog).getByRole("listbox")).getAllByRole("option");
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(input.getAttribute("aria-activedescendant")).toBe(options.at(-1)!.id);
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(input.getAttribute("aria-activedescendant")).toBe(within(within(dialog).getByRole("listbox")).getAllByRole("option")[1].id);
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const again = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(again).getByRole("combobox"), { target: { value: "zzz" } });
    expect(await within(again).findByText(/nothing matches/i)).toBeDefined();
  });

  it("leaves Ctrl+K to the shell when the terminal has focus", async () => {
    await open("/terminals/t1", live);
    const inside = document.createElement("textarea");
    const xterm = document.createElement("div");
    xterm.className = "xterm";
    xterm.append(inside);
    document.body.append(xterm);

    fireEvent.keyDown(inside, { key: "k", ctrlKey: true });
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.keyDown(inside, { key: "k", metaKey: true });
    expect(await screen.findByRole("dialog", { name: "Jump to" })).toBeDefined();
    xterm.remove();
  });

  it("opens the machines view from the top bar, its samples drawing as they arrive", async () => {
    mockActions();
    const router = await open("/", live);
    fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: "Machines" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/machines"));
    const card = await screen.findByRole("article", { name: "studio" });
    expect(screen.queryByRole("region", { name: "Working" })).toBeNull();
    expect(within(card).getByText("This machine")).toBeDefined();
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: sample(ME, 2, { load: 0.9, sessions: 3 }) })));
    expect(within(card).getByText("0.90")).toBeDefined();
    expect(within(within(card).getByText("Sessions").parentElement!).getByText("3")).toBeDefined();
    expect(within(card).getByRole("img", { name: /load per core/i }).querySelector("polyline")?.getAttribute("points")?.split(" ")).toHaveLength(2);
    expect(within(card).getByText(/heard just now/)).toBeDefined();

    fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: /^Flow/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(await screen.findByRole("region", { name: "Need you" })).toBeDefined();
  });

  it("shows each machine online or offline by the machines the daemon hears, before any terminal", async () => {
    mockActions();
    const fleet = settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "100.64.0.2", key: "" }] });
    await open("/machines", { type: "state", protocol: 1, records: [sample(ME, 1), sample(OTHER, 1)], settings: fleet, online: [ME] });

    const here = await screen.findByRole("article", { name: "studio" });
    const away = screen.getByRole("article", { name: "laptop" });
    expect(within(here).getByText("online")).toBeDefined();
    expect(within(away).getByText("offline")).toBeDefined();
    expect(screen.queryByText("unknown")).toBeNull();
  });

  it("opens a machine's Storage page from its card, and tells an older machine by the protocol in the daemon's frame", async () => {
    mockActions();
    const fleet = settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "100.64.0.2", key: "" }] });
    const router = await open("/machines", { type: "state", protocol: STORAGE_SINCE, protocols: { [ME]: STORAGE_SINCE, [OTHER]: STORAGE_SINCE - 1 }, records: [sample(ME, 1), sample(OTHER, 1)], settings: fleet, online: [ME, OTHER] });
    const laptop = await screen.findByRole("article", { name: "laptop" });
    expect(within(laptop).getByText("Update this machine to see its storage.")).toBeDefined();
    fireEvent.click(within(laptop).getByRole("link", { name: "Storage" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Storage on laptop" })).toBeDefined();
    expect(router.state.location.pathname).toBe(`/machines/${OTHER}/storage`);
    expect(screen.getByText("laptop runs an older Foundry. Update it to see its storage.")).toBeDefined();
  });

  it("takes each machine's status and the acting machine from the daemon's frames, over what the online set and priority would give", async () => {
    mockActions();
    const fleet = settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "100.64.0.2", key: "" }], priority: [ME, OTHER] });
    await open("/machines", { type: "state", protocol: 1, records: [sample(ME, 1), sample(OTHER, 1)], settings: fleet, online: [ME, OTHER], status: { [ME]: "online", [OTHER]: "unknown" }, acting: OTHER });

    const here = await screen.findByRole("article", { name: "studio" });
    const away = screen.getByRole("article", { name: "laptop" });
    expect(within(away).getByText("unknown")).toBeDefined();
    expect(within(away).getByText("Coordinator")).toBeDefined();
    expect(within(here).queryByText("Coordinator")).toBeNull();

    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "settings", protocol: 1, settings: { ...fleet, seq: fleet.seq + 1 }, acting: ME })));
    await waitFor(() => expect(within(here).getByText("Coordinator")).toBeDefined());
    expect(within(away).queryByText("Coordinator")).toBeNull();
  });

  it("marks the Settings link in the top bar when a machine has a release waiting", async () => {
    mockActions();
    const waiting = sample(ME, 2) as AnyRecord & { kind: "machine_sample" };
    await open("/", { ...live, records: [{ ...waiting, body: { ...waiting.body, version: "0.9.0", update_ready: "v0.9.1" } }, ...live.records.slice(1)] });
    const link = await within(screen.getByRole("banner")).findByRole("link", { name: "Settings, release waiting" });
    expect(link.getAttribute("href")).toBe("/settings/machines");
    expect(document.querySelector("main")!.contains(link)).toBe(false);
    expect(screen.queryByRole("link", { name: /Release waiting/ })).toBeNull();
  });

  it("starts a task from a machine's card in the New task dialog, with no button on the head for it", async () => {
    const { calls } = daemonActions({ "/api/placements/preview": () => json(200, { pick: OTHER, room: { [OTHER]: { kind: "pick" }, [ME]: { kind: "room" } }, reasons: [] } satisfies PlacementPreview) }, json(202, { request: "r1", reasons: [] }));
    const fleet = settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "100.64.0.2", key: "" }] });
    await open("/machines", { type: "state", protocol: 1, records: [sample(ME, 1), sample(OTHER, 1, { load: 0.1 })], settings: fleet, online: [ME, OTHER] });

    const head = await screen.findByRole("region", { name: "Next task" });
    expect(head.textContent).toMatch(/laptop takes the next task/);
    expect(screen.queryByRole("button", { name: "New task, Foundry chooses the machine" })).toBeNull();
    fireEvent.click(await screen.findByRole("button", { name: "New task here on laptop" }));
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    fireEvent.change(within(dialog).getByLabelText("What should Claude work on?"), { target: { value: "Add search." } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toMatchObject({ name: "add search", machine: OTHER });
  });

  it("opens New task from Settings' Add schedule set to repeat every day at 09:00, and again from a day on The week set to that day each week", async () => {
    const schedule = { id: "s1", name: "nightly-deps", project: "p1", machine: null, model: "opus", prompt: "Bump the deps", when: { every: "weekday", hour: 9, minute: 0 }, zone: "Australia/Brisbane", paused: false, armed: 0, fired: null, next: null };
    daemonActions({ "GET /api/schedules": () => json(200, { schedules: [schedule] }) });
    await open("/settings/schedules", live);

    fireEvent.click(await screen.findByRole("button", { name: "Add schedule" }));
    const daily = await screen.findByRole("dialog", { name: "New task" });
    expect(Array.from((within(daily).getByLabelText("Repeat") as HTMLSelectElement).selectedOptions).map((o) => o.textContent)).toEqual(["Every day"]);
    expect((within(daily).getByLabelText("Time") as HTMLInputElement).value).toBe("09:00");
    expect(within(daily).queryByLabelText("Day")).toBeNull();
    fireEvent.keyDown(daily, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New task" })).toBeNull());

    fireEvent.click(await screen.findByRole("button", { name: "The week" }));
    fireEvent.click(await screen.findByRole("button", { name: "Add a schedule on Wednesday" }), { detail: 0 });
    const weekly = await screen.findByRole("dialog", { name: "New task" });
    expect(Array.from((within(weekly).getByLabelText("Repeat") as HTMLSelectElement).selectedOptions).map((o) => o.textContent)).toEqual(["Every week"]);
    expect((within(weekly).getByLabelText("Day") as HTMLSelectElement).value).toBe("wed");
    expect((within(weekly).getByLabelText("Time") as HTMLInputElement).value).toBe("09:00");
  });

  it("opens the top bar's New task on Don't repeat after an Add schedule dialog was closed, so it starts a task", async () => {
    daemonActions({ "GET /api/schedules": () => json(200, { schedules: [] }) });
    await open("/settings/schedules", live);

    fireEvent.click(await screen.findByRole("button", { name: "Add schedule" }));
    const daily = await screen.findByRole("dialog", { name: "New task" });
    expect(Array.from((within(daily).getByLabelText("Repeat") as HTMLSelectElement).selectedOptions).map((o) => o.textContent)).toEqual(["Every day"]);
    fireEvent.keyDown(daily, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New task" })).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "New task" }));
    const plain = await screen.findByRole("dialog", { name: "New task" });
    expect(Array.from((within(plain).getByLabelText("Repeat") as HTMLSelectElement).selectedOptions).map((o) => o.textContent)).toEqual(["Don't repeat"]);
    expect(within(plain).queryByLabelText("Time")).toBeNull();
    expect(within(plain).getByRole("button", { name: "Start" })).toBeDefined();
  });

  it("opens New task with a phone's share at /?share=<id>: its text as the task and its files attached, then drops it from the address", async () => {
    const calls = mockActions(
      json(200, {
        title: "",
        text: "The header overlaps the cart",
        url: "",
        files: [
          { name: "one.png", type: "image/png", size: 3 },
          { name: "two.png", type: "image/png", size: 3 },
        ],
      }),
      new Response("png", { headers: { "content-type": "image/png" } }),
      new Response("png", { headers: { "content-type": "image/png" } }),
    );
    const fresh = await open("/?share=5f0c", live);

    const dialog = await screen.findByRole("dialog", { name: "New task" });
    expect((within(dialog).getByLabelText("What should Claude work on?") as HTMLTextAreaElement).value).toBe("The header overlaps the cart");
    const chips = within(dialog).getByRole("list", { name: "Attached files" });
    expect(chips.textContent).toContain("one.png");
    expect(chips.textContent).toContain("two.png");
    expect(within(dialog).queryByText("That share is gone. Shares are kept for a day.")).toBeNull();
    expect(calls.map((c) => c.url)).toEqual(["/api/shares/5f0c", "/api/shares/5f0c/files/0", "/api/shares/5f0c/files/1"]);
    await waitFor(() => expect(fresh.state.location.searchStr).toBe(""));
    expect(fresh.state.location.pathname).toBe("/");
    expect(fresh.history.length).toBe(1);
  });

  it("keeps the rest of the address's search when it drops a loaded share", async () => {
    mockActions(json(200, { title: "", text: "The header overlaps the cart", url: "", files: [] }));
    const fresh = await open("/?machine=m1&share=5f0c", live);

    await screen.findByRole("dialog", { name: "New task" });
    await waitFor(() => expect(fresh.state.location.searchStr).toBe("?machine=m1"));
    expect(fresh.state.location.pathname).toBe("/");
  });

  it("puts a phone's share into New task when it arrives after New task was opened by hand", async () => {
    let answer: (response: Response) => void = () => {};
    mockActions(
      new Promise<Response>((resolve) => (answer = resolve)),
      new Response("png", { headers: { "content-type": "image/png" } }),
    );
    const fresh = await open("/?share=5f0c", live);
    fireEvent.click(screen.getAllByRole("button", { name: "New task" })[0]);
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    expect((within(dialog).getByLabelText("What should Claude work on?") as HTMLTextAreaElement).value).toBe("");

    answer(json(200, { title: "", text: "The header overlaps the cart", url: "", files: [{ name: "one.png", type: "image/png", size: 3 }] }));
    await waitFor(() => expect((within(screen.getByRole("dialog", { name: "New task" })).getByLabelText("What should Claude work on?") as HTMLTextAreaElement).value).toBe("The header overlaps the cart"));
    expect(within(screen.getByRole("dialog", { name: "New task" })).getByRole("list", { name: "Attached files" }).textContent).toContain("one.png");
    await waitFor(() => expect(fresh.state.location.searchStr).toBe(""));
  });

  it("opens the share the address names when it moves to another share before the first one is read", async () => {
    let first: (response: Response) => void = () => {};
    const calls = mockActions(
      new Promise<Response>((resolve) => (first = resolve)),
      json(200, { title: "", text: "The second share", url: "", files: [] }),
    );
    const fresh = await open("/?share=a", live);
    await waitFor(() => expect(calls.map((c) => c.url)).toEqual(["/api/shares/a"]));
    await act(() => fresh.navigate({ to: "/", search: { share: "b" } } as never));
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    await waitFor(() => expect((within(dialog).getByLabelText("What should Claude work on?") as HTMLTextAreaElement).value).toBe("The second share"));

    await act(async () => first(json(200, { title: "", text: "The first share", url: "", files: [] })));
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect((within(screen.getByRole("dialog", { name: "New task" })).getByLabelText("What should Claude work on?") as HTMLTextAreaElement).value).toBe("The second share");
    expect(calls.map((c) => c.url)).toEqual(["/api/shares/a", "/api/shares/b"]);
    expect(fresh.state.location.searchStr).toBe("");
  });

  it("opens New task saying the share could not be read, and keeps it in the address to try again, when the daemon cannot read it", async () => {
    mockActions(json(500, { error: "the share could not be read" }));
    const fresh = await open("/?share=5f0c", live);

    const dialog = await screen.findByRole("dialog", { name: "New task" });
    expect(within(dialog).getByText("That share could not be read. Reload to try again.")).toBeDefined();
    expect(within(dialog).queryByText("That share is gone. Shares are kept for a day.")).toBeNull();
    await act(() => new Promise((resolve) => setTimeout(resolve, 100)));
    expect(fresh.state.location.searchStr).toBe("?share=5f0c");
  });

  it("opens New task empty, saying the share is gone, at /?share=<id> of a share that is not kept", async () => {
    mockActions(json(404, { error: "that share is gone: shares are kept for 24 hours" }));
    const fresh = await open("/?share=old", live);

    const dialog = await screen.findByRole("dialog", { name: "New task" });
    expect(within(dialog).getByText("That share is gone. Shares are kept for a day.")).toBeDefined();
    expect((within(dialog).getByLabelText("What should Claude work on?") as HTMLTextAreaElement).value).toBe("");
    expect(within(dialog).queryByRole("list", { name: "Attached files" })).toBeNull();
    await waitFor(() => expect(fresh.state.location.searchStr).toBe(""));

    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New task" })).toBeNull());
    fireEvent.click(screen.getAllByRole("button", { name: "New task" })[0]);
    const again = await screen.findByRole("dialog", { name: "New task" });
    expect(within(again).queryByText("That share is gone. Shares are kept for a day.")).toBeNull();
  });

  it("starts a task from this machine's card in the New task dialog with no machine named, on the first project", async () => {
    const calls = mockActions(json(201, { id: "w1" }), json(201, { id: "s1" }));
    const fleet = settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "100.64.0.2", key: "" }] });
    await open("/machines", { type: "state", protocol: 1, records: [sample(ME, 1), sample(OTHER, 1, { load: 0.1 })], settings: fleet, online: [ME, OTHER] });

    fireEvent.click(await screen.findByRole("button", { name: "New task here on studio" }));
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    fireEvent.change(within(dialog).getByLabelText("What should Claude work on?"), { target: { value: "Add search." } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls.length).toBeGreaterThan(0));
    expect(calls[0].body).toEqual({ project: fleet.projects[0].id, base: "", name: "add search" });
  });

  const heldStatus = (generation: number) => ({
    project: "p1",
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

  it("keeps the board working after a factory_status or a message it does not know", async () => {
    mockActions();
    await open("/", live);
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: heldStatus(2) })));
    act(() => events.deliver(JSON.stringify({ type: "something_new", protocol: 6 })));
    expect(await screen.findByRole("region", { name: "Need you" })).toBeDefined();
  });

  it("leaves a live factory run's stuck session out of the tab's title and raises no alert for it", async () => {
    const shown: string[] = [];
    vi.stubGlobal(
      "Notification",
      class {
        static permission = "granted";
        onclick: (() => void) | null = null;
        close() {}
        constructor(readonly title: string) {
          shown.push(title);
        }
      },
    );
    localStorage.setItem("foundry.alerts", "on");
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    mockActions();
    await open("/", live);
    const run = { run: "original-solutions__foundry__162__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: ["w1"], sessions: ["s1"] };
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [run] } })));
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "stuck", { model: "sonnet", version: 2 }) })));
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    await waitFor(() => expect(document.title).toBe("Foundry"));
    expect(shown).toEqual([]);
    vi.restoreAllMocks();
  });

  it("raises no alert for a live factory run's stuck session when the daemon resends the fleet", async () => {
    const shown: string[] = [];
    vi.stubGlobal(
      "Notification",
      class {
        static permission = "granted";
        onclick: (() => void) | null = null;
        close() {}
        constructor(readonly title: string) {
          shown.push(title);
        }
      },
    );
    localStorage.setItem("foundry.alerts", "on");
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    mockActions();
    const factoryOn = { ...live, settings: settings({ project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } }) };
    await open("/", factoryOn);
    const run = { run: "original-solutions__foundry__162__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: ["w1"], sessions: ["s1"] };
    const status = JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [run] } });
    const stuck = session(ME, "s1", "w1", "t1", "stuck", { model: "sonnet", version: 2 });
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(status));
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: stuck })));
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    act(() => events.deliver(JSON.stringify({ ...factoryOn, records: [...factoryOn.records.filter((r) => !(r.kind === "session" && r.body.id === "s1")), stuck] })));
    act(() => events.deliver(status));
    expect(shown).toEqual([]);
    vi.restoreAllMocks();
  });

  it("says a live factory run's stuck session is quiet in its terminal's tab too", async () => {
    mockActions();
    await open("/terminals/t1", live);
    const run = { run: "original-solutions__foundry__162__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: ["w1"], sessions: ["s1"] };
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [run] } })));
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "stuck", { model: "sonnet", version: 2 }) })));
    const strip = await screen.findByRole("tablist", { name: "Terminals in fix login" });
    await waitFor(() => expect(within(strip).getByRole("tab", { selected: true }).getAttribute("title")).toBe("fix login / sonnet: Quiet 10+ min"));
  });

  it("names a workspace on a commit by its commit in the terminal's header", async () => {
    mockActions();
    await open("/terminals/t1", { ...live, records: [sample(ME, 1), onCommit(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "working", { model: "sonnet" })] });
    expect(await screen.findByTitle("fedcba9 · demo")).toBeDefined();
  });

  it("says in the while-you-were-away card that a live factory run's stuck session is quiet", async () => {
    localStorage.setItem("foundry.away", JSON.stringify({ at: Date.now() - 5 * 60_000, versions: { s1: 1 } }));
    mockActions();
    await open("/", live);
    const run = { run: "original-solutions__foundry__162__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: ["w1"], sessions: ["s1"] };
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [run] } })));
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "stuck", { model: "sonnet", version: 2 }) })));
    const card = await screen.findByRole("complementary", { name: "While you were away" });
    expect(within(card).getByRole("button", { name: "Open sonnet in fix login: Quiet 10+ min" })).toBeDefined();
  });

  describe("unattended work", () => {
    const merged: Digest = {
      from: 0,
      needs_you: [],
      wedged_runs: [],
      wedged_slots: [],
      ready: [],
      merged: [{ project: "p1", project_name: "demo", run: "original-solutions__foundry__7__1", issue: 7, title: "Fix the login", issue_url: "https://github.com/original-solutions/foundry/issues/7", pr_url: "https://github.com/original-solutions/foundry/pull/8" }],
      merged_by_factory: [],
      held: [],
      ended: [],
      scheduled: [],
    };

    async function comeBack(away: boolean, found = merged) {
      localStorage.setItem(NOTIFY_KEY, JSON.stringify({ cards: true, desktop: false, away }));
      localStorage.setItem(AWAY_KEY, JSON.stringify({ at: Date.now() - 2 * AWAY_MS, versions: { s1: 1 } }));
      const digest = vi.fn(() => json(200, found));
      daemonActions({ "/api/digest": digest });
      await open("/", live);
      return digest;
    }

    it("shows the Fleet section on coming back with the catch-up on", async () => {
      const digest = await comeBack(true);
      const fleet = await screen.findByRole("region", { name: "Fleet" });
      expect(within(fleet).getByRole("link", { name: /Fix the login/ })).toBeDefined();
      expect(digest).toHaveBeenCalledTimes(1);
    });

    it("lists what the daemon says moved once it is heard again, though the digest was empty before that", async () => {
      const digest = await comeBack(true, { ...merged, merged: [] });
      await waitFor(() => expect(digest).toHaveBeenCalledTimes(1));
      await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
      const moved = session(ME, "s1", "w1", "t1", "stuck", { model: "sonnet", version: 2 });
      act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ ...live, records: live.records.map((record) => (record.kind === "session" ? moved : record)) })));
      const card = await screen.findByRole("complementary", { name: "While you were away" });
      expect(within(card).getByRole("button", { name: "Open sonnet in fix login: Stuck" })).toBeDefined();
    });

    it("never shows the Fleet section, nor reads the digest, with the catch-up off", async () => {
      const digest = await comeBack(false);
      await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
      act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "idle", { model: "sonnet", version: 2 }) })));
      await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
      expect(digest).not.toHaveBeenCalled();
      expect(screen.queryByRole("region", { name: "Fleet" })).toBeNull();
      expect(screen.queryByRole("complementary", { name: "While you were away" })).toBeNull();
    });
  });

  it("gives the Projects dialog each project's factory settings from the events socket, and follows a later settings message", async () => {
    mockActions();
    await open("/", {
      type: "state",
      protocol: 1,
      records: [sample(ME, 1)],
      settings: settings({ project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } }),
    });
    fireEvent.click(screen.getByRole("button", { name: "Projects" }));
    const dialog = await screen.findByRole("dialog", { name: "Projects" });
    expect((within(dialog).getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(true);
    expect((within(dialog).getByLabelText("GitHub logins for demo") as HTMLInputElement).value).toBe("bot");

    const events = sockets("/api/events").at(-1)!;
    act(() =>
      events.deliver(
        JSON.stringify({ type: "settings", protocol: 1, settings: settings({ seq: 2, project_factory: { p1: { on: true, logins: ["ops"], login: "ops", paused: true, priority: "normal" } } }) }),
      ),
    );
    await waitFor(() => expect((within(dialog).getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(false));
    expect((within(dialog).getByLabelText("GitHub logins for demo") as HTMLInputElement).value).toBe("ops");
  });

  it("offers no factory controls from the fleet this browser remembers, only once the daemon's own settings arrive", async () => {
    mockActions();
    const remembered = settings({ project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } });
    keep({ records: live.records, settings: remembered, synced: true, held: {}, capabilities: {} }, Date.now() - 180_000);
    const events = await before("/");
    fireEvent.click(screen.getByRole("button", { name: "New task" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "New task" })).getByRole("button", { name: "Projects" }));
    const dialog = await screen.findByRole("dialog", { name: "Projects" });
    expect(within(dialog).queryByRole("switch", { name: "Factory for demo" })).toBeNull();
    expect(within(dialog).queryByLabelText("Pause claims for demo")).toBeNull();

    act(() => events.open());
    act(() => events.deliver(JSON.stringify({ ...live, settings: settings({ seq: 2, project_factory: { p1: { on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } }) })));
    await waitFor(() => expect((within(dialog).getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(false));
  });

  it("starts a new shell from the palette and opens it", async () => {
    const calls = mockActions(json(201, { id: "t9" }));
    const router = await open("/", live);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "new shell" } });
    fireEvent.click(within(dialog).getByRole("option", { name: /new shell in fix login/i }));

    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
    expect(calls).toEqual([{ url: "/api/workspaces/w1/shells", method: "POST", body: undefined }]);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  describe("gives the keyboard back to what opened a dialog when it closes", () => {
    const settled = () => act(() => new Promise((resolve) => setTimeout(resolve, 0)));

    it("from New task, on Esc", async () => {
      mockActions();
      await open("/", live);
      const opener = screen.getByRole("button", { name: "New task" });
      opener.focus();
      fireEvent.click(opener);
      const dialog = await screen.findByRole("dialog", { name: "New task" });
      fireEvent.keyDown(within(dialog).getByLabelText("What should Claude work on?"), { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      await settled();
      expect(document.activeElement).toBe(opener);
    });

    it("but not from New task once a task has started, whose session takes it", async () => {
      mockActions(json(201, { id: "w9" }), json(201, { id: "s9" }));
      await open("/", live);
      const opener = screen.getByRole("button", { name: "New task" });
      opener.focus();
      fireEvent.click(opener);
      const dialog = await screen.findByRole("dialog", { name: "New task" });
      fireEvent.change(within(dialog).getByLabelText("What should Claude work on?"), { target: { value: "Add search." } });
      fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      await settled();
      expect(document.activeElement).not.toBe(opener);
    });

    it("from the jump palette, on Esc", async () => {
      await open("/", live);
      const opener = screen.getByRole("button", { name: "Jump to" });
      opener.focus();
      fireEvent.click(opener);
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      fireEvent.keyDown(within(dialog).getByRole("combobox"), { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      await settled();
      expect(document.activeElement).toBe(opener);
    });

    it("but not from the jump palette after a pick, which takes it to what was picked", async () => {
      const router = await open("/terminals/t1", live);
      const before = screen.getByRole("button", { name: "New task" });
      before.focus();
      fireEvent.keyDown(window, { key: "k", metaKey: true });
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "login shell" } });
      fireEvent.keyDown(within(dialog).getByRole("combobox", { name: "Jump to" }), { key: "Enter" });
      await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
      await settled();
      expect(before.isConnected).toBe(true);
      expect(document.activeElement).not.toBe(before);
    });

    it("from a workspace's changes, on Esc", async () => {
      mockFetch(json(200, { base: "main", commits: [], files: [] }));
      await open("/terminals/t1", live);
      const opener = within(screen.getByLabelText("Open terminal")).getByRole("button", { name: /^Changes/ });
      opener.focus();
      fireEvent.click(opener);
      const dialog = await screen.findByRole("dialog", { name: "Changes in fix login" });
      fireEvent.keyDown(dialog, { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      await settled();
      expect(document.activeElement).toBe(opener);
    });
  });

  it("lands in the new workspace's session once it starts, with its setup shell as a tab beside it", async () => {
    const calls = mockActions(json(201, { id: "w9" }), json(201, { id: "s9" }));
    const router = await open("/", live);

    fireEvent.click(screen.getByRole("button", { name: "New task" }));
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    fireEvent.change(within(dialog).getByLabelText("What should Claude work on?"), { target: { value: "Add search." } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(router.state.location.pathname).toBe("/");

    const events = sockets("/api/events").at(-1)!;
    const arrive = (record: ReturnType<typeof workspace>) => act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record })));
    arrive(workspace(ME, "w9", "add search", { setup: "t8" }));
    arrive(terminal(ME, "t8", "w9", "running"));
    arrive(terminal(ME, "t9", "w9", "running"));
    arrive(session(ME, "s9", "w9", "t9", "starting"));

    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([expect.stringMatching(/^opus/), expect.stringMatching(/^setup/)]);
    expect(screen.getAllByRole("tab")[0].getAttribute("aria-selected")).toBe("true");
  });

  it("holds one task box and one Start on the first-run page, the launchpad's own", async () => {
    mockActions();
    await open("/", { type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() });
    const main = within(document.querySelector("main")!);
    expect(main.getAllByLabelText("What should Claude work on?")).toHaveLength(1);
    expect(main.getByLabelText("What should Claude work on?").id).toBe("launch-task");
    expect(main.queryByRole("textbox", { name: "New task" })).toBeNull();
    expect(main.getAllByRole("button", { name: "Start" })).toHaveLength(1);
  });

  it("opens a fleet with no workspaces on what Claude should work on, and starting a task lands in its session", async () => {
    const calls = mockActions(json(201, { id: "w9" }), json(201, { id: "s9" }));
    const router = await open("/", { type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() });

    expect(screen.queryByText(/0 workspaces/)).toBeNull();
    fireEvent.change(screen.getByLabelText("What should Claude work on?"), { target: { value: "Add search to the board." } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toEqual({ project: "p1", base: "", name: "add search to the board" });

    const events = sockets("/api/events").at(-1)!;
    const arrive = (record: ReturnType<typeof workspace>) => act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record })));
    arrive(workspace(ME, "w9", "add search to the board"));
    arrive(terminal(ME, "t9", "w9", "running"));
    arrive(session(ME, "s9", "w9", "t9", "working"));

    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
  });

  async function startFromFirstRun(router: Awaited<ReturnType<typeof open>>, calls: Call[]) {
    const box = screen.getByLabelText("What should Claude work on?");
    expect(box.id).toBe("launch-task");
    fireEvent.change(box, { target: { value: "Add search." } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toHaveLength(2));

    const events = sockets("/api/events").at(-1)!;
    const arrive = (record: ReturnType<typeof workspace>) => act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record })));
    arrive(workspace(ME, "w9", "add search"));
    arrive(terminal(ME, "t9", "w9", "running"));
    arrive(session(ME, "s9", "w9", "t9", "working"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
  }

  const noSetup = "workspace w9 was made, but its setup could not be started: no holder";
  const firstRun: UiMessage & { type: "state" } = { type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() };

  it("keeps the daemon's warning on screen after a task from the first-run page lands in its session, until it is dismissed", async () => {
    const calls = mockActions(json(201, { id: "w9", error: noSetup }), json(201, { id: "s9" }));
    const router = await open("/", firstRun);

    await startFromFirstRun(router, calls);

    const alert = screen.getByRole("alert", { name: "Task warning" });
    expect(alert.textContent).toContain("its setup could not be started");
    fireEvent.click(within(alert).getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("alert", { name: "Task warning" })).toBeNull();
  });

  it("shows no task warning when the create has none", async () => {
    const calls = mockActions(json(201, { id: "w9" }), json(201, { id: "s9" }));
    const router = await open("/", firstRun);

    await startFromFirstRun(router, calls);

    expect(screen.queryByRole("alert", { name: "Task warning" })).toBeNull();
  });

  it("shows the daemon's warning as text", async () => {
    const said = "<b>machine</b> is over its limits";
    const calls = mockActions(json(201, { id: "w9", warning: said }), json(201, { id: "s9" }));
    const router = await open("/", firstRun);

    await startFromFirstRun(router, calls);
    const alert = screen.getByRole("alert", { name: "Task warning" });
    expect(alert.textContent).toContain(said);
    expect(alert.querySelector("b")).toBeNull();

    await act(() => router.navigate({ to: "/" }));
    expect(screen.getByRole("alert", { name: "Task warning" })).toBeDefined();
  });

  describe("with no workspace on any machine", () => {
    const openPr = { run: "original-solutions__foundry__175__1", title: "feat: the clock", step: "pr-open", machine: ME, gate_retries_used: 0, minutes_used: 12, workspaces: [], sessions: [], holds_slot: false, holds_gate: false, relaunching: false, pr_url: "https://github.com/original-solutions/foundry/pull/180" };
    const vimsRun = { run: "original-solutions__foundry__176__1", title: "feat: the bell", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 3, workspaces: [], sessions: [], holds_slot: true, holds_gate: false, relaunching: false, host: { kind: "vims", workspace: "fac-176-1", unreachable: false, power: "running" } };
    const statusWith = (runs: object[]) => JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs } });

    it("shows the board, not the first-run page, while a run waits for its pull request to merge", async () => {
      await open("/", firstRun);
      act(() => sockets("/api/events").at(-1)!.deliver(statusWith([openPr])));

      const lane = await screen.findByRole("region", { name: "Ready for merge" });
      expect(within(lane).getByRole("article", { name: "feat: the clock" })).toBeDefined();
      expect(screen.queryByRole("heading", { name: "What should Claude work on?" })).toBeNull();
    });

    it("shows the board while a run on Vims is live", async () => {
      await open("/", firstRun);
      act(() => sockets("/api/events").at(-1)!.deliver(statusWith([vimsRun])));

      expect(await screen.findByRole("article", { name: "feat: the bell" })).toBeDefined();
      expect(screen.queryByRole("heading", { name: "What should Claude work on?" })).toBeNull();
    });

    it("shows the board, not the first-run page, while a local run has no workspace yet", async () => {
      await open("/", firstRun);
      expect(await screen.findByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
      act(() => sockets("/api/events").at(-1)!.deliver(statusWith([{ ...openPr, run: "original-solutions__foundry__177__1", title: "feat: the lamp", step: "building", pr_url: undefined, holds_slot: true }])));

      await waitFor(() => expect(screen.queryByRole("heading", { name: "What should Claude work on?" })).toBeNull());
    });

    it("shows the first-run page when no project has a run", async () => {
      await open("/", firstRun);
      act(() => sockets("/api/events").at(-1)!.deliver(statusWith([])));

      expect(await screen.findByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
    });

    it("shows the board, not the first-run page, when the only runs are held up", async () => {
      await open("/", firstRun);
      const held = { run: "original-solutions__foundry__178__1", kind: "stuck", reason: "gate red", workspaces: [] };
      expect(await screen.findByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
      act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [], held_up: [held] } })));

      expect(await screen.findByRole("region", { name: "Need you" })).toBeDefined();
      expect(screen.queryByRole("heading", { name: "What should Claude work on?" })).toBeNull();
    });
  });

  it("shows no first-run page before the daemon's state arrives", async () => {
    const fresh = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ["/"] }) });
    await fresh.load();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <RouterProvider router={fresh} />
      </QueryClientProvider>,
    );
    expect(screen.queryByLabelText("What should Claude work on?")).toBeNull();
    expect(screen.queryByText(/0 workspaces/)).toBeNull();
  });

  it("goes to every view from the palette, saying which one you are on, and a view has a URL of its own", async () => {
    const router = await open("/", live);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    let palette = await screen.findByRole("dialog", { name: "Jump to" });
    const views = within(palette).getByRole("navigation", { name: "Views" });
    expect(within(views).getAllByRole("button").map((b) => b.textContent)).toEqual(["Flow", "Machines", "Director", "Settings"]);
    expect(within(views).getByRole("button", { name: "Flow" }).getAttribute("aria-current")).toBe("page");
    const lacks = (el: Element, look: string) => look.split(" ").filter((c) => !el.classList.contains(c));
    expect(lacks(within(views).getByRole("button", { name: "Flow" }), viewLook.on)).toEqual([]);
    expect(lacks(within(views).getByRole("button", { name: "Machines" }), viewLook.off)).toEqual([]);

    fireEvent.change(within(palette).getByRole("combobox"), { target: { value: "memory disk" } });
    expect(within(within(palette).getByRole("listbox")).getAllByRole("option")[0].textContent).toMatch(/^Machines/);
    fireEvent.keyDown(within(palette).getByRole("combobox", { name: "Jump to" }), { key: "Enter" });
    await waitFor(() => expect(router.state.location.pathname).toBe("/machines"));
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    palette = await screen.findByRole("dialog", { name: "Jump to" });
    expect(within(within(palette).getByRole("navigation", { name: "Views" })).getByRole("button", { name: "Machines" }).getAttribute("aria-current")).toBe("page");
    expect(within(within(palette).getByRole("navigation", { name: "Views" })).getByRole("button", { name: "Flow" }).getAttribute("aria-current")).toBeNull();
    fireEvent.click(within(palette).getByRole("button", { name: "Settings" }));
    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/settings/));
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    palette = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(palette).getByRole("combobox"), { target: { value: "board" } });
    fireEvent.keyDown(within(palette).getByRole("combobox", { name: "Jump to" }), { key: "Enter" });
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(await screen.findByRole("region", { name: "Need you" })).toBeDefined();
  });

  describe("Settings", () => {
    const fleetFactory = { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" }, projects: [] };
    const pathname = (r: Awaited<ReturnType<typeof open>>) => r.state.location.pathname;

    it("shows Factory at /settings and for a category it does not know, in a nav with each entry's values", async () => {
      daemonActions(factoryIs(fleetFactory));
      await open("/settings", live);
      const nav = await screen.findByRole("navigation", { name: "Settings" });
      expect(within(nav).queryByRole("link", { name: "← Board" })).toBeNull();
      expect(await screen.findByRole("spinbutton", { name: "Runs at once" })).toBeDefined();
      expect(screen.getByRole("heading", { name: "Factory" })).toBeDefined();
      expect(await within(nav).findByText(/3 runs/)).toBeDefined();
      expect(within(nav).getByRole("link", { name: /^Factory/ }).getAttribute("aria-current")).toBe("page");
      expect(within(nav).getByRole("link", { name: /^Projects/ }).textContent).toBe("Projects1 project");
      expect(within(nav).getByRole("link", { name: /^This browser/ }).textContent).toContain("notifications · system · keys");
      expect(within(nav).getByRole("link", { name: /^Machines/ }).textContent).toContain("1 machine");

      document.body.innerHTML = "";
      await open("/settings/nonsense", live);
      expect(await screen.findByRole("spinbutton", { name: "Runs at once" })).toBeDefined();
    });

    it("scrolls the open category into sight in the menu, as a short window cuts the last ones off", async () => {
      daemonActions(factoryIs(fleetFactory));
      const scrolled: Element[] = [];
      Element.prototype.scrollIntoView = function (this: Element) {
        scrolled.push(this);
      };
      try {
        await open("/settings/browser", live);
        const nav = await screen.findByRole("navigation", { name: "Settings" });
        const last = within(nav).getByRole("link", { name: /^This browser/ });
        expect(last.getAttribute("aria-current")).toBe("page");
        await waitFor(() => expect(scrolled).toContain(last));
      } finally {
        delete (Element.prototype as Partial<Element>).scrollIntoView;
      }
    });

    it("counts the machines on Machines and badges the one that is offline, listing none of them", async () => {
      daemonActions(factoryIs(fleetFactory));
      await open("/settings/machines", {
        ...live,
        records: [sample(ME, 1), sample(OTHER, 1)],
        settings: settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "100.64.0.2", key: "" }] }),
        online: [ME],
      });
      const nav = await screen.findByRole("navigation", { name: "Settings" });
      expect((await within(nav).findByRole("link", { name: /^Machines/ })).textContent).toBe("Machines1 offline2 machines");
      expect(within(nav).queryByRole("link", { name: /laptop|studio/ })).toBeNull();
    });

    it("shows the Projects page, and the Machines page and a machine's page with their controls", async () => {
      daemonActions(factoryIs(fleetFactory));
      const r = await open("/settings/projects", { ...live, settings: settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }] }) });
      expect(await screen.findByRole("heading", { name: "Projects" })).toBeDefined();
      fireEvent.click(screen.getByRole("button", { name: "Edit demo" }));
      expect((await screen.findByRole("region", { name: "demo" })).id).toBe("project-p1");
      await r.navigate({ to: "/settings/$category", params: { category: "machines" } });
      expect(await screen.findByRole("heading", { name: "Machines" })).toBeDefined();
      expect(screen.getByRole("list", { name: "Coordinator order" })).toBeDefined();
      expect(screen.getByRole("region", { name: "Release" })).toBeDefined();
      await r.navigate({ to: "/settings/machines/$machine", params: { machine: ME } });
      expect(await screen.findByRole("region", { name: "studio" })).toBeDefined();
      expect(screen.getByRole("heading", { name: "On this machine" })).toBeDefined();
    });

    it("opens on Cmd+, from the board, but not from a text field or a terminal", async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
      daemonActions(factoryIs(fleetFactory));
      const r = await open("/", live);
      fireEvent.click(await screen.findByRole("button", { name: "New task" }));
      const dialog = await screen.findByRole("dialog", { name: "New task" });
      fireEvent.keyDown(within(dialog).getByLabelText("What should Claude work on?"), { key: ",", metaKey: true });
      const xterm = document.body.appendChild(document.createElement("div"));
      xterm.className = "xterm";
      fireEvent.keyDown(xterm.appendChild(document.createElement("textarea")), { key: ",", metaKey: true });
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(pathname(r)).toBe("/");
      fireEvent.keyDown(dialog, { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "New task" })).toBeNull());

      fireEvent.keyDown(document.body, { key: ",", metaKey: true });
      await waitFor(() => expect(pathname(r)).toBe("/settings"));
      xterm.remove();
      vi.restoreAllMocks();
    });

    it("opens from the palette's Settings, and each category from its own entry", async () => {
      daemonActions(factoryIs(fleetFactory));
      const r = await open("/", live);
      const pick = async (query: string, expected: RegExp) => {
        fireEvent.keyDown(window, { key: "k", metaKey: true });
        const palette = await screen.findByRole("dialog", { name: "Jump to" });
        fireEvent.change(within(palette).getByRole("combobox"), { target: { value: query } });
        expect(within(within(palette).getByRole("listbox")).getAllByRole("option")[0].textContent).toMatch(expected);
        fireEvent.keyDown(within(palette).getByRole("combobox", { name: "Jump to" }), { key: "Enter" });
      };
      await pick("settings", /^Settings/);
      await waitFor(() => expect(pathname(r)).toBe("/settings"));
      await pick("settings appearance", /^Settings: This browser/);
      await waitFor(() => expect(pathname(r)).toBe("/settings/browser"));
      await pick("settings when nobody is watching", /^Settings: When nobody is watching/);
      await waitFor(() => expect(pathname(r)).toBe("/settings/watching"));
      await pick("settings keyboard", /^Settings: This browser/);
      await waitFor(() => expect(pathname(r)).toBe("/settings/browser"));
      await pick("settings digest", /^Settings: When nobody is watching/);
      await waitFor(() => expect(pathname(r)).toBe("/settings/watching"));
      await pick("settings theme", /^Settings: This browser/);
      await waitFor(() => expect(pathname(r)).toBe("/settings/browser"));
      await pick("settings webhook", /^Settings: When nobody is watching/);
      await waitFor(() => expect(pathname(r)).toBe("/settings/watching"));
    });

    it("offers the Settings view in the palette's strip, saying when you are on it", async () => {
      daemonActions(factoryIs(fleetFactory));
      await open("/settings", live);
      fireEvent.keyDown(window, { key: "k", metaKey: true });
      const palette = await screen.findByRole("dialog", { name: "Jump to" });
      expect(within(within(palette).getByRole("navigation", { name: "Views" })).getByRole("button", { name: "Settings" }).getAttribute("aria-current")).toBe("page");
    });

    it("asks before leaving with an unsaved edit, and Cancel stays", async () => {
      daemonActions(factoryIs(fleetFactory));
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      const r = await open("/settings", live);
      fireEvent.change(await screen.findByRole("spinbutton", { name: "Runs at once" }), { target: { value: "4" } });
      expect(await screen.findByRole("region", { name: "Unsaved changes" })).toBeDefined();

      fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: /^Flow/ }));
      await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
      expect(pathname(r)).toBe("/settings");
      expect((screen.getByRole("spinbutton", { name: "Runs at once" }) as HTMLInputElement).value).toBe("4");

      confirm.mockReturnValue(true);
      fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: /^Flow/ }));
      await waitFor(() => expect(pathname(r)).toBe("/"));
      confirm.mockRestore();
    });

    it("leaves without asking when nothing is unsaved", async () => {
      daemonActions(factoryIs(fleetFactory));
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      const r = await open("/settings", live);
      await screen.findByRole("spinbutton", { name: "Runs at once" });
      fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: /^Flow/ }));
      await waitFor(() => expect(pathname(r)).toBe("/"));
      expect(confirm).not.toHaveBeenCalled();
      confirm.mockRestore();
    });

    it("shows Settings, not the launchpad, for a fleet with no workspaces", async () => {
      daemonActions(factoryIs(fleetFactory));
      await open("/settings", { type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() });
      expect(await screen.findByRole("spinbutton", { name: "Runs at once" })).toBeDefined();
      expect(screen.queryByText("What should Claude work on?")).toBeNull();
    });

    it("reads the overview again when the settings or a factory status arrive, so the page and the nav follow", async () => {
      const { answer } = daemonActions(factoryIs(fleetFactory));
      await open("/settings/factory", live);
      expect(((await screen.findByRole("spinbutton", { name: "Runs at once" })) as HTMLInputElement).value).toBe("3");
      const events = sockets("/api/events").at(-1)!;
      const nav = () => screen.getByRole("navigation", { name: "Settings" });

      answer("GET /api/factory", () => json(200, { ...fleetFactory, settings: { ...fleetFactory.settings, max_runs: 4 } }));
      act(() => events.deliver(JSON.stringify({ type: "settings", protocol: 1, settings: settings({ seq: 99 }) })));
      await waitFor(() => expect((screen.getByRole("spinbutton", { name: "Runs at once" }) as HTMLInputElement).value).toBe("4"));
      await waitFor(() => expect(nav().textContent).toContain("4 runs"));

      answer("GET /api/factory", () => json(200, { ...fleetFactory, settings: { ...fleetFactory.settings, max_runs: 6 } }));
      act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: heldStatus(2) })));
      await waitFor(() => expect((screen.getByRole("spinbutton", { name: "Runs at once" }) as HTMLInputElement).value).toBe("6"));
      await waitFor(() => expect(nav().textContent).toContain("6 runs"));
    });

    it("does not render the board at /settings, for a fleet that has workspaces", async () => {
      daemonActions(factoryIs(fleetFactory));
      await open("/settings", live);
      await screen.findByRole("spinbutton", { name: "Runs at once" });
      expect(screen.queryByRole("radiogroup", { name: "View" })).toBeNull();
      expect(screen.queryByRole("region", { name: "Need you" })).toBeNull();
    });

    it("flags the Factory nav entry with what its Status has left to do", async () => {
      const login: FactoryStatus = { project: "p1", pass: 3, holds: true, generation: 7, not_holding: null, idle: null, owner_ignored: false, ready: [], feedback_waiting: [], runs: [], held_up: [], gate_infra: [], finished: [], foreign: [], credential: { kind: "login", login: "tom" } };
      const factory = { ...fleetFactory, projects: [{ id: "p1", name: "demo", factory: { on: true, logins: ["tom"], login: "tom", paused: false, priority: "normal" as const }, writer: ME, status: login }] };
      daemonActions(factoryIs(factory));
      await open("/settings", live);
      const nav = await screen.findByRole("navigation", { name: "Settings" });
      await waitFor(() => expect(within(nav).getByRole("link", { name: /^Factory/ }).textContent).toContain("1 to do"));
      expect(within(nav).getByRole("link", { name: /^Factory/ }).querySelector("[title]")?.getAttribute("title")).not.toContain("to do");
    });

    it("shows the whole Factory summary in a title on the nav entry", async () => {
      daemonActions(factoryIs(fleetFactory));
      await open("/settings", live);
      const nav = await screen.findByRole("navigation", { name: "Settings" });
      const line = "opus · high · 3 runs · 2 gates";
      await waitFor(() => expect(within(nav).getByRole("link", { name: /^Factory/ }).querySelector("[title]")?.getAttribute("title")).toBe(line));
    });

    it("counts desktop alerts in the This browser summary only when the browser allows them", async () => {
      localStorage.setItem("foundry.notify", JSON.stringify({ cards: false, desktop: true, away: false }));
      daemonActions(factoryIs(fleetFactory));
      await open("/settings", live);
      const nav = await screen.findByRole("navigation", { name: "Settings" });
      expect(within(nav).getByRole("link", { name: /^This browser/ }).textContent).toContain("notifications off · system · keys");
    });

    it("shows the notification choices at /settings/browser, from Settings' own list", async () => {
      daemonActions(factoryIs(fleetFactory));
      const r = await open("/settings", live);
      fireEvent.click(await within(await screen.findByRole("navigation", { name: "Settings" })).findByRole("link", { name: /^This browser/ }));
      await waitFor(() => expect(pathname(r)).toBe("/settings/browser"));
      expect(await screen.findByRole("switch", { name: "Desktop alerts" })).toBeDefined();
      fireEvent.click(screen.getByRole("switch", { name: "Cards in the page" }));
      expect(JSON.parse(localStorage.getItem("foundry.notify")!).cards).toBe(false);
      fireEvent.click(screen.getByRole("switch", { name: "Catch-up when you come back" }));
      expect(within(screen.getByRole("navigation", { name: "Settings" })).getByRole("link", { name: /^This browser/ }).textContent).toContain("notifications off · system · keys");
    });

    it.each([
      ["/settings/notifications", "notifications", "Notifications"],
      ["/settings/appearance", "theme", "Theme"],
      ["/settings/keyboard", "keyboard", "Keyboard"],
      ["/settings/notifications#desktop", "desktop", "Notifications"],
      ["/settings/notifications#away", "away", "Notifications"],
      ["/settings/notifications#gone", "notifications", "Notifications"],
    ])("opens a bookmark to %s on This browser, at #%s", async (old, spot, title) => {
      daemonActions(factoryIs(fleetFactory));
      const r = await open(old, live);
      expect(await screen.findByRole("region", { name: "This browser" })).toBeDefined();
      expect([pathname(r), r.state.location.hash]).toEqual(["/settings/browser", spot]);
      expect(screen.queryByRole("heading", { name: "Factory" })).toBeNull();
      const landed = document.querySelector(`[data-land="${spot}"]`)!;
      expect(screen.getByRole("region", { name: title }).contains(landed)).toBe(true);
      await waitFor(() => expect(landed.contains(document.activeElement)).toBe(true));
    });

    it("opens the sheet on ? and Settings on ⌘, with a notification switch focused", async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
      daemonActions(factoryIs(fleetFactory));
      const r = await open("/settings/browser", live);
      const cards = await screen.findByRole("switch", { name: "Cards in the page" });
      cards.focus();
      fireEvent.keyDown(cards, { key: "?" });
      const sheet = await screen.findByRole("dialog", { name: "Keyboard" });
      fireEvent.keyDown(sheet, { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "Keyboard" })).toBeNull());
      fireEvent.keyDown(cards, { key: ",", metaKey: true });
      await waitFor(() => expect(pathname(r)).toBe("/settings"));
      vi.restoreAllMocks();
    });

    it("opens the sheet of every key from All shortcuts, as ? does", async () => {
      daemonActions(factoryIs(fleetFactory));
      await open("/settings/browser", live);
      fireEvent.click(await screen.findByRole("button", { name: "All shortcuts →" }));
      expect(await screen.findByRole("dialog", { name: "Keyboard" })).toBeDefined();
    });

    describe("director", () => {
      it("opens the Director page at /settings/director from its nav entry, which reads the saved values", async () => {
        daemonActions(factoryIs(fleetFactory));
        const r = await open("/settings", live);
        const nav = await screen.findByRole("navigation", { name: "Settings" });
        const links = within(nav).getAllByRole("link").map((l) => l.textContent ?? "");
        expect(links.findIndex((t) => t.startsWith("Director"))).toBe(links.findIndex((t) => t.startsWith("Skills")) + 1);
        const director = within(nav).getByRole("link", { name: /^Director/ });
        expect(director.textContent).toContain("running");
        fireEvent.click(director);
        await waitFor(() => expect(pathname(r)).toBe("/settings/director"));
        expect(await screen.findByRole("heading", { name: "Director" })).toBeDefined();
        expect(screen.getByRole("switch", { name: "Run the Director" })).toBeDefined();
      });

      it("opens the Director page from the palette", async () => {
        daemonActions(factoryIs(fleetFactory));
        const r = await open("/", live);
        fireEvent.keyDown(window, { key: "k", metaKey: true });
        const palette = await screen.findByRole("dialog", { name: "Jump to" });
        fireEvent.change(within(palette).getByRole("combobox"), { target: { value: "settings director" } });
        expect(within(within(palette).getByRole("listbox")).getAllByRole("option")[0].textContent).toMatch(/^Settings: Director/);
        fireEvent.keyDown(within(palette).getByRole("combobox", { name: "Jump to" }), { key: "Enter" });
        await waitFor(() => expect(pathname(r)).toBe("/settings/director"));
      });
    });

    describe("council", () => {
      it("opens the Council page at /settings/council from its nav entry, directly after Director, which counts its members, with the Review Gate's and its own gate's entries next", async () => {
        daemonActions(factoryIs(fleetFactory));
        const r = await open("/settings", { ...live, settings: settings({ council: { members: [{}, { model: "sonnet" }] } }) });
        const nav = await screen.findByRole("navigation", { name: "Settings" });
        const links = within(nav).getAllByRole("link").map((l) => l.textContent ?? "");
        expect(links.findIndex((t) => t.startsWith("Council"))).toBe(links.findIndex((t) => t.startsWith("Director")) + 1);
        const council = within(nav).getByRole("link", { name: /^Council(?! Review)/ });
        expect(council.textContent).toContain("2 voting members");
        const after = links.slice(links.findIndex((t) => t.startsWith("Council")) + 1);
        expect(after[0]).toMatch(/^Review Gate/);
        expect(after[1]).toMatch(/^Council Review GateOff · optional/);
        fireEvent.click(council);
        await waitFor(() => expect(pathname(r)).toBe("/settings/council"));
        expect(await screen.findByRole("heading", { name: "Council" })).toBeDefined();
        expect(screen.queryByRole("region", { name: "Review seats" })).toBeNull();
      });

      it("finds a seat's model from the jump palette with the value the fleet holds, and opens the Council Review Gate page at its row", async () => {
        daemonActions(factoryIs(fleetFactory));
        const router = await open("/", { ...live, settings: settings({ council: { intent: { model: "haiku" } } }) });
        fireEvent.keyDown(window, { key: "k", metaKey: true });
        const palette = await screen.findByRole("dialog", { name: "Jump to" });
        const input = within(palette).getByRole("combobox");
        fireEvent.change(input, { target: { value: "intent model" } });
        const found = within(within(palette).getByRole("listbox")).getAllByRole("option")[0];
        expect(found.textContent).toContain("Intent model");
        expect(found.textContent).toContain("Council Review Gate");
        expect(found.textContent).toContain("haiku");
        fireEvent.keyDown(input, { key: "Enter" });
        await waitFor(() => expect(router.state.location.hash).toBe("intent_model"));
        expect(router.state.location.pathname).toBe("/settings/council-gate");
      });
    });
  });

  it("does the app's actions from the palette: a new task, the next that needs you and the list of keys", async () => {
    const waiting: UiMessage & { type: "state" } = {
      ...live,
      records: [...live.records, workspace(ME, "w2", "tidy readme"), terminal(ME, "t3", "w2", "running"), session(ME, "s3", "w2", "t3", "waiting_for_you")],
    };
    const router = await open("/", waiting);
    const pick = async (query: string, expected: RegExp) => {
      fireEvent.keyDown(window, { key: "k", metaKey: true });
      const palette = await screen.findByRole("dialog", { name: "Jump to" });
      fireEvent.change(within(palette).getByRole("combobox"), { target: { value: query } });
      expect(within(within(palette).getByRole("listbox")).getAllByRole("option")[0].textContent).toMatch(expected);
      fireEvent.keyDown(within(palette).getByRole("combobox", { name: "Jump to" }), { key: "Enter" });
    };

    await pick("needs you next", /^Next that needs you.*1 needs you/);
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t3"));

    await pick("keyboard", /^Keyboard shortcuts.*\?/);
    expect(await screen.findByRole("dialog", { name: "Keyboard" })).toBeDefined();
    fireEvent.keyDown(screen.getByRole("dialog", { name: "Keyboard" }), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Keyboard" })).toBeNull());

    await pick("new task", /^New task/);
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    expect((within(dialog).getByLabelText("What should Claude work on?") as HTMLTextAreaElement).value).toBe("");
  });

  it("hands what was typed in the palette to New task", async () => {
    await open("/", live);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const palette = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(palette).getByRole("combobox");
    fireEvent.change(input, { target: { value: "zzz nothing" } });
    fireEvent.keyDown(input, { key: "Enter" });

    const dialog = await screen.findByRole("dialog", { name: "New task" });
    expect((within(dialog).getByLabelText("What should Claude work on?") as HTMLTextAreaElement).value).toBe("zzz nothing");
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();
  });

  const two: UiMessage & { type: "state" } = {
    ...live,
    records: [...live.records, workspace(ME, "w2", "add search"), terminal(ME, "t5", "w2", "running"), session(ME, "s5", "w2", "t5", "idle", { model: "opus" })],
  };

  it("tabs the open workspace's terminals with their states, swaps them for another workspace's, and a tab you go back to has not reconnected", async () => {
    const router = await open("/terminals/t1", two);
    const strip = screen.getByRole("tablist", { name: "Terminals in fix login" });
    const tabs = within(strip).getAllByRole("tab");
    expect(tabs.map((t) => t.textContent)).toEqual([expect.stringMatching(/^sonnet/), expect.stringMatching(/^shell/)]);
    expect(tabs[0].getAttribute("aria-selected")).toBe("true");

    fireEvent.click(tabs[1]);
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    await act(() => router.navigate({ to: "/terminals/$terminalId", params: { terminalId: "t5" } }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t5"));
    expect(within(screen.getByRole("tablist", { name: "Terminals in add search" })).getAllByRole("tab").map((t) => t.textContent)).toEqual([expect.stringMatching(/^opus/)]);

    await act(() => router.navigate({ to: "/terminals/$terminalId", params: { terminalId: "t1" } }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
    expect(sockets("/api/terminals/t1")).toHaveLength(1);
    expect(sockets("/api/terminals/t1")[0].live).toBe(true);
    expect(sockets("/api/terminals/t5")[0].live).toBe(true);
    expect(localStorage.getItem("foundry.tabs")).toBeNull();
    expect(within(screen.getByRole("tablist", { name: "Terminals in fix login" })).getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual(["New in fix login"]);
  });

  it("starts a new shell in the open workspace from the tabs' + and opens it", async () => {
    const calls = mockActions(json(201, { id: "t9" }));
    const router = await open("/terminals/t1", live);
    fireEvent.keyDown(within(screen.getByRole("tablist", { name: "Terminals in fix login" })).getByRole("button", { name: "New in fix login" }), { key: "Enter" });
    const menu = await screen.findByRole("menu");
    expect(within(menu).getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["New session…", "New shell"]);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "New shell" }));

    await waitFor(() => expect(calls).toEqual([{ url: "/api/workspaces/w1/shells", method: "POST", body: undefined }]));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
  });

  it.each([
    [
      "the tabs' +",
      async () => {
        fireEvent.keyDown(screen.getByRole("button", { name: "New in fix login" }), { key: "Enter" });
        fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "New session…" }));
      },
    ],
    [
      "the palette",
      async () => {
        fireEvent.keyDown(window, { key: "k", metaKey: true });
        const dialog = await screen.findByRole("dialog", { name: "Jump to" });
        fireEvent.click(within(dialog).getByRole("button", { name: "Actions for fix login / sonnet" }));
        fireEvent.click(within(dialog).getByRole("option", { name: "New session in fix login" }));
      },
    ],
  ])("starts a new session in the workspace from %s and lands in it once it starts", async (_, ask) => {
    const calls = mockActions(json(201, { id: "s9" }));
    const router = await open("/terminals/t1", live);
    await ask();

    const dialog = await screen.findByRole("dialog", { name: "New session" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));
    await waitFor(() => expect(calls).toEqual([{ url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "opus", effort: "high" } }]));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(router.state.location.pathname).toBe("/terminals/t1");

    const events = sockets("/api/events").at(-1)!;
    const arrive = (record: ReturnType<typeof terminal>) => act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record })));
    arrive(terminal(ME, "t9", "w1", "running"));
    arrive(session(ME, "s9", "w1", "t9", "starting"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
  });

  it("offers no + on another machine's workspace, which only that machine can start terminals in", async () => {
    await open("/terminals/t7", {
      ...live,
      records: [...live.records, sample(OTHER, 1), workspace(OTHER, "w7", "far away"), terminal(OTHER, "t7", "w7", "running"), terminal(OTHER, "t8", "w7", "running")],
      settings: settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] }),
    });
    expect(within(screen.getByRole("tablist", { name: "Terminals in far away" })).getAllByRole("tab")).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "New in far away" })).toBeNull();
  });

  it("lets a file be dropped on this machine's terminals only", async () => {
    const router = await open("/terminals/t7", {
      ...live,
      records: [...live.records, sample(OTHER, 1), workspace(OTHER, "w7", "far away"), terminal(OTHER, "t7", "w7", "running")],
    });
    const drag = { types: ["Files"], files: [], items: [{ kind: "file" }] };
    const pane = async (id: string) => within(await screen.findByTestId(`pane-${id}`)).getByTestId("terminal-pane");
    fireEvent.dragEnter(await pane("t7"), { dataTransfer: drag });
    expect(screen.getByText("Files go only to terminals on this machine")).toBeDefined();
    fireEvent.dragLeave(await pane("t7"), { dataTransfer: drag });

    await act(() => router.navigate({ to: "/terminals/$terminalId", params: { terminalId: "t1" } }));
    fireEvent.dragEnter(await pane("t1"), { dataTransfer: drag });
    expect(await screen.findByText(/^Drop to hand .* this file$/)).toBeDefined();
  });

  it("gives a relay session's pane on its owner no file drops and no next steps", async () => {
    await open("/terminals/s9", live);
    const relay: HostSession = {
      session: "s9",
      generation: 1,
      owner: ME,
      workspace: "w9",
      project: "p1",
      task: { kind: "manual" },
      state: "idle",
      offset: 0,
      prompts: 0,
      steps: { launch: 0, capture: 0, kill: 0, wake: 0 },
      keyboard: { holder: "person" },
      power: "running",
    };
    act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "host_records", protocol: 1, sessions: [relay], workspaces: [] })));
    const pane = within(await screen.findByTestId("pane-s9")).getByTestId("terminal-pane");

    fireEvent.dragEnter(pane, { dataTransfer: { types: ["Files"], files: [], items: [{ kind: "file" }] } });
    expect(screen.getByText("Files go only to terminals on this machine")).toBeDefined();
    expect(screen.queryByRole("group", { name: /^Next for/ })).toBeNull();
  });

  describe("a relay session's page and the wait before an absent terminal is left", () => {
    const relay: HostSession = {
      session: "s9",
      generation: 1,
      owner: ME,
      workspace: "w9",
      project: "p1",
      task: { kind: "manual" },
      state: "idle",
      offset: 0,
      prompts: 0,
      steps: { launch: 0, capture: 0, kill: 0, wake: 0 },
      keyboard: { holder: "person" },
      power: "running",
    };
    const withheld = { ...live, hosts_withheld: true };
    const sendHosts = (sessions: HostSession[]) =>
      act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "host_records", protocol: 1, sessions, workspaces: [] })));

    it("stays while the relay records hold the session", async () => {
      mockActions();
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        const router = await open("/terminals/s9", live);
        sendHosts([relay]);
        await act(() => vi.advanceTimersByTimeAsync(ABSENT_AFTER * 2));
        expect(router.state.location.pathname).toBe("/terminals/s9");
        expect(screen.getByTestId("pane-s9")).toBeDefined();
      } finally {
        vi.useRealTimers();
      }
    });

    it("stays while the daemon says the relay records are withheld, and after they arrive with the session", async () => {
      mockActions();
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        const router = await open("/terminals/s9", withheld);
        await act(() => vi.advanceTimersByTimeAsync(ABSENT_AFTER * 2));
        expect(router.state.location.pathname).toBe("/terminals/s9");
        sendHosts([relay]);
        await act(() => vi.advanceTimersByTimeAsync(ABSENT_AFTER * 2));
        expect(router.state.location.pathname).toBe("/terminals/s9");
        expect(screen.getByTestId("pane-s9")).toBeDefined();
      } finally {
        vi.useRealTimers();
      }
    });

    it("stays named and reconnects when the daemon withholds the relay records of an open page", async () => {
      mockActions();
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        await open("/terminals/s9", live);
        sendHosts([relay]);
        const keys = within(screen.getByTestId("pane-s9")).getByRole("toolbar", { name: /^Keys for/ });
        const label = keys.getAttribute("aria-label");
        act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify(withheld)));
        expect(within(screen.getByTestId("pane-s9")).getByRole("toolbar", { name: /^Keys for/ }).getAttribute("aria-label")).toBe(label);

        const before = sockets("/api/terminals/s9").length;
        act(() => sockets("/api/terminals/s9").at(-1)!.end(1006));
        await act(() => vi.advanceTimersByTimeAsync(new Backoff().next() + 1));
        expect(screen.queryByText(/no longer running/i)).toBeNull();
        expect(sockets("/api/terminals/s9")).toHaveLength(before + 1);
      } finally {
        vi.useRealTimers();
      }
    });

    it("leaves once the withheld relay records arrive without the session and the wait has passed", async () => {
      mockActions();
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        const router = await open("/terminals/s9", withheld);
        await act(() => vi.advanceTimersByTimeAsync(ABSENT_AFTER * 2));
        sendHosts([]);
        await act(() => vi.advanceTimersByTimeAsync(ABSENT_AFTER / 2));
        expect(router.state.location.pathname).toBe("/terminals/s9");
        await act(() => vi.advanceTimersByTimeAsync(ABSENT_AFTER));
        await waitFor(() => expect(router.state.location.pathname).not.toBe("/terminals/s9"));
      } finally {
        vi.useRealTimers();
      }
    });
  });

  it("offers Take over on a factory relay session's terminal header while its run is building", async () => {
    await open("/terminals/s9", live);
    const relay: HostSession = {
      session: "s9",
      generation: 1,
      owner: ME,
      workspace: "w9",
      project: "p1",
      task: { kind: "factory", run: "original-solutions__foundry__162__1" },
      state: "working",
      offset: 0,
      prompts: 1,
      steps: { launch: 1, capture: 0, kill: 0, wake: 0 },
      keyboard: { holder: "factory" },
      power: "running",
    };
    const events = sockets("/api/events").at(-1)!;
    const run = { run: "original-solutions__foundry__162__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: [], sessions: [] };
    act(() => events.deliver(JSON.stringify({ type: "host_records", protocol: 1, sessions: [relay], workspaces: [] })));
    act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [run] } })));
    const bar = await screen.findByRole("banner", { name: "Open terminal" });
    expect(await within(bar).findByRole("button", { name: "Take over" })).toBeDefined();
  });

  it("marks a tab in the background whose state changed since you looked, until you look", async () => {
    const router = await open("/terminals/t1", live);
    fireEvent.click(screen.getByRole("tab", { name: /^shell/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    const tab = () => screen.getByRole("tab", { name: /^sonnet/ });
    expect(tab().getAttribute("data-changed")).toBeNull();

    const events = sockets("/api/events").at(-1)!;
    const idle: UiMessage = { type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "idle", { model: "sonnet", version: 2 }) };
    act(() => events.deliver(JSON.stringify(idle)));
    expect(tab().getAttribute("data-changed")).toBe("true");
    expect(within(tab()).getByText("Ready")).toBeDefined();

    fireEvent.click(tab());
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
    expect(tab().getAttribute("data-changed")).toBeNull();
  });

  it("marks an ended terminal's tab in a factory run's workspace once when the run's step moves, since its label says the stage", async () => {
    const records = [...live.records, terminal(ME, "t3", "w1", "exited", { exit_code: 0 })];
    const router = await open("/terminals/t3", { ...live, records });
    const events = sockets("/api/events").at(-1)!;
    const run = { run: "original-solutions__foundry__162__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: ["w1"], sessions: ["s1"] };
    const at = (step: string) => act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [{ ...run, step }] } })));
    at("building");
    const ended = () => screen.getByRole("tab", { name: /^shell 2/ });
    await waitFor(() => expect(ended().getAttribute("title")).toBe("fix login / shell 2: Building"));
    fireEvent.click(screen.getByRole("tab", { name: /^sonnet/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
    expect(ended().getAttribute("data-changed")).toBeNull();

    at("pr-open");
    expect(ended().getAttribute("data-changed")).toBe("true");
    expect(within(ended()).getByText("Waiting for merge")).toBeDefined();
    fireEvent.click(ended());
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t3"));
    fireEvent.click(screen.getByRole("tab", { name: /^sonnet/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
    at("pr-open");
    expect(ended().getAttribute("data-changed")).toBeNull();
  });

  it("marks a live factory run's idle session's tab once when the run's step moves, since its label says the stage", async () => {
    const records = live.records.map((r) => (r.kind === "session" ? session(ME, "s1", "w1", "t1", "idle", { model: "sonnet" }) : r));
    const router = await open("/terminals/t1", { ...live, records });
    const events = sockets("/api/events").at(-1)!;
    const run = { run: "original-solutions__foundry__162__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: ["w1"], sessions: ["s1"] };
    const at = (step: string) => act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [{ ...run, step }] } })));
    at("building");
    const idle = () => screen.getByRole("tab", { name: /^sonnet/ });
    await waitFor(() => expect(within(idle()).getByText("Building")).toBeDefined());
    fireEvent.click(screen.getByRole("tab", { name: /^shell/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    expect(idle().getAttribute("data-changed")).toBeNull();

    at("pr-open");
    expect(idle().getAttribute("data-changed")).toBe("true");
    expect(within(idle()).getByText("Waiting for merge")).toBeDefined();
    fireEvent.click(idle());
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
    fireEvent.click(screen.getByRole("tab", { name: /^shell/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    expect(idle().getAttribute("data-changed")).toBeNull();
    at("pr-open");
    expect(idle().getAttribute("data-changed")).toBeNull();
  });

  it("slides in a card when a session you are not looking at finishes its turn, and its Open goes there", async () => {
    const router = await open("/terminals/t2", live);
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "idle", { model: "sonnet", version: 2 }) })));
    const news = screen.getByRole("article", { name: "fix login: sonnet finished its turn" });

    fireEvent.click(within(news).getByRole("button", { name: "Open" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
    expect(screen.queryByRole("article")).toBeNull();
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "working", { model: "sonnet", version: 3 }) })));
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "idle", { model: "sonnet", version: 4 }) })));
    expect(screen.queryByRole("article")).toBeNull();
  });

  it("drops the tab of a terminal that is gone, as when its workspace is archived", async () => {
    const router = await open("/terminals/t1", live);
    fireEvent.click(screen.getByRole("tab", { name: /^shell/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    fireEvent.click(screen.getByRole("tab", { name: /^sonnet/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));

    const events = sockets("/api/events").at(-1)!;
    const gone: UiMessage = { type: "record", protocol: 1, record: terminal(ME, "t2", "w1", "exited", { deleted: true, version: 2 }) };
    act(() => events.deliver(JSON.stringify(gone)));
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([expect.stringMatching(/^sonnet/)]);
    expect(sockets("/api/terminals/t2")[0].live).toBe(false);
  });

  const ended: UiMessage & { type: "state" } = {
    ...live,
    records: [...live.records, terminal(ME, "t3", "w1", "exited", { exit_code: 0 }), terminal(ME, "t4", "w1", "exited", { exit_code: 2 })],
  };

  const actionsFor = async (title: RegExp) => {
    fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" }).closest("header")!).getByRole("button", { name: "Jump to" }));
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.click(within(dialog).getByRole("button", { name: title }));
    return within(dialog).findByRole("listbox", { name: title });
  };

  const closePalette = async () => {
    for (let press = 0; press < 2; press++) {
      const dialog = screen.queryByRole("dialog", { name: "Jump to" });
      if (dialog) fireEvent.keyDown(within(dialog).getByRole("combobox"), { key: "Escape" });
    }
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  };

  it("ends a running session from the header's menu only after asking, then keeps its last screen with Ended. and no Resume once it is gone, having got no prompt", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    const router = await open("/terminals/t1", live);
    fireEvent.click(screen.getByRole("tab", { name: /^shell/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    fireEvent.click(screen.getByRole("tab", { name: /^sonnet/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));

    expect(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }).title).toBe("More");
    fireEvent.keyDown(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }), { key: "Enter" });
    const menu = await screen.findByRole("menu");
    expect(within(menu).queryByRole("menuitem", { name: "Open" })).toBeNull();
    fireEvent.click(within(menu).getByRole("menuitem", { name: "End sonnet…" }));
    const dialog = await screen.findByRole("dialog", { name: "End sonnet?" });
    expect(dialog.textContent).toMatch(/middle of a turn/);
    expect(calls).toEqual([]);
    expect(within(dialog).getByRole("button", { name: "End" }).className).toBe(dangerButton);
    fireEvent.click(within(dialog).getByRole("button", { name: "End" }));
    await waitFor(() => expect(calls).toEqual([{ url: "/api/terminals/t1/close", method: "POST", body: undefined }]));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    const events = sockets("/api/events").at(-1)!;
    const gone: UiMessage = { type: "record", protocol: 1, record: terminal(ME, "t1", "w1", "exited", { deleted: true, version: 2 }) };
    act(() => events.deliver(JSON.stringify(gone)));
    const bar = await screen.findByTestId("kept-bar");
    expect(within(bar).getByText("Ended.")).toBeDefined();
    expect(within(bar).queryByRole("button")).toBeNull();
    expect(router.state.location.pathname).toBe("/terminals/t1");
  });

  it("leaves for the next tab when a person's own shell ends while it is open", async () => {
    const router = await open("/terminals/t2", live);
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: terminal(ME, "t2", "w1", "exited", { deleted: true, version: 2 }) })));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
    expect(screen.queryByTestId("kept-bar")).toBeNull();
  });

  it("leaves for the board when the workspace of an open session that got no prompt is archived from its page", async () => {
    let answer: (response: Response) => void = () => {};
    mockActions(new Promise<Response>((resolve) => (answer = resolve)));
    const router = await open("/terminals/t1", live);
    fireEvent.click(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Archive fix login…" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Archive fix login?" })).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const events = sockets("/api/events").at(-1)!;
    const shut = (id: string) => act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: terminal(ME, id, "w1", "exited", { deleted: true, version: 2 }) })));
    shut("t2");
    await act(async () => answer(new Response(null, { status: 204 })));
    shut("t1");
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(screen.queryByTestId("kept-bar")).toBeNull();
  });

  it("puts the keyboard on the board's first card when the last terminal of the open workspace goes and the board takes its place", async () => {
    const router = await open("/terminals/t2", {
      ...live,
      records: [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t2", "w1", "running"), workspace(ME, "w2", "add search"), terminal(ME, "t5", "w2", "running"), session(ME, "s5", "w2", "t5", "idle", { model: "opus" })],
    });
    within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }).focus();
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: terminal(ME, "t2", "w1", "exited", { deleted: true, version: 2 }) })));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    const first = (await screen.findAllByRole("article"))[0];
    await waitFor(() => expect(document.activeElement).toBe(first));
  });

  it("ends a session that got a prompt and keeps its page open with its name and workspace under its last screen, then Ended. once its state arrives", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    const talked = (state: "working" | "failed", version: number) => {
      const record = session(ME, "s1", "w1", "t1", state, { model: "sonnet", version });
      return { ...record, body: { ...record.body, conversation: "c1" } } as AnyRecord;
    };
    const router = await open("/terminals/t1", { ...live, records: live.records.map((r) => (r.kind === "session" ? talked("working", 1) : r)) });
    await waitFor(() => expect(sockets("/api/terminals/t1").some((s) => s.live)).toBe(true));

    fireEvent.keyDown(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }), { key: "Enter" });
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "End sonnet…" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "End sonnet?" })).getByRole("button", { name: "End" }));
    await waitFor(() => expect(calls).toEqual([{ url: "/api/terminals/t1/close", method: "POST", body: undefined }]));

    const events = sockets("/api/events").at(-1)!;
    const gone: UiMessage = { type: "record", protocol: 1, record: terminal(ME, "t1", "w1", "exited", { deleted: true, version: 2 }) };
    act(() => events.deliver(JSON.stringify(gone)));
    const bar = await screen.findByTestId("kept-bar");
    expect(within(bar).getAllByText("fix login")).toHaveLength(2);
    expect(screen.getByTestId("terminal-pane").contains(bar)).toBe(true);
    expect(router.state.location.pathname).toBe("/terminals/t1");
    expect(screen.queryByText(/^Ended\./)).toBeNull();
    expect((within(bar).getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(true);
    const attached = sockets("/api/terminals/t1").length;
    act(() => sockets("/api/terminals/t1").at(-1)!.close());

    const ended: UiMessage = { type: "record", protocol: 1, record: talked("failed", 3) };
    act(() => events.deliver(JSON.stringify(ended)));
    expect(await screen.findByText(/^Ended\./)).toBeDefined();
    expect((within(bar).getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(false);
    expect(router.state.location.pathname).toBe("/terminals/t1");
    expect(sockets("/api/terminals/t1")).toHaveLength(attached);
  });

  it("says why a terminal could not be ended", async () => {
    mockActions(json(500, { error: "no such terminal" }));
    await open("/terminals/t1", ended);
    fireEvent.click(within(await actionsFor(/^Actions for fix login \/ shell 3/)).getByRole("option", { name: "Clear" }));

    expect((await screen.findByRole("alert")).textContent).toMatch(/^Could not clear the terminal: no such terminal\./);
  });

  it("ends and clears another machine's terminals, and starts new ones there, all of which the daemon carries to it", async () => {
    const calls = mockActions(new Response(null, { status: 204 }), new Response(null, { status: 204 }));
    await open("/terminals/t1", {
      ...ended,
      records: [
        ...ended.records,
        sample(OTHER, 1),
        workspace(OTHER, "w9", "remote job"),
        terminal(OTHER, "t9", "w9", "exited", { exit_code: 101 }),
        terminal(OTHER, "t8", "w9", "running"),
      ],
      settings: settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "attic", address: "10.0.0.2", key: "" }] }),
      online: [ME, OTHER],
    });
    const failed = await actionsFor(/^Actions for remote job \/ shell 1$/);
    expect(within(failed).getAllByRole("option").map((o) => o.textContent)).toContain("Clear");
    fireEvent.click(within(failed).getByRole("option", { name: "Clear" }));
    await waitFor(() => expect(calls).toEqual([{ url: "/api/terminals/t9/close", method: "POST", body: undefined }]));
    await closePalette();

    const running = await actionsFor(/^Actions for remote job \/ shell 2$/);
    fireEvent.click(within(running).getByRole("option", { name: "Clear 1 ended in remote job" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]).toEqual({ url: "/api/terminals/t9/close", method: "POST", body: undefined });
  });

  it("archives a workspace from its actions in the palette after showing what stops, closing at once and saying it archives until it is done", async () => {
    let answer: (response: Response) => void = () => {};
    const calls = mockActions(new Promise<Response>((resolve) => (answer = resolve)));
    await open("/", live);

    fireEvent.click(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Archive fix login…" }));
    const dialog = await screen.findByRole("dialog", { name: "Archive fix login?" });
    expect(within(dialog).getByRole("region", { name: "Stops" }).textContent).toMatch(/sonnet.*Working.*mid-turn/);
    expect(calls).toEqual([]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Archive" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls).toEqual([{ url: "/api/workspaces/w1/archive", method: "POST", body: { force: false } }]);
    expect(screen.queryByRole("status")).toBeNull();

    answer(new Response(null, { status: 204 }));
    expect((await screen.findByRole("status")).textContent).toMatch(/Archived fix login.*fix-login.*kept/);
  });

  it("opens the dialog again with what holds an archive up, and archives anyway with force from it", async () => {
    const calls = mockActions(
      json(409, { error: "workspace has unsaved work", uncommitted: ["src/a.rs"], unpushed: ["abc123 wip"], submodules: [] }),
      new Response(null, { status: 204 }),
    );
    await open("/", live);
    fireEvent.click(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Archive fix login…" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Archive fix login?" })).getByRole("button", { name: "Archive" }));

    const held = await screen.findByRole("region", { name: "Archiving now would lose this work" });
    expect(held.textContent).toContain("src/a.rs");
    expect(held.textContent).toContain("abc123 wip");
    expect(screen.queryByText("Archiving…")).toBeNull();
    fireEvent.click(within(screen.getByRole("dialog", { name: "Archive fix login?" })).getByRole("button", { name: "Archive anyway" }));

    expect((await screen.findByRole("status")).textContent).toMatch(/Archived fix login/);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(calls.map((c) => c.body)).toEqual([{ force: false }, { force: true }]);
  });

  it("still asks before archiving a workspace where one terminal has ended and another still runs", async () => {
    const calls = mockActions();
    await open("/", {
      ...live,
      records: [...live.records, workspace(ME, "w2", "half run"), terminal(ME, "t3", "w2", "exited", { exit_code: 0 }), terminal(ME, "t4", "w2", "running")],
    });

    fireEvent.click(within(await actionsFor(/^Actions for half run \/ shell 2$/)).getByRole("option", { name: "Archive half run…" }));

    expect(await screen.findByRole("dialog", { name: "Archive half run?" })).toBeDefined();
    expect(calls).toEqual([]);
  });

  it("offers Clear at the foot of a terminal that has just ended, so its next step is beside the word Ended", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    await open("/terminals/t2", live);
    const pane = sockets("/api/terminals/t2").at(-1)!;
    act(() => pane.open());
    act(() => pane.end(1000, "exited"));
    expect(await screen.findByText("Ended")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));
    await waitFor(() => expect(calls).toEqual([{ url: "/api/terminals/t2/close", method: "POST", body: undefined }]));
  });

  it("offers no Clear at the foot of a terminal that only lost its connection, nor one that ended with an error whose words read Ended", async () => {
    mockActions();
    await open("/terminals/t2", live);
    const pane = sockets("/api/terminals/t2").at(-1)!;
    act(() => pane.open());
    act(() => pane.end(1006, ""));
    expect(await screen.findByText("Disconnected; reconnecting")).toBeDefined();
    expect(screen.queryByRole("button", { name: "Clear" })).toBeNull();
    const again = sockets("/api/terminals/t2").at(-1)!;
    act(() => again.open());
    act(() => again.end(1011, "Ended"));
    expect(await screen.findByText("Ended")).toBeDefined();
    expect(screen.queryByRole("button", { name: "Clear" })).toBeNull();
  });

  it("does nothing when Archive is chosen again for a workspace that is still archiving", async () => {
    const calls = mockActions(new Promise<Response>(() => {}));
    await open("/", live);
    fireEvent.click(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Archive fix login…" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Archive fix login?" })).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    fireEvent.click(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Archive fix login…" }));

    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(screen.queryByRole("dialog", { name: "Archive fix login?" })).toBeNull();
    expect(calls).toEqual([{ url: "/api/workspaces/w1/archive", method: "POST", body: { force: false } }]);
  });

  it("shows each archive held up, one dialog at a time, leaving one already open in place", async () => {
    const both: UiMessage & { type: "state" } = { ...live, records: [...live.records, workspace(ME, "w2", "add search"), terminal(ME, "t3", "w2", "running")] };
    let answerFirst: (response: Response) => void = () => {};
    mockActions(
      new Promise<Response>((resolve) => (answerFirst = resolve)),
      json(409, { error: "workspace has unsaved work", uncommitted: ["src/b.rs"], unpushed: [], submodules: [] }),
    );
    await open("/", both);
    fireEvent.click(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Archive fix login…" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Archive fix login?" })).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(within(await actionsFor(/^Actions for add search \/ shell/)).getByRole("option", { name: "Archive add search…" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Archive add search?" })).getByRole("button", { name: "Archive" }));
    const second = await screen.findByRole("dialog", { name: "Archive add search?" });
    expect((await within(second).findByRole("region", { name: "Archiving now would lose this work" })).textContent).toContain("src/b.rs");

    answerFirst(json(409, { error: "workspace has unsaved work", uncommitted: ["src/a.rs"], unpushed: [], submodules: [] }));
    await new Promise((resolve) => setTimeout(resolve, 50));

    expect(screen.getByRole("dialog", { name: "Archive add search?" })).toBeDefined();
    expect(screen.queryByRole("dialog", { name: "Archive fix login?" })).toBeNull();
    fireEvent.click(within(screen.getByRole("dialog", { name: "Archive add search?" })).getByRole("button", { name: "Cancel" }));
    const first = await screen.findByRole("dialog", { name: "Archive fix login?" });
    expect(within(first).getByRole("region", { name: "Archiving now would lose this work" }).textContent).toContain("src/a.rs");
  });

  it("opens the dialog again saying why an archive failed", async () => {
    mockActions(json(500, { error: "disk on fire" }));
    await open("/", live);
    fireEvent.click(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Archive fix login…" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Archive fix login?" })).getByRole("button", { name: "Archive" }));

    const dialog = await screen.findByRole("dialog", { name: "Archive fix login?" });
    expect((await within(dialog).findByRole("alert")).textContent).toBe("Could not archive fix login: disk on fire.");
    expect(screen.queryByText("Archiving…")).toBeNull();
  });

  it("offers archiving for a workspace on any machine, which the daemon carries to its owner", async () => {
    mockActions();
    await open("/", {
      ...live,
      records: [...live.records, sample(OTHER, 1), workspace(OTHER, "w9", "remote job"), terminal(OTHER, "t9", "w9", "running")],
      settings: settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "attic", address: "10.0.0.2", key: "" }] }),
    });
    expect(within(await actionsFor(/^Actions for remote job \/ shell/)).getByRole("option", { name: "Archive remote job…" })).toBeDefined();
    await closePalette();
    expect(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Archive fix login…" })).toBeDefined();
  });

  it("shows a held-up run's whole reason on hover in the palette's actions and the End dialog", async () => {
    mockActions();
    const reason = "gate red: make check fails on main, see the gate log";
    const records = live.records.map((r) => (r.kind === "session" && r.body.id === "s1" ? session(ME, "s1", "w1", "t1", "idle", { model: "sonnet" }) : r));
    await open("/terminals/t1", { ...live, records });
    const events = sockets("/api/events").at(-1)!;
    const held = { run: "original-solutions__foundry__170__1", kind: "stuck", reason, workspaces: ["w1"] };
    act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), held_up: [held] } })));
    const cut = "Stuck · gate red: make check…";

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const palette = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(palette).getByRole("combobox");
    fireEvent.change(input, { target: { value: "login sonnet" } });
    fireEvent.keyDown(input, { key: "Tab" });
    expect(within(palette).getByRole("listbox", { name: "Actions for fix login / sonnet" })).toBeDefined();
    expect(within(palette).getByText(cut, { selector: ".ml-auto > span" }).getAttribute("title")).toBe(`Stuck · ${reason}`);
    fireEvent.keyDown(input, { key: "Escape" });
    fireEvent.keyDown(input, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());

    fireEvent.keyDown(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }), { key: "Enter" });
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "End sonnet…" }));
    const end = await screen.findByRole("dialog", { name: "End sonnet?" });
    expect(within(end).getByText(cut).getAttribute("title")).toBe(`Stuck · ${reason}`);
  });

  it("starts a new shell in a terminal's workspace from its actions and opens it", async () => {
    const calls = mockActions(json(201, { id: "t9" }));
    const router = await open("/terminals/t1", live);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Actions for fix login / sonnet" }));
    fireEvent.click(within(dialog).getByRole("option", { name: "New shell in fix login" }));

    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
    expect(calls).toEqual([{ url: "/api/workspaces/w1/shells", method: "POST", body: undefined }]);
  });

  it("opens the open terminal's workspace changes from its header, and the header then shows their size", async () => {
    const calls = mockFetch(
      json(200, {
        base: "main",
        commits: [],
        files: [{ path: "a.ts", from: null, status: "modified", added: 4, removed: 2, uncommitted: true, patch: "@@ -1 +1 @@\n-a\n+b\n" }],
      }),
    );
    await open("/terminals/t1", live);
    const header = screen.getByLabelText("Open terminal");
    fireEvent.click(within(header).getByRole("button", { name: /changes/i }));

    const panel = await screen.findByRole("dialog", { name: "Changes in fix login" });
    await within(panel).findByRole("region", { name: "a.ts" });
    expect(calls[0].url).toBe("/api/workspaces/w1/changes");

    fireEvent.click(within(panel).getByRole("button", { name: "Close changes" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(within(header).getByRole("button", { name: /changes/i }).textContent).toContain("+4");
  });

  it("offers an idle session's next step in its header, and sends it to the session as a prompt", async () => {
    const changes = { base: "main", commits: [], files: [{ path: "a.ts", from: null, status: "modified", added: 4, removed: 2, uncommitted: true, patch: null }] };
    daemonActions({ "/api/workspaces/:id/changes": () => json(200, changes) });
    const idle = { ...live, records: live.records.map((r) => (r.kind === "session" ? session(ME, "s1", "w1", "t1", "idle", { model: "sonnet" }) : r)) };
    await open("/terminals/t1", idle);
    const header = screen.getByLabelText("Open terminal");

    fireEvent.click(await within(header).findByRole("button", { name: "Commit 1 file" }));
    const once = sockets("/api/terminals/t1").at(-1)!;
    act(() => once.open());

    const typed = once.sent.map((d) => new TextDecoder().decode(d as Uint8Array));
    expect(typed).toEqual([`\x1b[200~${nextSteps(changes as Changes)[0].prompt}\x1b[201~`, "\r"]);
    expect(sockets("/api/terminals/t1")).toHaveLength(2);

    fireEvent.click(within(header).getByRole("button", { name: "Open beside" }));
    fireEvent.keyDown(within(await screen.findByRole("dialog", { name: /^Open beside/ })).getByRole("combobox"), { key: "Enter" });
    await waitFor(() => expect(within(screen.getByLabelText("Terminal beside")).getByText("sonnet")).toBeDefined());
    const beside = screen.getByLabelText("Terminal beside");
    expect(within(beside).queryByRole("group", { name: "Next for sonnet" })).toBeNull();
  });

  it("opens the open session's steps beside its terminal, follows the terminal you open, and closes", async () => {
    const calls = mockActions(json(200, { steps: [{ kind: "prompt", text: "fix the login bug", at: Date.now() }, { kind: "tool", tool: "Edit", text: "Edit src/login.ts", at: Date.now() }] }));
    const router = await open("/terminals/t1", live);
    fireEvent.click(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "Steps" }));

    const steps = screen.getByRole("complementary", { name: "Steps" });
    expect(await within(steps).findByText("src/login.ts", { exact: false })).toBeDefined();
    expect(calls[0].url).toBe("/api/sessions/s1/trail");
    expect(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "Steps" }).getAttribute("aria-pressed")).toBe("true");

    await router.navigate({ to: "/terminals/$terminalId", params: { terminalId: "t2" } });
    const shell = () => screen.getByRole("complementary", { name: "Steps" });
    await waitFor(() => expect(within(shell()).getByText(/shell has no hooks/i)).toBeDefined());
    expect(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "Steps" })).toBeDefined();

    fireEvent.click(within(shell()).getByRole("button", { name: "Close steps" }));
    expect(screen.queryByRole("complementary", { name: "Steps" })).toBeNull();
  });

  describe("Steps from the keyboard", () => {
    const settled = () => act(() => new Promise((resolve) => setTimeout(resolve, 0)));
    const stepsButton = () => within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "Steps" });

    function press(el: HTMLElement, key: "Enter" | " ") {
      el.focus();
      fireEvent.keyDown(el, { key });
      if (key === "Enter") fireEvent.click(el, { detail: 0 });
      fireEvent.keyUp(el, { key });
      if (key === " ") fireEvent.click(el, { detail: 0 });
    }

    for (const [name, key] of [["Enter", "Enter"], ["Space", " "]] as const) {
      it(`opens Steps with the keyboard on Close steps when ${name} is pressed on the Steps button`, async () => {
        mockActions(json(200, { steps: [] }));
        await open("/terminals/t1", live);

        press(stepsButton(), key);

        const panel = screen.getByRole("complementary", { name: "Steps" });
        await waitFor(() => expect(document.activeElement).toBe(within(panel).getByRole("button", { name: "Close steps" })));
        expect(stepsButton().getAttribute("aria-pressed")).toBe("true");
      });
    }

    it("leaves the keyboard on the Steps button when the pointer opens Steps", async () => {
      mockActions(json(200, { steps: [] }));
      await open("/terminals/t1", live);
      const steps = stepsButton();

      fireEvent.pointerDown(steps);
      fireEvent.mouseDown(steps, { detail: 1 });
      steps.focus();
      fireEvent.mouseUp(steps, { detail: 1 });
      fireEvent.click(steps, { detail: 1 });
      await settled();

      expect(screen.getByRole("complementary", { name: "Steps" })).toBeDefined();
      expect(document.activeElement).toBe(steps);
    });

    it("closes Steps on Enter on Close steps and gives the keyboard back to the terminal", async () => {
      mockActions(json(200, { steps: [] }));
      await open("/terminals/t1", live);
      press(stepsButton(), "Enter");
      const close = within(screen.getByRole("complementary", { name: "Steps" })).getByRole("button", { name: "Close steps" });
      await waitFor(() => expect(document.activeElement).toBe(close));
      const focus = vi.spyOn(Terminal.prototype, "focus");
      try {
        press(close, "Enter");

        expect(screen.queryByRole("complementary", { name: "Steps" })).toBeNull();
        await waitFor(() => expect(focus).toHaveBeenCalled());
      } finally {
        focus.mockRestore();
      }
    });

    it("does not take the keyboard from the terminal when Steps, opened from the keyboard, follows the terminal you open", async () => {
      mockActions(json(200, { steps: [] }));
      const router = await open("/terminals/t1", live);
      press(stepsButton(), "Enter");
      await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Close steps" })));
      const elsewhere = document.body.appendChild(document.createElement("input"));
      try {
        elsewhere.focus();
        await router.navigate({ to: "/terminals/$terminalId", params: { terminalId: "t2" } });
        await waitFor(() => expect(within(screen.getByRole("complementary", { name: "Steps" })).getByText(/shell has no hooks/i)).toBeDefined());
        await router.navigate({ to: "/terminals/$terminalId", params: { terminalId: "t1" } });
        await settled();

        expect(document.activeElement).not.toBe(screen.getByRole("button", { name: "Close steps" }));
      } finally {
        elsewhere.remove();
      }
    });

    it("puts the keyboard on Close steps once, so Steps showing a newer session of the terminal leaves the keyboard where it went", async () => {
      mockActions(json(200, { steps: [] }));
      await open("/terminals/t1", live);
      press(stepsButton(), "Enter");
      const first = within(screen.getByRole("complementary", { name: "Steps" })).getByRole("button", { name: "Close steps" });
      await waitFor(() => expect(document.activeElement).toBe(first));
      const elsewhere = document.body.appendChild(document.createElement("input"));
      try {
        elsewhere.focus();
        const events = sockets("/api/events").at(-1)!;
        act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "working", { model: "sonnet", deleted: true, version: 2 }) })));
        act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s2", "w1", "t1", "working", { model: "sonnet" }) })));
        await waitFor(() => expect(within(screen.getByRole("complementary", { name: "Steps" })).getByRole("button", { name: "Close steps" })).not.toBe(first));
        await settled();

        expect(document.activeElement).toBe(elsewhere);
      } finally {
        elsewhere.remove();
      }
    });

    it("does not put the keyboard on Close steps when the menu opens Steps after an earlier keyboard open was closed by a click", async () => {
      mockActions(json(200, { steps: [] }));
      await open("/terminals/t1", live);
      press(stepsButton(), "Enter");
      await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Close steps" })));
      fireEvent.click(screen.getByRole("button", { name: "Close steps" }), { detail: 1 });
      expect(screen.queryByRole("complementary", { name: "Steps" })).toBeNull();

      fireEvent.keyDown(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }), { key: "Enter" });
      fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Steps" }));
      await settled();

      const close = within(screen.getByRole("complementary", { name: "Steps" })).getByRole("button", { name: "Close steps" });
      expect(document.activeElement).not.toBe(close);
    });
  });

  it("renames a session from its tab: a double-click swaps the name for a field, Enter saves, and the name the owner writes shows everywhere", async () => {
    const { calls } = daemonActions({ "/api/briefs": () => json(200, { s1: { title: "fix the login redirect", now: null } } satisfies Briefs) }, new Response(null, { status: 204 }));
    await open("/terminals/t1", live);
    const tabs = screen.getByRole("tablist", { name: "Terminals in fix login" });
    const tab = await within(tabs).findByRole("tab", { name: /^sonnet fix the login redirect/ });
    expect(tab.getAttribute("href")).toBe("/terminals/t1");

    fireEvent.doubleClick(tab);
    const field = within(tabs).getByRole<HTMLInputElement>("textbox", { name: "Session name" });
    expect(field.value).toBe("fix the login redirect");
    fireEvent.change(field, { target: { value: "login redirect" } });
    fireEvent.keyDown(field, { key: "Enter" });

    await waitFor(() => expect(within(tabs).queryByRole("textbox")).toBeNull());
    expect(calls).toEqual([{ url: "/api/sessions/s1/rename", method: "POST", body: { name: "login redirect" } }]);
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "working", { model: "sonnet", version: 2, name: "login redirect" }) })));
    expect(within(tabs).getByRole("tab", { name: /^sonnet login redirect/ })).toBeDefined();
  });

  it("gives the keyboard back to the terminal when a rename ends with Enter or Escape, not to the page", async () => {
    mockActions(new Response(null, { status: 204 }));
    await open("/terminals/t1", live);
    const tabs = screen.getByRole("tablist", { name: "Terminals in fix login" });
    const focus = vi.spyOn(Terminal.prototype, "focus");
    try {
      for (const key of ["Escape", "Enter"]) {
        fireEvent.doubleClick(await within(tabs).findByRole("tab", { name: /^sonnet/ }));
        const field = within(tabs).getByRole<HTMLInputElement>("textbox", { name: "Session name" });
        if (key === "Enter") fireEvent.change(field, { target: { value: "login redirect" } });
        focus.mockClear();
        fireEvent.keyDown(field, { key });
        await waitFor(() => expect(within(tabs).queryByRole("textbox")).toBeNull());
        await waitFor(() => expect(focus).toHaveBeenCalled());
      }
    } finally {
      focus.mockRestore();
    }
  });

  it("leaves the keyboard where a click took it when that ends a rename, rather than taking it back to the terminal", async () => {
    mockActions(new Response(null, { status: 204 }));
    await open("/terminals/t1", live);
    const tabs = screen.getByRole("tablist", { name: "Terminals in fix login" });
    const focus = vi.spyOn(Terminal.prototype, "focus");
    const elsewhere = document.body.appendChild(document.createElement("input"));
    try {
      fireEvent.doubleClick(await within(tabs).findByRole("tab", { name: /^sonnet/ }));
      const field = within(tabs).getByRole<HTMLInputElement>("textbox", { name: "Session name" });
      await waitFor(() => expect(document.activeElement).toBe(field));
      focus.mockClear();
      act(() => elsewhere.focus());
      await waitFor(() => expect(within(tabs).queryByRole("textbox")).toBeNull());
      await act(() => new Promise((resolve) => setTimeout(resolve, 10)));
      expect(focus).not.toHaveBeenCalled();
      expect(document.activeElement).toBe(elsewhere);
    } finally {
      focus.mockRestore();
      elsewhere.remove();
    }
  });

  it("offers Rename in a session's menu, which opens the field in its tab, and none for a shell", async () => {
    const calls = mockActions();
    await open("/terminals/t1", live);
    const tabs = screen.getByRole("tablist", { name: "Terminals in fix login" });

    fireEvent.click(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Rename" }));
    expect(await within(tabs).findByRole<HTMLInputElement>("textbox", { name: "Session name" })).toBeDefined();
    fireEvent.keyDown(within(tabs).getByRole("textbox", { name: "Session name" }), { key: "Escape" });
    await waitFor(() => expect(within(tabs).queryByRole("textbox")).toBeNull());

    const shell = await actionsFor(/^Actions for fix login \/ shell/);
    expect(within(shell).queryByRole("option", { name: "Rename" })).toBeNull();
    await closePalette();

    fireEvent.keyDown(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }), { key: "Enter" });
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Rename" }));
    expect(await within(tabs).findByRole("textbox", { name: "Session name" })).toBeDefined();
    expect(calls).toEqual([]);
  });

  it("keeps the keyboard in the field when Rename opens a terminal that was not open, so typing reaches it", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    await open("/", live);
    const focus = vi.spyOn(Terminal.prototype, "focus");
    try {
      fireEvent.click(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Rename" }));
      const tabs = await screen.findByRole("tablist", { name: "Terminals in fix login" });
      const field = await within(tabs).findByRole<HTMLInputElement>("textbox", { name: "Session name" });
      await waitFor(() => expect(document.activeElement).toBe(field));
      await act(() => new Promise((resolve) => setTimeout(resolve, 10)));
      expect(document.activeElement).toBe(field);
      expect(focus).not.toHaveBeenCalled();
      fireEvent.change(field, { target: { value: "login redirect" } });
      fireEvent.keyDown(field, { key: "Enter" });
      await waitFor(() => expect(calls).toEqual([{ url: "/api/sessions/s1/rename", method: "POST", body: { name: "login redirect" } }]));
      await waitFor(() => expect(focus).toHaveBeenCalled());
    } finally {
      focus.mockRestore();
    }
  });

  it("saves a rename that opened a terminal that was not open when a click takes the keyboard elsewhere, and leaves it there", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    await open("/", live);
    const focus = vi.spyOn(Terminal.prototype, "focus");
    const elsewhere = document.body.appendChild(document.createElement("input"));
    try {
      fireEvent.click(within(await actionsFor(/^Actions for fix login \/ sonnet/)).getByRole("option", { name: "Rename" }));
      const tabs = await screen.findByRole("tablist", { name: "Terminals in fix login" });
      const field = await within(tabs).findByRole<HTMLInputElement>("textbox", { name: "Session name" });
      await waitFor(() => expect(document.activeElement).toBe(field));
      fireEvent.change(field, { target: { value: "login redirect" } });
      act(() => elsewhere.focus());
      await waitFor(() => expect(calls).toEqual([{ url: "/api/sessions/s1/rename", method: "POST", body: { name: "login redirect" } }]));
      await act(() => new Promise((resolve) => setTimeout(resolve, 10)));
      expect(focus).not.toHaveBeenCalled();
      expect(document.activeElement).toBe(elsewhere);
    } finally {
      focus.mockRestore();
      elsewhere.remove();
    }
  });

  it("opens a workspace's changes at a file its terminal names, on ⌘-click", async () => {
    const login = { path: "src/login.ts", from: null, status: "modified", added: 1, removed: 0, uncommitted: true, patch: "@@ -1 +1,2 @@\n a\n+b" };
    const named = { base: "main", commits: [], files: [{ ...login, path: "README.md" }, login] };
    daemonActions({ "/api/workspaces/:id/changes": () => json(200, named) });
    xtermScreen.text = "● Update(src/login.ts)";
    try {
      await open("/terminals/t1", live);
      const [link] = await new Promise<ILink[]>((done) => xtermScreen.links!.provideLinks(1, (found) => done(found ?? [])));
      expect(link.text).toBe("src/login.ts");
      act(() => link.activate(new MouseEvent("click", { metaKey: true }), link.text));

      const panel = await screen.findByRole("dialog", { name: "Changes in fix login" });
      await waitFor(() => expect(panel.querySelector("section[aria-current='true']")?.getAttribute("aria-label")).toBe("src/login.ts"));
    } finally {
      xtermScreen.text = "cargo test: 1 error";
    }
  });

  it("closes a workspace's changes when the page moves to another address, so Back does not leave them over the board", async () => {
    mockFetch(json(200, { base: "main", commits: [], files: [] }));
    const router = await open("/terminals/t1", live);
    fireEvent.click(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: /^Changes/ }));
    await screen.findByRole("dialog", { name: "Changes in fix login" });
    await act(() => router.navigate({ to: "/" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Changes in fix login" })).toBeNull());
  });

  const three: UiMessage & { type: "state" } = { ...live, records: [...live.records, terminal(ME, "t3", "w1", "running")] };

  it("opens a second terminal beside the open one, and both stay attached and headed", async () => {
    const router = await open("/terminals/t1", live);
    fireEvent.click(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "Open beside" }));
    const picker = await screen.findByRole("dialog", { name: "Open beside fix login / sonnet" });
    expect(within(picker).getByRole("combobox", { name: "Open beside fix login / sonnet" })).toBeDefined();
    expect(within(picker).getAllByRole("option").map((o) => o.textContent)).toEqual([
      expect.stringContaining("fix login / shell"),
      expect.stringContaining("New shell in fix login"),
    ]);
    fireEvent.keyDown(within(picker).getByRole("combobox"), { key: "Enter" });

    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(within(screen.getByLabelText("Open terminal")).getByText("shell")).toBeDefined();
    expect(within(screen.getByLabelText("Terminal beside")).getByText("sonnet")).toBeDefined();
    expect(sockets("/api/terminals/t1")[0].live).toBe(true);
    expect(sockets("/api/terminals/t2")).toHaveLength(1);
    const selected = (label: string) => within(within(screen.getByLabelText(label)).getByRole("tablist", { name: "Terminals in fix login" })).getByRole("tab", { selected: true });
    expect(selected("Open terminal").textContent).toMatch(/^shell/);
    expect(selected("Terminal beside").textContent).toMatch(/^sonnet/);
  });

  it("moves focus to the pane you press in, shows a tab you pick in the focused side, and closes a side to one", async () => {
    const router = await open("/terminals/t1", three);
    const heads = (side: string) => within(screen.getByLabelText(side)).getByRole("tab", { selected: true }).textContent;
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const palette = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(palette).getByRole("combobox"), { target: { value: "shell" } });
    fireEvent.keyDown(within(palette).getByRole("combobox", { name: "Jump to" }), { key: "Enter", shiftKey: true });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    expect(screen.getByLabelText("Terminal beside")).toBeDefined();

    fireEvent.pointerDown(screen.getByTestId("pane-t1"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
    expect(heads("Terminal beside")).toMatch(/^shell/);

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const again = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(again).getByRole("combobox");
    fireEvent.change(input, { target: { value: "shell" } });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t3"));
    expect(heads("Terminal beside")).toMatch(/^shell/);
    expect(heads("Open terminal")).toMatch(/^shell/);
    expect(sockets("/api/terminals/t1")[0].live).toBe(true);

    fireEvent.click(within(screen.getByLabelText("Terminal beside")).getByRole("button", { name: "Close pane" }));
    expect(screen.queryByLabelText("Terminal beside")).toBeNull();
    expect(router.state.location.pathname).toBe("/terminals/t3");
  });

  const many: UiMessage & { type: "state" } = {
    ...live,
    records: [...live.records, ...["t3", "t4", "t5", "t6", "t7", "t8"].map((id) => terminal(ME, id, "w1", "running"))],
  };
  const live_ = (id: string) => sockets(`/api/terminals/${id}`).filter((s) => s.live);
  const visit = async (router: Awaited<ReturnType<typeof open>>, id: string) => {
    await act(() => router.navigate({ to: "/terminals/$terminalId", params: { terminalId: id } }));
    expect(router.state.location.pathname).toBe(`/terminals/${id}`);
  };

  it("keeps only the six terminals used last attached, and one you go back to attaches again with its tab intact", async () => {
    const router = await open("/terminals/t1", many);
    for (const id of ["t2", "t3", "t4", "t5", "t6", "t7"]) await visit(router, id);

    expect(screen.getAllByRole("tab")).toHaveLength(8);
    expect(screen.queryByTestId("pane-t1")).toBeNull();
    expect(live_("t1")).toHaveLength(0);
    for (const id of ["t2", "t3", "t4", "t5", "t6", "t7"]) expect(live_(id)).toHaveLength(1);

    const events = sockets("/api/events").at(-1)!;
    const idle: UiMessage = { type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "idle", { model: "sonnet", version: 2 }) };
    act(() => events.deliver(JSON.stringify(idle)));
    const tab = screen.getByRole("tab", { name: /^sonnet/ });
    expect(tab.getAttribute("data-changed")).toBe("true");
    expect(within(tab).getByText("Ready")).toBeDefined();

    await visit(router, "t1");
    expect(sockets("/api/terminals/t1")).toHaveLength(2);
    expect(live_("t1")).toHaveLength(1);
    expect(live_("t2")).toHaveLength(0);
    expect(screen.getByRole("tab", { name: /^sonnet/ }).getAttribute("data-changed")).toBeNull();
  });

  it("never detaches the other side of a split, however many terminals pass through the focused side", async () => {
    const router = await open("/terminals/t1", many);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    const picker = await screen.findByRole("dialog", { name: /^Open beside/ });
    fireEvent.keyDown(within(picker).getByRole("combobox"), { key: "Enter" });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    for (const id of ["t3", "t4", "t5", "t6", "t7", "t8"]) await visit(router, id);

    expect(within(screen.getByLabelText("Terminal beside")).getByText("sonnet")).toBeDefined();
    expect(live_("t1")).toHaveLength(1);
    expect(sockets("/api/terminals/t1")).toHaveLength(1);
    expect(screen.getAllByTestId(/^pane-/)).toHaveLength(6);
  });

  it("toggles the split with Cmd+\\: a picker opens it, the same keys close it", async () => {
    await open("/terminals/t1", live);
    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    const picker = await screen.findByRole("dialog", { name: /^Open beside/ });
    fireEvent.keyDown(within(picker).getByRole("combobox"), { key: "Enter" });
    await waitFor(() => expect(screen.getByLabelText("Terminal beside")).toBeDefined());

    fireEvent.keyDown(window, { key: "\\", metaKey: true });
    expect(screen.queryByLabelText("Terminal beside")).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("finds text in the open terminal with Cmd+F or the header's Find button, and closes on Escape", async () => {
    await open("/terminals/t1", live);
    fireEvent.keyDown(window, { key: "f", metaKey: true });

    const box = screen.getByRole("searchbox", { name: "Find in sonnet" });
    fireEvent.change(box, { target: { value: "error" } });
    expect(screen.getByRole("status").textContent).toBe("1 of 1");
    fireEvent.keyDown(box, { key: "Escape" });
    expect(screen.queryByRole("searchbox")).toBeNull();

    const find = within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "Find" });
    fireEvent.click(find);
    expect(screen.getByRole("searchbox", { name: "Find in sonnet" })).toBeDefined();
    expect(find.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(find);
    expect(screen.queryByRole("searchbox")).toBeNull();
  });

  it("on a narrow screen, where the header has no room for Find, offers it in the header's menu", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false }));
    await open("/terminals/t1", live);
    fireEvent.keyDown(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }), { key: "Enter" });
    const menu = await screen.findByRole("menu");
    expect(within(menu).queryByRole("menuitem", { name: "Open beside" })).toBeNull();

    fireEvent.click(within(menu).getByRole("menuitem", { name: "Find in scrollback" }));
    const box = await screen.findByRole("searchbox", { name: "Find in sonnet" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(document.activeElement).toBe(box);
  });

  it("leaves Ctrl+F inside the terminal to the program running there", async () => {
    await open("/terminals/t1", live);
    const inside = document.createElement("div");
    inside.className = "xterm";
    document.body.append(inside);
    fireEvent.keyDown(inside, { key: "f", ctrlKey: true });
    expect(screen.queryByRole("searchbox")).toBeNull();
    inside.remove();
  });
  describe("The top bar, the routes and the lenses", () => {
    it.each(["/", "/machines", "/settings", "/settings/machines", "/terminals/t1"])("mounts one top bar over the page on %s", async (path) => {
      mockActions();
      await open(path, live);
      const bars = screen.getAllByRole("navigation", { name: "Foundry" });
      expect(bars).toHaveLength(1);
      const top = bars[0].closest("header")!;
      expect(top.compareDocumentPosition(document.querySelector("main")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(within(top).queryByRole("button", { name: "Sessions" })).toBeNull();
      expect(within(top).getByRole("button", { name: "Jump to" })).toBeDefined();
      expect(within(top).getByRole("button", { name: "New task" })).toBeDefined();
      expect(within(top).getByRole("link", { name: /^Settings/ })).toBeDefined();
    });

    it("follows the route in the top bar: Flow is current on /, Machines, Director and Settings on their own pages", async () => {
      mockActions();
      const router = await open("/", live);
      const nav = () => within(screen.getByRole("navigation", { name: "Foundry" }));
      const links = () => [nav().getByRole("link", { name: /^Flow/ }), nav().getByRole("link", { name: /^Machines/ }), nav().getByRole("link", { name: "Director" }), nav().getByRole("link", { name: /^Settings/ })];
      const current = () => links().filter((l) => l.className.split(" ").includes("font-semibold")).map((l) => l.textContent);
      expect(current()).toEqual(["Flow"]);
      fireEvent.click(nav().getByRole("link", { name: /^Machines/ }));
      await waitFor(() => expect(router.state.location.pathname).toBe("/machines"));
      expect(current()).toEqual(["Machines"]);
      fireEvent.click(nav().getByRole("link", { name: "Director" }));
      await waitFor(() => expect(router.state.location.pathname).toBe("/director"));
      expect(current()).toEqual(["Director"]);
      fireEvent.click(nav().getByRole("link", { name: /^Settings/ }));
      await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/settings/));
      expect(current()).toEqual(["Settings"]);
      fireEvent.click(nav().getByRole("link", { name: /^Flow/ }));
      await waitFor(() => expect(router.state.location.pathname).toBe("/"));
      expect(current()).toEqual(["Flow"]);
    });

    it.each(["/", "/machines", "/settings"])("mounts the phone bar below the page on %s", async (path) => {
      mockActions();
      await open(path, live);
      const bar = screen.getByRole("navigation", { name: "Home" });
      expect(bar.className.split(" ")).toContain("md:hidden");
      expect(document.querySelector("main")!.lastElementChild).toBe(bar);
      expect(bar.hasAttribute("data-fleet")).toBe(true);
    });

    it("mounts no phone bar over an open terminal", async () => {
      mockActions();
      await open("/terminals/t1", live);
      expect(screen.queryByRole("navigation", { name: "Home" })).toBeNull();
    });

    it("shows the machines on /machines as a page of their own: a Machines heading, no task box, counts line or lens control", async () => {
      mockActions();
      await open("/machines", live);
      expect(await screen.findByRole("heading", { level: 1, name: "Machines" })).toBeDefined();
      expect(await screen.findByRole("article", { name: "studio" })).toBeDefined();
      expect(screen.queryByLabelText("What should Claude work on?")).toBeNull();
      expect(screen.queryByRole("navigation", { name: "View" })).toBeNull();
      expect(screen.queryByText(/\d+ sessions? ·/)).toBeNull();
      expect(screen.queryByRole("region", { name: "Working" })).toBeNull();
    });
  });

  describe("the Director page", () => {
    it("opens from the palette at /director, with the thread, and the palette says Here on it", async () => {
      const entry: DirectorThreadList["entries"][number] = { kind: "event", stamp: { seq: 1, by: ME }, at: "2026-12-20T09:05:00Z", event: { kind: "ruling_saved" }, text: "The finding stands.", work: OTHER };
      daemonActions({
        "GET /api/director/thread": () => json(200, { entries: [entry], paused: false } satisfies DirectorThreadList),
        "POST /api/machines/:id/director/work": () => json(503, { error: "laptop is offline", reason: "offline" }),
      });
      const router = await open("/machines", { ...live, settings: settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] }) });
      fireEvent.keyDown(window, { key: "k", metaKey: true });
      let palette = await screen.findByRole("dialog", { name: "Jump to" });
      fireEvent.click(within(within(palette).getByRole("navigation", { name: "Views" })).getByRole("button", { name: "Director" }));
      expect(await screen.findByRole("heading", { level: 1, name: "Director" })).toBeDefined();
      expect(router.state.location.pathname).toBe("/director");
      expect(await screen.findByText("The finding stands.")).toBeDefined();
      fireEvent.click(screen.getByRole("button", { name: "Show work" }));
      expect(await screen.findByText("This work is on laptop, which is offline.")).toBeDefined();

      fireEvent.keyDown(window, { key: "k", metaKey: true });
      palette = await screen.findByRole("dialog", { name: "Jump to" });
      const views = within(within(palette).getByRole("navigation", { name: "Views" })).getAllByRole("button");
      expect(views.filter((view) => view.getAttribute("aria-current") === "page").map((view) => view.textContent)).toEqual(["Director"]);
    });

    it("opens the conversation's terminal with no workspace record, under the name Director, with no way to changes or steps", async () => {
      mockActions();
      const record = session(ME, "ds", "dw", "dt", "working");
      await open("/terminals/dt", { ...live, records: [...live.records, terminal(ME, "dt", "dw", "running"), { ...record, body: { ...record.body, director_thread: true } } as AnyRecord] });
      const bar = await screen.findByRole("banner", { name: "Open terminal" });
      expect(within(bar).getByText("Director")).toBeDefined();
      expect(within(bar).queryByRole("button", { name: /^(Changes|Steps)/ })).toBeNull();
    });
  });

  describe("issues and pull requests in the palette", () => {
    it("lists a run from the Flow board under Issues and pull requests", async () => {
      mockActions();
      await open("/", { ...live, settings: settings({ projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }] }) });
      const run = { ...liveRun({ run: "o__r__1285__1", title: "find cards" }), pr_url: "https://github.com/o/r/pull/1300" };
      act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [run] } })));
      await screen.findByRole("article", { name: "find cards" });

      fireEvent.keyDown(window, { key: "k", metaKey: true });
      const palette = await screen.findByRole("dialog", { name: "Jump to" });
      fireEvent.change(within(palette).getByRole("combobox"), { target: { value: "#1285" } });
      const [first] = within(within(palette).getByRole("listbox")).getAllByRole("option");
      expect(first.textContent).toMatch(/^#1285 find cards/);
      expect(first.textContent).toContain("demo · Building · PR #1300");
      expect(within(palette).getByText("Issues and pull requests")).toBeDefined();
    });
  });

  describe("new session defaults and header", () => {
    const stored = settings({ accounts: { providers: {}, defaults: { provider: "claude", model: "sonnet", effort: "high" } } });

    it("opens New session from the tabs' + with the workspace's project, branch and machine in its header", async () => {
      mockActions();
      await open("/terminals/t1", { ...live, settings: settings({ projects: [{ id: "p1", name: "demo", repo: "/tmp/demo.git" }] }) });
      fireEvent.keyDown(screen.getByRole("button", { name: "New in fix login" }), { key: "Enter" });
      fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "New session…" }));

      const dialog = await screen.findByRole("dialog", { name: "New session" });
      expect(within(dialog).getByText("Workspace").parentElement!.textContent).toBe("Workspacedemo · fix-login · studio");
    });

    it("keeps New session open, named for its workspace, when the workspace drops out of the fleet", async () => {
      mockActions();
      await open("/terminals/t1", { ...live, settings: settings({ projects: [{ id: "p1", name: "demo", repo: "/tmp/demo.git" }] }) });
      fireEvent.keyDown(screen.getByRole("button", { name: "New in fix login" }), { key: "Enter" });
      fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "New session…" }));
      await screen.findByRole("dialog", { name: "New session" });

      const events = sockets("/api/events").at(-1)!;
      act(() => events.deliver(JSON.stringify({ ...live, records: [sample(ME, 1)] })));

      const dialog = await screen.findByRole("dialog", { name: "New session" });
      expect(within(dialog).getByText("Workspace").parentElement!.textContent).toBe("Workspacefix login");
    });

    it("starts a fresh New task draft on the stored default model and effort", async () => {
      mockActions();
      await open("/", { ...live, settings: settings({ accounts: { providers: {}, defaults: { provider: "claude", model: "sonnet", effort: "low" } } }) });
      fireEvent.click(screen.getByRole("button", { name: "New task" }));
      const dialog = await screen.findByRole("dialog", { name: "New task" });
      expect(within(dialog).getByRole("button", { name: "Model sonnet" })).toBeDefined();
      expect((within(dialog).getByRole("combobox", { name: "Effort" }) as HTMLSelectElement).value).toBe("low");
    });

    it("shows the stored default model and effort on New session's trigger for a workspace on the serving machine", async () => {
      mockActions();
      await open("/terminals/t1", { ...live, settings: stored });
      fireEvent.keyDown(screen.getByRole("button", { name: "New in fix login" }), { key: "Enter" });
      fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "New session…" }));
      const dialog = await screen.findByRole("dialog", { name: "New session" });
      expect(within(dialog).getByText("Claude · sonnet · high")).toBeDefined();
    });
  });
});

describe("App with a manual Vims workspace", () => {
  const vimsSettings = () =>
    settings({
      projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/demo" }],
      host: { vims: { kind: "vims", login: "", vcpu_limit: 8 } },
      project_host: { p1: { kind: "vims", on: false, paused: false, login: "", template: "tpl", gate_template: "" } },
    });
  async function mountVims() {
    mockActions();
    const fresh = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ["/"] }) });
    await fresh.load();
    const client = new QueryClient();
    client.setQueryData(machineQuery.queryKey, ME);
    render(
      <QueryClientProvider client={client}>
        <RouterProvider router={fresh} />
      </QueryClientProvider>,
    );
    const events = sockets("/api/events").at(-1)!;
    const send = (message: UiMessage) => act(() => events.deliver(JSON.stringify(message)));
    act(() => events.open());
    send({ type: "state", protocol: 1, records: [sample(ME, 1)], settings: vimsSettings(), held: { [ME]: { logins: [], skill: false, default: null, gateway: null, vims: true } } });
    return { fresh, send };
  }
  it("shows the board and its relay card instead of the first-run page, offers Vims in New task, and lists the workspace in the Vims card", async () => {
    const { fresh, send } = await mountVims();
    const relay: HostSession = {
      session: "sv1",
      generation: 1,
      owner: ME,
      workspace: "wv1",
      project: "p1",
      task: { kind: "manual" },
      state: "working",
      offset: 0,
      prompts: 1,
      steps: { launch: 1, capture: 0, kill: 0, wake: 0 },
      keyboard: { holder: "person" },
      power: "running",
    };
    send({
      type: "host_records",
      protocol: 1,
      sessions: [relay],
      workspaces: [{ workspace: "wv1", owner: ME, name: "foundry-manual-ab12", vims_id: "wsp_9f3a", project: "p1", branch: "tom/relay", source: "tpl", power: "running", vcpu: 2 }],
    });
    const card = await screen.findByRole("article", { name: "foundry-manual-ab12" });
    expect(within(screen.getByRole("region", { name: "Building" })).getByRole("article", { name: "foundry-manual-ab12" })).toBe(card);
    fireEvent.click(screen.getAllByRole("button", { name: "New task" })[0]);
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    const select = await within(dialog).findByRole("combobox", { name: "Machine" });
    expect(within(select).getByRole("option", { name: "Vims" })).toBeDefined();
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New task" })).toBeNull());

    await act(() => fresh.navigate({ to: "/machines" }));
    const pool = await screen.findByRole("article", { name: "Vims" });
    expect(within(within(pool).getByRole("list", { name: "Vims workspaces" })).getByText("foundry-manual-ab12")).toBeDefined();
    expect(within(pool).getByText("1 workspace · 1 session")).toBeDefined();
  });

  it("offers Vims in the machine select of the New task dialog the top bar opens", async () => {
    const { send } = await mountVims();
    send({ type: "host_records", protocol: 1, sessions: [], workspaces: [{ workspace: "wv1", owner: ME, name: "foundry-manual-ab12", vims_id: "wsp_9f3a", project: "p1", branch: "tom/relay", source: "tpl", power: "running", vcpu: 2 }] });
    fireEvent.click((await screen.findAllByRole("button", { name: "New task" }))[0]);
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    const select = await within(dialog).findByRole("combobox", { name: "Machine" });
    expect(within(select).getByRole("option", { name: "Vims" })).toBeDefined();
  });

  it("offers Vims in the machine select of the Launchpad when there are no workspaces at all", async () => {
    const { send } = await mountVims();
    send({ type: "host_records", protocol: 1, sessions: [], workspaces: [] });
    await screen.findByLabelText("What should Claude work on?");
    expect(screen.queryByRole("dialog", { name: "New task" })).toBeNull();
    const select = await screen.findByRole("combobox", { name: "Machine" });
    expect(within(select).getByRole("option", { name: "Vims" })).toBeDefined();
  });

  it("shows the Launchpad when the only manual workspace is removed", async () => {
    const { send } = await mountVims();
    const made = { workspace: "wv1", owner: ME, name: "foundry-manual-ab12", vims_id: "wsp_9f3a", project: "p1", branch: "tom/relay", source: "tpl", power: "running" as const, vcpu: 2 };
    send({ type: "host_records", protocol: 1, sessions: [], workspaces: [{ ...made, removed: true }] });
    await screen.findByLabelText("What should Claude work on?");
  });
});
