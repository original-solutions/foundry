import type { FoundIssue, Project } from "./api";
import { cardActs, fromActs, linkActs, workFor } from "./flow/CardMenu";
import { locate, type MachineView } from "./fleet";
import type { Destination } from "./jump";
import { taskActs } from "./jumpTask";
import { actsFor, OPEN_ICON, workspaceActs, type Act, type Context } from "./TerminalMenu";

export const RESUME_ICON = "M3.5 8a4.5 4.5 0 1 0 1.32-3.18M3.5 2.75v2.5H6";

export function foundActs(item: FoundIssue, at: Context | undefined): Act[] {
  const link = { number: item.number, url: item.url };
  const pr = item.kind === "pull_request";
  const work = pr && item.state !== "open" ? undefined : workFor(item.project, pr ? undefined : link, pr ? link : undefined);
  return [...fromActs(work, at), ...linkActs(pr ? "pr" : "issue", pr ? `PR #${item.number}` : `#${item.number}`, item.url)];
}

export function settledActs(d: Extract<Destination, { kind: "settled" }>, at: Context, machines: MachineView[]): Act[] {
  const { id, name, workspaceId, archived } = d.ended;
  const owner = machines.find((m) => m.settled?.some((s) => s.id === id));
  const workspace = archived ? undefined : owner?.workspaces.find((w) => w.id === workspaceId);
  const resume: Act[] = d.unreachable || d.ended.run !== undefined || at.resuming.has(id) ? [] : [{ key: "resume", label: "Resume", icon: RESUME_ICON, run: () => at.resume(id, name), waits: true, group: "go" }];
  return [...resume, { key: "open", label: "Open its page", icon: OPEN_ICON, run: () => at.onOpen(d.terminal), group: "go" }, ...(owner && workspace ? workspaceActs(workspace, owner, at) : [])];
}

export function rowActs(d: Destination | undefined, at: Context, machines: MachineView[], projects: Project[]): Act[] | undefined {
  if (d?.kind === "terminal") {
    const found = locate(machines, d.terminal);
    return found && actsFor(d.terminal, at, found);
  }
  if (d?.kind === "card") return cardActs(d.card, projects, at);
  if (d?.kind === "found") return foundActs(d.item, at);
  if (d?.kind === "settled") return settledActs(d, at, machines);
  if (d?.kind === "workspace") return taskActs(d, projects, at.onNewTask);
  if (d?.kind === "shell") {
    const owner = machines.find((m) => m.workspaces.some((w) => w.id === d.workspace));
    const workspace = owner?.workspaces.find((w) => w.id === d.workspace);
    return owner && workspace ? workspaceActs(workspace, owner, at) : undefined;
  }
  return undefined;
}

export function hasActs(d: Destination | undefined, at: Context, machines: MachineView[], projects: Project[]): boolean {
  return d?.kind === "terminal" || (rowActs(d, at, machines, projects)?.length ?? 0) > 0;
}

export function actsName(d: Destination): string {
  if (d.kind === "terminal") return d.path;
  if (d.kind === "settled") return d.ended.name === d.ended.workspace ? d.ended.name : `${d.ended.workspace} / ${d.ended.name}`;
  return d.title;
}
