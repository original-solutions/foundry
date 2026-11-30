import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import { fetchUsage, fleetLine, fleetSummary, machineSummary, percent, runs, type Usage, type UsagePoint } from "./usage";
import { json } from "./test-utils";

const point = (at: number, minutes: number, cpu_mean: number, cpu_max: number, memory_mean: number): UsagePoint => ({ at, minutes, cpu_mean, cpu_max, memory_mean, memory_max: memory_mean });
const usage = (points: UsagePoint[]): Usage => ({ bucket_seconds: 3600, from: 0, to: 7200, points });

const a = usage([point(0, 60, 20, 50, 40), point(3600, 60, 80, 100, 60)]);
const b = usage([point(0, 30, 50, 70, 50)]);

afterEach(() => vi.unstubAllGlobals());

describe("summaries", () => {
  it("averages a machine by minutes and takes its highest peak", () => {
    expect(machineSummary(a.points)).toEqual({ cpu: 50, peak: 100, memory: 50 });
  });

  it("has no summary for no points", () => {
    expect(machineSummary([])).toBeUndefined();
    expect(fleetSummary([])).toBeUndefined();
  });

  it("means the machines that have a point in each bucket", () => {
    expect(fleetLine([a, b]).map((p) => [p.at, p.cpu])).toEqual([
      [0, 35],
      [3600, 80],
    ]);
  });

  it("averages the fleet by minutes and finds its busiest bucket", () => {
    expect(fleetSummary([a, b])).toMatchObject({ cpu: 50, busiest: 80 });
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

  it("throws an ApiError with the status on a refusal", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(404, { error: "nope" })));
    await expect(fetchUsage("m1", 7)).rejects.toMatchObject({ status: 404, message: "nope" });
    await expect(fetchUsage("m1", 7)).rejects.toBeInstanceOf(ApiError);
  });
});
