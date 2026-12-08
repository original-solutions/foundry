import { afterEach, describe, expect, it, vi } from "vitest";
import { fakeDaemon, json } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const body = async (response: Response) => (await response.json()) as unknown;

describe("fakeDaemon", () => {
  it("answers a background read from its default, with nothing queued", async () => {
    fakeDaemon({});
    expect(await body(await fetch("/api/attention"))).toEqual({ items: [] });
    expect(await body(await fetch("/api/machines/m1/usage", { method: "POST", body: JSON.stringify({ days: 1 }) }))).toEqual({ bucket_seconds: 3600, from: 0, to: 3600, points: [] });
    expect(await body(await fetch("/api/workspaces/w1/pr"))).toEqual({ branch: "b", pushed: false, unpushed: 0, pr: null, unreachable: false });
  });

  it("answers from the test's route before the default", async () => {
    fakeDaemon({ "/api/attention": () => json(200, { items: ["mine"] }) });
    expect(await body(await fetch("/api/attention"))).toEqual({ items: ["mine"] });
  });

  it("matches a :name segment to one path segment, and hands the reply the request", async () => {
    const seen: [RequestInit, string][] = [];
    fakeDaemon(
      {
        "/api/workspaces/:id/changes": (init, url) => {
          seen.push([init, url]);
          return json(200, { url });
        },
      },
      json(200, { queued: true }),
    );
    expect(await body(await fetch("/api/workspaces/w1/changes"))).toEqual({ url: "/api/workspaces/w1/changes" });
    expect(seen).toEqual([[{}, "/api/workspaces/w1/changes"]]);
    expect(await body(await fetch("/api/workspaces/w1/x/changes"))).toEqual({ queued: true });
  });

  it("leaves the other methods of a METHOD route to the queue", async () => {
    const { calls } = fakeDaemon({ "GET /api/factory": () => json(200, { read: true }) }, json(200, { saved: true }));
    expect(await body(await fetch("/api/factory"))).toEqual({ read: true });
    expect(await body(await fetch("/api/factory", { method: "PUT", body: JSON.stringify({ max_runs: 4 }) }))).toEqual({ saved: true });
    expect(calls).toEqual([{ url: "/api/factory", method: "PUT", body: { max_runs: 4 } }]);
  });

  it("lists only the queued requests in calls, and every request in reads", async () => {
    const { calls, reads } = fakeDaemon({ "/api/briefs": () => json(200, {}) }, new Response(null, { status: 204 }));
    await fetch("/api/briefs");
    await fetch("/api/attention");
    await fetch("/api/sessions/s1", { method: "PATCH", body: JSON.stringify({ name: "x" }) });
    expect(calls).toEqual([{ url: "/api/sessions/s1", method: "PATCH", body: { name: "x" } }]);
    expect(reads).toEqual([
      { url: "/api/briefs", method: "GET", body: undefined },
      { url: "/api/attention", method: "GET", body: undefined },
      { url: "/api/sessions/s1", method: "PATCH", body: { name: "x" } },
    ]);
  });

  it("replaces a route while the test runs, through answer", async () => {
    const { answer } = fakeDaemon({ "/api/attention": () => json(200, { items: ["first"] }) });
    expect(await body(await fetch("/api/attention"))).toEqual({ items: ["first"] });
    answer("/api/attention", () => json(200, { items: ["second"] }));
    expect(await body(await fetch("/api/attention"))).toEqual({ items: ["second"] });
    answer("/api/machine", () => json(200, { id: "m1" }));
    expect(await body(await fetch("/api/machine"))).toEqual({ id: "m1" });
  });

  it("throws unexpected request for a request with no route, no default and an empty queue", async () => {
    fakeDaemon({});
    await expect(fetch("/api/nowhere")).rejects.toThrow("unexpected request");
  });
});
