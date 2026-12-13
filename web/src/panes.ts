import { useNavigate } from "@tanstack/react-router";
import { useEffect, useMemo, useState } from "react";
import { rows, settledSessions, settledUntil, type Located, type MachineView } from "./fleet";
import type { AnyRecord } from "./generated/wire";
import { beside, follow, type Split } from "./split";
import { touched, withoutTab } from "./tabs";

const LONGEST_WAIT = 2 ** 31 - 1;

export function useSettledNow(records: AnyRecord[]): number {
  const [now, setNow] = useState(() => Date.now());
  const next = Math.min(...settledSessions(records, now).flatMap((s) => settledUntil(s) ?? []));
  useEffect(() => {
    if (!Number.isFinite(next)) return;
    const timer = setTimeout(() => setNow(Date.now()), Math.min(Math.max(0, next - Date.now()), LONGEST_WAIT));
    return () => clearTimeout(timer);
  }, [next, now]);
  return now;
}

interface PanesIn {
  terminalId: string | undefined;
  machines: MachineView[];
  records: AnyRecord[];
  located: Located | undefined;
}

export function usePanes({ terminalId, machines, records, located }: PanesIn) {
  const navigate = useNavigate();
  const [split, setSplit] = useState<Split>();
  const [landing, setLanding] = useState<string>();
  const now = useSettledNow(records);
  const gone = useMemo(() => {
    const kept = new Set(settledSessions(records, now).map((s) => s.terminal));
    return new Set(records.flatMap((r) => (r.kind === "terminal" && r.deleted && !kept.has(r.body.id) ? [r.body.id] : [])));
  }, [records, now]);
  const [attached, setAttached] = useState<string[]>([]);
  const [seen, setSeen] = useState<Record<string, string>>({});
  const [opened, setOpened] = useState<string>();
  if (terminalId !== opened) {
    setOpened(terminalId);
    const next = follow(split, opened, terminalId);
    setSplit(next);
    if (terminalId) setAttached(touched(attached, terminalId, next ? [next.left, next.right] : []));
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
    if (left) void navigate(left.to ? { to: "/terminals/$terminalId", params: { terminalId: left.to } } : { to: "/" });
  }, [left, navigate]);
  if (attached.some((id) => id !== terminalId && gone.has(id))) setAttached(attached.filter((id) => id === terminalId || !gone.has(id)));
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
