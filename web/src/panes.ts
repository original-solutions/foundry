import { useNavigate, useRouter } from "@tanstack/react-router";
import { useEffect, useMemo, useState } from "react";
import { rows, settledSessions, stuckRuns, type Located, type MachineView } from "./fleet";
import type { AnyRecord, FactoryStatus } from "./generated/wire";
import { lostFocus } from "./Modal";
import { beside, follow, type Split } from "./split";
import { touched, withoutTab } from "./tabs";

interface PanesIn {
  terminalId: string | undefined;
  machines: MachineView[];
  records: AnyRecord[];
  located: Located | undefined;
  now: number;
  factory?: Record<string, FactoryStatus>;
}

function runLetGo(records: AnyRecord[], statuses: Record<string, FactoryStatus> | undefined): (s: { run?: string; workspaceId: string }) => boolean {
  const stuck = stuckRuns(statuses);
  const projectOf = new Map(records.flatMap((r) => (r.kind === "workspace" ? [[r.body.id, r.body.project] as const] : [])));
  return ({ run, workspaceId }) => {
    if (run === undefined || stuck.has(run)) return false;
    const project = projectOf.get(workspaceId);
    return project !== undefined && statuses?.[project] !== undefined;
  };
}

export function usePanes({ terminalId, machines, records, located, now, factory }: PanesIn) {
  const navigate = useNavigate();
  const router = useRouter();
  const [split, setSplit] = useState<Split>();
  const [landing, setLanding] = useState<string>();
  const gone = useMemo(() => {
    const letGo = runLetGo(records, factory);
    const kept = new Set(settledSessions(records, now).flatMap((s) => (letGo(s) ? [] : [s.terminal])));
    return new Set(records.flatMap((r) => (r.kind === "terminal" && r.deleted && !kept.has(r.body.id) ? [r.body.id] : [])));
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
  const [left, setLeft] = useState<{ from: string; to?: string }>();
  if (terminalId && gone.has(terminalId) && left?.from !== terminalId) {
    setLeft({ from: terminalId, to: withoutTab(lastTabs.filter((id) => id === terminalId || !gone.has(id)), terminalId).next });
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
