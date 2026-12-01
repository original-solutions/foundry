import { describe, expect, it } from "vitest";
import { STUCK_AFTER_SECONDS } from "./generated/limits";
import { QUIET, quietText } from "./fleet";

describe("The quiet text with the daemon's own threshold", () => {
  it("reads Quiet 10+ min", () => {
    expect(STUCK_AFTER_SECONDS).toBe(600);
    expect(QUIET).toBe("Quiet 10+ min");
    expect(quietText(STUCK_AFTER_SECONDS)).toBe("Quiet 10+ min");
  });
});
