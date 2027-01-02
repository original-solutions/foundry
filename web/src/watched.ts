import { gateWorkspace } from "./factory";
import { settledSessions, stuckBuild, type Located, type WorkspaceView } from "./fleet";
import type { AnyRecord, FactoryStatus } from "./generated/wire";

export interface Watched {
  workspaceId: string;
  name: string;
  workspace: string;
  ended?: "settled" | "gone";
}

export const keepsScreen = (workspace: WorkspaceView, terminal: string, session: string | undefined): boolean =>
  session !== undefined || (workspace.setup === terminal && (workspace.factory ?? gateWorkspace(workspace.name)) !== undefined);

export const stillKept = ({ settled, was, archived }: { settled: boolean; was: boolean; archived: boolean }): boolean => settled || !(was || archived);

interface Now {
  located: Located | undefined;
  closed: boolean;
  records: AnyRecord[];
  now: number;
  factory: Record<string, FactoryStatus> | undefined;
  archiving: readonly string[];
}

export function watch(terminal: string, had: Watched | undefined, { located, closed, records, now, factory, archiving }: Now): Watched | undefined {
  const settled = settledSessions(records, now).find((s) => s.terminal === terminal);
  if (!closed && !settled) {
    if (!located) return had;
    if (!keepsScreen(located.workspace, terminal, located.session)) return undefined;
    const next = { workspaceId: located.workspace.id, name: located.name, workspace: located.workspace.name };
    return had && !had.ended && had.workspaceId === next.workspaceId && had.name === next.name && had.workspace === next.workspace ? had : next;
  }
  if (!had) return undefined;
  if (!stillKept({ settled: settled !== undefined, was: had.ended === "settled", archived: archiving.includes(had.workspaceId) })) return undefined;
  if (settled) {
    if (settled.run && stuckBuild(records, factory, terminal)) return undefined;
    return had.ended === "settled" ? had : { ...had, ended: "settled" };
  }
  return had.ended === "gone" ? had : { ...had, ended: "gone" };
}
