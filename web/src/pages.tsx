import { useParams } from "@tanstack/react-router";
import { createContext, useContext, useMemo } from "react";
import type { When } from "./api";
import { liveMachines } from "./fleet";
import { useFleetView, useTelemetry } from "./FleetView";
import { lazyPart } from "./lazyPart";
import type { PageProps } from "./SettingsRow";
import type { History } from "./samples";

const DirectorPage = lazyPart(() => import("./DirectorPage").then((module) => module.DirectorPage));
const MachinesPage = lazyPart(() => import("./Machines").then((module) => module.MachinesPage));
const MachineStoragePage = lazyPart(() => import("./MachineStorage").then((module) => module.MachineStoragePage));
const SettingsPage = lazyPart(() => import("./SettingsPage").then((module) => module.SettingsPage));

export async function preloadPages(): Promise<void> {
  await Promise.allSettled([DirectorPage, MachinesPage, MachineStoragePage, SettingsPage].map((page) => page.preload()));
}

export interface ShellValue {
  openJump: () => void;
  openKeys: () => void;
  openCreate: (task?: string, machine?: string) => void;
  openSchedule: (when: When) => void;
  openChanges: (workspace: string, file?: string) => void;
  openSteps: (terminal: string) => void;
  started: (session: string, warning: string | null) => void;
  notify: PageProps["notify"];
}

export const Shell = createContext<ShellValue | undefined>(undefined);

export function useShell(): ShellValue {
  const value = useContext(Shell);
  if (!value) throw new Error("useShell needs a Shell");
  return value;
}

const NO_HISTORY: History = {};

export function MachinesRoute() {
  const { state, machines, here, connected } = useFleetView();
  const telemetry = useTelemetry();
  const { openCreate } = useShell();
  const live = useMemo(() => liveMachines(machines, state.records, telemetry?.latest), [machines, state.records, telemetry]);
  return (
    <MachinesPage
      machines={live}
      history={telemetry?.samples ?? NO_HISTORY}
      here={here}
      connected={connected}
      onCreate={(machine) => openCreate("", machine)}
      factory={state.factory}
      settings={state.settings}
      hostWorkspaces={state.hostWorkspaces}
      hostSessions={state.hostSessions}
      protocols={state.protocols}
    />
  );
}

export function DirectorRoute() {
  const { machines, connected } = useFleetView();
  return <DirectorPage machines={machines} connected={connected} />;
}

export function StorageRoute() {
  const { state } = useFleetView();
  const { machine } = useParams({ strict: false });
  if (!state.synced || machine === undefined) return null;
  return <MachineStoragePage key={machine} id={machine} />;
}

export function SettingsRoute() {
  const { state, machines, here } = useFleetView();
  const { notify, openSchedule, openKeys } = useShell();
  if (!state.synced) return null;
  return <SettingsPage notify={notify} machines={machines} here={here} state={state} onSchedule={openSchedule} onKeys={openKeys} />;
}
