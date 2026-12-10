import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { AnyRecord, MachineSample, UiMessage } from "./api";
import { applyBatch, emptyState } from "./fleet";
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

export interface TelemetrySnapshot {
  samples: History;
  latest: Record<string, { version: number; body: MachineSample }>;
}

export interface TelemetryStore {
  subscribe: (listener: () => void) => () => void;
  getSnapshot: () => TelemetrySnapshot;
}

const EMPTY_TELEMETRY: TelemetrySnapshot = { samples: {}, latest: {} };

const BATCH_WINDOW_MS = 2;

interface SampleMeta {
  version: number;
  appVersion: string | null;
  updateReady: string | null;
  updateRefused: string | null;
}

function createTelemetryStore() {
  let snapshot: TelemetrySnapshot = EMPTY_TELEMETRY;
  const listeners = new Set<() => void>();
  const store: TelemetryStore = {
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getSnapshot: () => snapshot,
  };
  const update = (records: AnyRecord[], now: number, reset: boolean) => {
    if (!reset && records.length === 0) return;
    const nextSamples = remember(snapshot.samples, records, now);
    let nextLatest = reset ? {} : snapshot.latest;
    let latestChanged = reset;
    for (const r of records) {
      if (r.kind !== "machine_sample") continue;
      const prev = nextLatest[r.owner];
      if (!prev || r.version > prev.version) {
        if (!latestChanged) {
          nextLatest = { ...nextLatest };
          latestChanged = true;
        }
        nextLatest[r.owner] = { version: r.version, body: r.body };
      }
    }
    if (nextSamples === snapshot.samples && !latestChanged) return;
    snapshot = { samples: nextSamples, latest: nextLatest };
    for (const listener of listeners) listener();
  };
  return { store, update };
}

export function useFleetCore() {
  const [state, setState] = useState(emptyState);
  const [connected, setConnected] = useState(false);
  const [link, setLink] = useState<Omit<Link, "retry">>({ tries: 0 });
  const retryNow = useRef(() => {});
  const retry = useCallback(() => retryNow.current(), []);
  const telemetry = useMemo(() => createTelemetryStore(), []);

  useEffect(() => {
    let stopped = false;
    let socket: WebSocket | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let flushTimer: ReturnType<typeof setTimeout> | undefined;
    let pending: UiMessage[] = [];
    let pendingSamples: AnyRecord[] = [];
    const knownMeta = new Map<string, SampleMeta>();
    const backoff = new Backoff();
    let opened = false;

    const commit = (messages: UiMessage[], sampleRecords: AnyRecord[], resetSamples: boolean) => {
      if (messages.length > 0) {
        setState((current) => applyBatch(current, messages));
      }
      if (resetSamples || sampleRecords.length > 0) {
        telemetry.update(sampleRecords, Date.now(), resetSamples);
      }
    };

    const flush = () => {
      flushTimer = undefined;
      if (pending.length === 0 && pendingSamples.length === 0) return;
      const messages = pending;
      const sampleRecords = pendingSamples;
      pending = [];
      pendingSamples = [];
      commit(messages, sampleRecords, false);
    };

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
          if (message.type === "state") {
            if (flushTimer !== undefined) {
              clearTimeout(flushTimer);
              flushTimer = undefined;
            }
            pending = [];
            pendingSamples = [];
            knownMeta.clear();
            const sampleRecords: AnyRecord[] = [];
            for (const r of message.records) {
              if (r.kind !== "machine_sample") continue;
              sampleRecords.push(r);
              const prev = knownMeta.get(r.owner);
              if (!prev || r.version > prev.version) {
                knownMeta.set(r.owner, {
                  version: r.version,
                  appVersion: r.body.version,
                  updateReady: r.body.update_ready,
                  updateRefused: r.body.update_refused,
                });
              }
            }
            commit([message], sampleRecords, true);
            return;
          }

          let structural: UiMessage | undefined = message;
          let sampleRecord: AnyRecord | undefined;
          if (message.type === "record" && message.record.kind === "machine_sample") {
            const r = message.record;
            const prev = knownMeta.get(r.owner);
            if (prev && r.version <= prev.version) return;
            sampleRecord = r;
            if (
              prev &&
              prev.appVersion === r.body.version &&
              prev.updateReady === r.body.update_ready &&
              prev.updateRefused === r.body.update_refused
            ) {
              prev.version = r.version;
              structural = undefined;
            } else {
              knownMeta.set(r.owner, {
                version: r.version,
                appVersion: r.body.version,
                updateReady: r.body.update_ready,
                updateRefused: r.body.update_refused,
              });
            }
          }

          if (flushTimer === undefined) {
            commit(structural ? [structural] : [], sampleRecord ? [sampleRecord] : [], false);
            flushTimer = setTimeout(flush, BATCH_WINDOW_MS);
            return;
          }
          if (structural) pending.push(structural);
          if (sampleRecord) pendingSamples.push(sampleRecord);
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
      if (flushTimer !== undefined) clearTimeout(flushTimer);
      socket?.close();
    };
  }, [telemetry]);

  const linkValue = useMemo<Link>(() => ({ ...link, retry }), [link, retry]);
  return { state, connected, link: linkValue, telemetry: telemetry.store };
}

export function useFleet() {
  const { state, connected, link, telemetry } = useFleetCore();
  const snap = useSyncExternalStore(telemetry.subscribe, telemetry.getSnapshot);
  return { state, connected, samples: snap.samples, link };
}
