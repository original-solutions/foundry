import { useContext, useEffect, useSyncExternalStore } from "react";
import { FleetViewContext } from "../FleetView";
import { readStored, store, unstore } from "../storage";
import { COLUMNS, type Column, type FlowBoard, type FlowCard } from "./place";

export interface FlowFilter {
  project?: string;
  machine?: string;
}

export const FILTER_KEY = "foundry.flow.filter";

const NONE: FlowFilter = {};

export const filterOn = (filter: FlowFilter): boolean => filter.project !== undefined || filter.machine !== undefined;

function machinesOf(card: FlowCard): string[] {
  return [
    ...card.workspaces.flatMap((entry) => (entry.machine ? [entry.machine.id] : [])),
    ...card.terminals.flatMap((entry) => (entry.machine ? [entry.machine.id] : [])),
    ...card.items.map((item) => item.machine),
  ];
}

export function matches(card: FlowCard, filter: FlowFilter): boolean {
  if (filter.project !== undefined && card.project !== undefined && card.project !== filter.project) return false;
  if (filter.machine !== undefined && !machinesOf(card).includes(filter.machine)) return false;
  return true;
}

export function filterBoard(board: FlowBoard, filter: FlowFilter): FlowBoard {
  if (!filterOn(filter)) return board;
  const columns = Object.fromEntries(COLUMNS.map((id) => [id, board.columns[id].filter((card) => matches(card, filter))])) as Record<Column, FlowCard[]>;
  return { columns, offBoard: board.offBoard };
}

function only(filter: FlowFilter): FlowFilter {
  const kept: FlowFilter = {};
  if (filter.project !== undefined) kept.project = filter.project;
  if (filter.machine !== undefined) kept.machine = filter.machine;
  return filterOn(kept) ? kept : NONE;
}

function parse(text: string | null): FlowFilter {
  if (text === null) return NONE;
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return NONE;
  }
  if (typeof value !== "object" || value === null) return NONE;
  const { project, machine } = value as Record<string, unknown>;
  return only({ project: typeof project === "string" ? project : undefined, machine: typeof machine === "string" ? machine : undefined });
}

let unkept: FlowFilter | undefined;
let cached: { text: string | null; filter: FlowFilter } | undefined;
const listeners = new Set<() => void>();

function current(): FlowFilter {
  if (unkept) return unkept;
  const text = readStored(FILTER_KEY);
  if (cached?.text !== text) cached = { text, filter: parse(text) };
  return cached.filter;
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function setFlowFilter(filter: FlowFilter) {
  const kept = only(filter);
  if (filterOn(kept)) unkept = store(FILTER_KEY, JSON.stringify(kept)) ? undefined : kept;
  else {
    unstore(FILTER_KEY);
    unkept = undefined;
  }
  for (const listener of listeners) listener();
}

export function clearFlowFilter() {
  setFlowFilter(NONE);
}

export function toggleProject(id: string) {
  const now = current();
  setFlowFilter({ ...now, project: now.project === id ? undefined : id });
}

export function toggleMachine(id: string) {
  const now = current();
  setFlowFilter({ ...now, machine: now.machine === id ? undefined : id });
}

export function useFlowFilter(): FlowFilter {
  const stored = useSyncExternalStore(subscribe, current);
  const fleet = useContext(FleetViewContext);
  const synced = fleet?.state.synced === true;
  const projects = fleet?.state.settings.projects ?? [];
  const machines = fleet?.machines ?? [];
  const dropProject = synced && stored.project !== undefined && !projects.some((project) => project.id === stored.project);
  const dropMachine = synced && stored.machine !== undefined && !machines.some((machine) => machine.id === stored.machine);
  const stale = dropProject || dropMachine;
  const shown = stale ? only({ project: dropProject ? undefined : stored.project, machine: dropMachine ? undefined : stored.machine }) : stored;
  useEffect(() => {
    if (stale) setFlowFilter(shown);
  });
  return shown;
}
