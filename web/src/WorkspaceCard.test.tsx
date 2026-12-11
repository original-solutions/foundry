import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router";
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord } from "./api";
import { fleet, withFactory, type MachineView } from "./fleet";
import { cards } from "./lanes";
import { factoryStatus, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { json } from "./test-utils";
import { WorkspaceCard } from "./WorkspaceCard";

const records: AnyRecord[] = [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];

beforeEach(() => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => json(404, { error: "none" })),
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

async function show(machines: MachineView[]) {
  const [card] = cards(machines);
  const root = createRootRoute({
    component: () => <WorkspaceCard card={card} showMachine={false} onChanges={() => {}} leaving={false} knownHere onNavigate={() => {}} />,
  });
  const router = createRouter({
    routeTree: root.addChildren([createRoute({ getParentRoute: () => root, path: "/terminals/$terminalId" })]),
    history: createMemoryHistory({ initialEntries: ["/"] }),
  });
  await router.load();
  render(
    <QueryClientProvider client={new QueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}

describe("WorkspaceCard on its own", () => {
  it("is named by its heading and links each terminal", async () => {
    await show(fleet(records, settings()));
    const article = await screen.findByRole("article", { name: "fix login" });
    expect(within(article).getByRole("heading", { name: "fix login" })).toBeDefined();
    expect(within(article).getByText(/fix-login/)).toBeDefined();
    expect(within(article).getAllByRole("link").some((a) => a.getAttribute("href") === "/terminals/t1")).toBe(true);
  });

  it("keeps a factory run card's workspace name as its accessible name while it shows the project", async () => {
    await show(withFactory(fleet(records, settings()), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] })));
    const article = await screen.findByRole("article", { name: "fix login" });
    expect(within(article).getByRole("heading").textContent).toBe("demo");
  });
});
