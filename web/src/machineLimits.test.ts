import { describe, expect, it } from "vitest";
import { NO_MAX_LOAD_PER_CORE, NO_MAX_SESSIONS } from "./generated/limits";
import { limitsInEffect, limitStepped } from "./machineLimits";

const fleet = { max_sessions: 2, max_load_per_core: 2, min_free_disk: 50e9 };

describe("limitsInEffect", () => {
  it("takes the machine's own value where it has one and the fleet's where it has none", () => {
    expect(limitsInEffect({ max_sessions: 0, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 }, fleet)).toEqual({ max_sessions: 0, max_load_per_core: 2, min_free_disk: 50e9 });
    expect(limitsInEffect({ max_sessions: NO_MAX_SESSIONS, max_load_per_core: 1, min_free_disk: 20e9 }, fleet)).toEqual({ max_sessions: 2, max_load_per_core: 1, min_free_disk: 20e9 });
  });

  it("is the one that exists when only one does, and nothing when neither does", () => {
    const own = { max_sessions: 1, max_load_per_core: 1, min_free_disk: 1e9 };
    expect(limitsInEffect(own, undefined)).toEqual(own);
    expect(limitsInEffect(undefined, fleet)).toEqual(fleet);
    expect(limitsInEffect(undefined, undefined)).toBeUndefined();
  });
});

describe("limitStepped", () => {
  it.each([
    ["max_sessions", "2", 1, "3"],
    ["max_sessions", "0", -1, "0"],
    ["max_load_per_core", "1.5", 1, "2"],
    ["min_free_disk_gb", "50", -1, "40"],
  ] as const)("steps %s from %s by %i to %s", (limit, from, by, to) => {
    expect(Number(limitStepped(limit, from, by))).toBe(Number(to));
  });

  it("never steps the load or the disk to a value the daemon refuses or reads as no limit", () => {
    let load = "2";
    let disk = "50";
    for (let i = 0; i < 20; i++) {
      load = limitStepped("max_load_per_core", load, -1);
      disk = limitStepped("min_free_disk_gb", disk, -1);
    }
    expect(Number(load)).toBeGreaterThan(0);
    expect(Number(disk)).toBeGreaterThan(0);
  });
});
