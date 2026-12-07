import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useLeaving } from "./Archive";
import { changesQuery } from "./changesRead";
import type { PullRequest } from "./api";
import type { Card } from "./lanes";
import { BOARD_BUSY_EVERY, gone, pollEvery } from "./poll";
import { SHIPPING_STALE, shippingQuery } from "./shippingRead";
import { useTerminalActions } from "./TerminalMenu";

export function useOnScreen<T extends Element>() {
  const ref = useRef<T>(null);
  const [onScreen, setOnScreen] = useState(() => typeof IntersectionObserver === "undefined");
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver((entries) => setOnScreen(entries[entries.length - 1].isIntersecting), { rootMargin: "200px" });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return [ref, onScreen] as const;
}

export function useCardChanges(card: Card, onScreen: boolean) {
  const busy = card.rows.some((r) => r.glyph === "working");
  const workspace = card.workspace.id;
  const leaving = useLeaving(workspace);
  const { data, error } = useQuery({
    ...changesQuery(workspace),
    enabled: onScreen && !leaving,
    staleTime: BOARD_BUSY_EVERY,
    retry: false,
    refetchInterval: pollEvery(BOARD_BUSY_EVERY, busy),
  });
  useStaleOnChange(card, leaving, changesQuery);
  return { data, error, leaving };
}

function useStaleOnChange(card: Card, leaving: boolean, query: (workspace: string) => { queryKey: readonly unknown[] }) {
  const workspace = card.workspace.id;
  const client = useQueryClient();
  const states = card.rows.map((r) => `${r.terminal}:${r.glyph}`).join(" ");
  const last = useRef(states);
  useEffect(() => {
    if (last.current === states) return;
    last.current = states;
    if (leaving) return;
    const { queryKey } = query(workspace);
    if (!gone(client.getQueryState(queryKey)?.error)) void client.invalidateQueries({ queryKey, exact: true });
  }, [states, client, workspace, leaving, query]);
}

export function useCardPr(card: Card, onScreen: boolean): PullRequest | undefined {
  const workspace = card.workspace.id;
  const told = card.workspace.factory?.prUrl !== undefined;
  const leaving = useLeaving(workspace);
  const actions = useTerminalActions();
  const known = !actions || actions.here !== undefined;
  const client = useQueryClient();
  const { queryKey } = shippingQuery(workspace);
  const { data } = useQuery({
    ...shippingQuery(workspace),
    enabled: (query) => onScreen && known && !leaving && !told && !gone(query.state.error),
    ...(gone(client.getQueryState(queryKey)?.error) && { gcTime: Infinity }),
    notifyOnChangeProps: ["data", "error"],
    staleTime: SHIPPING_STALE,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  useStaleOnChange(card, leaving, shippingQuery);
  return !told && data?.pr?.state === "open" ? data.pr : undefined;
}
