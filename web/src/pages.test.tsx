import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { machineQuery, type FactoryOverview } from "./api";
import { emptyState, fleet } from "./fleet";
import { routeTree } from "./App";
import { FactoryRoute, MachinesRoute, SettingsRoute, Shell, useShell, type ShellValue } from "./pages";
import { factoryStatus, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { FakeSocket, json, mockFetch, renderApp, withFleet } from "./test-utils";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const shared = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
  projects: [{ id: "p1", name: "foundry", repo: "https://github.com/acme/foundry.git" }],
});
const machines = fleet([sample(ME, 2, { load: 0.5 }), sample(OTHER, 9, { load: 0.3 }), workspace(ME, "w1", "fix login")], shared, {}, [ME, OTHER]);

function shell(): ShellValue {
  return {
    openJump: vi.fn(),
    openCreate: vi.fn(),
    openChanges: vi.fn(),
    openSteps: vi.fn(),
    started: vi.fn(),
    notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
  };
}

const inShell = (ui: ReactNode, value: ShellValue) => <Shell.Provider value={value}>{ui}</Shell.Provider>;

const overview: FactoryOverview = {
  settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high" },
  projects: [{ id: "p1", name: "foundry", factory: { on: true, logins: ["bot"], paused: false, priority: "normal" }, writer: null, status: null }],
};

describe("MachinesRoute", () => {
  it("shows the fleet view's machines, and starts a task on one through the shell", async () => {
    mockFetch();
    const value = shell();
    await renderApp(withFleet(inShell(<MachinesRoute />, value), { machines, here: ME, state: { ...emptyState, synced: true, settings: shared } }));
    expect(screen.getByRole("heading", { name: "Machines" })).toBeDefined();
    const laptop = screen.getByRole("article", { name: "laptop" });
    expect(within(screen.getByRole("article", { name: "studio" })).getByText("This machine")).toBeDefined();
    fireEvent.click(within(laptop).getByRole("button", { name: "New task here on laptop" }));
    expect(value.openCreate).toHaveBeenLastCalledWith("", OTHER);
  });

  it("shows the machines before the fleet's first state", async () => {
    mockFetch();
    await renderApp(withFleet(inShell(<MachinesRoute />, shell()), { machines, here: ME, state: { ...emptyState, synced: false } }));
    expect(screen.getByRole("article", { name: "studio" })).toBeDefined();
  });
});

describe("FactoryRoute", () => {
  it("shows the fleet view's held-up run, and opens its workspace's changes through the shell", async () => {
    mockFetch(json(200, overview));
    const value = shell();
    const factory = factoryStatus("p1", {}, { "acme__foundry__170__1": { kind: "stuck", workspaces: ["w1"] } });
    await renderApp(withFleet(inShell(<FactoryRoute />, value), { machines, here: ME, state: { ...emptyState, synced: true, settings: shared, factory } }));
    expect(screen.getByRole("heading", { name: "Factory" })).toBeDefined();
    expect(await screen.findByRole("region", { name: "foundry" })).toBeDefined();
    fireEvent.click(await screen.findByRole("button", { name: "Changes in fix login" }));
    expect(value.openChanges).toHaveBeenLastCalledWith("w1");
  });

  it("shows nothing until the fleet's state is synced", async () => {
    mockFetch(json(200, overview));
    await renderApp(withFleet(inShell(<FactoryRoute />, shell()), { machines, here: ME, state: { ...emptyState, synced: false, settings: shared } }));
    expect(screen.queryByRole("heading", { name: "Factory" })).toBeNull();
  });
});

describe("SettingsRoute", () => {
  it("shows the settings page once the fleet's state is synced", async () => {
    mockFetch();
    await renderApp(withFleet(inShell(<SettingsRoute />, shell()), { machines, here: ME, state: { ...emptyState, synced: true, settings: shared } }), "/settings");
    expect(screen.getByRole("navigation", { name: "Settings" })).toBeDefined();
  });

  it("shows nothing until the fleet's state is synced", async () => {
    mockFetch();
    await renderApp(withFleet(inShell(<SettingsRoute />, shell()), { machines, here: ME, state: { ...emptyState, synced: false, settings: shared } }), "/settings");
    expect(screen.queryByRole("navigation", { name: "Settings" })).toBeNull();
  });
});

describe("a path the app does not route", () => {
  it("shows the board in the outlet, as it did before routes rendered pages", async () => {
    mockFetch();
    const NotFound = routeTree.options.notFoundComponent ?? (() => null);
    await renderApp(withFleet(inShell(<NotFound isNotFound routeId="__root__" />, shell()), { machines, here: ME, state: { ...emptyState, synced: true, settings: shared } }), "/");
    expect(screen.getByRole("textbox", { name: "New task" })).toBeDefined();
  });
});

describe("the first-run page", () => {
  it("keeps the next that needs you over the Launchpad while its task is still starting", async () => {
    FakeSocket.install();
    vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
    const posts: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((url: string, init: RequestInit = {}) => {
        if (url === "/api/attention") return Promise.resolve(json(200, { items: [] }));
        if (url === "/api/placements") return Promise.resolve(json(200, { requests: [] }));
        if (url === "/api/briefs") return Promise.resolve(json(200, {}));
        if (init.method === "POST") posts.push(url);
        return new Promise<Response>(() => {});
      }),
    );
    const app = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ["/"] }) });
    await app.load();
    const client = new QueryClient();
    client.setQueryData(machineQuery.queryKey, ME);
    render(
      <QueryClientProvider client={client}>
        <RouterProvider router={app} />
      </QueryClientProvider>,
    );
    const events = FakeSocket.all.filter((s) => s.url.endsWith("/api/events")).at(-1)!;
    act(() => events.open());
    act(() => events.deliver(JSON.stringify({ type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() })));

    fireEvent.change(await screen.findByLabelText("What should Claude work on?"), { target: { value: "Add search." } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(posts).toHaveLength(1));
    for (const record of [workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "waiting_for_you", { model: "sonnet" })]) {
      act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record })));
    }

    expect(screen.getByLabelText("What should Claude work on?")).toBeDefined();
    expect(await screen.findByRole("link", { name: /^Next that needs you: fix login \/ sonnet/ })).toBeDefined();
  });
});

describe("useShell", () => {
  it("throws outside a Shell", () => {
    function Reads() {
      useShell();
      return null;
    }
    vi.spyOn(console, "error").mockImplementation(() => {});
    expect(() => render(<Reads />)).toThrow();
  });
});
