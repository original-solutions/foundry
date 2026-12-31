import { useLayoutEffect, useRef } from "react";

export function isShortcut(event: KeyboardEvent, key: string): boolean {
  if (event.key.toLowerCase() !== key || event.altKey || event.shiftKey) return false;
  const inTerminal = event.target instanceof Element && event.target.closest(".xterm");
  return event.metaKey || (event.ctrlKey && !inTerminal);
}

export const sendsNow = (event: Pick<KeyboardEvent, "key" | "metaKey" | "ctrlKey">): boolean => event.key === "Enter" && (event.metaKey || event.ctrlKey);

export function useShortcut(key: string, run: (() => void) | undefined) {
  const latest = useRef(run);
  useLayoutEffect(() => {
    latest.current = run;
  });
  const on = run !== undefined;
  useLayoutEffect(() => {
    if (!on) return;
    const listener = (event: KeyboardEvent) => {
      if (!isShortcut(event, key)) return;
      event.preventDefault();
      event.stopPropagation();
      latest.current?.();
    };
    window.addEventListener("keydown", listener, true);
    return () => window.removeEventListener("keydown", listener, true);
  }, [key, on]);
}

export const settingsKey = onMac() ? "⌘," : "Ctrl ,";

export function onMac(): boolean {
  return typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
}

export function typing(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return target.isContentEditable || target.closest("input:not([type=checkbox], [type=radio]), textarea, select, .xterm") !== null;
}

export function useSettingsKey(run: () => void) {
  const latest = useRef(run);
  useLayoutEffect(() => {
    latest.current = run;
  });
  useLayoutEffect(() => {
    const listener = (event: KeyboardEvent) => {
      const [right, other] = onMac() ? [event.metaKey, event.ctrlKey] : [event.ctrlKey, event.metaKey];
      if (event.key !== "," || event.altKey || event.shiftKey || !right || other || typing(event.target)) return;
      event.preventDefault();
      latest.current();
    };
    window.addEventListener("keydown", listener);
    return () => window.removeEventListener("keydown", listener);
  }, []);
}
