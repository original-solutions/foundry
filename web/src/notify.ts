import { readStored, readStoredJson, storeJson, unstore } from "./storage";

export interface Notify {
  cards: boolean;
  desktop: boolean;
  away: boolean;
}

export const notifyChoices: Record<keyof Notify, { label: string; help: string }> = {
  cards: { label: "Cards in the page", help: "While you are at Foundry: what Claude said or asks, to open or answer." },
  desktop: { label: "Desktop alerts", help: "While Foundry is in the background, instead of a card. Cleared when you come back." },
  away: { label: "Catch-up when you come back", help: "After two minutes away: what each session did meanwhile." },
};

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
