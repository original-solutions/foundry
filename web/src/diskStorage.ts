import type { AnyRecord } from "./api";
import { shortId } from "./fleet";
import type { CleanupRow, CleanupsAnswer, Measured, StorageAnswer, StoredWorkspace } from "./generated/rest";
import { STORAGE_SINCE } from "./generated/limits";
import { plural } from "./labels";
import { heardAgo } from "./samples";
import { carriedPost } from "./usage";

export const STORAGE_EVERY = 600_000;
export const PAGE_EVERY = 30_000;
export const LOG_PAGE = 100;
export const NOT_MEASURED = "Not measured yet";
export const NOT_KNOWN = "not known";

export const storageKey = (machine: string) => ["storage", machine];
export const cleanupsKey = (machine: string) => ["cleanups", machine];

const machinePath = (machine: string, what: string) => `/api/machines/${encodeURIComponent(machine)}/${what}`;

export async function fetchStorage(machine: string, signal?: AbortSignal): Promise<StorageAnswer> {
  return (await carriedPost(machinePath(machine, "storage"), {}, signal)) as unknown as StorageAnswer;
}

async function fetchCleanups(machine: string, before?: number, signal?: AbortSignal): Promise<CleanupsAnswer> {
  return (await carriedPost(machinePath(machine, "cleanups"), before === undefined ? {} : { before }, signal)) as unknown as CleanupsAnswer;
}

export const fetchOlder = async (machine: string, before: number): Promise<CleanupRow[]> => (await fetchCleanups(machine, before)).rows;

export const olderStorage = (machine: string, protocols: Record<string, number> | undefined): boolean => {
  const speaks = protocols?.[machine];
  return speaks !== undefined && speaks < STORAGE_SINCE;
};

export function diskSize(bytes: number): string {
  if (bytes === 0) return "0 GB";
  if (bytes < 999.5e6) return `${Math.max(1, Math.round(bytes / 1e6))} MB`;
  return `${(bytes / 1e9).toFixed(1)} GB`;
}

export const measuredAgo = (at: number, now: number): string => `Measured ${heardAgo(at * 1000, now)}`;

export interface DiskPart {
  name: string;
  bytes: number | null;
  fill: string;
}

export const diskParts = (m: Measured): DiskPart[] => [
  { name: "Worktrees", bytes: m.worktrees, fill: "bg-[#0084d1]" },
  { name: "Build files", bytes: m.build_files, fill: "bg-[#e17100]" },
  { name: "Project clones", bytes: m.clones, fill: "bg-[#8e51ff]" },
  { name: "Foundry", bytes: m.foundry, fill: "bg-[#009966]" },
  { name: "Other", bytes: m.other, fill: "bg-neutral-500" },
  { name: "Free", bytes: m.free, fill: "bg-neutral-800" },
];

export const workspaceTotal = (w: StoredWorkspace): number | null => (w.worktree === null && w.build_files === null ? null : (w.worktree ?? 0) + (w.build_files ?? 0));

export const bySize = (list: StoredWorkspace[]): StoredWorkspace[] => [...list].sort((a, b) => (workspaceTotal(b) ?? -1) - (workspaceTotal(a) ?? -1));

export function newestTerminal(records: AnyRecord[], workspace: string): string | undefined {
  let newest: { id: string; running: boolean; version: number } | undefined;
  for (const r of records) {
    if (r.kind !== "terminal" || r.deleted || r.body.workspace !== workspace) continue;
    const running = r.body.state === "running";
    if (!newest || (running === newest.running ? r.version > newest.version : running)) newest = { id: r.body.id, running, version: r.version };
  }
  return newest?.id;
}

export function cleanupTime(at: number, now: number): string {
  const then = new Date(at * 1000);
  const today = new Date(now);
  const time: Intl.DateTimeFormatOptions = { hour: "2-digit", minute: "2-digit", hourCycle: "h23" };
  if (then.toDateString() === today.toDateString()) return then.toLocaleTimeString("en-GB", time);
  const year = then.getFullYear() === today.getFullYear() ? undefined : "numeric";
  return then.toLocaleString("en-GB", { weekday: "short", day: "numeric", month: "short", year, ...time });
}

const KINDS: Record<string, string> = { worktree: "worktree", build_files: "build files" };

function outcome(row: CleanupRow): string[] {
  if (row.state === "waiting") return ["deleting"];
  if (row.state === "failed") {
    const why = row.error ? `: ${row.error.charAt(0).toUpperCase()}${row.error.slice(1)}` : "";
    return [`failed ${plural(row.tries, "time")}${why}`, "trying again"];
  }
  return [row.bytes === null ? "size not known" : `freed about ${diskSize(row.bytes)}`];
}

export function cleanupLine(row: CleanupRow, projectName: (id: string) => string, now: number): string {
  const name = row.name ?? (row.workspace === null ? null : shortId(row.workspace));
  const subject = [row.project === null ? null : projectName(row.project), name].filter((part) => part !== null).join(" / ");
  return [cleanupTime(row.at, now), subject, KINDS[row.kind], row.reason, ...outcome(row)].filter(Boolean).join(" · ");
}

export interface CleanupLog {
  open: CleanupRow[];
  done: CleanupRow[];
  freed: number;
  more: boolean;
  oldest: number;
}

export const emptyLog: CleanupLog = { open: [], done: [], freed: 0, more: false, oldest: Infinity };

const lowest = (rows: CleanupRow[]) => rows.reduce((low, r) => Math.min(low, r.id), Infinity);
const highest = (rows: CleanupRow[]) => rows.reduce((high, r) => Math.max(high, r.id), -Infinity);
const newestFirst = (rows: CleanupRow[]) => [...rows].sort((a, b) => b.id - a.id);

export function logRows(log: CleanupLog): CleanupRow[] {
  const done = new Set(log.done.map((r) => r.id));
  return [...newestFirst(log.open.filter((r) => !done.has(r.id))), ...newestFirst(log.done)];
}

const merged = (held: CleanupRow[], rows: CleanupRow[]) => [...new Map([...held, ...rows].map((r) => [r.id, r])).values()];

export function absorb(log: CleanupLog, rows: CleanupRow[]): CleanupLog {
  const more = rows.length < LOG_PAGE ? false : lowest(rows) < log.oldest || log.more;
  return { ...log, done: merged(log.done, rows), more, oldest: Math.min(log.oldest, lowest(rows)) };
}

export async function readLog(machine: string, held: () => CleanupLog | undefined, signal?: AbortSignal): Promise<CleanupLog> {
  const before = held() ?? emptyLog;
  const answer = await fetchCleanups(machine, undefined, signal);
  const open = answer.rows.filter((r) => r.state !== "done");
  const first = answer.rows.filter((r) => r.state === "done");
  const pages = [first];
  const known = highest(before.done);
  let last = first;
  while (before.done.length > 0 && last.length >= LOG_PAGE && lowest(last) > known) {
    last = (await fetchCleanups(machine, lowest(last), signal)).rows;
    pages.push(last);
  }
  const ended: CleanupRow[] = [];
  for (const { id } of before.open) {
    const seen = [open, ended, ...pages].some((rows) => rows.some((r) => r.id === id));
    if (seen || first.length < LOG_PAGE) continue;
    const { rows } = await fetchCleanups(machine, id + 1, signal);
    ended.push(...rows.filter((r) => before.open.some((was) => was.id === r.id)));
  }
  const log = pages.reduce(absorb, held() ?? emptyLog);
  return { ...log, done: merged(log.done, ended), open, freed: answer.freed ?? 0 };
}
