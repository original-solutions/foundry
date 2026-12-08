import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import { keepGone, useRereadOnChange } from "./poll";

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
