import { factoryLetsGo, rows, type WorkspaceView } from "./fleet";
import { type Glyph, sessionGlyph } from "./labels";

export function endOf(glyph: Glyph): "end" | "clear" | undefined {
  if (glyph === "away") return undefined;
  return glyph === "done" || glyph === "failed" ? "clear" : "end";
}

export function ended(workspace: WorkspaceView): string[] {
  return rows(workspace).flatMap((row) => (endOf(row.glyph) === "clear" ? [row.terminal] : []));
}

export function nothingRuns(workspace: WorkspaceView): boolean {
  return [...rows(workspace).map((row) => row.glyph), ...(workspace.reviewers ?? []).map((s) => sessionGlyph[s.state])].every((glyph) => endOf(glyph) === "clear");
}

export function archivesAtOnce(workspace: WorkspaceView, stale: boolean): boolean {
  return !stale && factoryLetsGo(workspace) && nothingRuns(workspace);
}
