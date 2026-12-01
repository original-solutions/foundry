import type { Glyph } from "./labels";

export interface Key {
  label: string;
  title: string;
  data: string | { arrow: "A" | "B" | "C" | "D" };
  answer?: boolean;
}

const always: Key[] = [
  { label: "esc", title: "Escape", data: "\x1b" },
  { label: "⇧tab", title: "Shift+Tab", data: "\x1b[Z" },
  { label: "tab", title: "Tab", data: "\t" },
  { label: "↑", title: "Up", data: { arrow: "A" } },
  { label: "↓", title: "Down", data: { arrow: "B" } },
  { label: "←", title: "Left", data: { arrow: "D" } },
  { label: "→", title: "Right", data: { arrow: "C" } },
  { label: "^C", title: "Ctrl+C", data: "\x03" },
  { label: "⏎", title: "Enter", data: "\r" },
];

const answers: Key[] = ["1", "2", "3"].map((n) => ({ label: n, title: `Answer ${n}`, data: n, answer: true }));

export function keysFor(glyph: Glyph): Key[] {
  return glyph === "waiting" ? [...answers, ...always] : always;
}

export function keyData(key: Key, modes: { applicationCursorKeysMode: boolean }): string {
  if (typeof key.data === "string") return key.data;
  return `\x1b${modes.applicationCursorKeysMode ? "O" : "["}${key.data.arrow}`;
}
