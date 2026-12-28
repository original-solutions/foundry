import { useContext, useEffect, useSyncExternalStore } from "react";
import { FleetViewContext } from "../FleetView";
import { readStored, readStoredJson, store, unstore } from "../storage";
import { COLUMNS, type Column, type FlowBoard, type FlowCard } from "./place";
import { createListeners } from "../listeners";

export interface FlowFilter {
  project?: string;
  machine?: string;
}

export const FILTER_KEY = "foundry.flow.filter";

const NONE: FlowFilter = {};

export const filterOn = (filter: FlowFilter): boolean => filter.project !== undefined || filter.machine !== undefined;

function runMachine(card: FlowCard): string[] {
  const run = card.run;
  if (run === undefined) return [];
  if (run.held === undefined) return run.item.host ? [] : [run.item.machine];
  return run.item.machine ? [run.item.machine] : [];
}

function machinesOf(card: FlowCard): string[] {
  return [
    ...runMachine(card),
    ...card.workspaces.flatMap((entry) => (entry.machine ? [entry.machine.id] : [])),
    ...card.terminals.flatMap((entry) => (entry.machine ? [entry.machine.id] : [])),
    ...(card.shadows ?? []).flatMap((shadow) => shadow.seats.flatMap((seat) => (seat.machine ? [seat.machine.id] : []))),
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
  return { columns, offBoard: board.offBoard, ...(board.dismissed && { dismissed: board.dismissed.filter((card) => matches(card, filter)) }) };
}

function only(filter: FlowFilter): FlowFilter {
  const kept: FlowFilter = {};
  if (filter.project !== undefined) kept.project = filter.project;
  if (filter.machine !== undefined) kept.machine = filter.machine;
  return filterOn(kept) ? kept : NONE;
}

function parse(value: unknown): FlowFilter {
  if (typeof value !== "object" || value === null) return NONE;
  const { project, machine } = value as Record<string, unknown>;
  return only({ project: typeof project === "string" ? project : undefined, machine: typeof machine === "string" ? machine : undefined });
}

let unkept: FlowFilter | undefined;
let cached: { text: string | null; filter: FlowFilter } | undefined;
const { subscribe, tell } = createListeners();

function current(): FlowFilter {
  if (unkept) return unkept;
  const text = readStored(FILTER_KEY);
  if (cached?.text !== text) cached = { text, filter: parse(readStoredJson(FILTER_KEY)) };
  return cached.filter;
}

export function setFlowFilter(filter: FlowFilter) {
  const kept = only(filter);
  if (filterOn(kept)) unkept = store(FILTER_KEY, JSON.stringify(kept)) ? undefined : kept;
  else {
    unstore(FILTER_KEY);
    unkept = undefined;
  }
  tell();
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
