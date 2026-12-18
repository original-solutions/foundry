import { useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import { readStored, store } from "./storage";

export type Theme = "dark" | "light";
export type ThemeChoice = Theme | "system";

const KEY = "foundry.theme";
const LIGHT_DEVICE = "(prefers-color-scheme: light)";

export function flippedShade(shade: number): number {
  if (shade === 50) return 950;
  if (shade === 950) return 50;
  return 1000 - shade;
}

function asChoice(kept: string | null): ThemeChoice {
  return kept === "dark" || kept === "light" ? kept : "system";
}

function deviceTheme(): Theme {
  return typeof window.matchMedia === "function" && window.matchMedia(LIGHT_DEVICE).matches ? "light" : "dark";
}

function shown(choice: ThemeChoice): Theme {
  return choice === "system" ? deviceTheme() : choice;
}

export function storedTheme(): Theme {
  return shown(asChoice(readStored(KEY)));
}

export function applyTheme(theme: Theme, root: HTMLElement = document.documentElement) {
  root.dataset.theme = theme;
}

let unkept: ThemeChoice | undefined;
const listeners = new Set<() => void>();
let device: { query: MediaQueryList; stop: () => void } | undefined;

function currentChoice(): ThemeChoice {
  return unkept ?? asChoice(readStored(KEY));
}

function current(): Theme {
  return shown(currentChoice());
}

function tell() {
  for (const listener of listeners) listener();
}

function deviceChanged() {
  if (currentChoice() === "system") applyTheme(deviceTheme());
  tell();
}

function watchDevice() {
  if (device || typeof window.matchMedia !== "function") return;
  const query = window.matchMedia(LIGHT_DEVICE);
  if (typeof query.addEventListener !== "function") return;
  query.addEventListener("change", deviceChanged);
  device = { query, stop: () => query.removeEventListener("change", deviceChanged) };
}

function unwatchDevice() {
  device?.stop();
  device = undefined;
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  watchDevice();
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) unwatchDevice();
  };
}

export function useTheme(): Theme {
  return useSyncExternalStore(subscribe, current);
}

export function useThemeChoice(): ThemeChoice {
  return useSyncExternalStore(subscribe, currentChoice);
}

export function useDeviceTheme(): Theme {
  return useSyncExternalStore(subscribe, deviceTheme);
}

export function setTheme(choice: ThemeChoice) {
  unkept = store(KEY, choice) ? undefined : choice;
  applyTheme(shown(choice));
  tell();
}

export function revealTheme(choice: ThemeChoice, from: Element) {
  const swap = () => flushSync(() => setTheme(choice));
  const still = typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (!document.startViewTransition || still) {
    swap();
    return;
  }
  const box = from.getBoundingClientRect();
  const x = box.left + box.width / 2;
  const y = box.top + box.height / 2;
  const root = document.documentElement.style;
  root.setProperty("--reveal-x", `${x}px`);
  root.setProperty("--reveal-y", `${y}px`);
  root.setProperty("--reveal-r", `${Math.hypot(Math.max(x, innerWidth - x), Math.max(y, innerHeight - y))}px`);
  document.startViewTransition(swap);
}
