import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { Terminal, type ILink, type ILinkProvider } from "@xterm/xterm";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { machineQuery, type AnyRecord, type Briefs, type Changes, type HostSession, type Shipping, type UiMessage } from "./api";
import { router, routeTree } from "./App";
import { button, dangerButton, pressed, viewLook } from "./Modal";
import { keep, KEEP_AFTER, recall } from "./memory";
import { nextSteps } from "./next";
import { factoryStatus, ME, onCommit, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { FakeSocket, json, mockFetch, type Call } from "./test-utils";

const xtermScreen = vi.hoisted(() => ({ text: "cargo test: 1 error", links: null as ILinkProvider | null }));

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
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} } }));

let briefs: Briefs = {};
let attention: unknown[] = [];
let placements: unknown[] = [];
let preview: unknown = { pick: null, room: {}, reasons: [] };
let attentionFails = false;
let answered: string[] = [];
const quiet: Shipping = { branch: "b", pushed: false, unpushed: 0, pr: null, unreachable: false };
let shipping: Shipping = quiet;
let factoryNow: unknown;

function mockActions(...answers: (Response | Promise<Response>)[]): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      if (url.endsWith("/changes")) return json(200, { base: "main", commits: [], files: [] });
      if (url.endsWith("/api/briefs")) return json(200, briefs);
      if (url.endsWith("/pr")) return json(200, shipping);
      if (url.endsWith("/api/attention")) {
        answered.push(url);
        return attentionFails ? json(500, { error: "the store cannot be read" }) : json(200, { items: attention });
      }
      if (url.endsWith("/api/placements/preview")) return json(200, preview);
      if (url.endsWith("/api/placements")) {
        answered.push(url);
        return json(200, { requests: placements });
      }
      if (url.endsWith("/api/machines")) return json(200, { me: ME, machines: [] });
      if (/\/api\/machines\/[^/]+\/usage$/.test(url)) return json(200, { bucket_seconds: 3600, from: 0, to: 3600, points: [] });
      if (url.endsWith("/api/factory") && factoryNow !== undefined && init.method === undefined) return json(200, factoryNow);
      calls.push({ url, method: init.method ?? "GET", body: init.body ? JSON.parse(String(init.body)) : undefined });
      const next = answers.shift();
      if (!next) throw new Error("unexpected request");
      return next;
    }),
  );
  return calls;
}

const sockets = (path: string) => FakeSocket.all.filter((s) => s.url.endsWith(path));

