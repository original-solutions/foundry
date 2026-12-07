import type { QueryClient, QueryKey } from "@tanstack/react-query";
import { ApiError } from "./api";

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

export function pollEvery(every: number, live: boolean) {
  return (query: { state: { status: string; error: Error | null } }): number | false => {
    const { status, error } = query.state;
    if (gone(error)) return false;
    if (!live) return false;
    return status === "error" ? Math.max(every, RETRY_EVERY) : every;
  };
}

export const BOARD_BUSY_EVERY = 30_000;
