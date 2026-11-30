import { describe, expect, it } from "vitest";
import { ApiError } from "./api";
import { gone, pollEvery, RETRY_EVERY } from "./poll";

const read = (status: "success" | "error" | "pending", error: Error | null = null) => ({ state: { status, error } });

describe("pollEvery", () => {
  it("reads every `every` while live, and not on a timer while quiet", () => {
    expect(pollEvery(2000, true)(read("success"))).toBe(2000);
    expect(pollEvery(2000, false)(read("success"))).toBe(false);
  });

  it("keeps reading after a failed read, backing off, never faster than it was", () => {
    expect(pollEvery(2000, true)(read("error", new ApiError("daemon hiccup", 500)))).toBe(RETRY_EVERY);
    expect(pollEvery(2000, true)(read("error", new TypeError("network down")))).toBe(RETRY_EVERY);
    expect(pollEvery(60_000, true)(read("error", new ApiError("daemon hiccup", 500)))).toBe(60_000);
    expect(RETRY_EVERY).toBeGreaterThan(2000);
  });

  it("stops on a 404: the machine that owns what it reads no longer has it", () => {
    expect(pollEvery(2000, true)(read("error", new ApiError("no session here", 404)))).toBe(false);
  });

  it("stops on a 400: the owner runs an older Foundry, or the id is malformed", () => {
    expect(pollEvery(2000, true)(read("error", new ApiError("unknown route", 400)))).toBe(false);
  });
});

describe("gone", () => {
  it("is true for a 404 or a 400, and for no other failure", () => {
    expect(gone(new ApiError("no session here", 404))).toBe(true);
    expect(gone(new ApiError("unknown route", 400))).toBe(true);
    for (const status of [401, 403, 405, 409, 500, 502]) expect(gone(new ApiError("refused", status))).toBe(false);
    expect(gone(new TypeError("network down"))).toBe(false);
    expect(gone(null)).toBe(false);
  });
});
