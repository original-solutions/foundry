import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Usage } from "./Usage";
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

afterEach(() => vi.unstubAllGlobals());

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

  it("shows the message when a machine cannot be reached", async () => {
    stub((id) => (id === "m2" ? json(503, { error: "machine is offline" }) : json(200, body([0]))));
    await renderApp(<Usage machines={machines} />);
    const row = await screen.findByRole("listitem", { name: "laptop" });
    expect(within(row).getByText("Usage could not be loaded: machine is offline")).toBeDefined();
  });
});
