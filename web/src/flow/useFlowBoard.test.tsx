import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { machineQuery, type Changes, type UiMessage } from "../api";
import { routeTree } from "../App";
import { ME, sample, session, settings, terminal, workspace } from "../test-fixtures";
import { fakeDaemon, FakeSocket, json, type FakeDaemon } from "../test-utils";
import { COLUMN_NAMES } from "./place";
import { flowBoard } from "./place";
import { useBoard } from "./useFlowBoard";

vi.mock("./place", async (importOriginal) => {
  const real = await importOriginal<typeof import("./place")>();
  return { ...real, flowBoard: vi.fn(real.flowBoard) };
});

const placed = () => vi.mocked(flowBoard).mock.calls.length;

const state: UiMessage & { type: "state" } = {
  type: "state",
  protocol: 1,
  records: [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")],
  settings: settings(),
};

let daemon: FakeDaemon;

beforeEach(() => {
  localStorage.clear();
  vi.mocked(flowBoard).mockClear();
  FakeSocket.install();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  daemon = fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) });
});

afterEach(() => vi.unstubAllGlobals());

async function open(path: string, records = state.records) {
  const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: [path] }) });
  await router.load();
  const client = new QueryClient();
  client.setQueryData(machineQuery.queryKey, ME);
  render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  const events = FakeSocket.all.filter((s) => s.url.split("?")[0].endsWith("/api/events")).at(-1)!;
  act(() => events.open());
  act(() => events.deliver(JSON.stringify({ ...state, records })));
  return events;
}

async function settle() {
  let before = -1;
  while (before !== placed()) {
    before = placed();
    await act(() => new Promise((r) => setTimeout(r, 50)));
  }
}

const columnsShown = () => Object.values(COLUMN_NAMES).forEach((name) => expect(screen.getByRole("region", { name })).toBeDefined());

describe("the flow board", () => {
  it("is placed once per fleet message on the board page, not once for the top bar and again for the page", async () => {
    const events = await open("/");
    await waitFor(columnsShown);
    await waitFor(() => expect(daemon.reads.some((r) => r.url.endsWith("/api/workspaces/w1/pr"))).toBe(true));
    await settle();
    const before = placed();
    act(() => events.deliver(JSON.stringify({ type: "settings", protocol: 1, settings: settings({ seq: 2, projects: [{ id: "p1", name: "renamed", repo: "/tmp/demo.git" }] }) })));
    await settle();
    expect(placed() - before).toBe(1);
  });

  it("gives a gate's workspace made again for a Resume no card and reads no pull request for it", async () => {
    await open("/", [...state.records, workspace(ME, "w9", "gate #3001 · 1-1"), terminal(ME, "t9", "w9", "running"), session(ME, "s9", "w9", "t9", "working")]);
    await waitFor(columnsShown);
    await waitFor(() => expect(daemon.reads.some((r) => r.url.endsWith("/api/workspaces/w1/pr"))).toBe(true));
    await settle();
    expect(daemon.reads.some((r) => r.url.endsWith("/api/workspaces/w9/pr"))).toBe(false);
    expect(screen.queryByText("gate #3001 · 1-1")).toBeNull();
  });

  it("shows its columns at a path no route names", async () => {
    await open("/nowhere");
    await waitFor(columnsShown);
  });

  it("is not read outside a board provider", () => {
    function Reader() {
      useBoard();
      return null;
    }
    const quiet = vi.spyOn(console, "error").mockImplementation(() => {});
    expect(() => render(<Reader />)).toThrow(/FlowBoardContext/);
    quiet.mockRestore();
  });
});
