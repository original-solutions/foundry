import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import type { IssueKey, LiveRun, RunHost } from "./api";
import { issueShown, issueUrl, type Repo } from "./factory";
import { rows, type MachineView, type WorkspaceView } from "./fleet";
import { integrationOf } from "./integrations";

export function Issue({ number, repo }: { number: IssueKey; repo?: Repo }) {
  const url = repo && issueUrl({ ...repo, issue: number });
  if (!url) return <span>{issueShown(number)}</span>;
  return (
    <a href={url} target="_blank" rel="noreferrer" className="text-sky-300 hover:underline">
      {issueShown(number)}
    </a>
  );
}

export function RunPlace({ run, name }: { run: LiveRun; name: (id: string) => string }) {
  return run.host ? <span>{integrationOf(run.host.kind)?.label ?? run.host.kind}</span> : <span>{name(run.machine)}</span>;
}

const workspaceOf = (workspaces: string[], machines: MachineView[]): WorkspaceView | undefined => {
  const all = machines.flatMap((m) => m.workspaces);
  const id = [...workspaces].reverse().find((w) => all.some((x) => x.id === w));
  return all.find((w) => w.id === id);
};

export function WorkspaceLink({ workspaces, sessions = [], machines, missing, children }: { workspaces: string[]; sessions?: string[]; machines: MachineView[]; missing: string; children?: ReactNode }) {
  const workspace = workspaceOf(workspaces, machines);
  if (!workspace) return <span className="text-neutral-500">{missing}</span>;
  const list = rows(workspace);
  const terminal = (list.find((r) => r.session !== undefined && sessions.includes(r.session)) ?? list[0])?.terminal;
  if (!terminal) return <span>{workspace.name}</span>;
  return (
    <Link to="/terminals/$terminalId" params={{ terminalId: terminal }} aria-label={children === undefined ? undefined : workspace.name} title={children === undefined ? undefined : workspace.name} className="text-sky-300 hover:underline">
      {children ?? workspace.name}
    </Link>
  );
}

function HostWorkspace({ host }: { host: RunHost }) {
  const kind = integrationOf(host.kind);
  return (
    <>
      <span>
        <span className="font-mono text-neutral-200">{host.workspace}</span> {kind && <span className="text-neutral-500">· {kind.open(host.workspace)}</span>}
      </span>
      {host.waits_on && <span className="text-neutral-400">waits on {host.waits_on}</span>}
      {host.unreachable && <span className="text-amber-200">{kind?.label ?? host.kind} cannot be reached</span>}
    </>
  );
}

export function RunWorkspace({ run, machines, children }: { run: LiveRun; machines: MachineView[]; children?: ReactNode }) {
  return run.host ? (
    <HostWorkspace host={run.host} />
  ) : (
    <WorkspaceLink workspaces={run.workspaces} sessions={run.sessions} machines={machines} missing="workspace not here yet">
      {children}
    </WorkspaceLink>
  );
}
