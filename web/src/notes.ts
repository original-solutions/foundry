import type { DiffLine } from "./changes";
import { sessionLabelIn, type FactoryRun, type SessionView } from "./fleet";
import { sessionGlyph, type Glyph } from "./labels";

export interface Anchor {
  side: "new" | "old";
  line: number;
  code: string;
}

export interface Note extends Anchor {
  id: number;
  path: string;
  body: string;
}

export function anchor(line: DiffLine): Anchor | undefined {
  if (line.kind === "removed") return { side: "old", line: line.old, code: line.text };
  if (line.kind === "added" || line.kind === "same") return { side: "new", line: line.new, code: line.text };
  return undefined;
}

export function onLine(note: Note, path: string, at: Anchor): boolean {
  return note.path === path && note.side === at.side && note.line === at.line && note.code === at.code;
}

const QUOTED = 120;

const control = (c: string) => c !== "\n" && c !== "\t" && (c < " " || c === "\x7f");
const clean = (text: string) => [...text].filter((c) => !control(c)).join("");

export function review(notes: Note[]): string {
  const items = notes.map((n, i) => {
    const where = n.side === "new" ? `${n.path}:${n.line}` : `${n.path}, removed line ${n.line}`;
    const code = clean(n.code).trim();
    const quoted = code.length > QUOTED ? `${code.slice(0, QUOTED - 1)}…` : code;
    const body = clean(n.body)
      .trim()
      .split("\n")
      .map((l) => `   ${l}`);
    return [`${i + 1}. ${clean(where)}`, `   > ${quoted}`, ...body].join("\n");
  });
  return ["Review comments on your changes. Address each one, then say what you changed.", "", items.join("\n\n")].join("\n");
}

export interface Taker {
  terminal: string;
  name: string;
  ready: boolean;
  label: string;
  glyph: Glyph;
}

const TITLE_SHOWN = 40;

export function takers(sessions: SessionView[], run?: FactoryRun): Taker[] {
  return sessions.map((s) => {
    const title = s.title && (s.title.length > TITLE_SHOWN ? `${s.title.slice(0, TITLE_SHOWN - 1)}…` : s.title);
    const name = title ? `${s.name} · ${title}` : s.name;
    return { terminal: s.terminal, name, ready: s.state === "idle", label: sessionLabelIn(s.state, run), glyph: sessionGlyph[s.state] };
  });
}
