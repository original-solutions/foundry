import { useQueryClient, type Query, type QueryClient, type QueryKey } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { ApiError } from "./api";
import { trailQuery } from "./trailRead";

export const RETRY_EVERY = 10_000;

export function gone(error: unknown): boolean {
  return error instanceof ApiError && (error.status === 404 || error.status === 400);
}

export const GONE_KEPT = 60 * 60_000;

const notGone = (query: { state: { error: Error | null } }) => !gone(query.state.error);

export function readAgainOnlyOnChange(client: QueryClient, queryKey: QueryKey) {
  const ended = gone(client.getQueryState(queryKey)?.error);
  return {
    retryOnMount: !ended,
    refetchOnMount: notGone,
    refetchOnWindowFocus: notGone,
    refetchOnReconnect: notGone,
    ...(ended && { gcTime: GONE_KEPT }),
  };
}

export function keepGone(client: QueryClient, queryKey: readonly unknown[]) {
  return {
    enabled: notGone,
    ...(gone(client.getQueryState(queryKey)?.error) && { gcTime: Infinity }),
    notifyOnChangeProps: ["data", "error"] as ("data" | "error")[],
  };
}

export function useRereadOnChange(queryKey: readonly unknown[], signal: string, enabled = true) {
  const client = useQueryClient();
  const last = useRef(signal);
  useEffect(() => {
    if (last.current === signal) return;
    last.current = signal;
    if (!enabled || gone(client.getQueryState(queryKey)?.error)) return;
    void client.invalidateQueries({ queryKey, exact: true });
  }, [signal, enabled, client, queryKey]);
}

const seen = new WeakMap<Query, string>();

export function useRereadTrailsOnChange(states: string) {
  const client = useQueryClient();
  const known = useRef(new Set<string>());
  useEffect(() => {
    for (const line of states ? states.split("\n") : []) {
      const [id, state] = line.split("=", 2) as [string, string];
      const query = client.getQueryCache().find({ queryKey: trailQuery(id).queryKey, exact: true });
      if (!query?.isActive()) continue;
      const before = seen.get(query);
      const moved = before !== undefined && before !== state;
      if (moved && (known.current.has(id) || gone(query.state.error))) void client.invalidateQueries({ queryKey: query.queryKey, exact: true });
      seen.set(query, state);
      known.current.add(id);
    }
  }, [states, client]);
}

export function pollEvery(every: number, live: boolean) {
  return (query: { state: { status: string; error: Error | null } }): number | false => {
    const { status, error } = query.state;
    if (gone(error)) return false;
    if (!live) return false;
    return status === "error" ? Math.max(every, RETRY_EVERY) : every;
  };
}

function within<T>(ms: number, signal: AbortSignal, work: (signal: AbortSignal) => Promise<T>): Promise<T> {
  const limit = new AbortController();
  const stop = () => limit.abort(signal.reason);
  signal.addEventListener("abort", stop, { once: true });
  const timer = setTimeout(() => limit.abort(new Error(`no answer in ${ms / 1000} s`)), ms);
  return new Promise<T>((resolve, reject) => {
    limit.signal.addEventListener("abort", () => reject(limit.signal.reason), { once: true });
    work(limit.signal).then(resolve, reject);
  }).finally(() => {
    clearTimeout(timer);
    signal.removeEventListener("abort", stop);
  });
}

export function fewAtOnce(most: number, ms: number) {
  let running = 0;
  const waiting: (() => void)[] = [];
  return async <T>(signal: AbortSignal, work: (signal: AbortSignal) => Promise<T>): Promise<T> => {
    if (running < most) running++;
    else await new Promise<void>((go) => waiting.push(go));
    try {
      signal.throwIfAborted();
      return await within(ms, signal, work);
    } finally {
      const next = waiting.shift();
      if (next) next();
      else running--;
    }
  };
}

export const BOARD_BUSY_EVERY = 30_000;
export const PREVIEW_EVERY = 15_000;
