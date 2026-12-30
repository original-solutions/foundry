import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyState } from "./fleet";
import { fakeDaemon, json, withFleet } from "./test-utils";

const loads = vi.hoisted(() => ({ director: 0, machines: 0, storage: 0, settings: 0, broken: false }));

function counted(page: "director" | "machines" | "storage" | "settings", name: string) {
  return {
    get [name]() {
      loads[page] += 1;
      if (loads.broken) throw new TypeError("Failed to fetch dynamically imported module");
      return () => <p>{page} page</p>;
    },
  };
}

vi.mock("./DirectorPage", () => counted("director", "DirectorPage"));
vi.mock("./Machines", () => counted("machines", "MachinesPage"));
vi.mock("./MachineStorage", () => counted("storage", "MachineStoragePage"));
vi.mock("./SettingsPage", () => counted("settings", "SettingsPage"));

const reloadIfStale = vi.hoisted(() => vi.fn(async () => false));
vi.mock("./fresh", () => ({ reloadIfStale }));

beforeEach(() => {
  vi.resetModules();
  reloadIfStale.mockClear();
  Object.assign(loads, { director: 0, machines: 0, storage: 0, settings: 0, broken: false });
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

describe("preloadPages", () => {
  it("loads all four pages, and nothing loads before it is called", async () => {
    const { preloadPages } = await import("./pages");
    expect(loads).toMatchObject({ director: 0, machines: 0, storage: 0, settings: 0 });
    await expect(preloadPages()).resolves.toBeUndefined();
    expect(loads).toMatchObject({ director: 1, machines: 1, storage: 1, settings: 1 });
  });

  it("never rejects or reloads when the pages fail to load, and opening one later loads it again", async () => {
    fakeDaemon({ "/api/machines": () => json(200, { me: "", machines: [] }) });
    const { DirectorRoute, preloadPages } = await import("./pages");
    loads.broken = true;
    await expect(preloadPages()).resolves.toBeUndefined();
    expect(loads).toMatchObject({ director: 1, machines: 1, storage: 1, settings: 1 });
    expect(reloadIfStale).not.toHaveBeenCalled();

    loads.broken = false;
    render(withFleet(<DirectorRoute />, { machines: [], here: undefined, state: emptyState }));
    expect(await screen.findByText("director page")).toBeDefined();
    expect(loads.director).toBe(2);
  });
});

describe("main", () => {
  it("preloads the pages once, 2,000 ms after the first render", async () => {
    const preloadPages = vi.fn(async () => {});
    vi.doMock("./pages", () => ({ preloadPages }));
    vi.doMock("./App", () => ({ router: {} }));
    vi.doMock("@tanstack/react-router", () => ({ RouterProvider: () => <p>the app</p> }));
    document.body.innerHTML = '<div id="root"></div>';
    vi.useFakeTimers();
    await act(() => import("./main"));
    expect(screen.getByText("the app")).toBeDefined();

    await vi.advanceTimersByTimeAsync(1_999);
    expect(preloadPages).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(preloadPages).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(preloadPages).toHaveBeenCalledOnce();
    vi.doUnmock("./pages");
    vi.doUnmock("./App");
    vi.doUnmock("@tanstack/react-router");
  });
});
