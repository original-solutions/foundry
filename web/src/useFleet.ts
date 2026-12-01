import { useCallback, useEffect, useRef, useState } from "react";
import type { UiMessage } from "./api";
import { apply, emptyState } from "./fleet";
import { reloadIfStale } from "./fresh";
import { remember, type History } from "./samples";
import { Backoff, socketUrl } from "./socket";

export interface Link {
  lostAt?: number;
  retryAt?: number;
  tries: number;
  back?: { after: number; at: number };
  retry: () => void;
}

export function useFleet() {
  const [state, setState] = useState(emptyState);
  const [samples, setSamples] = useState<History>({});
  const [connected, setConnected] = useState(false);
  const [link, setLink] = useState<Omit<Link, "retry">>({ tries: 0 });
  const retryNow = useRef(() => {});
  const retry = useCallback(() => retryNow.current(), []);

  useEffect(() => {
    let stopped = false;
    let socket: WebSocket | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const backoff = new Backoff();
    let opened = false;

    const open = () => {
      timer = undefined;
      socket = new WebSocket(socketUrl("/api/events"));
      socket.onopen = () => {
        setConnected(true);
        if (opened) void reloadIfStale();
        opened = true;
      };
      socket.onmessage = (event) => {
        backoff.reset();
        setLink((current) => {
          if (current.lostAt === undefined) return current;
          const now = Date.now();
          return { tries: 0, back: { after: now - current.lostAt, at: now } };
        });
        try {
          const message = JSON.parse(String(event.data)) as UiMessage;
          setState((current) => apply(current, message));
          const records = message.type === "state" ? message.records : message.type === "record" ? [message.record] : [];
          const now = Date.now();
          setSamples((history) => remember(history, records, now));
        } catch {}
      };
      socket.onclose = () => {
        setConnected(false);
        if (stopped) return;
        const wait = backoff.next();
        const now = Date.now();
        setLink((current) => ({ lostAt: current.lostAt ?? now, retryAt: now + wait, tries: current.tries + 1 }));
        timer = setTimeout(open, wait);
      };
    };
    retryNow.current = () => {
      if (stopped || timer === undefined) return;
      clearTimeout(timer);
      setLink(({ lostAt, tries }) => ({ lostAt, tries }));
      open();
    };
    open();

    return () => {
      stopped = true;
      clearTimeout(timer);
      socket?.close();
    };
  }, []);

  return { state, connected, samples, link: { ...link, retry } };
}
