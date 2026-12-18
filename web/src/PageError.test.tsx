import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { machineQuery, type UiMessage } from "./api";
import { routeTree } from "./App";
import { COLUMN_NAMES } from "./flow/FlowPage";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import type { FactoryOverview, MachineList } from "./generated/rest";
import { fakeDaemon, FakeSocket, json } from "./test-utils";

const flow = vi.hoisted(() => ({ throws: false }));

vi.mock("./flow/FlowPage", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./flow/FlowPage")>();
  return {
    ...actual,
    FlowRoute: () => {
      if (flow.throws) throw new Error("the card's run has no stage");
      return <actual.FlowRoute />;
    },
  };
});

const elsewhere = vi.hoisted(() => ({ machines: false, settings: false, topBar: false }));

vi.mock("./pages", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./pages")>();
  return {
    ...actual,
    MachinesRoute: () => {
      if (elsewhere.machines) throw new Error("the machine has no samples");
      return <actual.MachinesRoute />;
    },
    SettingsRoute: () => {
      if (elsewhere.settings) throw new Error("the settings row has no key");
      return <actual.SettingsRoute />;
    },
  };
});

vi.mock("./flow/FlowTopBar", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./flow/FlowTopBar")>();
  return {
    ...actual,
    FlowTopBar: (props: Parameters<typeof actual.FlowTopBar>[0]) => {
      if (elsewhere.topBar) throw new Error("the top bar has no needs");
      return <actual.FlowTopBar {...props} />;
    },
  };
});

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
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} } }));

const sockets = (path: string) => FakeSocket.all.filter((s) => s.url.split("?")[0].endsWith(path));

const live: UiMessage & { type: "state" } = {
  type: "state",
  protocol: 1,
  records: [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "working")],
  settings: settings(),
};

async function open(path: string) {
  const fresh = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: [path] }) });
  await fresh.load();
  const client = new QueryClient();
  client.setQueryData(machineQuery.queryKey, ME);
  render(
    <QueryClientProvider client={client}>
      <RouterProvider router={fresh} />
    </QueryClientProvider>,
  );
  for (const events of sockets("/api/events").slice(-1)) {
    act(() => events.open());
    act(() => events.deliver(JSON.stringify(live)));
  }
  return fresh;
}

