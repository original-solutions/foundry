import type { AnyRecord, Mark } from "./api";
import { needsYouIn, rows, type MachineView, type Row } from "./fleet";
import { urgency } from "./labels";
import { turns } from "./trail";
import { readStoredJson, storeJson, unstore } from "./storage";

export const AWAY_MS = 2 * 60_000;
export const AWAY_KEY = "foundry.away";

export interface Left {
  at: number;
  versions: Record<string, number>;
}

export interface Absence extends Left {
  back: number;
  settled?: { machines: string[]; changed: string[] };
}

interface Seen {
  id: string;
  owner: string;
  version: number;
}

const sessionsIn = (records: AnyRecord[]): Seen[] => records.flatMap((r) => (r.kind === "session" && !r.deleted ? [{ id: r.body.id, owner: r.owner, version: r.version }] : []));

function changedIn(left: Omit<Absence, "back">, { id, owner, version }: Seen): boolean {
  if (left.settled?.machines.includes(owner)) return left.settled.changed.includes(id);
  const before = left.versions[id];
  return before === undefined || version > before;
}

export function settle(open: Absence, records: AnyRecord[], heard: string[]): Absence {
  const machines = [...new Set([...(open.settled?.machines ?? []), ...heard])];
  if (machines.length === (open.settled?.machines.length ?? 0)) return open;
  const changed = sessionsIn(records).filter((s) => changedIn(open, s));
  return { ...open, settled: { machines, changed: changed.map((s) => s.id) } };
}

export function awayAgain(open: Absence, from: Left, records: AnyRecord[], back: number): Absence {
  const versions = { ...open.versions };
  for (const { id, owner } of sessionsIn(records)) {
    const left = from.versions[id];
    if (left !== undefined && open.settled?.machines.includes(owner) && !open.settled.changed.includes(id)) versions[id] = left;
  }
  return { at: open.at, versions, back };
}

export function leaving(records: AnyRecord[], at: number): Left {
  const versions: Record<string, number> = {};
  for (const s of sessionsIn(records)) versions[s.id] = s.version;
  return { at, versions };
}

export interface Moved {
  row: Row & { session: string };
  workspace: string;
  changed: boolean;
  fresh: boolean;
  needs: boolean;
}

export function moved(left: Omit<Absence, "back">, records: AnyRecord[], machines: MachineView[]): Moved[] {
  const seen = new Map(sessionsIn(records).map((s) => [s.id, s]));
  const all = machines.flatMap((m) =>
    m.workspaces.flatMap((w) => {
      return rows(w).flatMap((row) => {
        if (!row.session) return [];
        const changed = changedIn(left, seen.get(row.session) ?? { id: row.session, owner: m.id, version: 0 });
        const needs = needsYouIn(row.glyph, w.factory);
        if (!changed && !needs) return [];
        return [{ row: { ...row, session: row.session }, workspace: w.name, changed, fresh: changed && left.versions[row.session] === undefined, needs }];
      });
    }),
  );
  if (!all.some((m) => m.changed)) return [];
  return all.sort((a, b) => Number(b.needs) - Number(a.needs) || urgency.indexOf(a.row.glyph) - urgency.indexOf(b.row.glyph));
}

export function since(trail: Mark[], from: number): { turns: number; steps: Mark[] } {
  let ended = 0;
  const steps: Mark[] = [];
  turns(trail).forEach((turn, i) => {
    if (i > 0 && turn.prompt === undefined && turn.steps.length > 0 && turn.steps.every((s) => s.kind === "ask")) return;
    if (turn.end !== undefined && turn.end >= from) ended += 1;
    steps.push(...turn.steps.filter((s) => s.at >= from));
  });
  return { turns: ended, steps };
}

export function takeLeft(): Left | undefined {
  const kept = readStoredJson(AWAY_KEY);
  unstore(AWAY_KEY);
  if (!kept || typeof kept !== "object") return undefined;
  const parsed = kept as Partial<Left>;
  return typeof parsed.at === "number" && parsed.versions && typeof parsed.versions === "object" ? { at: parsed.at, versions: parsed.versions } : undefined;
}

export function keepLeft(left: Left) {
  storeJson(AWAY_KEY, left);
}
