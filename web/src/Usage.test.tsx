import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { focusManager } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
// The extension is spelled out: on a case-insensitive disk (macOS) "./Usage" finds usage.ts first.
import { Usage } from "./Usage.tsx";
import { json, renderApp } from "./test-utils";
import type { UsagePoint } from "./usage";

const machines = [
  { id: "m1", name: "studio" },
  { id: "m2", name: "laptop" },
];

const point = (at: number, cpu: number): UsagePoint => ({ at, minutes: 60, cpu_mean: cpu, cpu_max: cpu + 10, memory_mean: 40, memory_max: 45 });
const body = (ats: number[]) => ({ bucket_seconds: 3600, from: 0, to: 4 * 3600, points: ats.map((at) => point(at, 20)) });

/** Stubs fetch with `answer(id, days)` per usage call, and returns every call's machine and body. */
function stub(answer: (id: string, days: number) => Response | Promise<Response>) {
  const calls: { id: string; body: { days: number } }[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      const id = /\/api\/machines\/([^/]+)\/usage/.exec(url)?.[1];
      if (!id) return json(200, {});
      const sent = JSON.parse(init.body as string) as { days: number };
      calls.push({ id, body: sent });
      return answer(id, sent.days);
    }),
  );
  return calls;
}

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("Usage", () => {
  it("shows 7 days pressed and asks for 7 days first", async () => {
    const calls = stub(() => json(200, body([0, 3600])));
    await renderApp(<Usage machines={machines} />);
    expect(screen.getByRole("button", { name: "7 days" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("button", { name: "1 day" }).getAttribute("aria-pressed")).toBe("false");
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls.every((c) => c.body.days === 7)).toBe(true);
  });

  it("says it is loading until the answers arrive", async () => {
    stub(() => json(200, body([0])));
    await renderApp(<Usage machines={machines} />);
    expect(screen.getByText("Loading utilisation…")).toBeDefined();
    expect(await screen.findByText(/^Fleet: CPU average/)).toBeDefined();
    expect(screen.queryByText("Loading utilisation…")).toBeNull();
  });

  it("fetches every machine with 90 days when 90 days is chosen", async () => {
    const calls = stub(() => json(200, body([0])));
    await renderApp(<Usage machines={machines} />);
    await screen.findByText(/^Fleet: CPU average/);
    fireEvent.click(screen.getByRole("button", { name: "90 days" }));
    await waitFor(() => expect(calls.filter((c) => c.body.days === 90).map((c) => c.id).sort()).toEqual(["m1", "m2"]));
  });

  it("breaks a machine's line at a missing bucket", async () => {
    stub((id) => json(200, body(id === "m1" ? [0, 3600, 3 * 3600] : [0])));
    await renderApp(<Usage machines={machines} />);
    const row = await screen.findByRole("listitem", { name: "studio" });
    expect(row.querySelectorAll('polyline[data-series="cpu-mean"]')).toHaveLength(2);
    expect(row.querySelectorAll('polyline[data-series="cpu-mean"]')[1].getAttribute("points")).toBe("75.00,24.00 100.00,24.00");
    expect(within(row).getByText(/CPU average 20%, peak 30% · memory average 40%/)).toBeDefined();
  });

  it("says an older Foundry cannot show its usage, and counts the machines that answered", async () => {
    stub((id) => (id === "m2" ? json(404, {}) : json(200, body([0]))));
    await renderApp(<Usage machines={machines} />);
    const row = await screen.findByRole("listitem", { name: "laptop" });
    expect(within(row).getByText("Runs an older Foundry. Update it to see its usage.")).toBeDefined();
    expect(screen.getByText(/from 1 of 2 machines/)).toBeDefined();
  });

  it("says the same for a carried call the owner does not carry", async () => {
    stub((id) => (id === "m2" ? json(400, { error: "a carried call names a route that is not carried" }) : json(200, body([0]))));
    await renderApp(<Usage machines={machines} />);
    const row = await screen.findByRole("listitem", { name: "laptop" });
    expect(within(row).getByText("Runs an older Foundry. Update it to see its usage.")).toBeDefined();
  });

  it("reads the not_carried reason, not the sentence", async () => {
    stub((id) => (id === "m2" ? json(400, { error: "another sentence", reason: "not_carried" }) : json(200, body([0]))));
    await renderApp(<Usage machines={machines} />);
    const row = await screen.findByRole("listitem", { name: "laptop" });
    expect(within(row).getByText("Runs an older Foundry. Update it to see its usage.")).toBeDefined();
  });

  it("shows the message when a machine cannot be reached", async () => {
    stub((id) => (id === "m2" ? json(503, { error: "machine is offline" }) : json(200, body([0]))));
    await renderApp(<Usage machines={machines} />);
    const row = await screen.findByRole("listitem", { name: "laptop" });
    expect(within(row).getByText("Usage could not be loaded: machine is offline")).toBeDefined();
  });

  it("shows the whole fleet row when CPU and memory differ, and no count when all answered", async () => {
    stub((id) => json(200, { bucket_seconds: 3600, from: 0, to: 7200, points: [{ at: 0, minutes: 60, cpu_mean: id === "m1" ? 20 : 40, cpu_max: 90, memory_mean: 70, memory_max: 80 }] }));
    await renderApp(<Usage machines={machines} />);
    const fleet = await screen.findByRole("listitem", { name: "Fleet" });
    expect(fleet.textContent).toBe("Fleet: CPU average 30%, busiest 30% · memory average 70%");
    expect(screen.queryByText(/ of 2 machines/)).toBeNull();
  });

  it("labels each chart with every series' low and high, and plots 50% halfway", async () => {
    stub(() => json(200, { bucket_seconds: 3600, from: 0, to: 7200, points: [point(0, 20), { ...point(3600, 50), memory_mean: 60 }] }));
    await renderApp(<Usage machines={machines} />);
    const row = await screen.findByRole("listitem", { name: "studio" });
    expect(row.querySelector("svg")!.getAttribute("aria-label")).toBe("last 7 days: CPU max from 30% to 60%, CPU mean from 20% to 50%, memory mean from 40% to 60%");
    expect(row.querySelector('polyline[data-series="cpu-mean"]')!.getAttribute("points")).toBe("0.00,24.00 50.00,15.00");
    const fleet = screen.getByRole("listitem", { name: "Fleet" });
    expect(fleet.querySelector("svg")!.getAttribute("aria-label")).toBe("last 7 days: CPU from 20% to 50%, memory from 40% to 60%");
  });

  it("says no machine's utilisation could be loaded when every machine fails", async () => {
    stub(() => json(503, { error: "machine is offline" }));
    await renderApp(<Usage machines={machines} />);
    const fleet = await screen.findByRole("listitem", { name: "Fleet" });
    expect(fleet.textContent).toBe("Fleet: no utilisation could be loaded · from 0 of 2 machines");
    expect(fleet.querySelector("svg")).toBeNull();
  });

  it("says a machine that answered with no points recorded none", async () => {
    stub((id) => json(200, body(id === "m2" ? [] : [0])));
    await renderApp(<Usage machines={machines} />);
    const row = await screen.findByRole("listitem", { name: "laptop" });
    expect(row.textContent).toBe("laptopNo utilisation recorded in this range");
    expect(row.querySelector("svg")).toBeNull();
    expect(screen.getByRole("listitem", { name: "Fleet" }).textContent).toBe("Fleet: CPU average 20%, busiest 20% · memory average 40%");
  });

  it("shows the error of a read that fails without an answer, and counts that machine out", async () => {
    stub((id) => (id === "m2" ? Promise.reject(new TypeError("Failed to fetch")) : json(200, body([0]))));
    await renderApp(<Usage machines={machines} />);
    const row = await screen.findByRole("listitem", { name: "laptop" });
    expect(within(row).getByText("Usage could not be loaded: Failed to fetch")).toBeDefined();
    expect(screen.getByText(/from 1 of 2 machines/)).toBeDefined();
  });

  it("shows the daemon's message for another refusal", async () => {
    stub((id) => (id === "m2" ? json(400, { error: "bad days" }) : json(200, body([0]))));
    await renderApp(<Usage machines={machines} />);
    const row = await screen.findByRole("listitem", { name: "laptop" });
    expect(within(row).getByText("Usage could not be loaded: bad days")).toBeDefined();
  });

  it("lets a failed refresh win over the earlier answer", async () => {
    let n = 0;
    stub((id) => (id === "m2" && ++n > 1 ? json(503, { error: "machine is offline" }) : json(200, body([0]))));
    const { client } = await renderApp(<Usage machines={machines} />);
    await screen.findByText(/^Fleet: CPU average/);
    expect(screen.queryByText(/ of 2 machines/)).toBeNull();
    await client.refetchQueries({ queryKey: ["usage"] });
    const row = await screen.findByRole("listitem", { name: "laptop" });
    await waitFor(() => expect(within(row).getByText("Usage could not be loaded: machine is offline")).toBeDefined());
    expect(within(row).queryByText(/CPU average/)).toBeNull();
    expect(screen.getByText(/from 1 of 2 machines/)).toBeDefined();
  });

  it("reads every machine again after five minutes, and not when the window is focused", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const calls = stub(() => json(200, body([0])));
    await renderApp(<Usage machines={machines} />);
    await screen.findByText(/^Fleet: CPU average/);
    expect(calls).toHaveLength(2);
    focusManager.setFocused(false);
    focusManager.setFocused(true);
    await vi.advanceTimersByTimeAsync(1000);
    expect(calls).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(5 * 60_000);
    await waitFor(() => expect(calls.map((c) => c.id).sort()).toEqual(["m1", "m1", "m2", "m2"]));
  });
});

