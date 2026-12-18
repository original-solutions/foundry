import { afterEach, describe, expect, it, vi } from "vitest";
import { browserZone, slotText } from "../scheduleApi";
import { fakeDaemon, json } from "../test-utils";
import { allAttention } from "./attention";

const INSTANT = "2026-12-17T03:00:00.000Z";
const LOCAL = slotText(Date.parse(INSTANT), browserZone());

afterEach(() => vi.unstubAllGlobals());

describe("allAttention: a spent GitHub limit in local time", () => {
  it("shows each instant in an item's what and todo in the browser's time zone", async () => {
    const item = {
      id: "factory_idle:p1",
      kind: "factory_idle",
      project: "p1",
      machine: "m1",
      machine_name: "w1",
      what: `GitHub's REST limit for softfac-bot is spent until ${INSTANT}`,
      todo: `Wait until ${INSTANT}`,
      terminal: null,
      issue_url: null,
      pr_url: null,
      retryable: false,
    };
    fakeDaemon({ "/api/attention": () => json(200, { items: [item] }) });
    const [got] = await allAttention();
    expect(got!.what).toBe(`GitHub's REST limit for softfac-bot is spent until ${LOCAL}`);
    expect(got!.todo).toBe(`Wait until ${LOCAL}`);
    expect(got!.id).toBe(item.id);
  });
});
