import { factoryLetsGo, rows, type WorkspaceView } from "./fleet";
import type { Glyph } from "./labels";

/**
 * What ending a terminal does from its state: `end` hangs up a child that still runs, so it is
 * asked first; `clear` removes one that already ended and only keeps its final screen. A
 * terminal whose machine cannot be reached cannot be ended from here.
 */
export function endOf(glyph: Glyph): "end" | "clear" | undefined {
  if (glyph === "away") return undefined;
  return glyph === "done" || glyph === "failed" ? "clear" : "end";
}

/** The terminals of `workspace` that have ended, in sidebar order. */
export function ended(workspace: WorkspaceView): string[] {
  return rows(workspace).flatMap((row) => (endOf(row.glyph) === "clear" ? [row.terminal] : []));
}

/**
 * Whether nothing in `workspace` runs: it has no terminals, or every one has ended. One whose
 * machine cannot be reached may still run, so it does not count as ended.
 */
export function nothingRuns(workspace: WorkspaceView): boolean {
  return rows(workspace).every((row) => endOf(row.glyph) === "clear");
}

/**
 * Whether Archive on `workspace` goes straight through, unforced, with no dialog first: nothing in
 * it runs, the factory lets it go (`factoryLetsGo`), and the fleet shown is the daemon's live word
 * (not `stale`), so what it shows as ended has. The daemon still holds up one with work to lose,
 * and its answer opens the dialog.
 */
export function archivesAtOnce(workspace: WorkspaceView, stale: boolean): boolean {
  return !stale && factoryLetsGo(workspace) && nothingRuns(workspace);
}
