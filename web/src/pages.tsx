import { createContext, useContext, useMemo } from "react";
import { Board } from "./Board";
import { FactoryView } from "./FactoryView";
import { useFleetView, useTelemetry } from "./FleetView";
import { MachinesPage } from "./Machines";
import { SettingsPage } from "./SettingsPage";
import type { PageProps } from "./SettingsRow";

export interface ShellValue {
  openJump: () => void;
  openCreate: (task?: string, machine?: string) => void;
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

export function BoardRoute() {
  const { state, machines, stale, here } = useFleetView();
  const { openJump, started, openChanges, openSteps } = useShell();
  if (!state.synced) return null;
  return (
    <Board
      machines={machines}
      projects={state.settings.projects}
      factory={state.factory}
      onJump={openJump}
      onCreated={started}
      onChanges={openChanges}
      stale={stale}
      hostSessions={state.hostSessions}
      hostWorkspaces={state.hostWorkspaces}
      settings={state.settings}
      held={here ? state.held[here] : undefined}
      onSteps={openSteps}
    />
  );
}

export function MachinesRoute() {
  const { state, machines, samples, here, connected } = useFleetView();
  const telemetry = useTelemetry();
  const { openCreate } = useShell();
  const liveMachines = useMemo(() => {
    if (!telemetry) return machines;
    return machines.map((m) => {
      const latest = telemetry.latest[m.id];
      return latest && latest.body !== m.sample ? { ...m, sample: latest.body } : m;
    });
  }, [machines, telemetry]);
  return (
    <MachinesPage
      machines={liveMachines}
      history={telemetry ? telemetry.samples : samples}
      here={here}
      connected={connected}
      onCreate={(machine) => openCreate("", machine)}
      factory={state.factory}
      settings={state.settings}
      hostWorkspaces={state.hostWorkspaces}
      hostSessions={state.hostSessions}
    />
  );
}

export function FactoryRoute() {
  const { sent, state, machines } = useFleetView();
  const { openChanges } = useShell();
  if (!state.synced) return null;
  return <FactoryView statuses={state.factory} settings={state.settings} machines={machines} onChanges={openChanges} records={state.records} synced={sent.synced} />;
}

export function SettingsRoute() {
  const { state, machines, here } = useFleetView();
  const { notify } = useShell();
  if (!state.synced) return null;
  return <SettingsPage notify={notify} machines={machines} here={here} state={state} />;
}
