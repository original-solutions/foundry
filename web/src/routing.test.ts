import { createMemoryHistory, createRouter, useRouter, useSearch } from "@tanstack/react-router";
import { screen } from "@testing-library/react";
import { createElement } from "react";
import { describe, expect, it } from "vitest";
import { routeTree, router } from "./App";
import { paths, rootSearch } from "./routing";
import { renderApp } from "./test-utils";

const fullPaths = (routes: Record<string, { fullPath: string }>) => Object.values(routes).map((route) => (route.fullPath === "/" ? "/" : route.fullPath.replace(/\/$/, "")));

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
    expect(rootSearch({ machine: 123, share: 42 })).toEqual({ machine: "123", share: "42" });
  });

  it("keeps a string as it is", () => {
    expect(rootSearch({ machine: "m1", share: "abc" })).toEqual({ machine: "m1", share: "abc" });
  });

  it("leaves an absent key undefined", () => {
    const search = rootSearch({ lens: "shipping" });
    expect(search.machine).toBeUndefined();
    expect(search.share).toBeUndefined();
  });
});

describe("the root route's search", () => {
  it("reads share and machine as text in the app's router", async () => {
    const app = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ["/?machine=123&share=42"] }) });
    await app.load();
    expect(app.state.matches[0].search).toMatchObject({ machine: "123", share: "42" });
  });

  it("reads share and machine as text in renderApp's router", async () => {
    function Searched() {
      return createElement("output", null, JSON.stringify(useSearch({ from: "__root__" })));
    }
    await renderApp(createElement(Searched), "/?machine=123&share=42");
    expect(JSON.parse(screen.getByRole("status").textContent ?? "")).toMatchObject({ machine: "123", share: "42" });
  });
});

export function unregisteredPathFailsTsc() {
  // @ts-expect-error "/nowhere" is not a registered path
  void router.navigate({ to: "/nowhere" });
}
