import { useSyncExternalStore } from "react";
import { readStored, store } from "./storage";

export type Theme = "dark" | "light";

const KEY = "foundry.theme";

export function flippedShade(shade: number): number {
  if (shade === 50) return 950;
  if (shade === 950) return 50;
  return 1000 - shade;
}

export function storedTheme(): Theme {
  return readStored(KEY) === "light" ? "light" : "dark";
}

export function applyTheme(theme: Theme, root: HTMLElement = document.documentElement) {
  root.dataset.theme = theme;
}

let unkept: Theme | undefined;
const listeners = new Set<() => void>();

function current(): Theme {
  if (unkept) return unkept;
  const kept = readStored(KEY);
  return kept === "light" || kept === "dark" ? kept : "dark";
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useTheme(): Theme {
  return useSyncExternalStore(subscribe, current);
}

export function setTheme(theme: Theme) {
  unkept = store(KEY, theme) ? undefined : theme;
  applyTheme(theme);
  for (const listener of listeners) listener();
}
