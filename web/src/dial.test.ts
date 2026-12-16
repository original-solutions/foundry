import { describe, expect, it } from "vitest";
import { everyWords, slotBars, stepped } from "./dial";

describe("everyWords", () => {
  it.each([
    [45, "every 45 s"],
    [60, "every 1 min"],
    [90, "every 1 min 30 s"],
    [900, "every 15 min"],
    [3600, "every 1 h"],
    [5400, "every 1 h 30 min"],
    [3661, "every 1 h 1 min 1 s"],
    [0, "every 0 s"],
  ])("reads %i seconds as %j", (seconds, words) => {
    expect(everyWords(seconds)).toBe(words);
  });

  it.each([NaN, -5, 1.5, Infinity])("reads nothing for %s", (seconds) => {
    expect(everyWords(seconds)).toBeUndefined();
  });
});

describe("stepped", () => {
  it("adds or takes one step from the typed number", () => {
    expect(stepped("45", "30", 5, 1)).toBe("50");
    expect(stepped("45", "30", 5, -1)).toBe("40");
    expect(stepped("900", "900", 60, 1)).toBe("960");
  });

  it("lands on the next multiple of the step from a number between two, as the field's arrow keys do", () => {
    expect(stepped("90", "90", 60, 1)).toBe("120");
    expect(stepped("90", "90", 60, -1)).toBe("60");
    expect(stepped("32", "30", 5, 1)).toBe("35");
    expect(stepped("32", "30", 5, -1)).toBe("30");
  });

  it("steps from the saved number when the field holds no number", () => {
    expect(stepped("", "4", 1, 1)).toBe("5");
    expect(stepped("x", "4", 1, -1)).toBe("3");
  });

  it("does not step below zero", () => {
    expect(stepped("0", "3", 1, -1)).toBe("0");
    expect(stepped("3", "3", 5, -1)).toBe("0");
  });
});

describe("slotBars", () => {
  it("draws one kept bar per slot when nothing changed", () => {
    expect(slotBars(3, 3)).toEqual({ bars: ["kept", "kept", "kept"], more: 0 });
  });

  it("marks the slots a raise adds and a cut drops", () => {
    expect(slotBars(2, 4)).toEqual({ bars: ["kept", "kept", "added", "added"], more: 0 });
    expect(slotBars(4, 1)).toEqual({ bars: ["kept", "dropped", "dropped", "dropped"], more: 0 });
  });

  it("draws nothing for a field that holds no count", () => {
    expect(slotBars(3, NaN)).toEqual({ bars: [], more: 0 });
    expect(slotBars(3, -1)).toEqual({ bars: [], more: 0 });
  });

  it("treats a saved value that is no count as zero", () => {
    expect(slotBars(NaN, 2)).toEqual({ bars: ["added", "added"], more: 0 });
  });

  it("draws at most the cap and counts the rest", () => {
    const drawn = slotBars(30, 30, 24);
    expect(drawn.bars).toHaveLength(24);
    expect(drawn.more).toBe(6);
  });
});
