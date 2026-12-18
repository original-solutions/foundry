import type { FoundIssue, Project } from "./api";
import { cardActs, fromActs, linkActs, workFor } from "./flow/CardMenu";
import { locate, type MachineView } from "./fleet";
import type { Destination } from "./jump";
import { actsFor, type Act, type Context } from "./TerminalMenu";

export function foundActs(item: FoundIssue, at: Context | undefined): Act[] {
  const link = { number: item.number, url: item.url };
  const pr = item.kind === "pull_request";
  const work = pr && item.state !== "open" ? undefined : workFor(item.project, pr ? undefined : link, pr ? link : undefined);
  return [...fromActs(work, at), ...linkActs(pr ? "pr" : "issue", pr ? `PR #${item.number}` : `#${item.number}`, item.url)];
}

export function rowActs(d: Destination | undefined, at: Context, machines: MachineView[], projects: Project[]): Act[] | undefined {
  if (d?.kind === "terminal") {
    const found = locate(machines, d.terminal);
    return found && actsFor(d.terminal, at, found);
  }
  if (d?.kind === "card") return cardActs(d.card, projects, at);
  if (d?.kind === "found") return foundActs(d.item, at);
  return undefined;
}

export function hasActs(d: Destination | undefined, at: Context, machines: MachineView[], projects: Project[]): boolean {
  return d?.kind === "terminal" || (rowActs(d, at, machines, projects)?.length ?? 0) > 0;
}
