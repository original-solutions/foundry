import { useSyncExternalStore } from "react";
import type { AnswerKind } from "../generated/wire";

export const OTHER = "other";

export type Pick = { at: number | typeof OTHER; kind?: AnswerKind; text: string };
export type Picks = Readonly<Record<string, Pick>>;

const NONE: Picks = {};
const drafts = new Map<string, Picks>();
const listeners = new Set<() => void>();

const tell = () => listeners.forEach((listener) => listener());

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

export const usePicks = (run: string): Picks => useSyncExternalStore(subscribe, () => drafts.get(run) ?? NONE);

export function pickAnswer(run: string, question: string, pick: Pick) {
  drafts.set(run, { ...drafts.get(run), [question]: pick });
  tell();
}

export function forgetPicks(run?: string) {
  if (run === undefined) drafts.clear();
  else drafts.delete(run);
  tell();
}
