import { sessionDefaults, type SessionProvider } from "./accounts";
import type { AnyRecord } from "./api";
import { FleetViewContext } from "./FleetView";
import { sessionEnded } from "./labels";
import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { createListeners } from "./listeners";

export interface Draft {
  task: string;
  name: string;
  base: string;
  model: string;
  effort?: string;
  provider?: SessionProvider;
  codexModel?: string;
  codexEffort?: string;
  codexAccount?: string;
  antigravityModel?: string;
  antigravityAccount?: { machine: string; identity: string };
  grokModel?: string;
  grokEffort?: string;
  grokAccount?: string;
  projectId?: string;
  setup?: { project: string; task: string };
  machine?: string;
  pr?: number;
}

const REPLY = "reply:";
const replyTo = (terminal: string) => `${REPLY}${terminal}`;

const freshOn = (model: string): Draft => ({ task: "", name: "", base: "", model });

function onProject(draft: Draft, projectId: string): Draft {
  if (draft.projectId === projectId) return draft;
  const moved: Draft = { ...draft, projectId };
  delete moved.pr;
  return moved;
}

export type Send = "sending" | "failed" | undefined;

export interface ComposerDrafts {
  subscribe(listener: () => void): () => void;
  read(id: string): Draft;
  change(id: string, part: Partial<Draft>): void;
  open(id: string, initial: Partial<Draft>, keep: boolean): void;
  opened(id: string, initial: Partial<Draft>, keep: boolean): Draft;
  pickProject(projectId: string): void;
  clear(id: string): void;
  forgetSent(id: string, sent: Draft): void;
  dropReplies(records: AnyRecord[]): void;
  send(id: string): Send;
  setSend(id: string, to: Send): void;
  setDefaultModel(model: string): void;
}

export function createComposerDrafts(initialModel = "opus"): ComposerDrafts {
  let shared = initialModel;
  const drafts = new Map<string, Draft>();
  const chosen = new Set<string>();
  const sends = new Map<string, Send>();
  const frozen = new Map<string, Draft>();
  const fresh = () => freshOn(shared);
  const defaults = () => {
    const kept = frozen.get(shared) ?? Object.freeze(fresh());
    frozen.set(shared, kept);
    return kept;
  };
  const { subscribe, tell } = createListeners();
  let added: string | undefined;
  const read = (id: string) => drafts.get(id) ?? defaults();
  const store: ComposerDrafts = {
    subscribe,
    read,
    change(id, part) {
      if (part.model !== undefined) chosen.add(id);
      const was = read(id);
      drafts.set(id, { ...(part.projectId === undefined ? was : onProject(was, part.projectId)), ...part });
      tell();
    },
    open(id, initial, keep) {
      drafts.set(id, store.opened(id, initial, keep));
      if (keep) added = undefined;
      tell();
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
      for (const [id, draft] of drafts) drafts.set(id, onProject(draft, projectId));
      tell();
    },
    clear(id) {
      drafts.delete(id);
      chosen.delete(id);
      if (sends.get(id) === "failed") sends.delete(id);
      tell();
    },
    forgetSent(id, sent) {
      if (drafts.get(id) === sent) store.clear(id);
    },
    dropReplies(records) {
      const replies = [...drafts.keys()].filter((id) => id.startsWith(REPLY));
      if (replies.length === 0) return;
      const live = new Set(records.flatMap((r) => (r.kind === "session" && !r.deleted && !sessionEnded(r.body.state) ? [replyTo(r.body.terminal)] : [])));
      for (const id of replies) if (!live.has(id)) store.clear(id);
    },
    send: (id) => sends.get(id),
    setSend(id, to) {
      if (to === undefined) sends.delete(id);
      else sends.set(id, to);
      tell();
    },
    setDefaultModel(model) {
      if (model === shared) return;
      shared = model;
      for (const [id, draft] of drafts) if (!chosen.has(id)) drafts.set(id, { ...draft, model });
      tell();
    },
  };
  return store;
}

export const ComposerDraftsContext = createContext<ComposerDrafts | undefined>(undefined);

export function ComposerDraftsProvider({ children }: { children: ReactNode }) {
  const view = useContext(FleetViewContext);
  const model = sessionDefaults(view?.state.settings.accounts).model;
  const records = view?.sent.synced ? view.sent.records : undefined;
  const [store] = useState(() => createComposerDrafts(model));
  useLayoutEffect(() => store.setDefaultModel(model), [store, model]);
  useEffect(() => {
    if (records !== undefined) store.dropReplies(records);
  }, [store, records]);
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

export interface KeptReply {
  draft: string;
  setDraft: (task: string) => void;
  send: Send;
  setSend: (to: Send) => void;
}

export function useReplyDraft(terminal: string): KeptReply {
  const store = useComposerDrafts();
  const id = replyTo(terminal);
  return {
    draft: useSyncExternalStore(store.subscribe, () => store.read(id).task),
    setDraft: (task) => (task === "" ? store.clear(id) : store.change(id, { task })),
    send: useSyncExternalStore(store.subscribe, () => store.send(id)),
    setSend: (to) => store.setSend(id, to),
  };
}
