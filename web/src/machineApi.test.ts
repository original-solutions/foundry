import { afterEach, describe, expect, it, vi } from "vitest";
import { NO_MAX_LOAD_PER_CORE, NO_MAX_SESSIONS } from "./generated/limits";
import { isPaused, limitsText, pauseMachine } from "./machineApi";
import { json, mockFetch } from "./test-utils";

describe("limitsText", () => {
  it("lists only the limits that are set, the first one capitalised", () => {
    expect(limitsText({ max_sessions: 0, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 })).toBe("At most 0 sessions");
    expect(limitsText({ max_sessions: NO_MAX_SESSIONS, max_load_per_core: 4, min_free_disk: 1e9 })).toBe("Load 4 per core · 1 GB disk free");
    expect(limitsText({ max_sessions: NO_MAX_SESSIONS, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 1e9 })).toBe("1 GB disk free");
  });

  it("reads all three as before when all three are set", () => {
    expect(limitsText({ max_sessions: 5, max_load_per_core: 4, min_free_disk: 1e9 })).toBe("At most 5 sessions · load 4 per core · 1 GB disk free");
  });

  it("reads No limits when none is set", () => {
    expect(limitsText({ max_sessions: NO_MAX_SESSIONS, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 })).toBe("No limits");
  });
});

describe("machine pause", () => {
  afterEach(() => vi.unstubAllGlobals());

  const limits = (max_sessions: number) => ({ max_sessions, max_load_per_core: 2, min_free_disk: 10e9 });

  it("takes a machine as paused when it is paused, or when its Max sessions is 0", () => {
    expect(isPaused({ paused: true, limits: limits(6) })).toBe(true);
    expect(isPaused({ paused: false, limits: limits(0) })).toBe(true);
    expect(isPaused({ limits: limits(0) })).toBe(true);
    expect(isPaused({ paused: true })).toBe(true);
  });

  it("takes a machine as taking work when it is not paused and its Max sessions is above 0 or unset", () => {
    expect(isPaused({ paused: false, limits: limits(6) })).toBe(false);
    expect(isPaused({})).toBe(false);
  });

  it("posts the pause to the machine's pause route", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await pauseMachine({ id: "m1", paused: true });
    expect(calls).toEqual([{ url: "/api/machines/m1/pause", method: "POST", body: { paused: true } }]);
  });

  it("throws the daemon's refusal when the pause is not taken", async () => {
    mockFetch(json(404, { error: "no machine m1 in the fleet" }));
    await expect(pauseMachine({ id: "m1", paused: false })).rejects.toThrow("no machine m1 in the fleet");
  });
});
