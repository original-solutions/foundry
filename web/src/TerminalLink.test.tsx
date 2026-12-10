import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router";
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { TerminalLink, useShownTerminal } from "./TerminalLink";

function Shown() {
  return <output>{useShownTerminal() ?? "none"}</output>;
}

async function at(path: string, basepath?: string) {
  const ui = () => (
    <>
      <TerminalLink terminal="t 1">open</TerminalLink>
      <Shown />
    </>
  );
  const root = createRootRoute({ component: ui });
  const router = createRouter({
    routeTree: root.addChildren(["/", "/terminals/$terminalId"].map((path) => createRoute({ getParentRoute: () => root, path }))),
    history: createMemoryHistory({ initialEntries: [path] }),
    basepath,
  });
  await router.load();
  render(<RouterProvider router={router} />);
}

describe("TerminalLink", () => {
  it("takes its href from the terminal route, under the router's basepath", async () => {
    await at("/app/", "/app");
    expect(screen.getByRole("link", { name: "open" }).getAttribute("href")).toBe("/app/terminals/t%201");
  });

  it("reads which terminal the page shows from the route's own params", async () => {
    await at("/terminals/t%201");
    expect(screen.getByRole("status").textContent).toBe("t 1");
  });
});
