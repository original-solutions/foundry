import type { FileChange } from "./api";
import { diffLines, type DiffLine } from "./changes";
import { readStoredJson, storeJson } from "./storage";

export interface Seen {
  h: string;
  l: string[];
}

export type Viewed = Record<string, Seen>;

export type Standing = "unviewed" | "viewed" | "changed";

const LINES_KEPT = 2000;

const WORKSPACES_KEPT = 40;

const KEY = "foundry.viewed";

function hash(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return (h >>> 0).toString(36);
}

const lineHash = (line: DiffLine) => hash(`${line.kind}${line.text}`);
const changed = (line: DiffLine) => line.kind === "added" || line.kind === "removed";

function fingerprint(file: FileChange): string {
  return hash([file.status, file.from ?? "", file.patch ?? `${file.added}/${file.removed}`].join("\0"));
}

export function seen(file: FileChange): Seen {
  const lines = file.patch === null ? [] : diffLines(file.patch).filter(changed);
  return { h: fingerprint(file), l: lines.length > LINES_KEPT ? [] : lines.map(lineHash) };
}

export function standing(file: FileChange, kept: Seen | undefined): Standing {
  if (!kept) return "unviewed";
  return kept.h === fingerprint(file) ? "viewed" : "changed";
}

export function freshLines(lines: DiffLine[], kept: Seen | undefined): Set<number> {
  const fresh = new Set<number>();
  if (!kept || kept.l.length === 0) return fresh;
  const before = new Set(kept.l);
  lines.forEach((line, i) => {
    if (changed(line) && !before.has(lineHash(line))) fresh.add(i);
  });
  return fresh;
}

export function progress(files: FileChange[], viewed: Viewed) {
  let done = 0;
  let since = 0;
  for (const f of files) {
    const s = standing(f, viewed[f.path]);
    if (s === "viewed") done++;
    else if (s === "changed") since++;
  }
  return { total: files.length, viewed: done, changed: since };
}

export function nextUnviewed(files: FileChange[], viewed: Viewed, after: number): number | undefined {
  for (let step = 1; step <= files.length; step++) {
    const i = (after + step) % files.length;
    if (standing(files[i], viewed[files[i].path]) !== "viewed") return i;
  }
  return undefined;
}

function isSeen(value: unknown): value is Seen {
  if (typeof value !== "object" || value === null) return false;
  const v = value as Record<string, unknown>;
  return typeof v.h === "string" && Array.isArray(v.l) && v.l.every((l) => typeof l === "string");
}

function loadAll(): Record<string, Record<string, unknown>> {
  const kept = readStoredJson(KEY);
  return typeof kept === "object" && kept !== null && !Array.isArray(kept) ? (kept as Record<string, Record<string, unknown>>) : {};
}

export function loadViewed(workspace: string): Viewed {
  const entry = loadAll()[workspace];
  if (typeof entry !== "object" || entry === null) return {};
  return Object.fromEntries(Object.entries(entry).filter(([, s]) => isSeen(s))) as Viewed;
}

export function saveViewed(workspace: string, viewed: Viewed, files: FileChange[]) {
  const all = loadAll();
  delete all[workspace];
  const paths = new Set(files.map((f) => f.path));
  const kept = Object.fromEntries(Object.entries(viewed).filter(([path]) => paths.has(path)));
  if (Object.keys(kept).length > 0) all[workspace] = kept;
  const names = Object.keys(all);
  for (const old of names.slice(0, Math.max(0, names.length - WORKSPACES_KEPT))) delete all[old];
  storeJson(KEY, all);
}
