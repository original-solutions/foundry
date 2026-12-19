import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import { fetchUsage, fleetLine, fleetSummary, isOlder, keepUsage, keptUsage, machineSummary, percent, runs, ticks, USAGE_KEY, when, type UsageAnswer, type UsagePoint } from "./usage";
import { json } from "./test-utils";

const point = (at: number, minutes: number, cpu_mean: number, cpu_max: number, memory_mean: number): UsagePoint => ({ at, minutes, cpu_mean, cpu_max, memory_mean, memory_max: memory_mean });
const usage = (points: UsagePoint[]): UsageAnswer => ({ bucket_seconds: 3600, from: 0, to: 7200, points });

const a = usage([point(0, 60, 20, 50, 40), point(3600, 60, 80, 100, 60)]);
const b = usage([point(0, 30, 50, 70, 50)]);

afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("summaries", () => {
  it("averages a machine by minutes and takes its highest peak", () => {
    expect(machineSummary(a.points)).toEqual({ cpu: 50, peak: 100, memory: 50 });
  });

  it("weights a machine's mean by minutes, not by bucket", () => {
    const u = usage([point(0, 10, 0, 0, 0), point(3600, 50, 60, 60, 60)]);
    expect(machineSummary(u.points)).toEqual({ cpu: 50, peak: 60, memory: 50 });
  });

  it("weights the fleet's mean by minutes over every point", () => {
    expect(fleetSummary([usage([point(0, 10, 0, 0, 0)]), usage([point(3600, 50, 60, 60, 60)])])).toMatchObject({ cpu: 50, memory: 50 });
  });

  it("takes the busiest bucket from the fleet line, not the highest raw point", () => {
    const x = usage([point(0, 60, 90, 90, 0), point(3600, 60, 70, 70, 0)]);
    const y = usage([point(0, 60, 10, 10, 0)]);
    expect(fleetSummary([x, y])?.busiest).toBe(70);
  });

  it("has no summary for no points", () => {
    expect(machineSummary([])).toBeUndefined();
    expect(fleetSummary([])).toBeUndefined();
  });

  it("means the machines that have a point in each bucket", () => {
    expect(fleetLine([a, b])).toEqual([
      { at: 0, cpu: 35, memory: 45 },
      { at: 3600, cpu: 80, memory: 60 },
    ]);
  });

  it("averages the fleet by minutes and finds its busiest bucket", () => {
    expect(fleetSummary([a, b])).toEqual({ cpu: 50, busiest: 80, memory: 50 });
  });

  it("rounds half up to whole numbers", () => {
    expect(percent(49.5)).toBe("50");
    expect(percent(0.49)).toBe("0");
    expect(percent(99.5)).toBe("100");
  });

  it("splits points into runs at a gap", () => {
    const pts = [0, 3600, 10800].map((at) => point(at, 60, 1, 1, 1));
    expect(runs(pts, 3600).map((r) => r.map((p) => p.at))).toEqual([[0, 3600], [10800]]);
  });
});

describe("fetchUsage", () => {
  it("posts the days to the machine's usage route", async () => {
    const fetchMock = vi.fn(async () => json(200, a));
    vi.stubGlobal("fetch", fetchMock);
    expect(await fetchUsage("m1", 30)).toEqual(a);
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/machines/m1/usage");
    expect(init.method).toBe("POST");
    expect(JSON.parse(init.body as string)).toEqual({ days: 30 });
  });

  it("reads a body without points as no points", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(200, {})));
    expect((await fetchUsage("m1", 7)).points).toEqual([]);
  });

  it("keeps only the points it can read, so one malformed point draws nothing wrong", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(200, { ...a, points: [null, a.points[0], { at: 7200 }, "x"] })));
    expect((await fetchUsage("m1", 7)).points).toEqual([a.points[0]]);
  });

  it("throws an ApiError with the status on a refusal", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(404, { error: "nope" })));
    await expect(fetchUsage("m1", 7)).rejects.toMatchObject({ status: 404, message: "nope" });
    await expect(fetchUsage("m1", 7)).rejects.toBeInstanceOf(ApiError);
  });

  describe("with no answer", () => {
    const silent = () =>
      vi.fn(
        (_path: string, init: RequestInit) =>
          new Promise<Response>((_answer, fail) => init.signal?.addEventListener("abort", () => fail(init.signal?.reason))),
      );

    afterEach(() => vi.useRealTimers());

    it("fails after 30 seconds saying no answer came", async () => {
      vi.useFakeTimers();
      vi.stubGlobal("fetch", silent());
      let failed: unknown;
      void fetchUsage("m1", 7).catch((error: unknown) => (failed = error));
      await vi.advanceTimersByTimeAsync(29_999);
      expect(failed).toBeUndefined();
      await vi.advanceTimersByTimeAsync(1);
      expect(failed).toBeInstanceOf(Error);
      expect((failed as Error).message).toBe("no answer in 30 s");
    });

    it("fails after 30 seconds saying no answer came when the body is still arriving", async () => {
      vi.useFakeTimers();
      vi.stubGlobal(
        "fetch",
        vi.fn(
          async (_path: string, init: RequestInit) =>
            new Response(new ReadableStream({ start: (body) => init.signal?.addEventListener("abort", () => body.error(new DOMException("aborted", "AbortError"))) }), { status: 200 }),
        ),
      );
      let failed: unknown;
      void fetchUsage("m1", 7).catch((error: unknown) => (failed = error));
      await vi.advanceTimersByTimeAsync(30_000);
      expect((failed as Error | undefined)?.message).toBe("no answer in 30 s");
    });

    it("stops when the caller's signal aborts, with the abort and not the 30-second message", async () => {
      vi.useFakeTimers();
      vi.stubGlobal("fetch", silent());
      const stop = new AbortController();
      const reason = new DOMException("the range changed", "AbortError");
      let failed: unknown;
      void fetchUsage("m1", 7, stop.signal).catch((error: unknown) => (failed = error));
      await vi.advanceTimersByTimeAsync(1000);
      stop.abort(reason);
      await vi.advanceTimersByTimeAsync(0);
      expect(failed).toBe(reason);
    });

    it("fails at once for a caller's signal that has already aborted, without asking", async () => {
      const fetch = silent();
      vi.stubGlobal("fetch", fetch);
      const stop = new AbortController();
      stop.abort();
      await expect(fetchUsage("m1", 7, stop.signal)).rejects.toMatchObject({ name: "AbortError" });
      expect(fetch).not.toHaveBeenCalled();
    });

    it("leaves no timer behind once the answer arrives", async () => {
      vi.useFakeTimers();
      vi.stubGlobal("fetch", vi.fn(async () => json(200, a)));
      await fetchUsage("m1", 7);
      expect(vi.getTimerCount()).toBe(0);
    });
  });
});

