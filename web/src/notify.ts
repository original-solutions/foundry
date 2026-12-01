import { readStored, readStoredJson, storeJson, unstore } from "./storage";

export interface Notify {
  cards: boolean;
  desktop: boolean;
  away: boolean;
}

export const NOTIFY_KEY = "foundry.notify";
const OLD_KEY = "foundry.alerts";

const defaults: Notify = { cards: true, desktop: false, away: true };

export function loadNotify(): Notify {
  if (!readStored(NOTIFY_KEY)) return { ...defaults, desktop: readStored(OLD_KEY) === "on" };
  const kept = readStoredJson(NOTIFY_KEY);
  if (!kept || typeof kept !== "object") return defaults;
  const parsed = kept as Partial<Notify>;
  return {
    cards: typeof parsed.cards === "boolean" ? parsed.cards : defaults.cards,
    desktop: typeof parsed.desktop === "boolean" ? parsed.desktop : defaults.desktop,
    away: typeof parsed.away === "boolean" ? parsed.away : defaults.away,
  };
}

export function saveNotify(notify: Notify) {
  if (storeJson(NOTIFY_KEY, notify)) unstore(OLD_KEY);
}

export function route(where: { visible: boolean; focused: boolean }, notify: Notify, allowed: boolean): "card" | "desktop" | undefined {
  if (notify.desktop && allowed && !where.focused) return "desktop";
  if (where.visible && notify.cards) return "card";
  return undefined;
}
