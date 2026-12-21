import { useSyncExternalStore } from "react";
import { type FactoryStatus, type FactoryWaiting, setIssueLabels } from "../api";

export type LabelChange = { priority?: "high" | "normal"; postponed?: boolean };

export type LabelAsk = { project: string; issue: number; change: LabelChange };

type Held = LabelAsk & { id: number; answered: boolean; timer?: ReturnType<typeof setTimeout> };

export type Labels = { asks: readonly LabelAsk[]; alert: string | undefined };

const HOLD_MS = 60_000;
const SEND_MS = 20_000;
const LATE = "No answer in 20 s; the label may still change";
const LOCK_MS = 5 * 60_000;

let held: Held[] = [];
let snapshot: Labels = { asks: [], alert: undefined };
let made = 0;
let queues = new Map<string, Promise<void>>();
let stalled = new Set<string>();
let unsure = new Map<string, { ask: LabelAsk; timer: ReturnType<typeof setTimeout>; differed: boolean }>();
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
  held.push({ ...ask, id, answered: false });
  return id;
}

function answered(id: number) {
  const ask = held.find((one) => one.id === id);
  if (ask === undefined) return;
  ask.answered = true;
  ask.timer = setTimeout(() => {
    if (drop(new Set([id]))) publish(snapshot.alert);
  }, HOLD_MS);
}

function lock(key: string, ask: LabelAsk, madeAt: number) {
  const marks = unsure;
  const timer = setTimeout(() => {
    if (marks.get(key)?.timer === timer) marks.delete(key);
  }, Math.max(0, madeAt + LOCK_MS - Date.now()));
  clearTimeout(marks.get(key)?.timer);
  marks.set(key, { ask, timer, differed: false });
}

function send(ask: LabelAsk): Promise<void> {
  const key = `${ask.project}#${ask.issue}`;
  const busy = () => new Error(`#${ask.issue} still has an earlier change with no answer; try again once it lands`);
  if (stalled.has(key)) return Promise.reject(busy());
  const madeAt = Date.now();
  const before = queues.get(key);
  const marks = stalled;
  let ran = false;
  let give: (error: Error) => void = () => undefined;
  const late = new Promise<never>((_resolve, reject) => (give = reject));
  const timer = setTimeout(() => {
    ran = true;
    marks.add(key);
    give(new Error(LATE));
  }, SEND_MS);
  const go = () => {
    if (ran) return late;
    if (unsure.has(key)) return Promise.reject(busy());
    return setIssueLabels(ask.project, ask.issue, ask.change);
  };
  const request = before === undefined ? go() : before.then(go);
  const tail = request.catch((error: unknown) => {
    if (error instanceof TypeError) lock(key, ask, madeAt);
  });
  const line = queues;
  line.set(key, tail);
  void tail.then(() => {
    clearTimeout(timer);
    marks.delete(key);
    if (line.get(key) === tail) line.delete(key);
  });
  late.catch(() => undefined);
  return Promise.race([request, late]);
}

const reasonOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

export async function changeLabels(asks: LabelAsk[], summed = false): Promise<void> {
  const ids = asks.map(hold);
  publish(undefined);
  const answers = await Promise.allSettled(asks.map((ask, at) => send(ask).then(() => answered(ids[at]))));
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
  for (const [key, mark] of unsure) {
    const entry = statuses?.[mark.ask.project]?.ready.find((one) => one.issue === mark.ask.issue);
    if (entry === undefined) continue;
    if (!shows(entry, mark.ask.change)) {
      mark.differed = true;
      continue;
    }
    if (!mark.differed) continue;
    clearTimeout(mark.timer);
    unsure.delete(key);
  }
  const shown = held.filter((ask) => {
    const entry = statuses?.[ask.project]?.ready.find((one) => one.issue === ask.issue);
    return ask.answered && entry !== undefined && shows(entry, ask.change);
  });
  if (shown.length === 0) return;
  const later = (ask: Held) => shown.filter((one) => one.project === ask.project && one.issue === ask.issue && one.id > ask.id);
  drop(new Set(shown.map((ask) => ask.id)));
  held = held.flatMap((ask) => later(ask).reduce<Held[]>((now, one) => now.flatMap((kept) => without(kept, one.change) ?? []), [ask]));
  publish(snapshot.alert);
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
  queues = new Map();
  stalled = new Set();
  for (const { timer } of unsure.values()) clearTimeout(timer);
  unsure = new Map();
  publish(undefined);
}