beforeEach(() => {
  briefs = {};
  shipping = quiet;
  attention = [];
  placements = [];
  preview = { pick: null, room: {}, reasons: [] };
  attentionFails = false;
  answered = [];
  factoryNow = undefined;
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
    act(() => pane.end(1006));
    await new Promise((resolve) => setTimeout(resolve, 700));

    expect(sockets("/api/terminals/t1")).toHaveLength(1);
    expect(screen.getByText(/no longer running/i)).toBeDefined();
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
    machine: ME,
    machine_name: "this-mac",
    what: "this-mac has 2 GB of disk free",
    todo: "Free some disk, or archive workspaces you are done with",
    terminal: null,
    issue_url: null,
    pr_url: null,
  };
  const held = {
    id: "r1",
    project: "p1",
    name: "docs",
    state: "waiting",
    waiting_since: Date.now(),
    reasons: ["laptop: offline"],
    error: null,
  };
  const slot = () => document.querySelector("main")!.firstElementChild!;
  const list = () => screen.queryByRole("region", { name: "Sessions" });
  const topButton = () => within(screen.getByRole("navigation", { name: "Foundry" }).closest("header")!).getByRole("button", { name: "Sessions" });
  const sessions = () => {
    fireEvent.keyDown(window, { key: "b", metaKey: true });
    return within(screen.getByRole("region", { name: "Sessions" }));
  };

  const screens = [
    ["a wide screen", () => vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(min-width: 768px)" }))],
    ["a narrow screen", () => vi.stubGlobal("matchMedia", () => ({ matches: false }))],
    ["no matchMedia", () => {}],
  ] as const;

  const otherAlert = { ...diskLow, id: "gateway_unhealthy:" + ME, kind: "gateway_unhealthy", what: "The gateway cannot be checked" };
  const chip = (name: RegExp) => screen.queryByRole("link", { name });

  for (const [screenIs, size] of screens) {
    for (const path of ["/terminals/t1", "/", "/machines", "/shipping"]) {
      it(`with ${screenIs} on ${path}, puts neither the fleet alerts nor the waiting list in the strip`, async () => {
        size();
        attention = [diskLow];
        placements = [held];
        mockActions();
        await open(path, live);
        await waitFor(() => expect(answered.filter((u) => u.endsWith("/api/attention")).length).toBeGreaterThan(0));
        if (path === "/" || path === "/shipping") {
          await waitFor(() => expect(answered.filter((u) => u.endsWith("/api/placements")).length).toBeGreaterThan(0));
          await screen.findByRole("region", { name: "Waiting for a machine" });
        }
        if (path === "/") await screen.findByRole("region", { name: "Fleet alerts" });
        else await screen.findByRole("link", { name: "1 alert" });
        await act(() => new Promise((resolve) => setTimeout(resolve, 100)));
        expect(screen.queryByRole("region", { name: "Needs attention" })).toBeNull();
        expect(slot().querySelector("section")).toBeNull();
        expect(slot().contains(screen.queryByRole("region", { name: "Fleet alerts" }))).toBe(false);
        expect(slot().contains(screen.queryByRole("region", { name: "Waiting for a machine" }))).toBe(false);
        if (path !== "/" && path !== "/shipping") expect(screen.queryByRole("region", { name: "Waiting for a machine" })).toBeNull();
        if (path !== "/") expect(screen.queryByRole("region", { name: "Fleet alerts" })).toBeNull();
      });
    }
  }

  it("on the first-run page, where no board is mounted, the strip holds the waiting list and the Fleet alerts group, and no chip", async () => {
    attention = [diskLow];
    placements = [held];
    mockActions();
    await open("/", { type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() });
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    const waiting = await screen.findByRole("region", { name: "Waiting for a machine" });
    expect(within(group).getByText(diskLow.what)).toBeDefined();
    expect(slot().contains(group)).toBe(true);
    expect(slot().contains(waiting)).toBe(true);
    expect(chip(/^\d+ alerts?$/)).toBeNull();
  });

  it("gives the first-run page's Fleet alerts group a row of its own, so its one-line alerts have width", async () => {
    attention = [diskLow];
    mockActions();
    await open("/", { type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() });
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    const row = group.closest(".basis-full")!;
    expect(row).not.toBeNull();
    expect(slot().contains(row)).toBe(true);
    expect(row.className).toMatch(/\bpointer-events-auto\b/);
  });

  it("leaves the first-run page's strip empty while there are no alerts and nothing waits for a machine", async () => {
    mockActions();
    await open("/", { type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() });
    await waitFor(() => expect(answered.filter((u) => u.endsWith("/api/attention")).length).toBeGreaterThan(0));
    await waitFor(() => expect(answered.filter((u) => u.endsWith("/api/placements")).length).toBeGreaterThan(0));
    await act(() => new Promise((resolve) => setTimeout(resolve, 100)));
    expect(slot().childElementCount).toBe(0);
  });

  it("with only a run the Factory view holds listed, has no Needs you section on /, and no chip or dot on /machines", async () => {
    attention = [{ ...diskLow, id: "run_stuck:r1", kind: "run_stuck" }];
    mockActions();
    await open("/", live);
    await waitFor(() => expect(answered.filter((u) => u.endsWith("/api/attention")).length).toBeGreaterThan(0));
    await act(() => new Promise((resolve) => setTimeout(resolve, 100)));
    expect(screen.queryByRole("region", { name: "Needs you" })).toBeNull();
    cleanup();
    answered = [];
    await open("/machines", live);
    await waitFor(() => expect(answered.filter((u) => u.endsWith("/api/attention")).length).toBeGreaterThan(0));
    await act(() => new Promise((resolve) => setTimeout(resolve, 100)));
    expect(chip(/^\d+ alerts?$|^Alerts unread$/)).toBeNull();
    const board = within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: /^Board/ });
    expect(board.querySelector(".bg-neutral-400")).toBeNull();
  });

  it("off the board, says the alerts could not be read, in the chip and on the Board link's dot, when the first read fails", async () => {
    attentionFails = true;
    mockActions();
    await open("/machines", live);
    const unread = await screen.findByRole("link", { name: "Alerts unread" });
    expect(unread.getAttribute("href")).toBe("/");
    expect(slot().contains(unread)).toBe(true);
    const board = within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: /^Board/ });
    expect(board.textContent).toContain(", fleet alerts could not be read");
    expect(board.querySelector(".bg-neutral-400")).not.toBeNull();
  });

  it("opens the changes sheet for a held-up run's workspace from its Changes button on /factory", async () => {
    mockActions(factoryOverview(), factoryOverview(), factoryOverview());
    await open("/factory", live);
    await screen.findByRole("heading", { name: "Factory" });
    const status = { ...heldStatus(2), held_up: [{ run: "original-solutions__foundry__170__1", kind: "stuck", reason: "gate red", workspaces: ["w1"] }] };
    act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status })));
    fireEvent.click(await screen.findByRole("button", { name: "Changes in fix login" }));
    expect(await screen.findByRole("dialog", { name: /changes in fix login/i })).toBeDefined();
  });

  for (const path of ["/terminals/t1", "/machines", "/factory", "/shipping", "/timeline"]) {
    it(`on ${path}, says how many fleet alerts there are in a chip beside the strip that goes to the board`, async () => {
      attention = [diskLow];
      mockActions();
      await open(path, live);
      const one = await screen.findByRole("link", { name: "1 alert" });
      expect(slot().contains(one)).toBe(true);
      expect(one.getAttribute("href")).toBe("/");
      expect(one.className).toMatch(/\bpointer-events-auto\b/);
      expect(one.className).toMatch(/neutral/);
      expect(one.className).not.toMatch(/amber/);
    });
  }

  it("counts the chip's alerts, leaving out the kinds the Factory view holds", async () => {
    attention = [diskLow, otherAlert, { ...diskLow, id: "run_stuck:r1", kind: "run_stuck" }, { ...diskLow, id: "factory_idle:p1", kind: "factory_idle" }];
    mockActions();
    await open("/machines", live);
    expect(await screen.findByRole("link", { name: "2 alerts" })).toBeDefined();
  });

  it("has no chip on / or while there are no fleet alerts", async () => {
    attention = [diskLow];
    mockActions();
    await open("/", live);
    await screen.findByRole("region", { name: "Fleet alerts" });
    expect(chip(/^\d+ alerts?$/)).toBeNull();
    cleanup();
    attention = [];
    await open("/machines", live);
    await screen.findByRole("navigation", { name: "Foundry" });
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(chip(/^\d+ alerts?$/)).toBeNull();
  });

  it("hands the top bar the same count, so the Board link carries its grey dot", async () => {
    attention = [diskLow];
    mockActions();
    await open("/machines", live);
    const board = within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: /^Board/ });
    await waitFor(() => expect(board.textContent).toContain(", 1 fleet alert"));
  });

  it("shows the fleet alerts in the Needs you section of the board", async () => {
    attention = [diskLow];
    mockActions();
    await open("/", live);
    const needs = await screen.findByRole("region", { name: "Needs you" });
    expect(within(within(needs).getByRole("region", { name: "Fleet alerts" })).getByText(diskLow.what)).toBeDefined();
  });

  it("puts the waiting list under the board's task box", async () => {
    placements = [held];
    mockActions();
    await open("/", live);
    const waiting = await screen.findByRole("region", { name: "Waiting for a machine" });
    const task = screen.getByRole("textbox", { name: "New task" });
    expect(task.compareDocumentPosition(waiting) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(slot().contains(waiting)).toBe(false);
  });

  for (const [screenIs, size] of screens) {
    it(`with ${screenIs}, takes no room in the page while nothing needs attention or waits, and at most half of it otherwise`, async () => {
      size();
      mockActions();
      await open("/terminals/t1", live);
      await waitFor(() => expect(slot().className).toMatch(/\bempty:hidden\b/));
      expect(slot().className).toMatch(/\bshrink-0\b/);
      expect(slot().className).toMatch(/\bmax-h-\[50dvh\]/);
      expect(slot().className).toMatch(/\boverflow-y-auto\b/);
      expect(slot().childElementCount).toBe(0);
    });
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

    act(() => sockets("/api/events").at(-1)!.end(1006));

    expect(screen.getByRole("status").textContent).toContain("Lost the daemon");
    expect(screen.getAllByText("fix login").length).toBeGreaterThan(0);
    expect(document.querySelector("[data-stale]")).not.toBeNull();

    await act(() => new Promise((resolve) => setTimeout(resolve, 600)));
    const again = sockets("/api/events").at(-1)!;
    act(() => again.open());
    act(() => again.deliver(JSON.stringify(live)));

    expect(document.querySelector("[data-stale]")).toBeNull();
    expect(screen.getByRole("status").textContent).toContain("Back after");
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

    act(() => sockets("/api/events").at(-1)!.end(1006));
    expect(screen.getByRole("status").textContent).toContain("Lost the daemon");
    expect(unmoved()).toBe(true);
    expect(screen.getByRole("button", { name: "New task" }).closest("[data-stale]")).not.toBeNull();
    expect(screen.getByLabelText("Open terminal").closest("[data-stale]")).not.toBeNull();
    expect(pane.closest("[data-stale]")).toBeNull();

    await act(() => new Promise((resolve) => setTimeout(resolve, 600)));
    const again = sockets("/api/events").at(-1)!;
    act(() => again.open());
    act(() => again.deliver(JSON.stringify(live)));
    expect(screen.getByRole("status").textContent).toContain("Back after");
    expect(unmoved()).toBe(true);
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
    act(() => events.deliver(JSON.stringify({ ...live, records: [...live.records, workspace(ME, "w2", "add search")] })));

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

  it("keeps the Quiet lane's sweep from acting on a remembered fleet until the daemon's state arrives", async () => {
    mockActions();
    const remembered = [...live.records, terminal(ME, "t3", "w1", "exited", { exit_code: 0 }), workspace(ME, "w2", "fix logout")];
    keep({ records: remembered, settings: live.settings, synced: true, held: {}, capabilities: {} }, Date.now() - 180_000);
    const events = await before("/");
    const sweep = () => [within(screen.getByRole("region", { name: "Quiet" })).getByRole("button", { name: "Clear 1 ended" }), within(screen.getByRole("region", { name: "Quiet" })).getByRole("button", { name: "Archive 1 empty" })];
    expect(sweep().map((b) => b.hasAttribute("disabled"))).toEqual([true, true]);

    act(() => events.open());
    act(() => events.deliver(JSON.stringify({ ...live, records: remembered })));

    expect(sweep().map((b) => b.hasAttribute("disabled"))).toEqual([false, false]);
  });

  it("keeps the Quiet lane's sweep waiting while the link to the daemon is lost, until it sends again", async () => {
    mockActions();
    const swept = { ...live, records: [...live.records, terminal(ME, "t3", "w1", "exited", { exit_code: 0 }), workspace(ME, "w2", "fix logout")] };
    await open("/", swept);
    const sweep = () => [within(screen.getByRole("region", { name: "Quiet" })).getByRole("button", { name: "Clear 1 ended" }), within(screen.getByRole("region", { name: "Quiet" })).getByRole("button", { name: "Archive 1 empty" })];
    expect(sweep().map((b) => b.hasAttribute("disabled"))).toEqual([false, false]);

    act(() => sockets("/api/events").at(-1)!.end(1006));
    expect(sweep().map((b) => b.hasAttribute("disabled"))).toEqual([true, true]);

    await act(() => new Promise((resolve) => setTimeout(resolve, 600)));
    const again = sockets("/api/events").at(-1)!;
    act(() => again.open());
    act(() => again.deliver(JSON.stringify(swept)));
    expect(sweep().map((b) => b.hasAttribute("disabled"))).toEqual([false, false]);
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

  it("names the open session by its first prompt on its tab in the header and in the Sessions list, and says what it is doing", async () => {
    briefs = { s1: { title: "fix the login bug", now: { kind: "tool", tool: "Edit", text: "Edit src/login.ts" } } };
    mockActions();
    await open("/terminals/t1", live);

    const header = screen.getByLabelText("Open terminal");
    expect(await within(header).findByRole("tab", { name: /fix the login bug/, selected: true })).toBeDefined();
    expect(sessions().getByText("Edit src/login.ts")).toBeDefined();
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

  it("opens the Sessions list from the top bar's button and from Cmd+B, floating over the page, and closes it on a pick, on Escape or on a press in the page", async () => {
    const router = await open("/terminals/t1", live);
    const button = topButton();
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(list()).toBeNull();

    fireEvent.click(button);
    expect(button.getAttribute("aria-expanded")).toBe("true");
    expect(within(list()!).getByRole("link", { name: "fix login / sonnet: Working" }).getAttribute("aria-current")).toBe("page");
    fireEvent.click(button);
    expect(list()).toBeNull();

    fireEvent.keyDown(window, { key: "b", metaKey: true });
    expect(button.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(within(list()!).getByRole("link", { name: "fix login / shell: Open" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    expect(list()).toBeNull();

    fireEvent.keyDown(window, { key: "b", metaKey: true });
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    expect(list()).toBeNull();
    expect(document.activeElement).toBe(button);

    fireEvent.keyDown(window, { key: "b", metaKey: true });
    fireEvent.pointerDown(document.querySelector("main")!);
    expect(list()).toBeNull();

    fireEvent.keyDown(window, { key: "b", metaKey: true });
    fireEvent.keyDown(window, { key: "b", metaKey: true });
    expect(list()).toBeNull();
  });

  it("docks the Sessions list beside the page as the stored preference says, in the flow before the page, where a pick leaves it open", async () => {
    localStorage.setItem("foundry.sessions", "docked");
    const router = await open("/terminals/t1", live);
    expect(list()).not.toBeNull();
    expect(document.activeElement).toBe(document.body);
    const main = document.querySelector("main")!;
    expect(list()!.compareDocumentPosition(main) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(list()!.parentElement!.parentElement).toBe(main.parentElement);
    expect(list()!.parentElement!.className.split(" ")).not.toContain("absolute");

    fireEvent.click(within(list()!).getByRole("link", { name: "fix login / shell: Open" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.pointerDown(main);
    expect(list()).not.toBeNull();

    fireEvent.keyDown(window, { key: "b", metaKey: true });
    expect(list()).toBeNull();
    fireEvent.click(topButton());
    expect(list()).not.toBeNull();
    fireEvent.click(within(list()!).getByRole("button", { name: "Undock" }));
    expect(localStorage.getItem("foundry.sessions")).toBe("flyout");
    expect(list()!.parentElement!.className.split(" ")).toContain("absolute");
  });

  it("floats the Sessions list over the page, at its left edge, so a split's terminals keep their width", async () => {
    await open("/terminals/t1", live);
    fireEvent.click(topButton());
    expect(list()!.parentElement!.className.split(" ")).toEqual(expect.arrayContaining(["absolute", "left-0"]));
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

  it("heads the page over an open terminal with the next one that needs you, not its header, and goes to it with its link or Cmd+J", async () => {
    mockActions();
    const router = await open("/terminals/t1", asking);

    const next = screen.getByRole("link", { name: "Next that needs you: tidy cart / opus, 1 more needs you" });
    expect(slot().contains(next)).toBe(true);
    expect(within(screen.getByLabelText("Open terminal")).queryByRole("link", { name: /^Next that needs you/ })).toBeNull();

    fireEvent.keyDown(window, { key: "j", metaKey: true });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t3"));
    expect(screen.getByRole("link", { name: "Next that needs you: fix login / sonnet, 1 more needs you" })).toBeDefined();
    fireEvent.keyDown(window, { key: "j", metaKey: true });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
  });

  for (const path of ["/machines", "/factory", "/shipping", "/timeline"]) {
    it(`heads ${path} with the first that needs you, one way into them that every view shares`, async () => {
      mockActions();
      await open(path, asking);
      const first = screen.getByRole("link", { name: "Next that needs you: fix login / sonnet, 2 need you" });
      expect(slot().contains(first)).toBe(true);
      expect(first.getAttribute("href")).toBe("/terminals/t1");
      expect(screen.queryByRole("link", { name: /^Go through/ })).toBeNull();
    });
  }

  it("shows no strip to the next that needs you on /, where the Needs you section is the queue", async () => {
    mockActions();
    await open("/", asking);
    await screen.findByRole("region", { name: "Needs you" });
    expect(screen.queryByRole("link", { name: /^Next that needs you/ })).toBeNull();
  });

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

  it("says so on Cmd+J when nothing needs you, and keeps the key from the browser (Chrome's would open Downloads)", async () => {
    mockActions();
    const router = await open("/machines", live);
    const key = new KeyboardEvent("keydown", { key: "j", metaKey: true, bubbles: true, cancelable: true });
    act(() => void window.dispatchEvent(key));
    expect(key.defaultPrevented).toBe(true);
    expect((await screen.findByText("Nothing needs you")).getAttribute("role")).toBe("status");
    expect(router.state.location.pathname).toBe("/machines");
  });

  it("says nothing else needs you on Cmd+J from the only terminal that does, and takes the line away after 2.5 s", async () => {
    mockActions();
    const onlyMe = { ...asking, records: asking.records.map((r) => (r.kind === "session" && r.body.id === "s3" ? { ...r, body: { ...r.body, state: "idle" as const } } : r)) };
    const router = await open("/terminals/t1", onlyMe);
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      fireEvent.keyDown(window, { key: "j", metaKey: true });
      expect((await screen.findByText("Nothing else needs you")).getAttribute("role")).toBe("status");
      expect(screen.queryByText("Nothing needs you")).toBeNull();
      expect(router.state.location.pathname).toBe("/terminals/t1");
      act(() => void vi.advanceTimersByTime(2400));
      expect(screen.getByText("Nothing else needs you")).toBeDefined();
      act(() => void vi.advanceTimersByTime(200));
      expect(screen.queryByText("Nothing else needs you")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("opens the jump palette on Cmd+K, filters as you type and opens the pick with Enter", async () => {
    const router = await open("/", live);
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");
    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(
      expect.arrayContaining([expect.stringContaining("fix login / sonnet"), expect.stringContaining("fix login / shell"), expect.stringContaining("New shell in fix login")]),
    );

    fireEvent.change(input, { target: { value: "login shell" } });
    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([
      expect.stringContaining("fix login / shell"),
      expect.stringContaining("New shell in fix login"),
      expect.stringContaining("New task “login shell”"),
    ]);
    expect(within(dialog).getAllByRole("option")[0].getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(input, { key: "Enter" });

    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByText("shell", { selector: "header *" })).toBeDefined();
  });

  it("moves the pick with the arrow keys and says when nothing matches", async () => {
    const router = await open("/", live);
    fireEvent.click(screen.getByRole("button", { name: /jump to a session or shell/i }));
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");

    const options = within(dialog).getAllByRole("option");
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(input.getAttribute("aria-activedescendant")).toBe(options.at(-1)!.id);
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(input.getAttribute("aria-activedescendant")).toBe(within(dialog).getAllByRole("option")[1].id);
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const again = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(again).getByRole("combobox"), { target: { value: "zzz" } });
    expect(within(again).getByText(/nothing matches/i)).toBeDefined();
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

  it("shows the board with nothing open, and opens a card's changes sheet from its right-click menu", async () => {
    mockActions();
    await open("/", live);
    const card = screen.getByRole("article", { name: "fix login" });
    expect(within(screen.getByRole("region", { name: "Working" })).getByRole("article", { name: "fix login" })).toBe(card);
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.contextMenu(card);
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Changes in fix login" }));
    expect(await screen.findByRole("dialog", { name: /changes in fix login/i })).toBeDefined();
  });

  describe("On a phone, the Sessions page", () => {
    const phone = () => vi.stubGlobal("matchMedia", () => ({ matches: false }));
    const bar = () => within(screen.getByRole("navigation", { name: "Home" }));
    const tab = () => bar().getByRole("button", { name: "Sessions" });
    const page = () => screen.queryByRole("region", { name: "Sessions" });

    it("shows the Sessions list as the page between the top bar and the bottom bar, not as a sheet over the screen", async () => {
      phone();
      mockActions();
      await open("/", live);
      expect(page()).toBeNull();

      fireEvent.click(tab());

      const sessions = page()!;
      const main = document.querySelector("main")!;
      expect(main.contains(sessions)).toBe(true);
      expect(sessions.compareDocumentPosition(screen.getByRole("navigation", { name: "Home" })) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      for (let up: Element | null = sessions; up && up !== main; up = up.parentElement) expect(up.className.split(" ")).not.toEqual(expect.arrayContaining(["fixed"]));
      expect(within(sessions).getByRole("link", { name: "fix login / sonnet: Working" })).toBeDefined();
      expect(screen.queryByRole("region", { name: "Working" })).toBeNull();
    });

    it("keeps the bottom bar visible with the Sessions tab as the current page, and no place tab", async () => {
      phone();
      mockActions();
      await open("/", live);
      fireEvent.click(tab());

      expect(page()).not.toBeNull();
      expect(screen.getByRole("navigation", { name: "Home" })).toBeDefined();
      expect(tab().getAttribute("aria-current")).toBe("page");
      for (const name of ["Board", "Factory", "Machines"]) expect(bar().getByRole("link", { name }).getAttribute("aria-current")).toBeNull();
    });

    it.each([
      ["Board", "/", "Working"],
      ["Factory", "/factory", "Factory"],
      ["Machines", "/machines", "Machines"],
    ])("shows %s in its place when its tab is tapped, from %s too", async (name, to, heading) => {
      phone();
      mockActions();
      const router = await open(to, live);
      if (name !== "Board") expect(await screen.findByRole("heading", { name: heading })).toBeDefined();
      fireEvent.click(tab());
      expect(page()).not.toBeNull();
      if (name !== "Board") expect(screen.queryByRole("heading", { name: heading })).toBeNull();

      fireEvent.click(bar().getByRole("link", { name }));

      await waitFor(() => expect(page()).toBeNull());
      expect(router.state.location.pathname).toBe(to);
      expect(tab().getAttribute("aria-current")).toBeNull();
      expect(bar().getByRole("link", { name }).getAttribute("aria-current")).toBe("page");
      expect(heading === "Working" ? screen.getByRole("region", { name: heading }) : await screen.findByRole("heading", { name: heading })).toBeDefined();
    });

    it("shows each place from the Sessions page opened on another place", async () => {
      phone();
      mockActions();
      const router = await open("/machines", live);
      fireEvent.click(tab());
      fireEvent.click(bar().getByRole("link", { name: "Board" }));
      await waitFor(() => expect(router.state.location.pathname).toBe("/"));
      expect(page()).toBeNull();
      expect(await screen.findByRole("region", { name: "Working" })).toBeDefined();
    });

    it("has no close button and no Dock toggle, and Sessions again leaves the page as it is", async () => {
      phone();
      mockActions();
      await open("/", live);
      fireEvent.click(tab());

      expect(within(page()!).queryByRole("button", { name: /close|dock/i })).toBeNull();
      expect(screen.queryByRole("button", { name: /close/i })).toBeNull();
      fireEvent.click(tab());
      expect(page()).not.toBeNull();
    });

    it("opens the terminal of a row picked and takes the page away, the bottom bar going with the terminal", async () => {
      phone();
      mockActions();
      const router = await open("/", live);
      fireEvent.click(tab());

      fireEvent.click(within(page()!).getByRole("link", { name: "fix login / shell: Open" }));

      await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
      expect(page()).toBeNull();
    });

    it("closes with any change of address, Back included, and does not come back with it", async () => {
      phone();
      mockActions();
      const router = await open("/", live);
      fireEvent.click(tab());
      await act(() => router.navigate({ to: "/shipping" }));
      expect(page()).toBeNull();
      await act(() => router.navigate({ to: "/" }));
      expect(page()).toBeNull();
    });

    it("opens from the open terminal's Sessions button, which leaves the terminal for the page with the bottom bar", async () => {
      phone();
      mockActions();
      const router = await open("/terminals/t1", live);
      expect(screen.queryByRole("navigation", { name: "Home" })).toBeNull();

      fireEvent.click(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "Sessions" }));

      await waitFor(() => expect(router.state.location.pathname).toBe("/"));
      await waitFor(() => expect(page()).not.toBeNull());
      expect(tab().getAttribute("aria-current")).toBe("page");
      expect(screen.getByRole("navigation", { name: "Home" })).toBeDefined();
    });

    it("opens from the first-run page's menu button", async () => {
      phone();
      mockActions();
      await open("/", { ...live, records: [sample(ME, 1)] });
      expect(screen.getByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
      const menu = within(document.querySelector("main")!).getAllByRole("button", { name: "Sessions" }).filter((b) => b !== tab());
      expect(menu).toHaveLength(1);
      fireEvent.click(menu[0]);
      expect(page()).not.toBeNull();
      expect(tab().getAttribute("aria-current")).toBe("page");
      expect(screen.queryByRole("heading", { name: "What should Claude work on?" })).toBeNull();
    });

    it("takes Settings' own content away while the page shows", async () => {
      phone();
      factoryNow = { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" }, projects: [] };
      mockActions();
      await open("/settings", live);
      expect(await screen.findByRole("spinbutton", { name: "Runs at once" })).toBeDefined();
      fireEvent.click(tab());
      expect(page()).not.toBeNull();
      expect(screen.queryByRole("spinbutton", { name: "Runs at once" })).toBeNull();
      expect(screen.queryByRole("navigation", { name: "Settings" })).toBeNull();
    });

    it("does not dock the list on a phone, whatever the stored preference says: the page is the only list", async () => {
      localStorage.setItem("foundry.sessions", "docked");
      phone();
      mockActions();
      await open("/", live);
      expect(page()).toBeNull();
      fireEvent.click(tab());
      expect(screen.getAllByRole("region", { name: "Sessions" })).toHaveLength(1);
    });

    it("opens from Cmd+B and the palette's Sessions entry, and Cmd+B again closes it", async () => {
      phone();
      mockActions();
      await open("/", live);
      fireEvent.keyDown(window, { key: "b", metaKey: true });
      expect(page()).not.toBeNull();
      fireEvent.keyDown(window, { key: "b", metaKey: true });
      expect(page()).toBeNull();

      fireEvent.keyDown(window, { key: "k", metaKey: true });
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "sessions" } });
      fireEvent.keyDown(within(dialog).getByRole("combobox"), { key: "Enter" });
      await waitFor(() => expect(page()).not.toBeNull());
    });
  });

  it("offers Sessions in the palette with its key, and toggles the list from it on a wide screen", async () => {
    mockActions();
    await open("/", live);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "sessions" } });
    const option = within(dialog).getByRole("option", { name: /^Sessions/ });
    expect(option.textContent).toMatch(/(⌘B|Ctrl B)/);
    expect(within(dialog).queryByRole("option", { name: /sidebar/i })).toBeNull();
    fireEvent.keyDown(within(dialog).getByRole("combobox"), { key: "Enter" });
    await waitFor(() => expect(list()).not.toBeNull());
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
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: sample(ME, 2, { load: 0.9 }) })));
    expect(within(card).getByRole("img", { name: /load per core/i }).querySelector("polyline")?.getAttribute("points")?.split(" ")).toHaveLength(2);
    expect(within(card).getByText(/heard just now/)).toBeDefined();

    fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: "Board" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(await screen.findByRole("region", { name: "Working" })).toBeDefined();
  });

  it("lists this machine's own session in the Sessions list when the machine list does not hold this machine", async () => {
    mockActions();
    await open(
      "/",
      {
        type: "state",
        protocol: 1,
        records: [sample("c", 1), workspace("c", "w9", "still here"), terminal("c", "t9", "w9", "running"), session("c", "s9", "w9", "t9", "waiting_for_you", { model: "sonnet" })],
        settings: settings(),
      },
      "c",
    );

    expect(await sessions().findByRole("link", { name: "still here / sonnet: Needs you" })).toBeDefined();
  });

  it("lists this machine's own session in the Sessions list once the machine query answers after the state, with no record arriving", async () => {
    mockActions();
    const answered = fetch;
    let answer: (response: Response) => void = () => {};
    vi.stubGlobal(
      "fetch",
      vi.fn((url: string, init?: RequestInit) => (url.endsWith("/api/machine") ? new Promise<Response>((resolve) => (answer = resolve)) : answered(url, init))),
    );
    await open(
      "/",
      {
        type: "state",
        protocol: 1,
        records: [sample("c", 1), workspace("c", "w9", "still here"), terminal("c", "t9", "w9", "running"), session("c", "s9", "w9", "t9", "waiting_for_you")],
        settings: settings(),
      },
      null,
    );
    const rows = sessions();
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(rows.queryByRole("link", { name: /^still here/ })).toBeNull();

    await act(async () => answer(json(200, { id: "c" })));
    expect(await rows.findByRole("link", { name: "still here / opus: Needs you" })).toBeDefined();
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

  it("marks the Settings link in the top bar, and sends it to Settings → Machines, when a machine has a release waiting", async () => {
    mockActions();
    const waiting = sample(ME, 2) as AnyRecord & { kind: "machine_sample" };
    await open("/", { ...live, records: [{ ...waiting, body: { ...waiting.body, version: "0.9.0", update_ready: "v0.9.1" } }, ...live.records.slice(1)] });
    const link = await screen.findByRole("link", { name: "Settings, release waiting" });
    expect(link.getAttribute("href")).toBe("/settings/machines");
    expect(document.querySelector("main")!.contains(link)).toBe(false);
    expect(screen.queryByRole("link", { name: /Release waiting/ })).toBeNull();
  });

  it("starts a task from a machine's card in the New task dialog, with no button on the head for it", async () => {
    const calls = mockActions(json(202, { request: "r1", reasons: [] }));
    preview = { pick: OTHER, room: { [OTHER]: { kind: "pick" }, [ME]: { kind: "room" } }, reasons: [] };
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

  const factoryOverview = (status: unknown = null) =>
    json(200, {
      settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high" },
      projects: [{ id: "p1", name: "demo", factory: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }, writer: null, status }],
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
  });

  it("shows the Factory view at /factory in place of the board, and a factory_status reaches it", async () => {
    mockActions(factoryOverview(), factoryOverview(), factoryOverview());
    await open("/factory", live);
    expect(await screen.findByRole("heading", { name: "Factory" })).toBeDefined();
    expect(await screen.findByText("No status yet")).toBeDefined();
    expect(screen.queryByRole("radiogroup", { name: "View" })).toBeNull();

    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: heldStatus(9) })));
    expect(await screen.findByText(/Holds the lease at generation 9/)).toBeDefined();
  });

  it("does not mark a Slots row dead for a session with no record in a remembered fleet, until the daemon's state arrives", async () => {
    const running = { ...heldStatus(9), runs: [{ run: "acme__demo__9__1", title: "Run 9", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 3, workspaces: [], sessions: ["s9"], holds_slot: true, holds_gate: false }] };
    mockActions();
    factoryNow = {
      settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high" },
      projects: [{ id: "p1", name: "demo", factory: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }, writer: null, status: running }],
    };
    keep({ records: live.records, settings: live.settings, synced: true, held: {}, capabilities: {} }, Date.now() - 180_000);
    const events = await before("/factory");
    const slots = await screen.findByRole("region", { name: "Slots" });
    expect(within(slots).getAllByRole("listitem")[0].textContent).toContain("building");
    expect(within(slots).getAllByRole("listitem")[0].textContent).not.toContain("dead");
    expect(within(slots).queryByRole("button", { name: /dead run/ })).toBeNull();

    act(() => events.open());
    act(() => events.deliver(JSON.stringify(live)));
    await waitFor(() => expect(within(screen.getByRole("region", { name: "Slots" })).getAllByRole("listitem")[0].textContent).toContain("dead"));
    expect(within(screen.getByRole("region", { name: "Slots" })).getByRole("button", { name: /dead run/ })).toBeDefined();
  });

  it("shows the Factory view, not the launchpad, at /factory for a fleet with no workspaces", async () => {
    mockActions(factoryOverview());
    await open("/factory", { type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() });
    expect(await screen.findByRole("heading", { name: "Factory" })).toBeDefined();
    expect(screen.queryByText("What should Claude work on?")).toBeNull();
  });

  it("keeps the board working after a factory_status or a message it does not know", async () => {
    mockActions();
    await open("/", live);
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: heldStatus(2) })));
    act(() => events.deliver(JSON.stringify({ type: "something_new", protocol: 6 })));
    expect(await screen.findByRole("navigation", { name: "View" })).toBeDefined();
  });

  it("marks a factory run's workspace on the board and in the Sessions list once its status arrives", async () => {
    mockActions();
    await open("/", live);
    expect(await screen.findByRole("article", { name: "fix login" })).toBeDefined();
    expect(screen.queryByRole("link", { name: "factory #162" })).toBeNull();
    const run = { run: "original-solutions__foundry__162__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: ["w1"], sessions: ["s1"] };
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [run] } })));
    expect(await within(screen.getByRole("article", { name: "fix login" })).findByRole("link", { name: "factory #162" })).toBeDefined();
    expect(within(sessions().getByRole("link", { name: /^fix login \/ sonnet/ })).getByText("#162")).toBeDefined();
  });

  it("leaves a live factory run's stuck session out of the tab's title and raises no alert for it, as the board does", async () => {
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
    await waitFor(() => expect(screen.getByText("Quiet 10+ min")).toBeDefined());
    expect(document.title).toBe("Foundry");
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
    await waitFor(() => expect(screen.getByText("Quiet 10+ min")).toBeDefined());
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

  it("does not count an open, quiet factory session as one more that needs you", async () => {
    mockActions();
    const records = [...live.records, workspace(ME, "w2", "tidy"), terminal(ME, "t9", "w2", "running"), session(ME, "s9", "w2", "t9", "waiting_for_you")];
    await open("/terminals/t1", { ...live, records });
    const run = { run: "original-solutions__foundry__162__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: ["w1"], sessions: ["s1"] };
    const events = sockets("/api/events").at(-1)!;
    act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [run] } })));
    act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: session(ME, "s1", "w1", "t1", "stuck", { model: "sonnet", version: 2 }) })));
    const strip = await screen.findByRole("link", { name: /^Next that needs you/ });
    await waitFor(() => expect(strip.textContent).toContain("1 needs you"));
    expect(strip.textContent).not.toContain("more");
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

  it("gives the Projects dialog each project's factory settings from the events socket, and follows a later settings message", async () => {
    mockActions();
    await open("/", {
      type: "state",
      protocol: 1,
      records: [sample(ME, 1)],
      settings: settings({ project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" } } }),
    });
    fireEvent.click(screen.getByRole("button", { name: "Projects" }));
    const dialog = await screen.findByRole("dialog", { name: "Projects" });
    expect(within(dialog).getByRole("switch", { name: "Factory for demo" }).getAttribute("aria-checked")).toBe("true");
    expect((within(dialog).getByLabelText("GitHub logins for demo") as HTMLInputElement).value).toBe("bot");
    expect((within(dialog).getByLabelText("Pause claims for demo") as HTMLInputElement).checked).toBe(true);

    const events = sockets("/api/events").at(-1)!;
    act(() =>
      events.deliver(
        JSON.stringify({ type: "settings", protocol: 1, settings: settings({ seq: 2, project_factory: { p1: { on: false, logins: ["ops"], login: "ops", paused: false, priority: "normal" } } }) }),
      ),
    );
    await waitFor(() => expect(within(dialog).getByRole("switch", { name: "Factory for demo" }).getAttribute("aria-checked")).toBe("false"));
    expect((within(dialog).getByLabelText("GitHub logins for demo") as HTMLInputElement).value).toBe("ops");
    expect((within(dialog).getByLabelText("Pause claims for demo") as HTMLInputElement).checked).toBe(false);
  });

  it("offers no factory controls from the fleet this browser remembers, only once the daemon's own settings arrive", async () => {
    mockActions();
    const remembered = settings({ project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } });
    keep({ records: live.records, settings: remembered, synced: true, held: {}, capabilities: {} }, Date.now() - 180_000);
    const events = await before("/");
    fireEvent.focus(screen.getByRole("textbox", { name: "New task" }));
    fireEvent.click(screen.getByRole("button", { name: "Projects" }));
    const dialog = await screen.findByRole("dialog", { name: "Projects" });
    expect(within(dialog).queryByRole("switch", { name: "Factory for demo" })).toBeNull();
    expect(within(dialog).queryByLabelText("Pause claims for demo")).toBeNull();

    act(() => events.open());
    act(() => events.deliver(JSON.stringify({ ...live, settings: settings({ seq: 2, project_factory: { p1: { on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } }) })));
    await waitFor(() => expect(within(dialog).getByRole("switch", { name: "Factory for demo" }).getAttribute("aria-checked")).toBe("false"));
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
      const opener = screen.getByRole("button", { name: /jump to a session or shell/i });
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
      fireEvent.keyDown(within(dialog).getByRole("combobox"), { key: "Enter" });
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
    arrive(workspace(ME, "w9", "add search"));
    arrive(terminal(ME, "t8", "w9", "running"));
    arrive(terminal(ME, "t9", "w9", "running"));
    arrive(session(ME, "s9", "w9", "t9", "starting"));

    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([expect.stringMatching(/^opus/), expect.stringMatching(/^shell/)]);
    expect(screen.getAllByRole("tab")[0].getAttribute("aria-selected")).toBe("true");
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

  async function startFromBox(router: Awaited<ReturnType<typeof open>>, calls: Call[], from: "board" | "first-run") {
    const box = from === "board" ? screen.getByRole("textbox", { name: "New task" }) : screen.getByLabelText("What should Claude work on?");
    expect(box.id).toBe(from === "board" ? "board-task" : "launch-task");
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

  it("keeps the daemon's warning on screen after a task from the board's box lands in its session, until it is dismissed", async () => {
    const calls = mockActions(json(201, { id: "w9", error: noSetup }), json(201, { id: "s9" }));
    const router = await open("/", live);

    await startFromBox(router, calls, "board");

    const alert = screen.getByRole("alert", { name: "Task warning" });
    expect(alert.textContent).toContain("its setup could not be started");
    fireEvent.click(within(alert).getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("alert", { name: "Task warning" })).toBeNull();
  });

  it("keeps the daemon's warning on screen after a task from the first-run page lands in its session, until it is dismissed", async () => {
    const calls = mockActions(json(201, { id: "w9", error: noSetup }), json(201, { id: "s9" }));
    const router = await open("/", firstRun);

    await startFromBox(router, calls, "first-run");

    const alert = screen.getByRole("alert", { name: "Task warning" });
    expect(alert.textContent).toContain("its setup could not be started");
    fireEvent.click(within(alert).getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("alert", { name: "Task warning" })).toBeNull();
  });

  it("shows no task warning when the create has none", async () => {
    const calls = mockActions(json(201, { id: "w9" }), json(201, { id: "s9" }));
    const router = await open("/", live);

    await startFromBox(router, calls, "board");

    expect(screen.queryByRole("alert", { name: "Task warning" })).toBeNull();
  });

  it("shows the daemon's warning as text, and a later task from the board's box clears it when it has none", async () => {
    const said = "<b>machine</b> is over its limits";
    const calls = mockActions(json(201, { id: "w9", warning: said }), json(201, { id: "s9" }), json(201, { id: "w10" }), json(201, { id: "s10" }));
    const router = await open("/", live);

    await startFromBox(router, calls, "board");
    const alert = screen.getByRole("alert", { name: "Task warning" });
    expect(alert.textContent).toContain(said);
    expect(alert.querySelector("b")).toBeNull();

    await act(() => router.navigate({ to: "/" }));
    expect(screen.getByRole("alert", { name: "Task warning" })).toBeDefined();
    fireEvent.change(screen.getByRole("textbox", { name: "New task" }), { target: { value: "Add sorting." } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toHaveLength(4));
    await waitFor(() => expect(screen.queryByRole("alert", { name: "Task warning" })).toBeNull());
  });

  it("replaces the kept warning with a later task's own", async () => {
    const calls = mockActions(json(201, { id: "w9", error: noSetup }), json(201, { id: "s9" }), json(201, { id: "w10", warning: "this-mac is over its limits" }), json(201, { id: "s10" }));
    const router = await open("/", live);

    await startFromBox(router, calls, "board");
    await act(() => router.navigate({ to: "/" }));
    fireEvent.change(screen.getByRole("textbox", { name: "New task" }), { target: { value: "Add sorting." } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toHaveLength(4));

    await waitFor(() => expect(screen.getByRole("alert", { name: "Task warning" }).textContent).toContain("this-mac is over its limits"));
    expect(screen.getByRole("alert", { name: "Task warning" }).textContent).not.toContain("its setup could not be started");
  });

  describe("with no workspace on any machine", () => {
    const openPr = { run: "original-solutions__foundry__175__1", title: "feat: the clock", step: "pr-open", machine: ME, gate_retries_used: 0, minutes_used: 12, workspaces: [], sessions: [], holds_slot: false, holds_gate: false, relaunching: false, pr_url: "https://github.com/original-solutions/foundry/pull/180" };
    const vimsRun = { run: "original-solutions__foundry__176__1", title: "feat: the bell", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 3, workspaces: [], sessions: [], holds_slot: true, holds_gate: false, relaunching: false, host: { kind: "vims", workspace: "fac-176-1", unreachable: false, power: "running" } };
    const statusWith = (runs: object[]) => JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs } });

    it("shows the board, not the first-run page, while a run waits for its pull request to merge", async () => {
      await open("/", firstRun);
      act(() => sockets("/api/events").at(-1)!.deliver(statusWith([openPr])));

      const lane = await screen.findByRole("region", { name: "Waiting for merge" });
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

    it("shows the first-run page when the only runs are held up", async () => {
      await open("/", firstRun);
      const held = { run: "original-solutions__foundry__178__1", kind: "stuck", reason: "gate red", workspaces: [] };
      act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: { ...heldStatus(2), runs: [], held_up: [held] } })));

      expect(await screen.findByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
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
    expect(within(views).getAllByRole("button").map((b) => b.textContent)).toEqual(["Board", "Shipping", "Timeline", "Machines", "Factory", "Settings"]);
    expect(within(views).getByRole("button", { name: "Board" }).getAttribute("aria-current")).toBe("page");
    const lacks = (el: Element, look: string) => look.split(" ").filter((c) => !el.classList.contains(c));
    expect(lacks(within(views).getByRole("button", { name: "Board" }), viewLook.on)).toEqual([]);
    expect(lacks(within(views).getByRole("button", { name: "Timeline" }), viewLook.off)).toEqual([]);
    expect(lacks(screen.getByRole("link", { name: "Lanes", hidden: true }), viewLook.on)).toEqual([]);
    expect(within(palette).queryByRole("option", { name: /^Machines/ })).toBeNull();

    fireEvent.change(within(palette).getByRole("combobox"), { target: { value: "turns" } });
    expect(within(palette).getAllByRole("option")[0].textContent).toMatch(/^Timeline/);
    fireEvent.keyDown(within(palette).getByRole("combobox"), { key: "Enter" });
    await waitFor(() => expect(router.state.location.pathname).toBe("/timeline"));
    expect(screen.getByRole("link", { name: "Timeline" }).getAttribute("aria-current")).toBe("page");
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    palette = await screen.findByRole("dialog", { name: "Jump to" });
    expect(within(within(palette).getByRole("navigation", { name: "Views" })).getByRole("button", { name: "Timeline" }).getAttribute("aria-current")).toBe("page");
    fireEvent.click(within(palette).getByRole("button", { name: "Shipping" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/shipping"));
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    palette = await screen.findByRole("dialog", { name: "Jump to" });
    expect(within(within(palette).getByRole("navigation", { name: "Views" })).getByRole("button", { name: "Shipping" }).getAttribute("aria-current")).toBe("page");
    expect(within(within(palette).getByRole("navigation", { name: "Views" })).getByRole("button", { name: "Board" }).getAttribute("aria-current")).toBeNull();
    fireEvent.click(within(palette).getByRole("button", { name: "Factory" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/factory"));
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    palette = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(palette).getByRole("combobox"), { target: { value: "board" } });
    fireEvent.keyDown(within(palette).getByRole("combobox"), { key: "Enter" });
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(screen.getByRole("link", { name: "Lanes" }).getAttribute("aria-current")).toBe("page");
  });

  describe("Settings", () => {
    const fleetFactory = { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" }, projects: [] };
    const pathname = (r: Awaited<ReturnType<typeof open>>) => r.state.location.pathname;

    it("shows Factory at /settings and for a category it does not know, in a nav with each entry's values", async () => {
      factoryNow = fleetFactory;
      mockActions();
      await open("/settings", live);
      const nav = await screen.findByRole("navigation", { name: "Settings" });
      expect(within(nav).queryByRole("link", { name: "← Board" })).toBeNull();
      expect(await screen.findByRole("spinbutton", { name: "Runs at once" })).toBeDefined();
      expect(screen.getByRole("heading", { name: "Factory" })).toBeDefined();
      expect(await within(nav).findByText(/3 runs at once/)).toBeDefined();
      expect(within(nav).getByRole("link", { name: /^Factory/ }).getAttribute("aria-current")).toBe("page");
      expect(within(nav).getByRole("link", { name: /^Projects/ }).textContent).toContain("1 project · factory on 0");
      expect(within(nav).getByRole("link", { name: /^Appearance/ }).textContent).toContain("dark");
      expect(within(nav).getByRole("link", { name: /^Notifications/ }).textContent).toContain("cards · catch-up");
      expect(within(nav).getByRole("link", { name: /^Machines/ }).textContent).toContain("1 machine");

      document.body.innerHTML = "";
      await open("/settings/nonsense", live);
      expect(await screen.findByRole("spinbutton", { name: "Runs at once" })).toBeDefined();
    });

    it("scrolls the open category into sight in the nav, as a phone's row of categories cuts the last ones off", async () => {
      factoryNow = fleetFactory;
      mockActions();
      const scrolled: Element[] = [];
      Element.prototype.scrollIntoView = function (this: Element) {
        scrolled.push(this);
      };
      try {
        await open("/settings/keyboard", live);
        const nav = await screen.findByRole("navigation", { name: "Settings" });
        const keyboard = within(nav).getByRole("link", { name: /^Keyboard/ });
        expect(keyboard.getAttribute("aria-current")).toBe("page");
        await waitFor(() => expect(scrolled).toContain(keyboard));
      } finally {
        delete (Element.prototype as Partial<Element>).scrollIntoView;
      }
    });

    it("lists each machine under Machines, linked to its page, with a chip", async () => {
      factoryNow = fleetFactory;
      mockActions();
      await open("/settings/machines", {
        ...live,
        records: [sample(ME, 1), sample(OTHER, 1)],
        settings: settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "100.64.0.2", key: "" }] }),
        online: [ME],
      });
      const nav = await screen.findByRole("navigation", { name: "Settings" });
      const laptop = await within(nav).findByRole("link", { name: /laptop/ });
      expect(laptop.getAttribute("href")).toBe(`/settings/machines/${OTHER}`);
      expect(laptop.textContent).toContain("offline");
      expect(within(nav).getByRole("link", { name: /studio/ }).textContent).toContain("coordinator");
      expect(within(nav).getByRole("link", { name: /^Machines/ }).textContent).toContain("2 machines · 1 offline");
    });

    it("shows the Projects page, and the Machines page and a machine's page with their controls", async () => {
      factoryNow = fleetFactory;
      mockActions();
      const r = await open("/settings/projects", { ...live, settings: settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }] }) });
      expect(await screen.findByRole("heading", { name: "Projects" })).toBeDefined();
      expect(screen.getByRole("region", { name: "demo" }).id).toBe("project-p1");
      await r.navigate({ to: "/settings/$category", params: { category: "machines" } });
      expect(await screen.findByRole("heading", { name: "Machines" })).toBeDefined();
      expect(screen.getByRole("list", { name: "Coordinator order" })).toBeDefined();
      expect(screen.getByRole("region", { name: "Install the waiting release" })).toBeDefined();
      await r.navigate({ to: "/settings/machines/$machine", params: { machine: ME } });
      await waitFor(() => expect(document.querySelector("section[aria-label='studio']")).not.toBeNull());
      expect(screen.getByRole("heading", { name: "In the shared settings" })).toBeDefined();
    });

    it("opens on Cmd+, from the board, but not from a text field or a terminal", async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
      factoryNow = fleetFactory;
      mockActions();
      const r = await open("/", live);
      const field = await screen.findByRole("textbox", { name: "New task" });
      fireEvent.keyDown(field, { key: ",", metaKey: true });
      const xterm = document.body.appendChild(document.createElement("div"));
      xterm.className = "xterm";
      fireEvent.keyDown(xterm.appendChild(document.createElement("textarea")), { key: ",", metaKey: true });
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(pathname(r)).toBe("/");

      fireEvent.keyDown(document.body, { key: ",", metaKey: true });
      await waitFor(() => expect(pathname(r)).toBe("/settings"));
      xterm.remove();
      vi.restoreAllMocks();
    });

    it("opens from the palette's Settings, and each category from its own entry", async () => {
      factoryNow = fleetFactory;
      mockActions();
      const r = await open("/", live);
      const pick = async (query: string, expected: RegExp) => {
        fireEvent.keyDown(window, { key: "k", metaKey: true });
        const palette = await screen.findByRole("dialog", { name: "Jump to" });
        fireEvent.change(within(palette).getByRole("combobox"), { target: { value: query } });
        expect(within(palette).getAllByRole("option")[0].textContent).toMatch(expected);
        fireEvent.keyDown(within(palette).getByRole("combobox"), { key: "Enter" });
      };
      await pick("settings", /^Settings/);
      await waitFor(() => expect(pathname(r)).toBe("/settings"));
      await pick("settings appearance", /^Settings: Appearance/);
      await waitFor(() => expect(pathname(r)).toBe("/settings/appearance"));
      await pick("settings keyboard", /^Settings: Keyboard/);
      await waitFor(() => expect(pathname(r)).toBe("/settings/keyboard"));
    });

    it("offers the Settings view in the palette's strip, saying when you are on it", async () => {
      factoryNow = fleetFactory;
      mockActions();
      await open("/settings", live);
      fireEvent.keyDown(window, { key: "k", metaKey: true });
      const palette = await screen.findByRole("dialog", { name: "Jump to" });
      expect(within(within(palette).getByRole("navigation", { name: "Views" })).getByRole("button", { name: "Settings" }).getAttribute("aria-current")).toBe("page");
    });

    it("asks before leaving with an unsaved edit, and Cancel stays", async () => {
      factoryNow = fleetFactory;
      mockActions();
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      const r = await open("/settings", live);
      fireEvent.change(await screen.findByRole("spinbutton", { name: "Runs at once" }), { target: { value: "4" } });
      expect(await screen.findByRole("region", { name: "Unsaved changes" })).toBeDefined();

      fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: "Board" }));
      await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
      expect(pathname(r)).toBe("/settings");
      expect((screen.getByRole("spinbutton", { name: "Runs at once" }) as HTMLInputElement).value).toBe("4");

      confirm.mockReturnValue(true);
      fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: "Board" }));
      await waitFor(() => expect(pathname(r)).toBe("/"));
      confirm.mockRestore();
    });

    it("leaves without asking when nothing is unsaved", async () => {
      factoryNow = fleetFactory;
      mockActions();
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      const r = await open("/settings", live);
      await screen.findByRole("spinbutton", { name: "Runs at once" });
      fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: "Board" }));
      await waitFor(() => expect(pathname(r)).toBe("/"));
      expect(confirm).not.toHaveBeenCalled();
      confirm.mockRestore();
    });

    it("shows the alerts chip on /settings, as on /factory", async () => {
      factoryNow = fleetFactory;
      attention = [diskLow];
      mockActions();
      await open("/settings", live);
      const one = await screen.findByRole("link", { name: "1 alert" });
      expect(slot().contains(one)).toBe(true);
    });

    it("shows Settings, not the launchpad, for a fleet with no workspaces", async () => {
      factoryNow = fleetFactory;
      mockActions();
      await open("/settings", { type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() });
      expect(await screen.findByRole("spinbutton", { name: "Runs at once" })).toBeDefined();
      expect(screen.queryByText("What should Claude work on?")).toBeNull();
    });

    it("reads the overview again when the settings or a factory status arrive, so the page and the nav follow", async () => {
      factoryNow = fleetFactory;
      mockActions();
      await open("/settings/factory", live);
      expect(((await screen.findByRole("spinbutton", { name: "Runs at once" })) as HTMLInputElement).value).toBe("3");
      const events = sockets("/api/events").at(-1)!;
      const nav = () => screen.getByRole("navigation", { name: "Settings" });

      factoryNow = { ...fleetFactory, settings: { ...fleetFactory.settings, max_runs: 4 } };
      act(() => events.deliver(JSON.stringify({ type: "settings", protocol: 1, settings: settings({ seq: 99 }) })));
      await waitFor(() => expect((screen.getByRole("spinbutton", { name: "Runs at once" }) as HTMLInputElement).value).toBe("4"));
      await waitFor(() => expect(nav().textContent).toContain("4 runs at once"));

      factoryNow = { ...fleetFactory, settings: { ...fleetFactory.settings, max_runs: 6 } };
      act(() => events.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: heldStatus(2) })));
      await waitFor(() => expect((screen.getByRole("spinbutton", { name: "Runs at once" }) as HTMLInputElement).value).toBe("6"));
      await waitFor(() => expect(nav().textContent).toContain("6 runs at once"));
    });

    it("does not render the board at /settings, for a fleet that has workspaces", async () => {
      factoryNow = fleetFactory;
      mockActions();
      await open("/settings", live);
      await screen.findByRole("spinbutton", { name: "Runs at once" });
      expect(screen.queryByRole("radiogroup", { name: "View" })).toBeNull();
      expect(screen.queryByRole("textbox", { name: "New task" })).toBeNull();
    });

    it("shows the whole Factory summary in a title on the nav entry", async () => {
      factoryNow = fleetFactory;
      mockActions();
      await open("/settings", live);
      const nav = await screen.findByRole("navigation", { name: "Settings" });
      const line = "opus · high effort · 3 runs at once · 2 gates at once · looks every 30s · feedback every 300s";
      await waitFor(() => expect(within(nav).getByRole("link", { name: /^Factory/ }).querySelector("[title]")?.getAttribute("title")).toBe(line));
    });

    it("counts desktop alerts in the Notifications summary only when the browser allows them", async () => {
      factoryNow = fleetFactory;
      localStorage.setItem("foundry.notify", JSON.stringify({ cards: true, desktop: true, away: true }));
      mockActions();
      await open("/settings", live);
      const nav = await screen.findByRole("navigation", { name: "Settings" });
      expect(within(nav).getByRole("link", { name: /^Notifications/ }).textContent).toContain("cards · catch-up");
      expect(within(nav).getByRole("link", { name: /^Notifications/ }).textContent).not.toContain("desktop");
    });

    it("shows the notification choices at /settings/notifications, from Settings' own list", async () => {
      factoryNow = fleetFactory;
      mockActions();
      const r = await open("/settings", live);
      fireEvent.click(await within(await screen.findByRole("navigation", { name: "Settings" })).findByRole("link", { name: /^Notifications/ }));
      await waitFor(() => expect(pathname(r)).toBe("/settings/notifications"));
      expect(await screen.findByRole("switch", { name: "Desktop alerts" })).toBeDefined();
      fireEvent.click(screen.getByRole("switch", { name: "Cards in the page" }));
      expect(JSON.parse(localStorage.getItem("foundry.notify")!).cards).toBe(false);
      expect(within(screen.getByRole("navigation", { name: "Settings" })).getByRole("link", { name: /^Notifications/ }).textContent).toContain("catch-up");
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
      expect(within(palette).getAllByRole("option")[0].textContent).toMatch(expected);
      fireEvent.keyDown(within(palette).getByRole("combobox"), { key: "Enter" });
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

  it("offers a new task of what you typed in the palette", async () => {
    await open("/", live);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const palette = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(palette).getByRole("combobox");
    fireEvent.change(input, { target: { value: "zzz nothing" } });

    expect(within(palette).getAllByRole("option").map((o) => o.textContent)).toEqual([expect.stringContaining("New task “zzz nothing”")]);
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
    fireEvent.click(sessions().getByRole("link", { name: /^add search \/ opus/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t5"));
    expect(within(screen.getByRole("tablist", { name: "Terminals in add search" })).getAllByRole("tab").map((t) => t.textContent)).toEqual([expect.stringMatching(/^opus/)]);

    fireEvent.click(sessions().getByRole("link", { name: /^fix login \/ sonnet/ }));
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
      "a terminal's actions",
      async () => {
        fireEvent.contextMenu(sessions().getByRole("link", { name: /^fix login \/ shell/ }));
        fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "New session in fix login" }));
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

    const dialog = await screen.findByRole("dialog", { name: "New session in fix login" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toEqual([{ url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "opus" } }]));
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
    fireEvent.click(sessions().getByRole("link", { name: /^fix login \/ shell/ }));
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
    fireEvent.click(sessions().getByRole("link", { name: /^fix login \/ shell/ }));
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

  it("right-clicking a terminal lists what can be done with it, and clearing an exited shell needs no asking", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    await open("/terminals/t1", ended);

    fireEvent.contextMenu(sessions().getByRole("link", { name: /^fix login \/ shell 2: Ended/ }));
    const menu = await screen.findByRole("menu");
    expect(within(menu).getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Open",
      "Open beside",
      "Changes in fix login",
      "New session in fix login",
      "New shell in fix login",
      "Clear",
      "Clear 2 ended in fix login",
      "Archive fix login…",
    ]);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Clear" }));

    await waitFor(() => expect(calls).toEqual([{ url: "/api/terminals/t3/close", method: "POST", body: undefined }]));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("clears every ended terminal of a workspace at once from a terminal's menu", async () => {
    const calls = mockActions(new Response(null, { status: 204 }), new Response(null, { status: 204 }));
    await open("/terminals/t1", ended);

    fireEvent.contextMenu(sessions().getByRole("link", { name: /^fix login \/ shell 2: Ended/ }));
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Clear 2 ended in fix login" }));

    await waitFor(() => expect(calls.map((c) => c.url).sort()).toEqual(["/api/terminals/t3/close", "/api/terminals/t4/close"]));
  });

  const quiet = () => within(screen.getByRole("region", { name: "Quiet" }));

  it("clears every ended terminal of every workspace at once from the Quiet lane's header", async () => {
    const calls = mockActions(...Array.from({ length: 3 }, () => new Response(null, { status: 204 })));
    await open("/", {
      ...ended,
      records: [...ended.records, workspace(ME, "w2", "fix logout"), terminal(ME, "t5", "w2", "exited", { exit_code: 0 })],
    });

    fireEvent.click(quiet().getByRole("button", { name: "Clear 3 ended" }));

    await waitFor(() => expect(calls.map((c) => c.url).sort()).toEqual(["/api/terminals/t3/close", "/api/terminals/t4/close", "/api/terminals/t5/close"]));
  });

  it("counts a terminal already gone (404) as cleared, so a batch with one says nothing", async () => {
    const calls = mockActions(new Response(null, { status: 204 }), json(404, { error: "terminal t4 is not a live terminal of this machine" }), new Response(null, { status: 204 }));
    await open("/", {
      ...ended,
      records: [...ended.records, workspace(ME, "w2", "fix logout"), terminal(ME, "t5", "w2", "exited", { exit_code: 0 })],
    });

    fireEvent.click(quiet().getByRole("button", { name: "Clear 3 ended" }));

    await waitFor(() => expect(calls).toHaveLength(3));
    await act(async () => {});
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("tries every terminal of a batch and counts only the real failures", async () => {
    const calls = mockActions(new Response(null, { status: 204 }), json(500, { error: "the holder is gone" }), new Response(null, { status: 204 }));
    await open("/", {
      ...ended,
      records: [...ended.records, workspace(ME, "w2", "fix logout"), terminal(ME, "t5", "w2", "exited", { exit_code: 0 })],
    });

    fireEvent.click(quiet().getByRole("button", { name: "Clear 3 ended" }));

    expect((await screen.findByRole("alert")).textContent).toMatch(/^Could not clear 1 of 3 ended terminals: the holder is gone\./);
    expect(calls).toHaveLength(3);
  });

  it("counts a close that never reached the daemon as a failure too, and names the first one", async () => {
    const lost = Promise.reject(new TypeError("Failed to fetch"));
    lost.catch(() => {});
    const calls = mockActions(new Response(null, { status: 204 }), lost, json(500, { error: "the holder is gone" }));
    await open("/", {
      ...ended,
      records: [...ended.records, workspace(ME, "w2", "fix logout"), terminal(ME, "t5", "w2", "exited", { exit_code: 0 })],
    });

    fireEvent.click(quiet().getByRole("button", { name: "Clear 3 ended" }));

    expect((await screen.findByRole("alert")).textContent).toMatch(/^Could not clear 2 of 3 ended terminals: Failed to fetch\./);
    expect(calls).toHaveLength(3);
  });

  it("clears the ended terminals from the Sessions list", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    await open("/terminals/t1", ended);

    const rows = sessions();
    expect(within(rows.getByRole("group", { name: "Needs you" })).getByRole("link").getAttribute("aria-label")).toMatch(/Failed · exit 2$/);
    fireEvent.click(within(rows.getByRole("group", { name: "Ended" })).getByRole("button", { name: "Clear 1" }));

    await waitFor(() => expect(calls.map((c) => c.url)).toEqual(["/api/terminals/t3/close"]));
  });

  it("archives every workspace with no terminals left from the Quiet lane's header, keeping those with work to lose", async () => {
    let answer = () => {};
    const held = new Promise<Response>((resolve) => (answer = () => resolve(new Response(null, { status: 204 }))));
    const calls = mockActions(held, json(409, { uncommitted: ["a.txt"], unpushed: [], submodules: [], detached: false }));
    await open("/", {
      ...live,
      records: [...live.records, workspace(ME, "w2", "fix logout"), workspace(ME, "w3", "fix signup")],
    });

    fireEvent.click(quiet().getByRole("button", { name: "Archive 2 empty" }));
    expect((await quiet().findByRole("button", { name: "Archiving 2…" })).hasAttribute("disabled")).toBe(true);
    answer();

    await waitFor(() =>
      expect(calls.sort((a, b) => a.url.localeCompare(b.url))).toEqual([
        { url: "/api/workspaces/w2/archive", method: "POST", body: { force: false } },
        { url: "/api/workspaces/w3/archive", method: "POST", body: { force: false } },
      ]),
    );
    expect((await quiet().findByRole("status")).textContent).toBe("1 kept: it has work archiving would lose. Archive it from its card.");
  });

  it("counts a workspace the Quiet lane's sweep finds a factory build running in as kept", async () => {
    mockActions(
      new Response(null, { status: 204 }),
      json(409, { error: "archive refused: a factory session runs here", uncommitted: [], unpushed: [], submodules: [], detached: false, factory_sessions: ["s9"] }),
    );
    await open("/", {
      ...live,
      records: [...live.records, workspace(ME, "w2", "fix logout"), workspace(ME, "w3", "fix signup")],
    });

    fireEvent.click(quiet().getByRole("button", { name: "Archive 2 empty" }));

    expect((await quiet().findByRole("status")).textContent).toBe("1 kept: it has work archiving would lose. Archive it from its card.");
  });

  it("says on the board that each workspace the Quiet lane's sweep archives is archiving, as a single archive does", async () => {
    const calls = mockActions(new Promise<Response>(() => {}), new Promise<Response>(() => {}));
    await open("/", { ...live, records: [...live.records, workspace(ME, "w2", "fix logout"), workspace(ME, "w3", "fix signup")] });
    const card = (name: string) => screen.getByRole("article", { name });
    expect(within(card("fix logout")).queryByText("Archiving…")).toBeNull();

    fireEvent.click(quiet().getByRole("button", { name: "Archive 2 empty" }));

    await waitFor(() => expect(within(card("fix logout")).getByText("Archiving…")).toBeDefined());
    expect(within(card("fix signup")).getByText("Archiving…")).toBeDefined();
    expect(within(card("fix login")).queryByText("Archiving…")).toBeNull();
    expect(calls.map((c) => c.url).sort()).toEqual(["/api/workspaces/w2/archive", "/api/workspaces/w3/archive"]);
  });

  it("says what the sweep archived, kept and could not archive when one archive of several fails", async () => {
    mockActions(new Response(null, { status: 204 }), json(409, { uncommitted: ["a.txt"], unpushed: [], submodules: [], detached: false }), json(500, { error: "disk full" }));
    await open("/", {
      ...live,
      records: [...live.records, workspace(ME, "w2", "fix logout"), workspace(ME, "w3", "fix signup"), workspace(ME, "w4", "fix search")],
    });

    fireEvent.click(quiet().getByRole("button", { name: "Archive 3 empty" }));

    expect((await quiet().findByRole("status")).textContent).toBe(
      "1 kept: it has work archiving would lose. Archive it from its card. Could not archive 1 of the 3 empty workspaces: disk full.",
    );
  });

  it("leaves a live factory run's workspace with no terminals out of the Quiet lane's sweep, and sweeps a held-up run's", async () => {
    const calls = mockActions(new Response(null, { status: 204 }), new Response(null, { status: 204 }));
    await open("/", {
      ...live,
      records: [...live.records, workspace(ME, "w2", "fac 162"), workspace(ME, "w3", "fac 170"), workspace(ME, "w4", "fix signup")],
    });
    const status = factoryStatus("p1", { "original-solutions__foundry__162__1": ["w2"] }, { "original-solutions__foundry__170__1": { kind: "stuck", workspaces: ["w3"] } }).p1;
    act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status })));

    fireEvent.click(await quiet().findByRole("button", { name: "Archive 2 empty" }));

    await waitFor(() => expect(calls.map((c) => c.url).sort()).toEqual(["/api/workspaces/w3/archive", "/api/workspaces/w4/archive"]));
    expect(calls.map((c) => c.body)).toEqual([{ force: false }, { force: false }]);
  });

  it("leaves a workspace of a project whose factory is on out of the sweep until the project's factory status is known", async () => {
    const calls = mockActions(new Response(null, { status: 204 }), new Response(null, { status: 204 }));
    await open("/", {
      ...live,
      records: [...live.records, workspace(ME, "w2", "fac 162"), workspace(ME, "w3", "fix signup", { project: "p2" })],
      settings: settings({
        projects: [
          { id: "p1", name: "demo", repo: "/tmp/demo.git" },
          { id: "p2", name: "other", repo: "/tmp/other.git" },
        ],
        project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } },
      }),
    });
    expect(quiet().getByRole("button", { name: "Archive 1 empty" })).toBeDefined();

    act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: factoryStatus("p1", {}).p1 })));
    expect(await quiet().findByRole("button", { name: "Archive 2 empty" })).toBeDefined();
    fireEvent.click(quiet().getByRole("button", { name: "Archive 2 empty" }));
    await waitFor(() => expect(calls.map((c) => c.url).sort()).toEqual(["/api/workspaces/w2/archive", "/api/workspaces/w3/archive"]));
  });

  it("sweeps every machine the board shows from the Quiet lane's header, counting each machine's ended terminals and empty workspaces", async () => {
    const calls = mockActions(...Array.from({ length: 6 }, () => new Response(null, { status: 204 })));
    await open("/", {
      ...ended,
      records: [
        ...ended.records,
        workspace(ME, "w2", "fix logout"),
        workspace(ME, "w7", "fix search"),
        terminal(ME, "t8", "w7", "exited", { exit_code: 0 }),
        sample(OTHER, 1),
        workspace(OTHER, "w5", "far off"),
        terminal(OTHER, "t9", "w5", "exited", { exit_code: 0 }),
        workspace(OTHER, "w6", "far empty"),
      ],
      settings: settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "10.0.0.2", key: "" }], priority: [ME, OTHER] }),
    });

    fireEvent.click(quiet().getByRole("button", { name: "Clear 4 ended" }));
    fireEvent.click(quiet().getByRole("button", { name: "Archive 2 empty" }));

    await waitFor(() =>
      expect(calls.map((c) => c.url).sort()).toEqual([
        "/api/terminals/t3/close",
        "/api/terminals/t4/close",
        "/api/terminals/t8/close",
        "/api/terminals/t9/close",
        "/api/workspaces/w2/archive",
        "/api/workspaces/w6/archive",
      ]),
    );
    expect(calls.filter((c) => c.url.endsWith("/archive")).map((c) => c.body)).toEqual([{ force: false }, { force: false }]);
  });

  it("asks to end a named session by its name, not its model, so two sessions on one model are told apart", async () => {
    mockActions();
    const named: UiMessage & { type: "state" } = { ...live, records: live.records.map((r) => (r.kind === "session" ? session(ME, "s1", "w1", "t1", "working", { model: "sonnet", name: "Fix the login redirect" }) : r)) };
    await open("/terminals/t1", named);
    fireEvent.keyDown(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }), { key: "Enter" });
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "End Fix the login redirect…" }));
    expect(await screen.findByRole("dialog", { name: "End Fix the login redirect?" })).toBeDefined();
  });

  it("ends a running session from the header's menu only after asking, then moves to the next tab once it is gone", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    const router = await open("/terminals/t1", live);
    fireEvent.click(sessions().getByRole("link", { name: /^fix login \/ shell/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    fireEvent.click(screen.getByRole("tab", { name: /^sonnet/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));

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
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    expect(sessions().queryByRole("link", { name: /^fix login \/ sonnet/ })).toBeNull();
  });

  it("says why a terminal could not be ended", async () => {
    mockActions(json(500, { error: "no such terminal" }));
    await open("/terminals/t1", ended);
    fireEvent.contextMenu(sessions().getByRole("link", { name: /^fix login \/ shell 3: Failed · exit 2/ }));
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Clear" }));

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
    const remote = sessions();
    const entries = async (row: HTMLElement) => {
      fireEvent.contextMenu(row);
      return within(await screen.findByRole("menu"))
        .getAllByRole("menuitem")
        .map((item) => item.textContent);
    };

    const running = remote.getByRole("link", { name: /^remote job \/ shell.*: Open$/ });
    const name = /\/ (.*): Open$/.exec(running.getAttribute("aria-label")!)![1];
    expect(await entries(running)).toEqual(["Open", "Open beside", "Changes in remote job", "New session in remote job", "New shell in remote job", `End ${name}…`, "Clear 1 ended in remote job", "Archive remote job…"]);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());

    const failed = sessions().getByRole("link", { name: /^remote job \/ .*Failed · exit 101$/ });
    expect(await entries(failed)).toEqual(["Open", "Open beside", "Changes in remote job", "New session in remote job", "New shell in remote job", "Clear", "Archive remote job…"]);
    fireEvent.click(within(screen.getByRole("menu")).getByRole("menuitem", { name: "Clear" }));
    await waitFor(() => expect(calls).toEqual([{ url: "/api/terminals/t9/close", method: "POST", body: undefined }]));

    fireEvent.contextMenu(within(list()!).getByRole("link", { name: /^remote job \/ shell.*: Open$/ }));
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Clear 1 ended in remote job" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]).toEqual({ url: "/api/terminals/t9/close", method: "POST", body: undefined });
  });

  it("archives a workspace from its board card after showing what stops, closing at once and saying it archives until it is done", async () => {
    let answer: (response: Response) => void = () => {};
    const calls = mockActions(new Promise<Response>((resolve) => (answer = resolve)));
    await open("/", live);
    const card = screen.getByRole("article", { name: "fix login" });

    fireEvent.click(within(card).getByRole("button", { name: "Archive fix login" }));
    const dialog = await screen.findByRole("dialog", { name: "Archive fix login?" });
    expect(within(dialog).getByRole("region", { name: "Stops" }).textContent).toMatch(/sonnet.*Working.*mid-turn/);
    expect(calls).toEqual([]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Archive" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls).toEqual([{ url: "/api/workspaces/w1/archive", method: "POST", body: { force: false } }]);
    expect(await within(card).findAllByText("Archiving…")).not.toEqual([]);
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
    fireEvent.click(within(screen.getByRole("article", { name: "fix login" })).getByRole("button", { name: "Archive fix login" }));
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

  it("archives a workspace with nothing running at once, with no dialog, and asks only when the daemon holds it up", async () => {
    const calls = mockActions(
      new Response(null, { status: 204 }),
      json(409, { error: "workspace has unsaved work", uncommitted: ["src/c.rs"], unpushed: [], submodules: [] }),
    );
    await open("/", {
      ...live,
      records: [...live.records, workspace(ME, "w2", "done here"), terminal(ME, "t3", "w2", "exited", { exit_code: 0 }), workspace(ME, "w3", "half done")],
    });

    fireEvent.click(within(screen.getByRole("article", { name: "done here" })).getByRole("button", { name: "Archive done here" }));
    expect((await screen.findByRole("status")).textContent).toMatch(/Archived done here/);
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.click(within(screen.getByRole("article", { name: "half done" })).getByRole("button", { name: "Archive half done" }));
    const dialog = await screen.findByRole("dialog", { name: "Archive half done?" });
    expect(within(dialog).getByRole("region", { name: "Archiving now would lose this work" }).textContent).toContain("src/c.rs");
    expect(calls).toEqual([
      { url: "/api/workspaces/w2/archive", method: "POST", body: { force: false } },
      { url: "/api/workspaces/w3/archive", method: "POST", body: { force: false } },
    ]);
  });

  it("still asks before archiving a live factory run's workspace with nothing running, since the factory builds in it", async () => {
    const calls = mockActions();
    await open("/", { ...live, records: [...live.records, workspace(ME, "w2", "fac 162")] });
    const status = factoryStatus("p1", { "original-solutions__foundry__162__1": ["w2"] }).p1;
    act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status })));

    fireEvent.click(await within(screen.getByRole("article", { name: "fac 162" })).findByRole("button", { name: "Archive fac 162" }));

    expect(await screen.findByRole("dialog", { name: "Archive fac 162?" })).toBeDefined();
    expect(calls).toEqual([]);
  });

  it("still asks before archiving an empty workspace of a project whose factory is on until its factory status is known", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    await open("/", {
      ...live,
      records: [...live.records, workspace(ME, "w2", "fac 162")],
      settings: settings({ projects: [{ id: "p1", name: "demo", repo: "/tmp/demo.git" }], project_factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } }),
    });

    fireEvent.click(within(screen.getByRole("article", { name: "fac 162" })).getByRole("button", { name: "Archive fac 162" }));
    const dialog = await screen.findByRole("dialog", { name: "Archive fac 162?" });
    expect(calls).toEqual([]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));

    act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status: factoryStatus("p1", {}).p1 })));
    fireEvent.click(within(screen.getByRole("article", { name: "fac 162" })).getByRole("button", { name: "Archive fac 162" }));
    expect((await screen.findByRole("status")).textContent).toMatch(/Archived fac 162/);
    expect(calls).toEqual([{ url: "/api/workspaces/w2/archive", method: "POST", body: { force: false } }]);
  });

  it("still asks before archiving a workspace with nothing running while the link to the daemon is lost", async () => {
    const calls = mockActions();
    await open("/", { ...live, records: [...live.records, workspace(ME, "w2", "done here")] });

    act(() => sockets("/api/events").at(-1)!.end(1006));
    fireEvent.click(within(screen.getByRole("article", { name: "done here" })).getByRole("button", { name: "Archive done here" }));

    expect(await screen.findByRole("dialog", { name: "Archive done here?" })).toBeDefined();
    expect(calls).toEqual([]);
  });

  it("still asks before archiving a workspace with nothing running in a remembered fleet, until the daemon's state arrives", async () => {
    const calls = mockActions();
    const remembered = [...live.records, workspace(ME, "w2", "done here")];
    keep({ records: remembered, settings: live.settings, synced: true, held: {}, capabilities: {} }, Date.now() - 180_000);
    await before("/");

    fireEvent.click(within(screen.getByRole("article", { name: "done here" })).getByRole("button", { name: "Archive done here" }));

    expect(await screen.findByRole("dialog", { name: "Archive done here?" })).toBeDefined();
    expect(calls).toEqual([]);
  });

  it("still asks before archiving a workspace where one terminal has ended and another still runs", async () => {
    const calls = mockActions();
    await open("/", {
      ...live,
      records: [...live.records, workspace(ME, "w2", "half run"), terminal(ME, "t3", "w2", "exited", { exit_code: 0 }), terminal(ME, "t4", "w2", "running")],
    });

    fireEvent.click(within(screen.getByRole("article", { name: "half run" })).getByRole("button", { name: "Archive half run" }));

    expect(await screen.findByRole("dialog", { name: "Archive half run?" })).toBeDefined();
    expect(calls).toEqual([]);
  });

  it("archives, from the Shipping lens, a held-up factory run's workspace with nothing running at once, unforced", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    await open("/shipping", { ...live, records: [...live.records, workspace(ME, "w2", "fac 170")] });
    const status = factoryStatus("p1", {}, { "original-solutions__foundry__170__1": { kind: "stuck", workspaces: ["w2"] } }).p1;
    act(() => sockets("/api/events").at(-1)!.deliver(JSON.stringify({ type: "factory_status", protocol: 5, status })));

    fireEvent.click(await within(await screen.findByRole("article", { name: "fac 170" })).findByRole("button", { name: "Archive fac 170" }));

    expect((await screen.findByRole("status")).textContent).toMatch(/Archived fac 170/);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(calls).toEqual([{ url: "/api/workspaces/w2/archive", method: "POST", body: { force: false } }]);
  });

  it("opens the dialog with the reason when an archive that started without it fails", async () => {
    mockActions(json(500, { error: "disk on fire" }));
    await open("/", { ...live, records: [...live.records, workspace(ME, "w2", "done here")] });

    fireEvent.click(within(screen.getByRole("article", { name: "done here" })).getByRole("button", { name: "Archive done here" }));

    const dialog = await screen.findByRole("dialog", { name: "Archive done here?" });
    expect((await within(dialog).findByRole("alert")).textContent).toBe("Could not archive done here: disk on fire.");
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

  it("names Archive without an ellipsis in the menu when it will not ask first", async () => {
    mockActions();
    await open("/", { ...live, records: [...live.records, workspace(ME, "w2", "done here"), terminal(ME, "t3", "w2", "exited", { exit_code: 0 })] });

    fireEvent.contextMenu(sessions().getByRole("link", { name: /^done here \/ shell: Ended/ }));

    const items = within(await screen.findByRole("menu")).getAllByRole("menuitem").map((item) => item.textContent);
    expect(items).toContain("Archive done here");
    expect(items).not.toContain("Archive done here…");
  });

  it("does nothing when Archive is chosen again for a workspace that is still archiving", async () => {
    const calls = mockActions(new Promise<Response>(() => {}));
    await open("/", live);
    const card = screen.getByRole("article", { name: "fix login" });
    fireEvent.click(within(card).getByRole("button", { name: "Archive fix login" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Archive fix login?" })).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await within(card).findAllByText("Archiving…")).not.toEqual([]);

    fireEvent.click(within(card).getByRole("button", { name: "Archive fix login" }));

    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(screen.queryByRole("dialog")).toBeNull();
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
    fireEvent.click(within(screen.getByRole("article", { name: "fix login" })).getByRole("button", { name: "Archive fix login" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Archive fix login?" })).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(within(screen.getByRole("article", { name: "add search" })).getByRole("button", { name: "Archive add search" }));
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
    fireEvent.click(within(screen.getByRole("article", { name: "fix login" })).getByRole("button", { name: "Archive fix login" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Archive fix login?" })).getByRole("button", { name: "Archive" }));

    const dialog = await screen.findByRole("dialog", { name: "Archive fix login?" });
    expect((await within(dialog).findByRole("alert")).textContent).toBe("Could not archive fix login: disk on fire.");
    expect(screen.queryByText("Archiving…")).toBeNull();
  });

  it("shows a card's merged pull request, linked to GitHub, and archives the workspace from it", async () => {
    shipping = {
      branch: "fix-login",
      pushed: true,
      unpushed: 0,
      pr: { number: 7, title: "Fix login", url: "https://github.com/o/r/pull/7", state: "merged", draft: false, checks: "passing", review: "approved" },
      unreachable: false,
    };
    const calls = mockActions();
    await open("/", live);
    const card = screen.getByRole("article", { name: "fix login" });
    const link = await within(card).findByRole("link", { name: /PR #7 merged/ });
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/pull/7");

    fireEvent.click(within(card).getByRole("button", { name: "Archive fix login: its pull request merged" }));
    expect(await screen.findByRole("dialog", { name: "Archive fix login?" })).toBeDefined();
    expect(calls).toEqual([]);
  });

  it("offers archiving for a workspace on any machine, which the daemon carries to its owner", async () => {
    mockActions();
    await open("/", {
      ...live,
      records: [...live.records, sample(OTHER, 1), workspace(OTHER, "w9", "remote job"), terminal(OTHER, "t9", "w9", "running")],
      settings: settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "attic", address: "10.0.0.2", key: "" }] }),
    });
    expect(within(screen.getByRole("article", { name: "remote job" })).getByRole("button", { name: "Archive remote job" })).toBeDefined();
    expect(within(screen.getByRole("article", { name: "fix login" })).getByRole("button", { name: "Archive fix login" })).toBeDefined();
  });

  it("does not end or clear anything when the button that opened the menu is let go over that item", async () => {
    const calls = mockActions();
    await open("/terminals/t1", ended);
    const rows = sessions();

    for (const name of ["Clear", "Clear 2 ended in fix login"]) {
      fireEvent.contextMenu(rows.getByRole("link", { name: /^fix login \/ shell 2: Ended/ }));
      fireEvent.pointerUp(within(await screen.findByRole("menu")).getByRole("menuitem", { name }));
    }
    fireEvent.contextMenu(rows.getByRole("link", { name: /^fix login \/ sonnet/ }));
    fireEvent.pointerUp(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "End sonnet…" }));
    fireEvent.keyDown(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }), { key: "Enter" });
    fireEvent.pointerUp(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "End sonnet…" }));

    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(calls).toEqual([]);
    expect(screen.queryByRole("dialog")).toBeNull();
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

  it("acts on a pick from the palette: Tab lists what can be done with it, typing narrows the list and Enter does it", async () => {
    mockActions();
    await open("/terminals/t1", live);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");
    fireEvent.change(input, { target: { value: "login shell" } });
    fireEvent.keyDown(input, { key: "Tab" });

    expect(within(dialog).getByRole("listbox", { name: "Actions for fix login / shell" })).toBeDefined();
    expect(input.getAttribute("aria-label")).toBe("Actions for fix login / shell");
    expect((input as HTMLInputElement).value).toBe("");
    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Open",
      "Open beside",
      "Changes in fix login",
      "New session in fix login",
      "New shell in fix login",
      "End shell…",
      "Archive fix login…",
    ]);

    fireEvent.change(input, { target: { value: "chan" } });
    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["Changes in fix login"]);
    fireEvent.keyDown(input, { key: "Enter" });

    expect(await screen.findByRole("dialog", { name: /changes in fix login/i })).toBeDefined();
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();
  });

  it("goes back from a pick's actions to the list as it was on Escape or on Backspace in an empty box", async () => {
    await open("/terminals/t1", live);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");
    fireEvent.change(input, { target: { value: "login" } });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    const picked = input.getAttribute("aria-activedescendant");

    fireEvent.keyDown(input, { key: "Tab" });
    expect(within(dialog).getByRole("listbox", { name: /^Actions for/ })).toBeDefined();
    fireEvent.keyDown(input, { key: "Escape" });
    expect(screen.getByRole("dialog", { name: "Jump to" })).toBe(dialog);
    expect((input as HTMLInputElement).value).toBe("login");
    expect(input.getAttribute("aria-activedescendant")).toBe(picked);

    fireEvent.keyDown(input, { key: "Tab" });
    fireEvent.keyDown(input, { key: "Backspace" });
    expect(within(dialog).getByRole("listbox", { name: "Sessions, shells, views and actions" })).toBeDefined();

    fireEvent.keyDown(input, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("opens a row's actions from its button, where a session offers its steps and ending it asks first", async () => {
    const calls = mockActions();
    await open("/", live);
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Actions for fix login / sonnet" }));

    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Open",
      "Steps",
      "Rename",
      "Changes in fix login",
      "New session in fix login",
      "New shell in fix login",
      "End sonnet…",
      "Archive fix login…",
    ]);
    fireEvent.click(within(dialog).getByRole("option", { name: "End sonnet…" }));

    const ask = await screen.findByRole("dialog", { name: "End sonnet?" });
    expect(ask.textContent).toMatch(/middle of a turn/);
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();
    expect(calls).toEqual([]);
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
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => (url.endsWith("/changes") ? json(200, changes) : url.endsWith("/pr") ? json(200, quiet) : json(200, {}))),
    );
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

  it("renames a session from its tab: a double-click swaps the name for a field, Enter saves, and the name the owner writes shows everywhere", async () => {
    briefs = { s1: { title: "fix the login redirect", now: null } };
    const calls = mockActions(new Response(null, { status: 204 }));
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
    expect(within(sessions().getByRole("link", { name: /^fix login \/ sonnet/ })).getByText("login redirect")).toBeDefined();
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
    const rows = sessions();
    const tabs = screen.getByRole("tablist", { name: "Terminals in fix login" });

    fireEvent.contextMenu(rows.getByRole("link", { name: /^fix login \/ sonnet/ }));
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Rename" }));
    expect(await within(tabs).findByRole<HTMLInputElement>("textbox", { name: "Session name" })).toBeDefined();
    expect(within(list() ?? document.body).queryByRole("textbox")).toBeNull();
    fireEvent.keyDown(within(tabs).getByRole("textbox", { name: "Session name" }), { key: "Escape" });

    fireEvent.contextMenu(rows.getByRole("link", { name: /^fix login \/ shell/ }));
    const menu = await screen.findByRole("menu");
    expect(within(menu).queryByRole("menuitem", { name: "Rename" })).toBeNull();
    fireEvent.keyDown(menu, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());

    fireEvent.keyDown(within(screen.getByLabelText("Open terminal")).getByRole("button", { name: "More" }), { key: "Enter" });
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Rename" }));
    expect(await within(tabs).findByRole("textbox", { name: "Session name" })).toBeDefined();
    expect(calls).toEqual([]);
  });

  it("renames a session from the Sessions list in its tab", async () => {
    const calls = mockActions();
    await open("/", live);

    fireEvent.contextMenu(sessions().getByRole("link", { name: /^fix login \/ sonnet/ }));
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Rename" }));

    const tabs = await screen.findByRole("tablist", { name: "Terminals in fix login" });
    expect(await within(tabs).findByRole("textbox", { name: "Session name" })).toBeDefined();
    expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();
    expect(calls).toEqual([]);
  });

  it("keeps the keyboard in the field when Rename opens a terminal that was not open, so typing reaches it", async () => {
    const calls = mockActions(new Response(null, { status: 204 }));
    await open("/", live);
    const focus = vi.spyOn(Terminal.prototype, "focus");
    try {
      fireEvent.contextMenu(sessions().getByRole("link", { name: /^fix login \/ sonnet/ }));
      fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Rename" }));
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
      fireEvent.contextMenu(sessions().getByRole("link", { name: /^fix login \/ sonnet/ }));
      fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Rename" }));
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

  it("closes the floating sessions list for good when another terminal opens from a row's menu, so coming back does not bring it up", async () => {
    mockActions();
    const router = await open("/terminals/t1", live);

    fireEvent.contextMenu(sessions().getByRole("link", { name: /^fix login \/ shell/ }));
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Open" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();

    await act(() => router.navigate({ to: "/terminals/$terminalId", params: { terminalId: "t1" } }));
    expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();
    expect(topButton().getAttribute("aria-expanded")).toBe("false");
  });

  it("opens a workspace's changes at a file its terminal names, on ⌘-click", async () => {
    const login = { path: "src/login.ts", from: null, status: "modified", added: 1, removed: 0, uncommitted: true, patch: "@@ -1 +1,2 @@\n a\n+b" };
    const named = { base: "main", commits: [], files: [{ ...login, path: "README.md" }, login] };
    vi.stubGlobal("fetch", vi.fn(async (url: string) => json(200, url.endsWith("/changes") ? named : url.endsWith("/pr") ? shipping : {})));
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
    fireEvent.keyDown(within(palette).getByRole("combobox"), { key: "Enter", shiftKey: true });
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
    const lens = () => within(screen.getByRole("navigation", { name: "View" }));

    it.each(["/", "/shipping", "/timeline", "/machines", "/factory", "/settings", "/settings/machines", "/terminals/t1"])("mounts one top bar over the page on %s", async (path) => {
      mockActions();
      await open(path, live);
      const bars = screen.getAllByRole("navigation", { name: "Foundry" });
      expect(bars).toHaveLength(1);
      const top = bars[0].closest("header")!;
      expect(top.compareDocumentPosition(document.querySelector("main")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(within(top).getByRole("button", { name: "Sessions" })).toBeDefined();
      expect(within(top).getByRole("button", { name: "New task" })).toBeDefined();
      expect(within(top).getByRole("link", { name: "Settings" })).toBeDefined();
    });

    it("follows the route in the top bar: Board is current on / and on the lenses, Factory and Machines on their own pages", async () => {
      mockActions();
      const router = await open("/", live);
      const current = () => ["Board", "Factory", "Machines"].filter((name) => within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name }).getAttribute("aria-current") === "page");
      expect(current()).toEqual(["Board"]);
      fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: "Machines" }));
      await waitFor(() => expect(router.state.location.pathname).toBe("/machines"));
      expect(current()).toEqual(["Machines"]);
      fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: "Factory" }));
      await waitFor(() => expect(router.state.location.pathname).toBe("/factory"));
      expect(current()).toEqual(["Factory"]);
      fireEvent.click(within(screen.getByRole("navigation", { name: "Foundry" })).getByRole("link", { name: "Board" }));
      await waitFor(() => expect(router.state.location.pathname).toBe("/"));
      expect(current()).toEqual(["Board"]);
    });

    it.each(["/", "/shipping", "/timeline", "/machines", "/factory", "/settings"])("mounts the phone bar below the page on %s", async (path) => {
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

    it("stays on the timeline after a reload on /timeline", async () => {
      mockActions();
      await open("/timeline", live);
      expect(await screen.findByRole("region", { name: "Timeline" })).toBeDefined();
      expect(screen.queryByRole("region", { name: "Working" })).toBeNull();
      expect(lens().getByRole("link", { name: "Timeline" }).getAttribute("aria-current")).toBe("page");
    });

    it("stays grouped by shipping after a reload on /shipping", async () => {
      mockActions();
      await open("/shipping", live);
      expect(lens().getByRole("link", { name: "Shipping" }).getAttribute("aria-current")).toBe("page");
      expect(screen.queryByRole("region", { name: "Working" })).toBeNull();
      expect(screen.queryByRole("region", { name: "Timeline" })).toBeNull();
      expect(await screen.findByRole("region", { name: /Only here|No changes yet|Not read from here/ })).toBeDefined();
    });

    it("opens grouped by attention on /", async () => {
      mockActions();
      await open("/", live);
      expect(await screen.findByRole("region", { name: "Working" })).toBeDefined();
      expect(lens().getByRole("link", { name: "Lanes" }).getAttribute("aria-current")).toBe("page");
    });

    it("keeps the board's head, and a task half typed in it, over a change of lens", async () => {
      mockActions();
      const router = await open("/", live);
      const task = screen.getByRole("textbox", { name: "New task" }) as HTMLTextAreaElement;
      fireEvent.change(task, { target: { value: "make the footer say the version" } });
      for (const [name, path] of [["Shipping", "/shipping"], ["Timeline", "/timeline"], ["Lanes", "/"]] as const) {
        fireEvent.click(lens().getByRole("link", { name }));
        await waitFor(() => expect(router.state.location.pathname).toBe(path));
        expect(screen.getByRole("textbox", { name: "New task" })).toBe(task);
        expect((screen.getByRole("textbox", { name: "New task" }) as HTMLTextAreaElement).value).toBe("make the footer say the version");
      }
    });

    it("shows the machines on /machines as a page of their own: a Machines heading, no task box, counts line or lens control", async () => {
      mockActions();
      await open("/machines", live);
      expect(await screen.findByRole("heading", { level: 1, name: "Machines" })).toBeDefined();
      expect(await screen.findByRole("article", { name: "studio" })).toBeDefined();
      expect(screen.queryByRole("textbox", { name: "New task" })).toBeNull();
      expect(screen.queryByRole("navigation", { name: "View" })).toBeNull();
      expect(screen.queryByText(/\d+ sessions? ·/)).toBeNull();
      expect(screen.queryByRole("region", { name: "Working" })).toBeNull();
    });
  });
});

