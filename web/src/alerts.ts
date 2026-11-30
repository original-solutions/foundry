import type { SessionState } from "./api";
import { byUrgency, needsYouIn, rows, tendedByFactory, type MachineView } from "./fleet";
import { needsYou, sessionGlyph, type Glyph } from "./labels";
import { needing } from "./needing";
import { shapes } from "./StateGlyph";

export interface Alert {
  terminal: string;
  tag: string;
  glyph: Glyph;
  title: string;
  body: string;
}

export type Seen = Map<string, { state: SessionState; tended: boolean }>;

const says: Partial<Record<SessionState, string>> = {
  waiting_for_you: "is waiting for you",
  stuck: "is stuck: no output for 10 minutes",
  failed: "failed",
};

export function alertsFor(before: Seen | undefined, machines: MachineView[]): { alerts: Alert[]; seen: Seen } {
  const seen: Seen = new Map();
  const alerts: Alert[] = [];
  for (const workspace of machines.flatMap((m) => m.workspaces)) {
    const tended = tendedByFactory(workspace.factory);
    for (const s of workspace.sessions) {
      const was = before?.get(s.id);
      const unmarked = was?.tended === true && was.state === s.state && workspace.statusUnknown === true;
      seen.set(s.id, { state: s.state, tended: tended || unmarked });
      if (!before || unmarked) continue;
      if (was?.state === s.state && was.tended === tended) continue;
      const phrase = was?.state === "working" && s.state === "idle" ? "finished its turn" : needsYouIn(sessionGlyph[s.state], workspace.factory) ? says[s.state] : undefined;
      if (phrase) alerts.push({ terminal: s.terminal, tag: s.id, glyph: sessionGlyph[s.state], title: workspace.name, body: `${s.name} ${phrase}` });
    }
  }
  return { alerts, seen };
}

export interface Pulse {
  glyph: Glyph | undefined;
  needYou: number;
  working: number;
}

export function pulse(machines: MachineView[]): Pulse {
  const workspaces = machines.flatMap((m) => m.workspaces);
  const all = workspaces.flatMap((w) => rows(w).filter((r) => needsYouIn(r.glyph, w.factory) || !needsYou.includes(r.glyph)));
  const count = (...glyphs: Glyph[]) => all.filter((r) => glyphs.includes(r.glyph)).length;
  return { glyph: byUrgency(all)[0]?.glyph, needYou: needing(machines).length, working: count("working") };
}

export function tabTitle({ needYou, working }: Pulse): string {
  if (needYou > 0) return `(${needYou}) Foundry · ${needYou} need${needYou === 1 ? "s" : ""} you`;
  if (working > 0) return `Foundry · ${working} working`;
  return "Foundry";
}

const hex: Record<Glyph, string> = {
  starting: "#d4d4d4",
  working: "#38bdf8",
  waiting: "#fbbf24",
  ready: "#a3a3a3",
  done: "#a3a3a3",
  failed: "#f87171",
  stuck: "#fb923c",
  away: "#737373",
};

export const rippleFrames = ["....#....", ".#.#.#.#.", "#.#...#.#"];

export function favicon(glyph: Glyph | undefined, frame?: string): string {
  const shape = frame ?? (glyph ? shapes[glyph] : shapes.ready);
  const colour = glyph ? hex[glyph] : hex.away;
  const dots = [...shape]
    .map((cell, i) => `<circle cx="${7 + (i % 3) * 9}" cy="${7 + Math.floor(i / 3) * 9}" r="3.4" fill="${colour}" opacity="${cell === "#" ? 1 : 0.22}"/>`)
    .join("");
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="7" fill="#171717"/>${dots}</svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}
