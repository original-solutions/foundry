import { useIsFetching, useQueries, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef } from "react";
import type { AnyRecord, FactoryStatus, HostSession, ManualWorkspace, SharedSettings, Shipping } from "../api";
import { IN_CONTACT, waitsForAny } from "../contact";
import { namesRun } from "../factory";
import { type MachineView, newestHostSessions } from "../fleet";
import { useFleetView } from "../FleetView";
import { pollEvery } from "../poll";
import { hostOn } from "../factoryReadout";
import { shippingQuery } from "../shippingRead";
import { useSteadyAttention } from "./attention";
import { labelled, settleLabels, useLabels } from "./labels";
import { type FlowBoard, flowBoard, type FlowInput } from "./place";

const PR_RETRY = 60_000;

export const useFirstPrReads = (): number => useIsFetching({ queryKey: ["pr"], predicate: (query) => query.state.data === undefined && query.state.errorUpdateCount === 0 });

function recordVersions(records: AnyRecord[]): { ids: Map<string, number>; byWorkspace: Map<string, number> } {
  const ids = new Map<string, number>();
  const byWorkspace = new Map<string, number>();
  const raise = (workspace: string, version: number) => byWorkspace.set(workspace, Math.max(byWorkspace.get(workspace) ?? 0, version));
  for (const record of records) {
    if (record.kind === "workspace") raise(record.body.id, record.version);
    else if (record.kind === "terminal" || record.kind === "session") raise(record.body.workspace, record.version);
    else continue;
    if (!record.deleted) ids.set(record.body.id, record.version);
  }
  return { ids, byWorkspace };
}

function manualWorkspaces(machines: MachineView[], statuses: Record<string, FactoryStatus> | undefined, hostSessions: HostSession[] | undefined, hostWorkspaces: ManualWorkspace[] | undefined): string[] {
  const runs = new Set(Object.values(statuses ?? {}).flatMap((s) => [...s.runs, ...s.held_up].map((r) => r.run)));
  const fleet = machines.flatMap((m) => m.workspaces.filter((w) => w.factory === undefined || !runs.has(w.factory.run)).map((w) => w.id));
  const relays = newestHostSessions(hostSessions).flatMap((session) => {
    const made = hostWorkspaces?.find((w) => w.workspace === session.workspace);
    return session.task.kind === "manual" && made && made.removed !== true && made.removal_asked !== true ? [made.workspace] : [];
  });
  return [...new Set([...fleet, ...relays])];
}

function settled(machines: MachineView[], statuses: Record<string, FactoryStatus> | undefined, settings: SharedSettings): MachineView[] {
  const waits = (w: MachineView["workspaces"][number]) => namesRun(w.name) && (w.statusUnknown === true || (statuses === undefined && settings.project_factory?.[w.projectId]?.on === true));
  return machines.map((m) => ({ ...m, workspaces: m.workspaces.filter((w) => !waits(w)) }));
}

export function useFlowBoard(): FlowBoard {
  const { state, machines, link, contact = IN_CONTACT } = useFleetView();
  const client = useQueryClient();
  const attention = useSteadyAttention(link.lostAt === undefined && !waitsForAny(contact.awaited));
  const { records, settings, factory: told, hostSessions, hostWorkspaces, synced } = state;
  const { asks } = useLabels();
  useEffect(() => settleLabels(told), [told]);
  const statuses = useMemo(() => labelled(told, asks), [told, asks]);
  const { ids, byWorkspace } = useMemo(() => recordVersions(records), [records]);
  const known = useMemo(() => settled(machines, told, settings), [machines, told, settings]);
  const manual = useMemo(() => manualWorkspaces(known, told, hostSessions, hostWorkspaces), [known, told, hostSessions, hostWorkspaces]);
  const combine = useCallback(
    (reads: { data?: Shipping; isError: boolean; errorUpdateCount: number }[]): FlowInput["prs"] =>
      Object.fromEntries(manual.map((ws, i) => [ws, reads[i]?.data ?? (reads[i]?.isError || (reads[i]?.errorUpdateCount ?? 0) > 0 ? "failed" : "pending")])),
    [manual],
  );
  const prs = useQueries({
    queries: manual.map((ws) => ({ ...shippingQuery(ws), staleTime: Infinity, retry: false, refetchOnMount: false, refetchOnWindowFocus: false, refetchOnReconnect: false, refetchInterval: (query: { state: { status: string; error: Error | null } }) => pollEvery(PR_RETRY, query.state.status === "error")(query) })),
    combine,
  });
  const versions = useMemo(() => manual.map((ws) => [ws, byWorkspace.get(ws) ?? 0] as const), [manual, byWorkspace]);
  const seen = useRef(new Map<string, number>());
  useEffect(() => {
    for (const [ws, version] of versions) {
      const was = seen.current.get(ws);
      seen.current.set(ws, version);
      if (was !== undefined && was !== version) void client.refetchQueries({ queryKey: shippingQuery(ws).queryKey, exact: true });
    }
  }, [client, versions]);
  return useMemo(() => {
    const onHost = Object.fromEntries(settings.projects.map((p) => [p.id, hostOn(settings, p.id)]));
    return flowBoard({
      machines: known,
      statuses,
      attention,
      hostSessions,
      hostWorkspaces,
      prs,
      projects: settings.projects,
      projectFactory: settings.project_factory,
      versions: ids,
      records,
      synced,
      onHost,
    });
  }, [known, statuses, attention, hostSessions, hostWorkspaces, prs, settings, ids, records, synced]);
}

export const FlowBoardContext = createContext<FlowBoard | undefined>(undefined);

export function useBoard(): FlowBoard {
  const board = useContext(FlowBoardContext);
  if (board === undefined) throw new Error("useBoard needs a FlowBoardContext provider");
  return board;
}

export function useShowCard(): (key: string) => void {
  const navigate = useNavigate();
  return (key) => void navigate({ to: ".", search: (s) => ({ ...s, card: key }), state: { focusCard: true } });
}
