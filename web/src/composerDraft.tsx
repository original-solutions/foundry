import { createContext, useContext, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";

export interface Draft {
  task: string;
  name: string;
  base: string;
  model: string;
  projectId?: string;
  machine?: string;
}

const fresh = (): Draft => ({ task: "", name: "", base: "", model: "opus" });

const defaults: Draft = Object.freeze(fresh());

export interface ComposerDrafts {
  subscribe(listener: () => void): () => void;
  read(id: string): Draft;
  change(id: string, part: Partial<Draft>): void;
  open(id: string, initial: Partial<Draft>, keep: boolean): void;
  opened(id: string, initial: Partial<Draft>, keep: boolean): Draft;
  pickProject(projectId: string): void;
  clear(id: string): void;
  forgetSent(id: string, sent: Draft): void;
}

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

export function ComposerDraftsProvider({ children }: { children: ReactNode }) {
  const [store] = useState(createComposerDrafts);
  return <ComposerDraftsContext.Provider value={store}>{children}</ComposerDraftsContext.Provider>;
}

export function useComposerDrafts(): ComposerDrafts {
  const store = useContext(ComposerDraftsContext);
  if (!store) throw new Error("useComposerDrafts needs a ComposerDraftsProvider above it");
  return store;
}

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
