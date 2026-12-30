import { afterEach, describe, expect, it, vi } from "vitest";
import { reloadIfStale } from "./fresh";
import { json } from "./test-utils";

const page = (script: string) => `<!doctype html><html><head><script type="module" crossorigin src="${script}"></script></head><body></body></html>`;

function loadedFrom(script: string) {
  const tag = document.createElement("script");
  tag.type = "module";
  tag.src = script;
  document.head.append(tag);
}

afterEach(() => {
  vi.useRealTimers();
  document.head.innerHTML = "";
  vi.unstubAllGlobals();
});

describe("reloadIfStale", () => {
  it("reloads when the daemon's page now loads another bundle, as after an upgrade", async () => {
    loadedFrom("/assets/index-old.js");
    const read = vi.fn(async () => new Response(page("/assets/index-new.js"), { status: 200 }));
    vi.stubGlobal("fetch", read);
    const reload = vi.fn();

    expect(await reloadIfStale(reload)).toBe(true);

    expect(read).toHaveBeenCalledWith("/", { cache: "no-store" });
    expect(reload).toHaveBeenCalledOnce();
  });

  it("stays when the daemon serves the bundle this page runs", async () => {
    loadedFrom("/assets/index-same.js");
    vi.stubGlobal("fetch", vi.fn(async () => new Response(page("/assets/index-same.js"), { status: 200 })));
    const reload = vi.fn();

    expect(await reloadIfStale(reload)).toBe(false);

    expect(reload).not.toHaveBeenCalled();
  });

  it("stays when the page cannot be read or names no bundle, and asks nothing when this page has none", async () => {
    const reload = vi.fn();
    loadedFrom("/assets/index-old.js");
    vi.stubGlobal("fetch", vi.fn(async () => json(500, { error: "down" })));
    expect(await reloadIfStale(reload)).toBe(false);
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("offline"))));
    expect(await reloadIfStale(reload)).toBe(false);
    vi.stubGlobal("fetch", vi.fn(async () => new Response("<html></html>", { status: 200 })));
    expect(await reloadIfStale(reload)).toBe(false);
    expect(reload).not.toHaveBeenCalled();

    document.head.innerHTML = "";
    const read = vi.fn();
    vi.stubGlobal("fetch", read);
    expect(await reloadIfStale(reload)).toBe(false);
    expect(read).not.toHaveBeenCalled();
  });

  it("waits as long as the answer takes when it is given no signal", async () => {
    vi.useFakeTimers();
    loadedFrom("/assets/index-old.js");
    vi.stubGlobal("fetch", vi.fn(() => new Promise((resolve) => setTimeout(() => resolve(new Response(page("/assets/index-new.js"), { status: 200 })), 60_000))));
    const reload = vi.fn();
    const stale = reloadIfStale(reload);

    await vi.advanceTimersByTimeAsync(60_000);

    expect(await stale).toBe(true);
    expect(reload).toHaveBeenCalledOnce();
  });

  it("ends its request and stays when its signal aborts", async () => {
    loadedFrom("/assets/index-old.js");
    const read = vi.fn((_: string, { signal }: RequestInit) => new Promise<Response>((_resolve, reject) => signal?.addEventListener("abort", () => reject(signal.reason))));
    vi.stubGlobal("fetch", read);
    const reload = vi.fn();
    const stop = new AbortController();
    const stale = reloadIfStale(reload, stop.signal);
    expect(read).toHaveBeenCalledWith("/", { cache: "no-store", signal: stop.signal });

    stop.abort();

    expect(await stale).toBe(false);
    expect(reload).not.toHaveBeenCalled();
  });
});
