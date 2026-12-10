import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import { keepGone, useRereadOnChange, useRereadOnStateChange } from "./poll";

const queryKey = ["workspaces", "w1", "changes"] as const;

async function answered(client: QueryClient, error: Error) {
  await client.prefetchQuery({ queryKey, queryFn: () => Promise.reject(error), retry: false });
}

function watch(client: QueryClient, signal: string, enabled = true) {
  const invalidate = vi.spyOn(client, "invalidateQueries").mockResolvedValue();
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  const view = renderHook(({ signal, enabled }: { signal: string; enabled: boolean }) => useRereadOnChange(queryKey, signal, enabled), {
    wrapper,
    initialProps: { signal, enabled },
  });
  return { invalidate, move: (signal: string, on = enabled) => view.rerender({ signal, enabled: on }) };
}

describe("useRereadOnChange", () => {
  it("reads its entry again when the signal changes, and not when it mounts", () => {
    const { invalidate, move } = watch(new QueryClient(), "t1:working");
    expect(invalidate).not.toHaveBeenCalled();
    move("t1:working");
    expect(invalidate).not.toHaveBeenCalled();
    move("t1:waiting");
    expect(invalidate).toHaveBeenCalledTimes(1);
    expect(invalidate).toHaveBeenCalledWith({ queryKey, exact: true });
  });

  it("reads nothing while it is switched off, and keeps the signal it saw", () => {
    const { invalidate, move } = watch(new QueryClient(), "t1:working", false);
    move("t1:waiting");
    expect(invalidate).not.toHaveBeenCalled();
    move("t1:waiting", true);
    expect(invalidate).not.toHaveBeenCalled();
    move("t1:stuck", true);
    expect(invalidate).toHaveBeenCalledTimes(1);
  });

  it.each([
    [404, "no session here"],
    [400, "unknown route"],
  ])("does not read again an entry whose owner answered %i", async (status, message) => {
    const client = new QueryClient();
    await answered(client, new ApiError(message, status));
    const { invalidate, move } = watch(client, "t1:working");
    move("t1:waiting");
    expect(invalidate).not.toHaveBeenCalled();
  });

  it("reads again an entry whose owner failed for another reason", async () => {
    const client = new QueryClient();
    await answered(client, new ApiError("daemon hiccup", 500));
    const { invalidate, move } = watch(client, "t1:working");
    move("t1:waiting");
    expect(invalidate).toHaveBeenCalledWith({ queryKey, exact: true });
  });
});

describe("keepGone", () => {
  const query = (error: Error | null) => ({ state: { error } });

  it.each([
    [404, "no session here"],
    [400, "unknown route"],
  ])("switches off a read whose owner answered %i, and keeps that answer for good", async (status, message) => {
    const client = new QueryClient();
    await answered(client, new ApiError(message, status));
    const kept = keepGone(client, queryKey);
    expect(kept.enabled(query(new ApiError(message, status)))).toBe(false);
    expect(kept.gcTime).toBe(Infinity);
    expect(kept.notifyOnChangeProps).toEqual(["data", "error"]);
  });

  it("leaves a read on, under the usual cache time, while its owner has not said it is gone", async () => {
    const client = new QueryClient();
    expect(keepGone(client, queryKey)).toEqual({ enabled: expect.any(Function), notifyOnChangeProps: ["data", "error"] });
    expect(keepGone(client, queryKey).enabled(query(null))).toBe(true);
    await answered(client, new ApiError("daemon hiccup", 500));
    const kept = keepGone(client, queryKey);
    expect(kept.enabled(query(new ApiError("daemon hiccup", 500)))).toBe(true);
    expect("gcTime" in kept).toBe(false);
  });
});

describe("useRereadOnStateChange", () => {
  const keysOf = (id: string) => [["shipping", id], ["changes", id]];

  const of = (states: string) => new Map(states ? states.split("\n").map((line) => line.split("=") as [string, string]) : []);

  function watchAll(client: QueryClient, states: string) {
    const invalidate = vi.spyOn(client, "invalidateQueries").mockResolvedValue();
    const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
    const view = renderHook(({ states }: { states: string }) => useRereadOnStateChange(of(states), keysOf), { wrapper, initialProps: { states } });
    return { invalidate, move: (states: string) => view.rerender({ states }) };
  }

  it("reads again every entry of only the workspace whose states changed, and nothing on first sight", () => {
    const { invalidate, move } = watchAll(new QueryClient(), "w1=t1:working\nw2=t2:idle");
    expect(invalidate).not.toHaveBeenCalled();
    move("w1=t1:working\nw2=t2:idle\nw3=t3:working");
    expect(invalidate).not.toHaveBeenCalled();
    move("w1=t1:waiting_for_you\nw2=t2:idle\nw3=t3:working");
    expect(invalidate.mock.calls).toEqual([[{ queryKey: ["shipping", "w1"], exact: true }], [{ queryKey: ["changes", "w1"], exact: true }]]);
  });

  it("reads nothing again on a render whose states did not change", () => {
    const { invalidate, move } = watchAll(new QueryClient(), "w1=t1:working");
    move("w1=t1:working");
    move("w1=t1:working");
    expect(invalidate).not.toHaveBeenCalled();
  });

  it("does not read again a workspace that left the states and came back changed", () => {
    const { invalidate, move } = watchAll(new QueryClient(), "w1=t1:working");
    move("");
    move("w1=t1:idle");
    expect(invalidate).not.toHaveBeenCalled();
    move("w1=t1:working");
    expect(invalidate).toHaveBeenCalledTimes(2);
  });

  it("skips an entry whose owner answered 404 and reads the other", async () => {
    const client = new QueryClient();
    await client.prefetchQuery({ queryKey: ["shipping", "w1"], queryFn: () => Promise.reject(new ApiError("gone", 404)), retry: false });
    const { invalidate, move } = watchAll(client, "w1=t1:working");
    move("w1=t1:idle");
    expect(invalidate.mock.calls).toEqual([[{ queryKey: ["changes", "w1"], exact: true }]]);
  });
});
