import { describe, expect, it } from "vitest";
import { NO_MAX_LOAD_PER_CORE, NO_MAX_SESSIONS } from "./generated/limits";
import { limitsText } from "./machineApi";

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