describe("isOlder", () => {
  it("is true for a 404", () => {
    expect(isOlder(new ApiError("not found", 404))).toBe(true);
  });

  it("is true for a 400 whose reason is not_carried, whatever sentence it gives", () => {
    expect(isOlder(new ApiError("some other sentence", 400, "not_carried"))).toBe(true);
  });

  it("is true for a 400 that names no reason, as an owner too old to send one answers, whatever sentence it gives", () => {
    expect(isOlder(new ApiError("some other sentence", 400))).toBe(true);
    expect(isOlder(new ApiError("the other machine does not take this request", 400))).toBe(true);
  });

  it("is false for a 400 that names another reason", () => {
    expect(isOlder(new ApiError("the other machine does not take this request", 400, "bad_days"))).toBe(false);
    expect(isOlder(new ApiError("some other sentence", 400, "bad_days"))).toBe(false);
  });

  it("is false for any other refusal and for what is not a refusal", () => {
    expect(isOlder(new ApiError("machine is offline", 503))).toBe(false);
    expect(isOlder(new Error("the other machine does not take this request"))).toBe(false);
    expect(isOlder(null)).toBe(false);
  });
});

describe("the time axis", () => {
  const start = Date.UTC(2026, 11, 1) / 1000;
  const DAY = 86_400;

  it("marks a day by the hour at its quarters, ending at now", () => {
    expect(ticks(start, start + DAY, 1, "UTC")).toEqual([
      { x: 0, label: "00:00" },
      { x: 25, label: "06:00" },
      { x: 50, label: "12:00" },
      { x: 75, label: "18:00" },
      { x: 100, label: "now" },
    ]);
  });

  it("marks a longer range by the date", () => {
    expect(ticks(start, start + 8 * DAY, 7, "UTC").map((t) => t.label)).toEqual(["Tue 1 Dec", "Thu 3 Dec", "Sat 5 Dec", "Mon 7 Dec", "now"]);
  });

  it("reads the time in the zone it is given", () => {
    expect(ticks(start, start + DAY, 1, "Australia/Brisbane")[0].label).toBe("10:00");
  });

  it("names a bucket by its day and hour, or by its day alone when it is a day or longer", () => {
    expect(when(start + 13 * 3600, 3600, "UTC")).toBe("Tue 1 Dec, 13:00");
    expect(when(start, DAY, "UTC")).toBe("Tue 1 Dec");
  });
});

describe("kept usage", () => {
  it("keeps a machine's answer for a range, with when it was read", () => {
    keepUsage("m1", 7, a, ["m1"], 1_000);
    expect(keptUsage("m1", 7)).toEqual({ at: 1_000, answer: a });
    expect(keptUsage("m1", 1)).toBeUndefined();
    expect(keptUsage("m2", 7)).toBeUndefined();
  });

  it("keeps every machine's ranges side by side, and drops a machine no longer listed", () => {
    keepUsage("m1", 7, a, ["m1", "m2"], 1);
    keepUsage("m2", 1, b, ["m1", "m2"], 2);
    expect(keptUsage("m1", 7)?.answer).toEqual(a);
    expect(keptUsage("m2", 1)?.answer).toEqual(b);
    keepUsage("m1", 30, b, ["m1"], 3);
    expect(keptUsage("m2", 1)).toBeUndefined();
    expect(keptUsage("m1", 7)?.answer).toEqual(a);
  });

  it("reads nothing from what is not a kept answer", () => {
    localStorage.setItem(USAGE_KEY, "not json");
    expect(keptUsage("m1", 7)).toBeUndefined();
    localStorage.setItem(USAGE_KEY, JSON.stringify({ "m1/7": { at: "soon", answer: a } }));
    expect(keptUsage("m1", 7)).toBeUndefined();
    localStorage.setItem(USAGE_KEY, JSON.stringify({ "m1/7": { at: 1, answer: { points: "none" } } }));
    expect(keptUsage("m1", 7)).toBeUndefined();
    localStorage.setItem(USAGE_KEY, JSON.stringify({ "m1/7": { at: 1, answer: { ...a, points: [null] } } }));
    expect(keptUsage("m1", 7)).toBeUndefined();
    keepUsage("m1", 7, a, ["m1"], 4);
    expect(keptUsage("m1", 7)?.answer).toEqual(a);
  });
});
