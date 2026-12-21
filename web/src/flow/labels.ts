import { useSyncExternalStore } from "react";
import { type FactoryStatus, type FactoryWaiting, setIssueLabels } from "../api";

export type LabelChange = { priority?: "high" | "normal"; postponed?: boolean };

export type LabelAsk = { project: string; issue: number; change: LabelChange };

type Held = LabelAsk & { id: number; timer: ReturnType<typeof setTimeout> };

export type Labels = { asks: readonly LabelAsk[]; alert: string | undefined };

const HOLD_MS = 60_000;

let held: Held[] = [];
let snapshot: Labels = { asks: [], alert: undefined };
let made = 0;
const listeners = new Set<() => void>();

function publish(alert: string | undefined) {
  snapshot = { asks: held.map(({ project, issue, change }) => ({ project, issue, change })), alert };
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useLabels(): Labels {
  return useSyncExternalStore(subscribe, () => snapshot);
}

function drop(ids: Set<number>) {
  const gone = held.filter((ask) => ids.has(ask.id));
  if (gone.length === 0) return false;
  for (const ask of gone) clearTimeout(ask.timer);
  held = held.filter((ask) => !ids.has(ask.id));
  return true;
}

function without(ask: Held, change: LabelChange): Held | undefined {
  const rest: LabelChange = { ...ask.change };
  if (change.priority !== undefined) delete rest.priority;
  if (change.postponed !== undefined) delete rest.postponed;
  if (rest.priority === undefined && rest.postponed === undefined) {
    clearTimeout(ask.timer);
    return undefined;
  }
  return { ...ask, change: rest };
}

function hold(ask: LabelAsk): number {
  const id = ++made;
  held = held.flatMap((other) => (other.project === ask.project && other.issue === ask.issue ? (without(other, ask.change) ?? []) : [other]));
  const timer = setTimeout(() => {
    if (drop(new Set([id]))) publish(snapshot.alert);
  }, HOLD_MS);
  held.push({ ...ask, id, timer });
  return id;
}

const reasonOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

export async function changeLabels(asks: LabelAsk[], summed = false): Promise<void> {
  const ids = asks.map(hold);
  publish(undefined);
  const answers = await Promise.allSettled(asks.map((ask) => setIssueLabels(ask.project, ask.issue, ask.change)));
  const refused = answers.flatMap((answer, at) => (answer.status === "rejected" ? [{ id: ids[at], reason: reasonOf(answer.reason) }] : []));
  if (refused.length === 0) return;
  drop(new Set(refused.map((one) => one.id)));
  const first = refused[0].reason;
  publish(summed ? `${refused.length} of ${asks.length} were refused: ${first}` : first);
}

const priorityOf = (entry: FactoryWaiting): "high" | "normal" => (entry.high_priority === true ? "high" : "normal");

function shows(entry: FactoryWaiting, change: LabelChange): boolean {
  return (change.priority === undefined || priorityOf(entry) === change.priority) && (change.postponed === undefined || (entry.postponed === true) === change.postponed);
}

export function settleLabels(statuses: Record<string, FactoryStatus> | undefined) {
  const shown = new Set(
    held.flatMap((ask) => {
      const entry = statuses?.[ask.project]?.ready.find((one) => one.issue === ask.issue);
      return entry !== undefined && shows(entry, ask.change) ? [ask.id] : [];
    }),
  );
  if (drop(shown)) publish(snapshot.alert);
}

function apply(entry: FactoryWaiting, change: LabelChange): FactoryWaiting {
  return {
    ...entry,
    ...(change.priority !== undefined && { high_priority: change.priority === "high" }),
    ...(change.postponed !== undefined && { postponed: change.postponed }),
  };
}

export function labelled(statuses: Record<string, FactoryStatus> | undefined, asks: readonly LabelAsk[]): Record<string, FactoryStatus> | undefined {
  if (statuses === undefined || asks.length === 0) return statuses;
  const out = { ...statuses };
  for (const project of new Set(asks.map((ask) => ask.project))) {
    const status = statuses[project];
    if (status === undefined) continue;
    const mine = asks.filter((ask) => ask.project === project);
    const ready = status.ready.map((entry) => mine.filter((ask) => ask.issue === entry.issue).reduce((now, ask) => apply(now, ask.change), entry));
    ready.sort((a, b) => Number(a.high_priority !== true) - Number(b.high_priority !== true) || a.issue - b.issue);
    out[project] = { ...status, ready };
  }
  return out;
}

export function forgetLabels() {
  drop(new Set(held.map((ask) => ask.id)));
  publish(undefined);
}
