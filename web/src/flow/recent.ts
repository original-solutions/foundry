import { useSyncExternalStore } from "react";
import type { FactoryStatus } from "../api";
import { createListeners } from "../listeners";
import { readStored, readStoredJson, store, unstore } from "../storage";
import { endedIn, followed, idOf } from "./changes";
import { type Column, COLUMNS, type FlowBoard, type FlowCard } from "./place";

export const RECENT_KEY = "foundry.flow.recent";
const KEPT = 8;

export interface RecentEntry {
  key: string;
  id: string;
  title: string;
  viewedColumn: Column;
  project?: string;
  issue?: number;
}

export type RecentEnd = "merged" | "closed" | "gone";

export type Recent = { entry: RecentEntry; card: FlowCard; movedFrom?: Column } | { entry: RecentEntry; ended: RecentEnd };

export const STAGE_DOT: Record<Column, string> = {
  need: "bg-(--flow-accent)",
  next: "bg-(--flow-muted)",
  building: "bg-(--flow-accent)",
  gate: "bg-(--flow-warn)",
  merge: "bg-(--flow-ok)",
};

const NONE: RecentEntry[] = [];

function entryOf(value: unknown): RecentEntry[] {
  if (typeof value !== "object" || value === null) return [];
  const { key, id, title, viewedColumn, project, issue } = value as Record<string, unknown>;
  const column = COLUMNS.find((each) => each === viewedColumn);
  if (typeof key !== "string" || typeof id !== "string" || typeof title !== "string" || column === undefined) return [];
  if (project !== undefined && typeof project !== "string") return [];
  if (issue !== undefined && typeof issue !== "number") return [];
  return [{ key, id, title, viewedColumn: column, ...(project !== undefined && { project }), ...(issue !== undefined && { issue }) }];
}

const once = (entries: RecentEntry[]) => entries.filter((entry, at) => entries.findIndex((other) => other.id === entry.id) === at).slice(0, KEPT);

let unkept: RecentEntry[] | undefined;
let cached: { text: string | null; entries: RecentEntry[] } | undefined;
const { subscribe: listen, tell, any } = createListeners();

function current(): RecentEntry[] {
  if (unkept) return unkept;
  const text = readStored(RECENT_KEY);
  if (cached?.text !== text) {
    const value = readStoredJson(RECENT_KEY);
    cached = { text, entries: Array.isArray(value) ? once(value.flatMap(entryOf)) : NONE };
  }
  return cached.entries;
}

function elsewhere(event: StorageEvent) {
  if (event.key !== null && event.key !== RECENT_KEY) return;
  unkept = undefined;
  tell();
}

function subscribe(listener: () => void) {
  if (!any()) window.addEventListener("storage", elsewhere);
  const stop = listen(listener);
  return () => {
    stop();
    if (!any()) window.removeEventListener("storage", elsewhere);
  };
}

function keep(entries: RecentEntry[]) {
  if (JSON.stringify(entries) === JSON.stringify(current())) return;
  if (entries.length > 0) unkept = store(RECENT_KEY, JSON.stringify(entries)) ? undefined : entries;
  else {
    unstore(RECENT_KEY);
    unkept = undefined;
  }
  tell();
}

export function recordViewed(card: FlowCard, title: string) {
  const entry: RecentEntry = {
    key: card.key,
    id: idOf(card),
    title,
    viewedColumn: card.column,
    ...(card.project !== undefined && { project: card.project }),
    ...(card.issue !== undefined && { issue: card.issue }),
  };
  keep(once([entry, ...current()]));
}

export function promoteRecent(id: string) {
  const entry = current().find((each) => each.id === id);
  if (entry) keep(once([entry, ...current()]));
}

export function dismissRecent(id: string) {
  keep(current().filter((entry) => entry.id !== id));
}

export function clearRecent() {
  keep(NONE);
}

export const useRecent = (): RecentEntry[] => useSyncExternalStore(subscribe, current);

export function findCardForTerminal(board: FlowBoard, terminalId: string | undefined, workspaceId: string | undefined): FlowCard | undefined {
  const cards = COLUMNS.flatMap((column) => board.columns[column]);
  const shadows = (card: FlowCard) => card.shadows ?? [];
  const sessions = (card: FlowCard) => [...card.terminals, ...shadows(card).flatMap((shadow) => shadow.seats)];
  const inWorkspace = (card: FlowCard) =>
    card.workspaces.some((at) => at.workspace.id === workspaceId) || shadows(card).some((shadow) => shadow.workspace === workspaceId) || card.terminals.some((at) => at.workspace === workspaceId);
  return (
    (terminalId === undefined ? undefined : cards.find((card) => sessions(card).some((at) => at.terminal === terminalId))) ?? (workspaceId === undefined ? undefined : cards.find(inWorkspace))
  );
}

export function resolveRecent(entries: RecentEntry[], board: FlowBoard, statuses: Record<string, FactoryStatus> | undefined): Recent[] {
  const ended = endedIn(statuses);
  return entries.map((entry) => {
    const card = followed(board, entry.key, entry.id);
    if (card === undefined) return { entry, ended: ended[entry.id] ?? "gone" };
    return { entry, card, ...(card.column !== entry.viewedColumn && { movedFrom: entry.viewedColumn }) };
  });
}
