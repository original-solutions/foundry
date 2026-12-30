import { describe, expect, it } from "vitest";
import { stepped } from "./dial";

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
