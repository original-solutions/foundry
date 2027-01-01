import type { SessionState, TerminalState } from "./api";

export const sessionLabel: Record<SessionState, string> = {
  starting: "Starting",
  working: "Working",
  waiting_for_you: "Needs you",
  idle: "Ready",
  finished: "Ended",
  failed: "Failed",
  stuck: "Stuck",
  unreachable: "Unreachable",
};

export function terminalLabel(state: TerminalState, exitCode: number | null): string {
  if (state === "running") return "Open";
  if (state === "unreachable") return sessionLabel.unreachable;
  return exitCode ? `${sessionLabel.failed} · exit ${exitCode}` : sessionLabel.finished;
}

export const words = {
  noChanges: "No changes yet",
  unreadable: "Its changes can't be read from here",
  changes: "What this workspace changed since it left its base branch",
  archive: "Archive: stop its terminals and remove its worktree, asking first when anything still runs. The branch stays.",
};

export function couldNot(what: string, error: unknown): string {
  const why = (error instanceof Error ? error.message : String(error)).trim().replace(/\.$/, "");
  return `Could not ${what}: ${why}.`;
}

export type Glyph = "starting" | "working" | "waiting" | "ready" | "done" | "failed" | "stuck" | "away";

export const sessionEnded = (state: SessionState): boolean => state === "finished" || state === "failed";

export const sessionGlyph: Record<SessionState, Glyph> = {
  starting: "starting",
  working: "working",
  waiting_for_you: "waiting",
  idle: "ready",
  finished: "done",
  failed: "failed",
  stuck: "stuck",
  unreachable: "away",
};

export function terminalGlyph(state: TerminalState, exitCode: number | null): Glyph {
  if (state === "running") return "ready";
  if (state === "unreachable") return "away";
  return exitCode ? "failed" : "done";
}

export const quietGlyph = (glyph: Glyph): boolean => glyph === "done" || glyph === "away";

export const urgency: Glyph[] = ["waiting", "stuck", "failed", "working", "starting", "ready", "done", "away"];

export const needsYou: Glyph[] = ["waiting", "stuck", "failed"];

export const busy: Glyph[] = ["starting", "working", "waiting", "stuck"];

export const addsSteps: Glyph[] = ["starting", "working"];

export const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

export const compilesWait = (n: number) => `${plural(n, "compile")} ${n === 1 ? "waits" : "wait"} for memory`;

export const listed = (names: string[]) => (names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`);
