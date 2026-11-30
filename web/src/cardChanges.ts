import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useLeaving } from "./Archive";
import { changesQuery } from "./ChangesPanel";
import type { Card } from "./lanes";
import { BOARD_BUSY_EVERY, gone, pollEvery } from "./poll";
import { shippingQuery } from "./Shipping";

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
  const client = useQueryClient();
  const leaving = useLeaving(workspace);
  const { data, error } = useQuery({
    ...changesQuery(workspace),
    enabled: onScreen && !leaving,
    staleTime: BOARD_BUSY_EVERY,
    retry: false,
    refetchInterval: pollEvery(BOARD_BUSY_EVERY, busy),
  });
  const states = card.rows.map((r) => `${r.terminal}:${r.glyph}`).join(" ");
  const last = useRef(states);
  useEffect(() => {
    if (last.current === states) return;
    last.current = states;
    if (leaving) return;
    const stale = (queryKey: readonly unknown[]) => {
      if (!gone(client.getQueryState(queryKey)?.error)) void client.invalidateQueries({ queryKey, exact: true });
    };
    stale(changesQuery(workspace).queryKey);
    stale(shippingQuery(workspace).queryKey);
  }, [states, client, workspace, leaving]);
  return { data, error, leaving };
}
