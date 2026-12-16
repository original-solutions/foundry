import { describe, expect, it } from "vitest";
import { PLACEMENTS_EVERY, placementsKey } from "./placementsRead";

describe("the placements read", () => {
  it("keys the placements as one list", () => {
    expect(placementsKey).toEqual(["placements"]);
  });

  it("reads the placements every 2000 ms", () => {
    expect(PLACEMENTS_EVERY).toBe(2000);
  });
});
