import { describe, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import { fewAtOnce, gone, pollEvery, RETRY_EVERY } from "./poll";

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

  it("stops on a 400: the owner runs an older Foundry", () => {
    expect(pollEvery(2000, true)(read("error", new ApiError("unknown route", 400)))).toBe(false);
  });
});

describe("fewAtOnce", () => {
  const held = () => {
    const started: number[] = [];
    const ends: { resolve: () => void; reject: (why: Error) => void }[] = [];
    const work = (n: number) => () => new Promise<void>((resolve, reject) => {
      started.push(n);
      ends[n] = { resolve, reject };
    });
    return { started, ends, work };
  };
  const settle = () => new Promise((go) => setTimeout(go));

  it("starts no more than its number, and the next as one ends, also when that one failed", async () => {
    const { started, ends, work } = held();
    const few = fewAtOnce(2, 60_000);
    const { signal } = new AbortController();
    const reads = [0, 1, 2, 3].map((n) => few(signal, work(n)));
    await settle();
    expect(started).toEqual([0, 1]);
    ends[0].reject(new Error("no"));
    await expect(reads[0]).rejects.toThrow("no");
    await settle();
    expect(started).toEqual([0, 1, 2]);
    ends[1].resolve();
    ends[2].resolve();
    await settle();
    expect(started).toEqual([0, 1, 2, 3]);
    ends[3].resolve();
    await Promise.all(reads.slice(1));
    void few(signal, work(4));
    void few(signal, work(5));
    void few(signal, work(6));
    await settle();
    expect(started).toEqual([0, 1, 2, 3, 4, 5]);
  });

  it("never starts one that was called off while it waited, and goes on to the next", async () => {
    const { started, ends, work } = held();
    const few = fewAtOnce(1, 60_000);
    const off = new AbortController();
    const { signal } = new AbortController();
    const first = few(signal, work(0));
    const second = few(off.signal, work(1));
    const third = few(signal, work(2));
    off.abort();
    ends[0].resolve();
    await first;
    await expect(second).rejects.toThrow();
    await settle();
    expect(started).toEqual([0, 2]);
    ends[2].resolve();
    await third;
  });

  it("gives up on one that does not answer in time, or is called off while it runs, and tells it to stop", async () => {
    vi.useFakeTimers();
    try {
      const few = fewAtOnce(1, 30_000);
      const off = new AbortController();
      const signals: AbortSignal[] = [];
      const hangs = (signal: AbortSignal) => {
        signals.push(signal);
        return new Promise<void>(() => {});
      };
      const late = expect(few(new AbortController().signal, hangs)).rejects.toThrow("no answer in 30 s");
      const dropped = expect(few(off.signal, hangs)).rejects.toThrow();
      const last = few(new AbortController().signal, () => Promise.resolve("read"));
      await vi.advanceTimersByTimeAsync(29_999);
      expect(signals).toHaveLength(1);
      expect(signals[0].aborted).toBe(false);
      await vi.advanceTimersByTimeAsync(1);
      await late;
      expect(signals[0].aborted).toBe(true);
      expect(signals).toHaveLength(2);
      off.abort();
      await dropped;
      expect(signals[1].aborted).toBe(true);
      expect(await last).toBe("read");
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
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
