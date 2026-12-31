import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { machineQuery, type UiMessage } from "./api";
import { emptyState, fleet } from "./fleet";
import { routeTree } from "./App";
import { MachinesRoute, preloadPages, SettingsRoute, Shell, useShell, type ShellValue } from "./pages";
import { ME, OTHER, sample, settings, terminal, workspace } from "./test-fixtures";
import { FakeSocket, json, mockFetch, renderApp, withFleet } from "./test-utils";

beforeAll(preloadPages);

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
    openKeys: vi.fn(),
    openCreate: vi.fn(),
    openSchedule: vi.fn(),
    openChanges: vi.fn(),
    openSteps: vi.fn(),
    started: vi.fn(),
    notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
  };
}

const inShell = (ui: ReactNode, value: ShellValue) => <Shell.Provider value={value}>{ui}</Shell.Provider>;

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

function stubFleetFetch(posts: string[] = []) {
  FakeSocket.install();
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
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
}

async function openApp(path: string, records: UiMessage & { type: "state" }) {
  const app = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: [path] }) });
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
  act(() => events.deliver(JSON.stringify(records)));
  return { app, events };
}

const withWork: UiMessage & { type: "state" } = { type: "state", protocol: 1, records: [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running")], settings: settings() };
const firstRun: UiMessage & { type: "state" } = { type: "state", protocol: 1, records: [sample(ME, 1)], settings: settings() };

describe("a path the app does not route", () => {
  it.each(["/foo", "/settings/a/b"])("shows the board at %s on a fleet with work", async (path) => {
    stubFleetFetch();
    await openApp(path, withWork);
    expect(await screen.findByRole("region", { name: "Need you" })).toBeDefined();
    expect(screen.queryByText(/not found/i)).toBeNull();
  });

  it("shows the Flow page, first-run box included, on a first-run fleet", async () => {
    stubFleetFetch();
    await openApp("/foo", firstRun);
    expect(await screen.findByLabelText("What should Claude work on?")).toBeDefined();
    expect(screen.queryByText(/not found/i)).toBeNull();
  });
});

describe("the settings route", () => {
  it("keeps one Settings page while moving between categories", async () => {
    stubFleetFetch();
    const { app } = await openApp("/settings", withWork);
    const nav = await screen.findByRole("navigation", { name: "Settings" });
    for (const category of ["director", "projects", "schedules"]) {
      await act(() => app.navigate({ to: "/settings/$category", params: { category } }));
      await waitFor(() => expect(app.state.location.pathname).toBe(`/settings/${category}`));
      expect(screen.getByRole("navigation", { name: "Settings" })).toBe(nav);
    }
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
