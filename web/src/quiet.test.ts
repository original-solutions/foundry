import { describe, expect, it, vi } from "vitest";

vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  STUCK_AFTER_SECONDS: 1200,
}));

describe("The quiet text", () => {
  it("follows the daemon's stuck threshold", async () => {
    const { QUIET } = await import("./fleet");
    expect(QUIET).toBe("Quiet 20+ min");
  });
});
