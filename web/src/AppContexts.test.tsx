import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { act, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { machineQuery, type Changes, type UiMessage } from "./api";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, FakeSocket, json } from "./test-utils";

const seen = vi.hoisted(() => ({ shell: [] as unknown[], factory: [] as unknown[] }));

vi.mock("./flow/FlowPage", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./flow/FlowPage")>();
  const { useContext } = await import("react");
  const { FactoryContext } = await import("./factory");
  const { Shell } = await import("./pages");
  return {
    ...actual,
    FlowRoute: () => {
      seen.shell.push(useContext(Shell));
      seen.factory.push(useContext(FactoryContext));
      return actual.FlowRoute();
    },
  };
});

const { routeTree } = await import("./App");

beforeEach(() => {
  seen.shell.length = 0;
  seen.factory.length = 0;
  localStorage.clear();
  FakeSocket.install();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) });
});

afterEach(() => vi.unstubAllGlobals());

const state = (glyph: "working" | "idle"): UiMessage & { type: "state" } => ({
  type: "state",
  protocol: 1,
  records: [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", glyph)],
  settings: settings(),
});

describe("the app shell", () => {
  it("hands the board the same Shell and factory values when a fleet update changes neither", async () => {
    const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ["/"] }) });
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
    act(() => events.deliver(JSON.stringify(state("working"))));
    await waitFor(() => expect(seen.shell.length).toBeGreaterThan(0));
    const renders = seen.shell.length;
    const shell = seen.shell.at(-1);
    const factory = seen.factory.at(-1);
    expect(shell).toBeDefined();
    expect(factory).toEqual({});

    act(() => events.deliver(JSON.stringify(state("idle"))));
    await waitFor(() => expect(seen.shell.length).toBeGreaterThan(renders));
    expect(seen.shell.slice(renders).every((value) => value === shell)).toBe(true);
    expect(seen.factory.slice(renders).every((value) => value === factory)).toBe(true);
  });
});
