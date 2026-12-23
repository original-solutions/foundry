import { useSyncExternalStore } from "react";
import type { Column } from "./place";

export const PHONE_ORDER: Column[] = ["need", "merge", "next", "building", "gate"];

const OPENS_ON: Column[] = ["merge", "need", "building"];

let looking: Column | undefined;
let aim: Column | undefined;
let places: Partial<Record<Column, number>> = {};
const listeners = new Set<() => void>();

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function lookAtColumn(column: Column) {
  if (looking === column) return;
  looking = column;
  for (const listener of listeners) listener();
}

export function settleColumn(column: Column) {
  if (looking === undefined) lookAtColumn(column);
}

export function forgetColumn() {
  looking = undefined;
  aim = undefined;
  places = {};
  for (const listener of listeners) listener();
}

export const aimedAt = () => aim;

export function aimAt(column: Column | undefined) {
  aim = column;
}

export const placeIn = (column: Column) => places[column] ?? 0;

export function keepPlace(column: Column, top: number) {
  places[column] = top;
}

export const opening = (shown: Column[]): Column | undefined => OPENS_ON.find((id) => shown.includes(id)) ?? shown[0];

export function nearest(column: Column, shown: Column[]): Column | undefined {
  const at = PHONE_ORDER.indexOf(column);
  const away = (id: Column) => Math.abs(PHONE_ORDER.indexOf(id) - at);
  return PHONE_ORDER.filter((id) => shown.includes(id)).sort((a, b) => away(a) - away(b))[0];
}

export const inView = (shown: Column[]): Column | undefined => (looking === undefined ? opening(shown) : nearest(looking, shown));

export function useColumnInView(shown: Column[]): { current: Column | undefined; settled: boolean } {
  const at = useSyncExternalStore(subscribe, () => looking);
  return { current: inView(shown), settled: at !== undefined };
}
