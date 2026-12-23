import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { AnyRecord, UiMessage } from "./api";
import { applyBatch, emptyState, newerSample, sameFacts, sampleFacts, type LatestSamples, type SampleFacts } from "./fleet";
import { reloadIfStale } from "./fresh";
import { EVENTS_SILENT_SECONDS } from "./generated/limits";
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
  latest: LatestSamples;
}

export interface TelemetryStore {
  subscribe: (listener: () => void) => () => void;
  getSnapshot: () => TelemetrySnapshot;
}

const EMPTY_TELEMETRY: TelemetrySnapshot = { samples: {}, latest: {} };

const BATCH_WINDOW_MS = 2;

const SILENT_MS = EVENTS_SILENT_SECONDS * 1000;

interface SampleMeta {
  version: number;
  facts: SampleFacts;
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
      if (newerSample(nextLatest[r.owner], r)) {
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

export function useFleet() {
  const [state, setState] = useState(emptyState);
  const [sentAt, setSentAt] = useState(0);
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
    let silence: ReturnType<typeof setTimeout> | undefined;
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

    const lose = () => {
      clearTimeout(silence);
      silence = undefined;
      setConnected(false);
      if (stopped) return;
      const wait = backoff.next();
      const now = Date.now();
      setLink((current) => ({ lostAt: current.lostAt ?? now, retryAt: now + wait, tries: current.tries + 1 }));
      timer = setTimeout(open, wait);
    };

    const watch = (own: WebSocket) => {
      clearTimeout(silence);
      silence = setTimeout(() => {
        if (socket !== own) return;
        socket = undefined;
        own.close();
        lose();
      }, SILENT_MS);
    };

    const open = () => {
      timer = undefined;
      const own = new WebSocket(socketUrl("/api/events"));
      socket = own;
      watch(own);
      own.onopen = () => {
        if (socket !== own) return;
        setConnected(true);
        if (opened) void reloadIfStale();
        opened = true;
      };
      own.onmessage = (event) => {
        if (socket !== own) return;
        watch(own);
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
              if (newerSample(knownMeta.get(r.owner), r)) {
                knownMeta.set(r.owner, { version: r.version, facts: sampleFacts(r.body) });
              }
            }
            setSentAt(Date.now());
            commit([message], sampleRecords, true);
            return;
          }

          let structural: UiMessage | undefined = message;
          let sampleRecord: AnyRecord | undefined;
          if (message.type === "record" && message.record.kind === "machine_sample") {
            const r = message.record;
            const prev = knownMeta.get(r.owner);
            if (!newerSample(prev, r)) return;
            sampleRecord = r;
            const facts = sampleFacts(r.body);
            if (prev && sameFacts(prev.facts, facts)) {
              prev.version = r.version;
              structural = undefined;
            } else {
              knownMeta.set(r.owner, { version: r.version, facts });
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
      own.onclose = () => {
        if (socket !== own) return;
        lose();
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
      clearTimeout(silence);
      if (flushTimer !== undefined) clearTimeout(flushTimer);
      socket?.close();
    };
  }, [telemetry]);

  const linkValue = useMemo<Link>(() => ({ ...link, retry }), [link, retry]);
  return { state, sentAt, connected, link: linkValue, telemetry: telemetry.store };
}
