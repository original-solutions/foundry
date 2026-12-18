import { createMemoryHistory, createRouter, useRouter, useSearch } from "@tanstack/react-router";
import { screen } from "@testing-library/react";
import { createElement } from "react";
import { describe, expect, it } from "vitest";
import { routeTree, router } from "./App";
import { paths, rootSearch } from "./routing";
import { renderApp } from "./test-utils";

const fullPaths = (routes: Record<string, { fullPath: string }>) => Object.values(routes).map((route) => (route.fullPath === "/" ? "/" : route.fullPath.replace(/\/$/, "")));

it("routes none of the removed pages", () => {
  for (const gone of ["/shipping", "/timeline", "/flow", "/factory"]) expect(paths as readonly string[]).not.toContain(gone);
});

it("lists every full path the app's router routes, and no other", () => {
  const routed = fullPaths(router.routesByPath);
  expect(new Set(routed)).toEqual(new Set(paths));
  expect(routed).toHaveLength(paths.length);
});

it("gives renderApp's router every listed path, and no other", async () => {
  function Routed() {
    return createElement("output", null, JSON.stringify(fullPaths(useRouter().routesByPath)));
  }
  await renderApp(createElement(Routed));
  const routed: string[] = JSON.parse(screen.getByRole("status").textContent ?? "");
  expect(new Set(routed)).toEqual(new Set(paths));
  expect(routed).toHaveLength(paths.length);
});

describe("rootSearch", () => {
  it("reads a number as text", () => {
    expect(rootSearch({ share: 42 })).toEqual({ share: "42" });
  });

  it("keeps a string as it is", () => {
    expect(rootSearch({ share: "abc" })).toEqual({ share: "abc" });
  });

  it("no longer reads the machine filter", () => {
    expect(rootSearch({ machine: "m1", share: "abc" })).toEqual({ share: "abc" });
  });

  it("leaves an absent key undefined", () => {
    expect(rootSearch({ lens: "shipping" }).share).toBeUndefined();
  });

  describe("blocked", () => {
    it("keeps blocked as the string 1 when given 1 or \"1\"", () => {
      expect(rootSearch({ blocked: 1 }).blocked).toBe("1");
      expect(rootSearch({ blocked: "1" }).blocked).toBe("1");
    });

    it("leaves blocked undefined when absent", () => {
      expect(rootSearch({ share: "abc" }).blocked).toBeUndefined();
    });

    it("leaves blocked undefined for any other value", () => {
      for (const raw of [0, 2, "0", "true", true, ""]) expect(rootSearch({ blocked: raw }).blocked).toBeUndefined();
    });
  });
});

describe("the root route's search", () => {
  it("reads share as text in the app's router", async () => {
    const app = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ["/?machine=123&share=42"] }) });
    await app.load();
    expect(app.state.matches[0].search).toMatchObject({ share: "42" });
  });

  it("reads share as text in renderApp's router", async () => {
    function Searched() {
      return createElement("output", null, JSON.stringify(useSearch({ from: "__root__" })));
    }
    await renderApp(createElement(Searched), "/?machine=123&share=42");
    expect(JSON.parse(screen.getByRole("status").textContent ?? "")).toMatchObject({ share: "42" });
  });

  describe("blocked in the URL", () => {
    it("writes blocked as 1 in the app's router", async () => {
      const app = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ["/"] }) });
      await app.load();
      await app.navigate({ to: ".", search: (s) => ({ ...s, blocked: "1" }) });
      expect(app.state.location.href).toBe("/?blocked=1");
      expect(app.state.matches[0].search).toMatchObject({ blocked: "1" });
    });

    it("writes blocked as 1 in renderApp's router", async () => {
      const { router: app } = await renderApp(createElement("p"), "/?share=x");
      await app.navigate({ to: ".", search: (s) => ({ ...s, blocked: "1" }) });
      expect(app.state.location.href).toBe("/?share=x&blocked=1");
    });

    it("keeps a loaded /?blocked=1 as it is", async () => {
      const { router: app } = await renderApp(createElement("p"), "/?blocked=1");
      expect(app.state.location.href).toBe("/?blocked=1");
      expect(app.state.location.search).toMatchObject({ blocked: 1 });
    });
  });
});

export function unregisteredPathFailsTsc() {
  // @ts-expect-error "/nowhere" is not a registered path
  void router.navigate({ to: "/nowhere" });
}
