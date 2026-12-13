import type { Card } from "./lanes";
import type { MachineView, Row, WorkspaceView } from "./fleet";

export type Fields<T> = { readonly [K in keyof T]-?: boolean | ((a: T[K], b: T[K]) => boolean) };

export function equal(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const keys = Object.keys(a);
  if (keys.length !== Object.keys(b).length) return false;
  return keys.every((key) => Object.hasOwn(b, key) && equal((a as Record<string, unknown>)[key], (b as Record<string, unknown>)[key]));
}

export function sameBy<T>(fields: Fields<T>): (a: T, b: T) => boolean {
  const keys = Object.keys(fields) as (keyof T)[];
  return (a, b) => {
    if (a === b) return true;
    if (a === undefined || b === undefined || a === null || b === null) return false;
    return keys.every((key) => {
      const field = fields[key];
      return field === false || (field === true ? equal(a[key], b[key]) : field(a[key], b[key]));
    });
  };
}

export const sameRow = sameBy<Row>({ terminal: true, session: true, name: true, title: true, now: true, said: true, label: true, since: true, fullLabel: true, glyph: true });

export const sameWorkspaceHead = sameBy<WorkspaceView>({
  id: true,
  name: true,
  branch: true,
  base: true,
  project: true,
  projectId: true,
  sessions: false,
  shells: false,
  ended: true,
  factory: true,
  statusUnknown: true,
});

export const sameMachineHead = sameBy<MachineView>({
  id: true,
  name: true,
  listed: true,
  address: true,
  limits: true,
  rank: true,
  acting: true,
  status: true,
  sample: true,
  workspaces: false,
  settled: false,
});

export const sameCard = sameBy<Card>({ workspace: sameWorkspaceHead, machine: sameMachineHead, rows: true, lead: true });
