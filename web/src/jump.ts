import type { ReactNode } from "react";
import { prNumber } from "./factory";
import { branchOf, rows, settledUntil, type MachineView, type WorkspaceView } from "./fleet";
import type { Column, FlowCard } from "./flow/place";
import type { Glyph } from "./labels";
import type { Project } from "./api";
import { agoText } from "./trail";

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
  | { kind: "settled"; key: string; terminal: string; title: string; unreachable: boolean; machine: string; words: string }
  | { kind: "shell"; key: string; workspace: string; title: string; machine: string; words: string }
  | { kind: "workspace"; key: string; name: string; title: string; machine: string; words: string }
  | { kind: "command"; key: string; command: Command; title: string; machine: string; words: string }
  | { kind: "card"; key: string; card: FlowCard; title: string; subtitle: string; machine: string; words: string; numbers: string[] };

export interface FlowCards {
  cards: FlowCard[];
  projects: Project[];
  headings: Record<Column, string>;
}

const NUMBER = /^#?(\d+)$/;

export function numberQuery(query: string): string | undefined {
  return NUMBER.exec(query.trim())?.[1];
}

function cardsOf(flow: FlowCards): Destination[] {
  const found: Destination[] = [];
  for (const card of flow.cards) {
    const pr = card.prUrl === undefined ? undefined : prNumber(card.prUrl);
    const shown = card.issue ?? pr;
    if (shown === undefined) continue;
    const project = flow.projects.find((p) => p.id === card.project)?.name;
    const title = `#${shown} ${card.title}`;
    const subtitle = [project, flow.headings[card.column], card.issue !== undefined && pr !== undefined ? `PR #${pr}` : undefined].filter(Boolean).join(" · ");
    const numbers = [card.issue, pr].filter((n) => n !== undefined).map(String);
    found.push({ kind: "card", key: `card:${card.key}`, card, title, subtitle, machine: "", words: `${card.title} ${project ?? ""}`, numbers });
  }
  return found;
}

function numbersOf(w: WorkspaceView): string {
  const run = w.factory;
  if (!run) return "";
  const pr = run.prUrl === undefined ? undefined : prNumber(run.prUrl);
  return [run.issue === undefined ? "" : `#${run.issue}`, pr === undefined ? "" : `#${pr} ${pr}`].join(" ");
}

function settledOf(machine: MachineView, now: number): Destination[] {
  const unreachable = machine.status === "offline";
  const found: Destination[] = [];
  for (const s of machine.settled ?? []) {
    const until = settledUntil(s);
    if (until === undefined || s.since === undefined || until <= now) continue;
    found.push({
      kind: "settled",
      key: `settled:${s.id}`,
      terminal: s.terminal,
      title: `${s.name} · ${s.model} · ended ${agoText(s.since, now)}`,
      unreachable,
      machine: machine.name,
      words: `${s.name} ${s.workspace} ${s.model} ${machine.name}${unreachable ? " unreachable" : ""}`,
    });
  }
  return found;
}

export function destinations(machines: MachineView[], commands: Command[] = [], flow?: FlowCards, now = Date.now()): Destination[] {
  const open: Destination[] = [];
  const shells: Destination[] = [];
  const settled = machines.flatMap((machine) => settledOf(machine, now));
  for (const machine of machines) {
    for (const w of machine.workspaces) {
      const where = `${w.name} ${w.project} ${branchOf(w)} ${machine.name}`;
      const numbers = numbersOf(w);
      for (const r of rows(w))
        open.push({ kind: "terminal", key: r.terminal, terminal: r.terminal, title: `${w.name} / ${r.name}`, subtitle: r.title, label: r.label, fullLabel: r.fullLabel, glyph: r.glyph, machine: machine.name, words: `${where} ${r.name} ${r.fullLabel} ${r.title ?? ""} ${numbers}` });
      const title = `New shell in ${w.name}`;
      shells.push({ kind: "shell", key: `new-shell:${w.id}`, workspace: w.id, title, machine: machine.name, words: `${title} ${where}` });
    }
  }
  const done: Destination[] = commands.map((c) => ({ kind: "command", key: `command:${c.key}`, command: c, title: c.title, machine: "", words: `${c.title} ${c.also ?? ""}` }));
  return [...open, ...settled, ...done, ...shells, ...(flow ? cardsOf(flow) : [])];
}

function matches(d: Destination, word: string): boolean {
  const digits = NUMBER.exec(word)?.[1];
  if (d.kind === "card" && digits !== undefined) return d.numbers.includes(digits);
  return d.words.toLowerCase().includes(word);
}

export function search(all: Destination[], query: string): Destination[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return all.filter((d) => d.kind !== "card");
  const found = all.filter((d) => words.every((word) => matches(d, word)));
  const first = words.some((word) => NUMBER.test(word)) ? ["card", "command"] : ["command"];
  return [...first.flatMap((kind) => found.filter((d) => d.kind === kind)), ...found.filter((d) => !first.includes(d.kind))];
}

export function newWorkspace(query: string): Destination[] {
  const name = query.trim().replace(/\s+/g, " ");
  return name ? [{ kind: "workspace", key: "new-workspace", name, title: `New task “${name}”`, machine: "", words: "" }] : [];
}
