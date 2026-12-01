import type { ReactNode } from "react";
import { branchOf, rows, type MachineView } from "./fleet";
import type { Glyph } from "./labels";

export interface Command {
  key: string;
  title: string;
  group: "Go to" | "Do";
  about: string;
  also?: string;
  hint?: string;
  keys?: string;
  icon?: ReactNode;
  run: () => void;
}

export type Destination =
  | { kind: "terminal"; key: string; terminal: string; title: string; subtitle?: string; label: string; fullLabel: string; glyph: Glyph; machine: string; words: string }
  | { kind: "shell"; key: string; workspace: string; title: string; machine: string; words: string }
  | { kind: "workspace"; key: string; name: string; title: string; machine: string; words: string }
  | { kind: "command"; key: string; command: Command; title: string; machine: string; words: string };

export function destinations(machines: MachineView[], commands: Command[] = []): Destination[] {
  const open: Destination[] = [];
  const shells: Destination[] = [];
  for (const machine of machines) {
    for (const w of machine.workspaces) {
      const where = `${w.name} ${w.project} ${branchOf(w)} ${machine.name}`;
      for (const r of rows(w))
        open.push({ kind: "terminal", key: r.terminal, terminal: r.terminal, title: `${w.name} / ${r.name}`, subtitle: r.title, label: r.label, fullLabel: r.fullLabel, glyph: r.glyph, machine: machine.name, words: `${where} ${r.name} ${r.fullLabel} ${r.title ?? ""}` });
      const title = `New shell in ${w.name}`;
      shells.push({ kind: "shell", key: `new-shell:${w.id}`, workspace: w.id, title, machine: machine.name, words: `${title} ${where}` });
    }
  }
  const done: Destination[] = commands.map((c) => ({ kind: "command", key: `command:${c.key}`, command: c, title: c.title, machine: "", words: `${c.title} ${c.also ?? ""}` }));
  return [...open, ...done, ...shells];
}

export function search(all: Destination[], query: string): Destination[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const found = all.filter((d) => {
    const hay = d.words.toLowerCase();
    return words.every((word) => hay.includes(word));
  });
  if (words.length === 0) return found;
  return [...found.filter((d) => d.kind === "command"), ...found.filter((d) => d.kind !== "command")];
}

export function newWorkspace(query: string): Destination[] {
  const name = query.trim().replace(/\s+/g, " ");
  return name ? [{ kind: "workspace", key: "new-workspace", name, title: `New task “${name}”`, machine: "", words: "" }] : [];
}