beforeEach(() => {
  localStorage.clear();
  flow.throws = false;
  elsewhere.machines = false;
  elsewhere.settings = false;
  elsewhere.topBar = false;
  FakeSocket.install();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.spyOn(console, "warn").mockImplementation(() => {});
  fakeDaemon({
    "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] }),
    "/api/machines": () => json(200, { me: ME, machines: [] } satisfies MachineList),
    "GET /api/factory": () => json(200, { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high" }, projects: [] } satisfies FactoryOverview),
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("a page that fails to render", () => {
  it("shows a message in the page's own area and keeps the top bar", async () => {
    flow.throws = true;
    await open("/");

    const alert = (await screen.findByText("This part of the page could not be drawn.")).closest("[role=alert]");
    expect(alert).not.toBeNull();
    expect(alert!.textContent).toContain("the card's run has no stage");
    expect(screen.getByRole("button", { name: "New task" })).toBeDefined();
    expect(screen.queryByText("Something went wrong!")).toBeNull();
  });

  it("keeps an attached terminal pane and its socket when the page it sits beside throws", async () => {
    const router = await open("/terminals/t1");
    const pane = screen.getByTestId("pane-t1");
    const socket = sockets("/api/terminals/t1").at(-1)!;
    act(() => socket.open());

    flow.throws = true;
    await act(() => router.navigate({ to: "/" }));
    await screen.findByText("This part of the page could not be drawn.");

    expect(screen.getByTestId("pane-t1")).toBe(pane);
    expect(pane.isConnected).toBe(true);
    expect(socket.live).toBe(true);
    expect(sockets("/api/terminals/t1")).toHaveLength(1);
  });

  it("clears the message on moving to another page, and Try again draws the board once it no longer throws", async () => {
    flow.throws = true;
    const router = await open("/");
    await screen.findByText("This part of the page could not be drawn.");

    await act(() => router.navigate({ to: "/machines" }));
    expect(await screen.findByRole("article", { name: "studio" })).toBeDefined();
    expect(screen.queryByText("This part of the page could not be drawn.")).toBeNull();

    await act(() => router.navigate({ to: "/" }));
    await screen.findByText("This part of the page could not be drawn.");
    flow.throws = false;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));

    await waitFor(() => expect(screen.queryByText("This part of the page could not be drawn.")).toBeNull());
    expect(await screen.findByRole("region", { name: COLUMN_NAMES.building })).toBeDefined();
  });

  it("reads again what the page read on Try again, so a page a bad daemon answer broke draws once the answer is good", async () => {
    const good = { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high" }, projects: [] } satisfies FactoryOverview;
    let answer: unknown = {};
    fakeDaemon({
      "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] }),
      "/api/machines": () => json(200, { me: ME, machines: [] } satisfies MachineList),
      "GET /api/factory": () => json(200, answer),
    });
    await open("/");
    await screen.findByText("This part of the page could not be drawn.");

    answer = good;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));

    expect(await screen.findByRole("region", { name: COLUMN_NAMES.building })).toBeDefined();
    expect(screen.queryByText("This part of the page could not be drawn.")).toBeNull();
  });

  describe.each([
    { page: "Machines", path: "/machines" as const, message: "the machine has no samples", breaks: "machines" as const },
    { page: "Settings", path: "/settings" as const, message: "the settings row has no key", breaks: "settings" as const },
  ])("on the $page page", ({ path, message, breaks }) => {
    it("shows the message in the page's area and keeps the top bar and an attached terminal pane", async () => {
      const router = await open("/terminals/t1");
      const pane = screen.getByTestId("pane-t1");
      const socket = sockets("/api/terminals/t1").at(-1)!;
      act(() => socket.open());

      elsewhere[breaks] = true;
      await act(() => router.navigate({ to: path }));

      const alert = (await screen.findByText("This part of the page could not be drawn.")).closest("[role=alert]");
      expect(alert).not.toBeNull();
      expect(alert!.textContent).toContain(message);
      expect(screen.getByRole("button", { name: "New task" })).toBeDefined();
      expect(screen.getByTestId("pane-t1")).toBe(pane);
      expect(socket.live).toBe(true);
      expect(screen.queryByText("Something went wrong!")).toBeNull();
    });
  });

  describe("the board drawn at an unmatched path", () => {
    it("shows the message in the page's area and keeps the top bar", async () => {
      flow.throws = true;
      const router = await open("/board");

      const alert = await screen.findByRole("alert");
      expect(alert.textContent).toContain("This part of the page could not be drawn.");
      expect(alert.textContent).toContain("the card's run has no stage");
      expect(screen.getByRole("button", { name: "New task" })).toBeDefined();
      expect(screen.queryByText("Something went wrong!")).toBeNull();
      expect(router.state.location.pathname).toBe("/board");
    });

    it("keeps an attached terminal pane and its socket", async () => {
      const router = await open("/terminals/t1");
      const pane = screen.getByTestId("pane-t1");
      const socket = sockets("/api/terminals/t1").at(-1)!;
      act(() => socket.open());

      flow.throws = true;
      await act(() => router.navigate({ href: "/board" }));
      await screen.findByText("This part of the page could not be drawn.");

      expect(screen.getByTestId("pane-t1")).toBe(pane);
      expect(pane.isConnected).toBe(true);
      expect(socket.live).toBe(true);
      expect(sockets("/api/terminals/t1")).toHaveLength(1);
    });

    it("clears the message on moving to the Machines page", async () => {
      flow.throws = true;
      const router = await open("/board");
      await screen.findByText("This part of the page could not be drawn.");

      await act(() => router.navigate({ to: "/machines" }));
      expect(await screen.findByRole("article", { name: "studio" })).toBeDefined();
      expect(screen.queryByText("This part of the page could not be drawn.")).toBeNull();
      expect(screen.queryByRole("alert")).toBeNull();
    });

    it("draws the board again on moving to another unmatched path once it no longer throws", async () => {
      flow.throws = true;
      const router = await open("/board");
      await screen.findByText("This part of the page could not be drawn.");

      flow.throws = false;
      await act(() => router.navigate({ href: "/nowhere" }));

      expect(await screen.findByRole("region", { name: COLUMN_NAMES.building })).toBeDefined();
      expect(screen.queryByText("This part of the page could not be drawn.")).toBeNull();
      expect(router.state.location.pathname).toBe("/nowhere");
    });
  });

  it("says the whole page could not be drawn when Layout itself throws, not the router's unstyled text", async () => {
    elsewhere.topBar = true;
    await open("/");

    const alert = (await screen.findByText("The page could not be drawn.")).closest("[role=alert]");
    expect(screen.queryByText("This part of the page could not be drawn.")).toBeNull();
    expect(alert).not.toBeNull();
    expect(alert!.textContent).toContain("the top bar has no needs");
    expect(screen.getByRole("button", { name: "Try again" })).toBeDefined();
    expect(screen.queryByText("Something went wrong!")).toBeNull();
  });
});
