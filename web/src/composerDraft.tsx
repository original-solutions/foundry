import { createContext, useContext, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";

/** What the task box holds while it is being written. */
export interface Draft {
  task: string;
  name: string;
  base: string;
  model: string;
  /** The project picked; absent until one is, which the box reads as the first. */
  projectId?: string;
  /** The machine picked: absent for this machine, `"choose"`, or a machine's id. */
  machine?: string;
}

const fresh = (): Draft => ({ task: "", name: "", base: "", model: "opus" });

/** What a box with no draft kept reads: one shared, frozen draft, never stored. */
const defaults: Draft = Object.freeze(fresh());

/**
 * The drafts kept, by the task box's id, and the project just added that the next box with no
 * draft starts on. A draft is replaced, never changed, so a snapshot is stable until it changes.
 */
export interface ComposerDrafts {
  subscribe(listener: () => void): () => void;
  /** The draft kept for `id`, or the shared defaults when there is none. */
  read(id: string): Draft;
  /** Changes part of the draft of box `id`. */
  change(id: string, part: Partial<Draft>): void;
  /**
   * Opens box `id` with `initial`. With `keep`, a box with no draft gets one, started on the
   * project a pick (`pickProject`) not yet used chose, which ends the pick; then each part of `initial` that is
   * not empty goes over what was kept. Without `keep` (a box in a dialog) the draft starts from the
   * defaults with all of `initial`, empty parts too. Opening again with the same arguments gives the same draft.
   */
  open(id: string, initial: Partial<Draft>, keep: boolean): void;
  /** The draft `open` with these arguments would give box `id` now, writing nothing. */
  opened(id: string, initial: Partial<Draft>, keep: boolean): Draft;
  /**
   * Picks `projectId` in every draft kept, so a project just added is the one chosen when its box
   * is back, and in the next box opened with no draft yet (a page loaded on Settings → Projects).
   */
  pickProject(projectId: string): void;
  /** Forgets the draft of box `id`, as a task starting does. */
  clear(id: string): void;
  /** Forgets the draft of box `id` if it is still `sent`, the draft a start was sent from, unchanged since. */
  forgetSent(id: string, sent: Draft): void;
}

/** A store with no drafts. */
export function createComposerDrafts(): ComposerDrafts {
  const drafts = new Map<string, Draft>();
  const listeners = new Set<() => void>();
  let added: string | undefined;
  const notify = () => listeners.forEach((l) => l());
  const read = (id: string) => drafts.get(id) ?? defaults;
  const store: ComposerDrafts = {
    subscribe(listener) {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    read,
    change(id, part) {
      drafts.set(id, { ...read(id), ...part });
      notify();
    },
    open(id, initial, keep) {
      drafts.set(id, store.opened(id, initial, keep));
      if (keep) added = undefined;
      notify();
    },
    opened(id, initial, keep) {
      const given = Object.fromEntries(Object.entries(initial).filter(([, value]) => value !== undefined));
      if (!keep) return { ...fresh(), ...given };
      const some = Object.fromEntries(Object.entries(given).filter(([, value]) => value !== ""));
      const kept = drafts.get(id) ?? (added === undefined ? fresh() : { ...fresh(), projectId: added });
      return Object.keys(some).length > 0 ? { ...kept, ...some } : kept;
    },
    pickProject(projectId) {
      added = projectId;
      for (const [id, draft] of drafts) drafts.set(id, { ...draft, projectId });
      notify();
    },
    clear(id) {
      drafts.delete(id);
      notify();
    },
    forgetSent(id, sent) {
      if (drafts.get(id) === sent) store.clear(id);
    },
  };
  return store;
}

export const ComposerDraftsContext = createContext<ComposerDrafts | undefined>(undefined);

/** Gives everything under it one store of task box drafts, made when it mounts. */
export function ComposerDraftsProvider({ children }: { children: ReactNode }) {
  const [store] = useState(createComposerDrafts);
  return <ComposerDraftsContext.Provider value={store}>{children}</ComposerDraftsContext.Provider>;
}

/** The store of task box drafts of the nearest `ComposerDraftsProvider`. */
export function useComposerDrafts(): ComposerDrafts {
  const store = useContext(ComposerDraftsContext);
  if (!store) throw new Error("useComposerDrafts needs a ComposerDraftsProvider above it");
  return store;
}

/**
 * The task box `id`'s draft and a way to change part of it. It is kept outside the box, so it
 * survives the box leaving the screen (a trip to Settings and back). `initial` is what the box
 * is opened with, applied once when the box mounts: with `keep` each part of it that is not empty
 * goes over what was kept; without it (a box in a dialog) the draft starts from the defaults with
 * all of `initial`, empty parts too, so each opening starts from what it is given. The store
 * takes the opened draft once the box has mounted; renders before that show it from `opened`.
 */
export function useComposerDraft(id: string, initial: Partial<Draft> = {}, keep = true): [Draft, (change: Partial<Draft>) => void] {
  const store = useComposerDrafts();
  const [opening] = useState(() => ({ initial, keep, draft: store.opened(id, initial, keep) }));
  const mounted = useRef(false);
  useLayoutEffect(() => {
    store.open(id, opening.initial, opening.keep);
    mounted.current = true;
  }, [store, id, opening]);
  const draft = useSyncExternalStore(store.subscribe, () => (mounted.current ? store.read(id) : opening.draft));
  return [draft, (part) => store.change(id, part)];
}