describe("Usage with a machine that does not answer", () => {
  /** Stubs fetch so `silent(id, days)` reads never answer and fail only once their signal aborts; others get `body([0])`. */
  function hang(silent: (id: string, days: number) => boolean) {
    const signals: { id: string; days: number; signal: AbortSignal | undefined }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((url: string, init: RequestInit = {}) => {
        const id = /\/api\/machines\/([^/]+)\/usage/.exec(url)?.[1];
        if (!id) return Promise.resolve(json(200, {}));
        const { days } = JSON.parse(init.body as string) as { days: number };
        signals.push({ id, days, signal: init.signal ?? undefined });
        if (!silent(id, days)) return Promise.resolve(json(200, body([0])));
        return new Promise<Response>((_answer, fail) => init.signal?.addEventListener("abort", () => fail(new DOMException("aborted", "AbortError"))));
      }),
    );
    return signals;
  }

  it("says no answer came in that machine's row after 30 seconds, and counts it out", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    hang((id) => id === "m2");
    await renderApp(<Usage machines={machines} />);
    await vi.advanceTimersByTimeAsync(29_000);
    expect(screen.getByText("Loading utilisation…")).toBeDefined();
    await vi.advanceTimersByTimeAsync(1_000);
    const row = await screen.findByRole("listitem", { name: "laptop" });
    expect(within(row).getByText("Usage could not be loaded: no answer in 30 s")).toBeDefined();
    expect(screen.getByText(/from 1 of 2 machines/)).toBeDefined();
    expect(screen.queryByText("Loading utilisation…")).toBeNull();
  });

  it("drops the reads of a range left behind and shows no error for them", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const signals = hang((_id, days) => days === 7);
    await renderApp(<Usage machines={machines} />);
    await waitFor(() => expect(signals.filter((s) => s.days === 7)).toHaveLength(2));
    fireEvent.click(screen.getByRole("button", { name: "30 days" }));
    await screen.findByText(/^Fleet: CPU average/);
    expect(signals.filter((s) => s.days === 7).every((s) => s.signal?.aborted)).toBe(true);
    await vi.advanceTimersByTimeAsync(31_000);
    expect(screen.queryByText(/Usage could not be loaded/)).toBeNull();
    expect(screen.queryByText(/ of 2 machines/)).toBeNull();
  });

  it("drops its reads when the section goes away", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const signals = hang(() => true);
    const { unmount } = await renderApp(<Usage machines={machines} />);
    await waitFor(() => expect(signals).toHaveLength(2));
    unmount();
    await waitFor(() => expect(signals.every((s) => s.signal?.aborted)).toBe(true));
  });
});

