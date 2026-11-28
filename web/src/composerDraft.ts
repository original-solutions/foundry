import { useEffect, useState, useSyncExternalStore } from "react";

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

const fresh = (): Draft => ({ task: "", name: "", base: "main", model: "opus", projectId: "", machine: "" });

/** The drafts kept, by the task box's id. A draft is replaced, never changed, so a snapshot is stable until it changes. */
const drafts = new Map<string, Draft>();
/** The boxes that left through a link to Settings → Projects and have not been mounted since. */
const left = new Set<string>();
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
 * is opened with, applied once when the box mounts. With `keep` `"always"` each part of it that
 * is not empty goes over what was kept. With `"leave"` the draft is kept only when the box left
 * through a link to Settings (`leaveComposer`), with the non-empty parts of `initial` over it;
 * any other opening starts from the defaults with all of `initial`, empty parts too.
 */
export function useComposerDraft(id: string, initial: Partial<Draft> = {}, keep: "always" | "leave" = "always"): [Draft, (change: Partial<Draft>) => void] {
  useState(() => {
    const given = Object.fromEntries(Object.entries(initial).filter(([, value]) => value !== undefined));
    const fromScratch = keep === "leave" && !left.has(id);
    const some = Object.fromEntries(Object.entries(given).filter(([, value]) => value !== ""));
    // Written during the first render, so that render shows it. Safe to run twice (StrictMode): it
    // touches only this id's entry and gives the same draft each time, since the leave mark is
    // cleared in an effect, not here.
    if (fromScratch) drafts.set(id, { ...fresh(), ...given });
    else if (Object.keys(some).length > 0) drafts.set(id, { ...read(id), ...some });
    return null;
  });
  useEffect(() => {
    left.delete(id);
  }, [id]);
  const draft = useSyncExternalStore(subscribe, () => read(id));
  const change = (part: Partial<Draft>) => {
    drafts.set(id, { ...read(id), ...part });
    notify();
  };
  return [draft, change];
}

/** Notes that box `id` is being left through a link to Settings → Projects, so a box that keeps its draft only across a leave keeps it. */
export function leaveComposer(id: string): void {
  left.add(id);
}

/** Picks `projectId` in every draft kept, so a project just added is the one chosen when its box is back. */
export function setComposerProject(projectId: string): void {
  for (const [id, draft] of drafts) drafts.set(id, { ...draft, projectId });
  notify();
}

/** Forgets the draft of box `id`, as a task starting does. */
export function clearComposerDraft(id: string): void {
  drafts.delete(id);
  notify();
}

/** Forgets every draft; for tests, so none leaks into the next. */
export function resetComposerDrafts(): void {
  drafts.clear();
  left.clear();
  notify();
}