describe("App with a manual Vims workspace", () => {
  const vimsSettings = () =>
    settings({
      projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/demo" }],
      host: { vims: { kind: "vims", owners: ["o"], login: "", vcpu_limit: 8 } },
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
    expect(within(screen.getByRole("region", { name: "Working" })).getByRole("article", { name: "foundry-manual-ab12" })).toBe(card);
    fireEvent.focus(screen.getByRole("textbox", { name: "New task" }));
    const select = await screen.findByRole("combobox", { name: "Machine" });
    expect(within(select).getByRole("option", { name: "Vims" })).toBeDefined();

    await act(() => fresh.navigate({ to: "/machines" }));
    const pool = await screen.findByRole("article", { name: "Vims" });
    expect(within(within(pool).getByRole("list", { name: "Vims workspaces" })).getByText("foundry-manual-ab12")).toBeDefined();
    expect(within(pool).getByText("1 workspace · 1 session")).toBeDefined();
  });

  it("offers Vims in the machine select of the New task dialog the top bar opens", async () => {
    const { send } = await mountVims();
    send({ type: "host_records", protocol: 1, sessions: [], workspaces: [{ workspace: "wv1", owner: ME, name: "foundry-manual-ab12", vims_id: "wsp_9f3a", project: "p1", branch: "tom/relay", source: "tpl", power: "running", vcpu: 2 }] });
    await screen.findByRole("textbox", { name: "New task" });
    fireEvent.click(screen.getAllByRole("button", { name: "New task" })[0]);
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