// Every source file in src, tests included, to check how each one names the modules it imports.
const everySource = import.meta.glob(["./**/*.ts", "./**/*.tsx"], { query: "?raw", import: "default", eager: true }) as Record<string, string>;

describe("the Usage module's name", () => {
  it("is imported by a path that finds the same file on a case-insensitive disk as on a case-sensitive one", () => {
    // usage.ts and Usage.tsx differ only in case. A bare "./Usage" finds Usage.tsx on Linux, but on a
    // case-insensitive disk (macOS) the bundler tries ".ts" first and finds usage.ts, so that import has to spell its extension.
    const files = Object.keys(everySource).map((path) => path.replace(/^\.\//, ""));
    const wrong: string[] = [];
    for (const [path, source] of Object.entries(everySource)) {
      const dir = path.replace(/^\.\//, "").split("/").slice(0, -1);
      for (const [, spec] of source.matchAll(/(?:from |import\()"(\.\.?\/[^"]+)"/g)) {
        if (/\.[cm]?[jt]sx?$/.test(spec)) continue;
        const target = spec.split("/").reduce((at, part) => (part === "." ? at : part === ".." ? at.slice(0, -1) : [...at, part]), dir).join("/");
        for (const ext of [".ts", ".tsx"]) {
          const sensitive = files.find((f) => f === target + ext);
          const insensitive = files.find((f) => f.toLowerCase() === (target + ext).toLowerCase());
          if (insensitive === undefined) continue;
          if (sensitive !== insensitive) wrong.push(`${path} imports "${spec}"`);
          break;
        }
      }
    }
    expect(wrong).toEqual([]);
  });
});
