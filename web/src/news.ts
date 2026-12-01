import type { Alert } from "./alerts";
import { rows, type MachineView, type Row } from "./fleet";

export const TOAST_MS = 12_000;
export const MAX_TOASTS = 3;

export type Toast = Alert;

export function arrive(list: Toast[], alerts: Alert[], onScreen: string[]): Toast[] {
  const fresh = alerts.filter((a) => !onScreen.includes(a.terminal)).reverse();
  if (fresh.length === 0) return list;
  const tags = new Set(fresh.map((a) => a.tag));
  return [...fresh, ...list.filter((t) => !tags.has(t.tag))].slice(0, MAX_TOASTS);
}

export interface Live {
  toast: Toast;
  row: Row;
  machine: string;
}

export function current(list: Toast[], machines: MachineView[], onScreen: string[]): Live[] {
  return list.flatMap((toast) => {
    if (onScreen.includes(toast.terminal)) return [];
    for (const machine of machines) {
      for (const workspace of machine.workspaces) {
        const row = rows(workspace).find((r) => r.session === toast.tag);
        if (row) return row.glyph === toast.glyph ? [{ toast, row, machine: machine.id }] : [];
      }
    }
    return [];
  });
}
