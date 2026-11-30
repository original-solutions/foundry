import { useState, useSyncExternalStore } from "react";

export interface Draft {
  task: string;
  name: string;
  base: string;
  model: string;
  projectId: string;
  machine: string;
}

let added = "";

const fresh = (): Draft => ({ task: "", name: "", base: "", model: "opus", projectId: "", machine: "" });

const drafts = new Map<string, Draft>();
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((l) => l());
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

function read(id: string): Draft {
  let draft = drafts.get(id);
  if (!draft) {
    draft = fresh();
    drafts.set(id, draft);
  }
  return draft;
}

export function useComposerDraft(id: string, initial: Partial<Draft> = {}, keep = true): [Draft, (change: Partial<Draft>) => void] {
  useState(() => {
    const given = Object.fromEntries(Object.entries(initial).filter(([, value]) => value !== undefined));
    const some = Object.fromEntries(Object.entries(given).filter(([, value]) => value !== ""));
    if (keep && added !== "") {
      if (!drafts.has(id)) drafts.set(id, { ...fresh(), projectId: added });
      added = "";
    }
    if (!keep) drafts.set(id, { ...fresh(), ...given });
    else if (Object.keys(some).length > 0) drafts.set(id, { ...read(id), ...some });
    return null;
  });
  const draft = useSyncExternalStore(subscribe, () => read(id));
  const change = (part: Partial<Draft>) => {
    drafts.set(id, { ...read(id), ...part });
    notify();
  };
  return [draft, change];
}

export function setComposerProject(projectId: string): void {
  added = projectId;
  for (const [id, draft] of drafts) drafts.set(id, { ...draft, projectId });
  notify();
}

export function clearComposerDraft(id: string): void {
  drafts.delete(id);
  notify();
}

export function forgetSentDraft(id: string, sent: Draft): void {
  if (drafts.get(id) === sent) clearComposerDraft(id);
}

export function resetComposerDrafts(): void {
  drafts.clear();
  added = "";
  notify();
}
