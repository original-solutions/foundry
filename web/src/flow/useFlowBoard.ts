import { type QueryClient, useQueries, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo } from "react";
import type { AnyRecord, FactoryStatus, HostSession, ManualWorkspace } from "../api";
import { type MachineView, newestHostSessions } from "../fleet";
import { useFleetView } from "../FleetView";
import { hostOn } from "../SettingsFactoryStatus";
import { shippingQuery } from "../shippingRead";
import { type FlowBoard, flowBoard, type FlowInput } from "./place";

const seen = new WeakMap<QueryClient, Map<string, number>>();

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
  const fleet = machines.flatMap((m) => m.workspaces.filter((w) => !w.statusUnknown && (w.factory === undefined || !runs.has(w.factory.run))).map((w) => w.id));
  const relays = newestHostSessions(hostSessions).flatMap((session) => {
    const made = hostWorkspaces?.find((w) => w.workspace === session.workspace);
    return session.task.kind === "manual" && made && made.removed !== true && made.removal_asked !== true ? [made.workspace] : [];
  });
  return [...new Set([...fleet, ...relays])];
}

export function useFlowBoard(): FlowBoard {
  const { state, machines } = useFleetView();
  const client = useQueryClient();
  const { records, settings, factory: statuses, hostSessions, hostWorkspaces, synced } = state;
  const { ids, byWorkspace } = useMemo(() => recordVersions(records), [records]);
  const manual = useMemo(() => manualWorkspaces(machines, statuses, hostSessions, hostWorkspaces), [machines, statuses, hostSessions, hostWorkspaces]);
  const reads = useQueries({
    queries: manual.map((ws) => ({ ...shippingQuery(ws), staleTime: Infinity, retry: false, refetchOnMount: false, refetchOnWindowFocus: false, refetchOnReconnect: false })),
  });
  const stamp = JSON.stringify(manual.map((ws) => [ws, byWorkspace.get(ws) ?? 0]));
  useEffect(() => {
    let known = seen.get(client);
    if (!known) {
      known = new Map();
      seen.set(client, known);
    }
    for (const [ws, version] of JSON.parse(stamp) as [string, number][]) {
      const was = known.get(ws);
      known.set(ws, version);
      if (was !== undefined && was !== version) void client.refetchQueries({ queryKey: shippingQuery(ws).queryKey, exact: true });
    }
  }, [client, stamp]);
  const prs: FlowInput["prs"] = Object.fromEntries(manual.map((ws, i) => [ws, reads[i]?.data ?? (reads[i]?.isError ? "failed" : "pending")]));
  const prsKey = JSON.stringify(prs);
  const known = useMemo(() => machines.map((m) => ({ ...m, workspaces: m.workspaces.filter((w) => !w.statusUnknown) })), [machines]);
  return useMemo(() => {
    const onHost = Object.fromEntries(settings.projects.map((p) => [p.id, hostOn(settings, p.id)]));
    return flowBoard({
      machines: known,
      statuses,
      attention: undefined,
      hostSessions,
      hostWorkspaces,
      prs: JSON.parse(prsKey) as FlowInput["prs"],
      projects: settings.projects,
      projectFactory: settings.project_factory,
      versions: ids,
      records,
      synced,
      onHost,
    });
  }, [known, statuses, hostSessions, hostWorkspaces, prsKey, settings, ids, records, synced]);
}
