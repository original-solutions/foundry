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

  it.each([
    ["the daemon does not answer", (answer: Promise<Response>) => answer],
    ["the answer never finishes", async (answer: Promise<Response>) => ({ ok: true, text: async () => (await answer).text() }) as Response],
  ])("stays after 5 seconds when %s, and a late answer does not reload", async (_, read) => {
    vi.useFakeTimers();
    loadedFrom("/assets/index-old.js");
    let answer!: (response: Response) => void;
    const late = new Promise<Response>((resolve) => (answer = resolve));
    vi.stubGlobal("fetch", vi.fn(() => read(late)));
    const reload = vi.fn();
    const settled = vi.fn();
    void reloadIfStale(reload).then(settled);

    await vi.advanceTimersByTimeAsync(4_999);
    expect(settled).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(settled).toHaveBeenCalledExactlyOnceWith(false);

    answer(new Response(page("/assets/index-new.js"), { status: 200 }));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(reload).not.toHaveBeenCalled();
  });
});
