import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useLayoutEffect, useRef, useState } from "react";
import { changesQuery } from "./changesRead";
import type { PullRequest } from "./api";
import type { Card } from "./lanes";
import { BOARD_BUSY_EVERY, gone, keepGone, pollEvery, useRereadOnChange } from "./poll";
import { SHIPPING_STALE, shippingQuery } from "./shippingRead";

interface SharedObserver {
  observer: IntersectionObserver;
  listeners: Map<Element, (visible: boolean) => void>;
}

const observers = new WeakMap<typeof IntersectionObserver, SharedObserver>();

function sharedObserver(): SharedObserver {
  const Ctor = IntersectionObserver;
  let entry = observers.get(Ctor);
  if (!entry) {
    const listeners = new Map<Element, (visible: boolean) => void>();
    const observer = new Ctor(
      (entries) => {
        for (const item of entries) {
          listeners.get(item.target)?.(item.isIntersecting);
        }
      },
      { rootMargin: "200px" },
    );
    entry = { observer, listeners };
    observers.set(Ctor, entry);
  }
  return entry;
}

export function useOnScreen<T extends Element>() {
  const ref = useRef<T>(null);
  const [onScreen, setOnScreen] = useState(() => typeof IntersectionObserver === "undefined");
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element || typeof IntersectionObserver === "undefined") return;
    const Ctor = IntersectionObserver;
    const { observer, listeners } = sharedObserver();
    listeners.set(element, setOnScreen);
    observer.observe(element);
    return () => {
      listeners.delete(element);
      if (typeof observer.unobserve === "function") observer.unobserve(element);
      if (listeners.size === 0) {
        observer.disconnect();
        observers.delete(Ctor);
      }
    };
  }, []);
  return [ref, onScreen] as const;
}

export function useCardChanges(card: Card, onScreen: boolean, leaving: boolean) {
  const busy = card.rows.some((r) => r.glyph === "working");
  const { data, error } = useQuery({
    ...changesQuery(card.workspace.id),
    enabled: onScreen && !leaving,
    staleTime: BOARD_BUSY_EVERY,
    retry: false,
    refetchInterval: pollEvery(BOARD_BUSY_EVERY, busy),
  });
  return { data, error, leaving };
}

export function useCardRereads(card: Card, leaving: boolean) {
  const states = card.rows.map((r) => `${r.terminal}:${r.glyph}`).join(" ");
  useRereadOnChange(changesQuery(card.workspace.id).queryKey, states, !leaving);
  useRereadOnChange(shippingQuery(card.workspace.id).queryKey, states, !leaving);
}

export function useCardPr(card: Card, onScreen: boolean, leaving: boolean, known: boolean): PullRequest | undefined {
  const workspace = card.workspace.id;
  const told = card.workspace.factory?.prUrl !== undefined;
  const client = useQueryClient();
  const { data } = useQuery({
    ...shippingQuery(workspace),
    ...keepGone(client, shippingQuery(workspace).queryKey),
    enabled: (query) => onScreen && known && !leaving && !told && !gone(query.state.error),
    staleTime: SHIPPING_STALE,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  return !told && data?.pr?.state === "open" ? data.pr : undefined;
}
