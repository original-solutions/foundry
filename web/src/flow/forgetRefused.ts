import { type Mutation, MutationObserver, type QueryClient, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";

export const RETRIED = "flow-retried";

const holders = new WeakMap<QueryClient, Map<string, number>>();

export type Forget = (m: Mutation<unknown, Error, unknown>) => boolean;

export const refused: Forget = (m) => m.state.status === "error";

export const succeeded: Forget = (m) => m.state.status === "success";

export const settled: Forget = (m) => refused(m) || succeeded(m);

export function forgetNow(client: QueryClient, mutationKey: string[]) {
  const cache = client.getMutationCache();
  for (const m of cache.findAll({ mutationKey, predicate: refused })) cache.remove(m);
}

export function keepRefused(client: QueryClient, mutationKey: string[], kept: Forget = () => true) {
  const keeper = new MutationObserver<unknown, Error, unknown>(client, { mutationKey });
  for (const m of client.getMutationCache().findAll({ mutationKey, exact: true, status: "pending", predicate: kept })) m.addObserver(keeper);
}

export function forgetUnheld(client: QueryClient, mutationKey: string[]) {
  if (holders.get(client)?.has(JSON.stringify(mutationKey))) return;
  const cache = client.getMutationCache();
  for (const m of cache.findAll({ mutationKey, exact: true })) cache.remove(m);
}

export function useForgetRefused(mutationKey: string[], forget: Forget = refused) {
  const client = useQueryClient();
  const id = JSON.stringify(mutationKey);
  useEffect(() => {
    const held = holders.get(client) ?? new Map<string, number>();
    holders.set(client, held);
    held.set(id, (held.get(id) ?? 0) + 1);
    return () => {
      const left = (held.get(id) ?? 1) - 1;
      if (left > 0) {
        held.set(id, left);
        return;
      }
      held.delete(id);
      client.removeQueries({ queryKey: [RETRIED, ...(JSON.parse(id) as string[])], exact: true });
      const cache = client.getMutationCache();
      for (const m of cache.findAll({ mutationKey: JSON.parse(id) as string[], exact: true, predicate: forget })) cache.remove(m);
    };
  }, [client, id, forget]);
}
