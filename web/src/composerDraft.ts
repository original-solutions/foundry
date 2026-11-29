import { useState, useSyncExternalStore } from "react";

/** What the task box holds while it is being written. */
export interface Draft {
  task: string;
  name: string;
  base: string;
  model: string;
  /** The project picked; empty until one is, which the box reads as the first. */
  projectId: string;
  /** The machine picked: empty for this machine. */
  machine: string;
}

/**
 * A project just added (`setComposerProject`), for a box whose draft did not exist then: the first
 * box that keeps its draft (not New task) shown after the add starts on it when it has no draft,
 * and the pick ends there.
 */
let added = "";

const fresh = (): Draft => ({ task: "", name: "", base: "main", model: "opus", projectId: "", machine: "" });

/** The drafts kept, by the task box's id. A draft is replaced, never changed, so a snapshot is stable until it changes. */
const drafts = new Map<string, Draft>();
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((l) => l());
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

/** The draft kept for `id`, made as the defaults when there is none. */
function read(id: string): Draft {
  let draft = drafts.get(id);
  if (!draft) {
    draft = fresh();
    drafts.set(id, draft);
  }
  return draft;
}

/**
 * The task box `id`'s draft and a way to change part of it. It is kept outside the box, so it
 * survives the box leaving the screen (a trip to Settings and back). `initial` is what the box
 * is opened with, applied once when the box mounts: with `keep` each part of it that is not empty
 * goes over what was kept; without it (a box in a dialog) the draft starts from the defaults with
 * all of `initial`, empty parts too, so each opening starts from what it is given.
 */
export function useComposerDraft(id: string, initial: Partial<Draft> = {}, keep = true): [Draft, (change: Partial<Draft>) => void] {
  useState(() => {
    const given = Object.fromEntries(Object.entries(initial).filter(([, value]) => value !== undefined));
    const some = Object.fromEntries(Object.entries(given).filter(([, value]) => value !== ""));
    // Written during the first render, so that render shows it. Safe to run twice (StrictMode): it
    // touches only this id's entry and gives the same draft each time, and the pick is used once.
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

/**
 * Picks `projectId` in every draft kept, so a project just added is the one chosen when its box is
 * back, and in the next box shown if it has no draft yet (a page loaded on Settings → Projects).
 */
export function setComposerProject(projectId: string): void {
  added = projectId;
  for (const [id, draft] of drafts) drafts.set(id, { ...draft, projectId });
  notify();
}

/** Forgets the draft of box `id`, as a task starting does. */
export function clearComposerDraft(id: string): void {
  drafts.delete(id);
  notify();
}

/** Forgets the draft of box `id` if it is still `sent`, the draft a start was sent from, unchanged since. */
export function forgetSentDraft(id: string, sent: Draft): void {
  if (drafts.get(id) === sent) clearComposerDraft(id);
}

/** Forgets every draft; for tests, so none leaks into the next. */
export function resetComposerDrafts(): void {
  drafts.clear();
  added = "";
  notify();
}
