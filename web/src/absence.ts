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

export function leaving(records: AnyRecord[], at: number): Left {
  const versions: Record<string, number> = {};
  for (const r of records) if (r.kind === "session" && !r.deleted) versions[r.body.id] = r.version;
  return { at, versions };
}

export interface Moved {
  row: Row & { session: string };
  workspace: string;
  changed: boolean;
  fresh: boolean;
  needs: boolean;
}

export function moved(left: Left, records: AnyRecord[], machines: MachineView[]): Moved[] {
  const version = new Map(records.flatMap((r) => (r.kind === "session" && !r.deleted ? [[r.body.id, r.version] as const] : [])));
  const all = machines.flatMap((m) =>
    m.workspaces.flatMap((w) => {
      return rows(w).flatMap((row) => {
        if (!row.session) return [];
        const before = left.versions[row.session];
        const changed = before === undefined || (version.get(row.session) ?? 0) > before;
        const needs = needsYouIn(row.glyph, w.factory);
        if (!changed && !needs) return [];
        return [{ row: { ...row, session: row.session }, workspace: w.name, changed, fresh: before === undefined, needs }];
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
