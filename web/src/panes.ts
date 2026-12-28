import { useNavigate, useRouter } from "@tanstack/react-router";
import { useEffect, useMemo, useState } from "react";
import { buildSessionLetGo, locate, rows, settledSessions, type Located, type MachineView } from "./fleet";
import type { AnyRecord, FactoryStatus, HostSession } from "./generated/wire";
import { lostFocus } from "./Modal";
import { beside, follow, type Split } from "./split";
import { touched, withoutTab } from "./tabs";

export const ABSENT_AFTER = 5_000;

interface PanesIn {
  terminalId: string | undefined;
  machines: MachineView[];
  records: AnyRecord[];
  located: Located | undefined;
  now: number;
  factory?: Record<string, FactoryStatus>;
  current?: boolean;
  hostSessions?: HostSession[];
}

export function usePanes({ terminalId, machines, records, located, now, factory, current, hostSessions }: PanesIn) {
  const navigate = useNavigate();
  const router = useRouter();
  const [split, setSplit] = useState<Split>();
  const [landing, setLanding] = useState<string>();
  const { deleted, held } = useMemo(() => {
    const letGo = buildSessionLetGo(factory);
    const kept = new Set(settledSessions(records, now).flatMap((s) => (letGo(s) ? [] : [s.terminal])));
    const terminals = records.flatMap((r) => (r.kind === "terminal" ? [{ id: r.body.id, deleted: r.deleted }] : []));
    return {
      deleted: terminals.flatMap((t) => (t.deleted && !kept.has(t.id) ? [t.id] : [])),
      held: new Set(terminals.map((t) => t.id)),
    };
  }, [records, now, factory]);
  const [attached, setAttached] = useState<string[]>([]);
  const [seen, setSeen] = useState<Record<string, string>>({});
  const [opened, setOpened] = useState<string>();
  let keep = attached;
  if (terminalId !== opened) {
    setOpened(terminalId);
    const next = follow(split, opened, terminalId);
    setSplit(next);
    if (terminalId) keep = touched(attached, terminalId, next ? [next.left, next.right] : []);
  }
  if (terminalId && located && seen[terminalId] !== located.label) setSeen({ ...seen, [terminalId]: located.label });
  const tabs = located ? rows(located.workspace) : [];
  const [lastTabs, setLastTabs] = useState<string[]>([]);
  if (located && tabs.map((t) => t.terminal).join() !== lastTabs.join()) setLastTabs(tabs.map((t) => t.terminal));
  const watched = [...new Set([...keep, ...lastTabs])];
  const [relayed, setRelayed] = useState<string[]>([]);
  const unheld = watched.filter((id) => !held.has(id) && !relayed.includes(id)).map((id) => ({ id, at: locate(machines, id, hostSessions, undefined, records) }));
  const relays = unheld.flatMap(({ id, at }) => (at?.relay ? [id] : []));
  if (relays.length > 0) setRelayed([...relayed, ...relays]);
  const missing = current ? unheld.flatMap(({ id, at }) => (at ? [] : [id])) : [];
  const waiting = JSON.stringify(missing);
  const [absent, setAbsent] = useState<string[]>([]);
  useEffect(() => {
    const ids = JSON.parse(waiting) as string[];
    if (ids.length === 0) return;
    const timer = setTimeout(() => setAbsent(ids), ABSENT_AFTER);
    return () => clearTimeout(timer);
  }, [waiting]);
  const gone = new Set([...deleted, ...missing.filter((id) => absent.includes(id))]);
  const [left, setLeft] = useState<{ from: string; to?: string }>();
  if (terminalId && gone.has(terminalId) && left?.from !== terminalId) {
    setLeft({ from: terminalId, to: withoutTab(lastTabs.filter((id) => id === terminalId || !(gone.has(id) || missing.includes(id))), terminalId).next });
  }
  useEffect(() => {
    if (!left) return;
    const from = router.buildLocation({ to: "/terminals/$terminalId", params: { terminalId: left.from } }).pathname;
    if (router.history.location.pathname !== from) return;
    if (left.to) {
      void navigate({ to: "/terminals/$terminalId", params: { terminalId: left.to } });
      return;
    }
    void navigate({ to: "/" }).then(() => {
      if (lostFocus()) boards.current()?.();
    });
  }, [left, navigate, router]);
  if (keep.some((id) => id !== terminalId && gone.has(id))) keep = keep.filter((id) => id === terminalId || !gone.has(id));
  if (keep !== attached) setAttached(keep);
  if (split && (gone.has(split.left) || gone.has(split.right))) setSplit(undefined);
  const pair = split && terminalId && (split.left === terminalId || split.right === terminalId) ? split : undefined;

  const [landed, setLanded] = useState<string>();
  const arrived = landing ? machines.flatMap((m) => m.workspaces).find((w) => w.sessions.some((s) => s.id === landing)) : undefined;
  if (arrived) {
    const session = arrived.sessions.find((s) => s.id === landing)!;
    setLanding(undefined);
    setLanded(session.terminal);
  }
  useEffect(() => {
    if (landed) void navigate({ to: "/terminals/$terminalId", params: { terminalId: landed } });
  }, [landed, navigate]);

  const changed = new Set(
    machines.flatMap((m) => m.workspaces.flatMap((w) => rows(w).flatMap((t) => (seen[t.terminal] !== undefined && seen[t.terminal] !== t.label ? [t.terminal] : [])))),
  );
  const show = (id: string) => void navigate({ to: "/terminals/$terminalId", params: { terminalId: id } });
  const closePane = (id: string) => {
    setSplit(undefined);
    if (pair && id === terminalId) show(id === pair.left ? pair.right : pair.left);
  };
  const openBeside = (id: string) => {
    if (!terminalId || id === terminalId) return;
    setSplit(beside(pair, terminalId, id));
    show(id);
  };
  const closeSplit = () => setSplit(undefined);
  const land = (session: string) => setLanding(session);

  return { attached, split, pair, changed, closePane, openBeside, closeSplit, land };
}

export function focusHolders() {
  const held: (() => void)[] = [];
  return {
    hold: (focus: () => void) => void held.push(focus),
    release: (focus: () => void) => {
      const at = held.lastIndexOf(focus);
      if (at >= 0) held.splice(at, 1);
    },
    current: (): (() => void) | undefined => held.at(-1),
  };
}

const boards = focusHolders();

export const holdBoardFocus = boards.hold;

export const releaseBoardFocus = boards.release;

const terminals = focusHolders();

export const holdTerminalFocus = terminals.hold;

export const releaseTerminalFocus = terminals.release;

export function refocusTerminal() {
  setTimeout(() => {
    if (lostFocus()) terminals.current()?.();
  });
}
