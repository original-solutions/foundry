import { useSyncExternalStore } from "react";
import { createListeners } from "../listeners";

export interface PeekDraft {
  answer?: string;
  picked?: string[];
  reason?: string;
  learning?: string;
  offered?: boolean;
  attempt?: { text: string; id: string };
  resuming?: boolean;
  resumeMessage?: string;
}

const NONE: PeekDraft = {};
const drafts = new Map<string, PeekDraft>();
const { subscribe, tell } = createListeners();

export const peekDraft = (key: string): PeekDraft => drafts.get(key) ?? NONE;

export const usePeekDraft = (key: string): PeekDraft => useSyncExternalStore(subscribe, () => peekDraft(key));

export function keepPeekDraft(key: string, change: PeekDraft) {
  drafts.set(key, { ...drafts.get(key), ...change });
  tell();
}

export function forgetPeekDrafts() {
  drafts.clear();
  tell();
}
