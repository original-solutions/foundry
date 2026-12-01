import { describe, expect, it, vi } from "vitest";

vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  MAX_FILE_BYTES: 2048,
}));

describe("The upload limit", () => {
  it("is the daemon's", async () => {
    const { MAX_FILE } = await import("./api");
    expect(MAX_FILE).toBe(2048);
  });
});
