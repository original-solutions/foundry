import { useEffect, useMemo, useState } from "react";
import type { AnyRecord } from "./api";
import { factoryWatched } from "./factoryReadout";
import { type FleetState, recordKey } from "./fleet";
import { EVENTS_SILENT_SECONDS } from "./generated/limits";
import type { Link } from "./useFleet";

export const BACK_WITHIN = EVENTS_SILENT_SECONDS * 1000;

export interface Awaited {
  machines: string[];
  projects: string[];
}

export interface Contact {
  awaited: Awaited;
  missed?: Awaited & { at: number };
  since: Record<string, number>;
}

const lines = (text: string) => (text === "" ? [] : text.split("\n"));

const NOBODY: Awaited = { machines: [], projects: [] };

export const IN_CONTACT: Contact = { awaited: NOBODY, since: {} };

export const waitsForAny = ({ machines, projects }: Awaited): boolean => machines.length + projects.length > 0;

export function awaitedBy(before: FleetState, now: FleetState): Awaited {
  const listed = new Set(now.settings.machines.map((m) => m.id));
  const machines = now.online === undefined ? [] : (before.online ?? []).filter((id) => listed.has(id) && !now.online?.includes(id));
  const projects = Object.entries(before.factory ?? {}).flatMap(([id, { holds }]) => {
    const word = now.factory?.[id];
    return factoryWatched(now.settings, id) && (word === undefined || (holds && !word.holds)) ? [id] : [];
  });
  return { machines, projects };
}

function lastWord(before: AnyRecord[], now: AnyRecord[], machines: Set<string>): AnyRecord[] {
  const held = new Map(before.flatMap((r) => (machines.has(r.owner) ? [[recordKey(r), r] as const] : [])));
  return now.map((r) => (machines.has(r.owner) && !r.deleted ? (held.get(recordKey(r)) ?? r) : r));
}

export function bridged(before: FleetState, now: FleetState): FleetState {
  const awaited = awaitedBy(before, now);
  if (before === now || !waitsForAny(awaited)) return now;
  const pick = <T>(from: Record<string, T> | undefined, ids: string[]) => Object.fromEntries(ids.flatMap((id) => (from?.[id] === undefined ? [] : [[id, from[id]]])));
  return {
    ...now,
    records: lastWord(before.records, now.records, new Set(awaited.machines)),
    online: [...(now.online ?? []), ...awaited.machines],
    status: { ...now.status, ...Object.fromEntries(awaited.machines.map((id) => [id, "unknown" as const])) },
    held: { ...pick(before.held, awaited.machines), ...now.held },
    factory: { ...now.factory, ...pick(before.factory, awaited.projects) },
    hostSessions: now.hostSessions ?? before.hostSessions,
    hostWorkspaces: now.hostWorkspaces ?? before.hostWorkspaces,
  };
}

interface Seen {
  online: string[];
  since: Record<string, number>;
}

function seenNow(was: Seen, online: string[], listed: string[], at: number): Seen {
  const since = listed.flatMap((id): [string, number][] => {
    if (online.includes(id)) return [];
    if (was.since[id] !== undefined) return [[id, was.since[id]]];
    return was.online.includes(id) ? [[id, at]] : [];
  });
  return { online, since: Object.fromEntries(since) };
}

export function useContact(sent: FleetState, link: Link, sentAt: number): { state: FleetState; contact: Contact } {
  const [before, setBefore] = useState<FleetState>();
  const [missed, setMissed] = useState<Contact["missed"]>();
  const lost = link.lostAt !== undefined;
  const state = useMemo(() => (before === undefined ? sent : bridged(before, sent)), [before, sent]);
  const awaited = useMemo(() => (before === undefined || lost || before === sent ? NOBODY : awaitedBy(before, sent)), [before, sent, lost]);
  if (lost && missed !== undefined) setMissed(undefined);
  if (lost && before === undefined && sent.synced) setBefore(sent);
  if (!lost && before !== undefined && before !== sent && !waitsForAny(awaited)) setBefore(undefined);
  const waiting = waitsForAny(awaited);
  const machines = awaited.machines.join("\n");
  const projects = awaited.projects.join("\n");
  const until = waiting && link.back ? link.back.at + BACK_WITHIN : undefined;
  useEffect(() => {
    if (until === undefined) return;
    const timer = setTimeout(
      () => {
        setBefore(undefined);
        setMissed({ at: Date.now(), machines: lines(machines), projects: lines(projects) });
      },
      Math.max(0, until - Date.now()),
    );
    return () => clearTimeout(timer);
  }, [until, machines, projects]);
  const [seen, setSeen] = useState<Seen>({ online: [], since: {} });
  if (state.online !== undefined && state.online !== seen.online) setSeen(seenNow(seen, state.online, state.settings.machines.map((m) => m.id), Math.max(sentAt, missed?.at ?? 0)));
  const since = seen.since;
  const contact = useMemo<Contact>(() => ({ awaited, since, ...(missed && { missed }) }), [awaited, since, missed]);
  return { state, contact };
}
