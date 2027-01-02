import type { Mark } from "./api";

export interface Turn {
  prompt?: string;
  steps: Mark[];
  start: number;
  end?: number;
  said?: string;
  failed?: boolean;
}

export function turns(trail: Mark[]): Turn[] {
  const all: Turn[] = [];
  let open: Turn | undefined;
  for (const mark of trail) {
    if (mark.kind === "prompt" || !open || open.end !== undefined) {
      open = { prompt: undefined, steps: [], start: mark.at, end: undefined };
      all.push(open);
    }
    if (mark.kind === "prompt" && open.steps.length === 0 && open.prompt === undefined) open.prompt = mark.text;
    else if (mark.kind === "done") {
      open.end = mark.at;
      if (mark.said) open.said = mark.said;
      if (mark.outcome === "failed") open.failed = true;
    } else open.steps.push(mark);
  }
  return all;
}

export type StepKind = "command" | "edit" | "read" | "search" | "web" | "agent" | "ask" | "other";

const toolKinds = new Map<string, StepKind>([
  ["Bash", "command"],
  ["Edit", "edit"],
  ["Write", "edit"],
  ["MultiEdit", "edit"],
  ["NotebookEdit", "edit"],
  ["Read", "read"],
  ["Grep", "search"],
  ["Glob", "search"],
  ["WebFetch", "web"],
  ["WebSearch", "web"],
  ["Task", "agent"],
  ["Agent", "agent"],
]);

export function kindOf(mark: Mark): StepKind {
  if (mark.kind === "ask") return "ask";
  return (mark.tool !== undefined && toolKinds.get(mark.tool)) || "other";
}

const words: Record<StepKind, [string, string]> = {
  command: ["command", "commands"],
  edit: ["edit", "edits"],
  read: ["read", "reads"],
  search: ["search", "searches"],
  web: ["web look-up", "web look-ups"],
  agent: ["agent", "agents"],
  ask: ["question", "questions"],
  other: ["other tool", "other tools"],
};

export function tally(steps: Mark[]): string {
  if (steps.length === 0) return "no tools";
  const counts = new Map<StepKind, number>();
  for (const step of steps) counts.set(kindOf(step), (counts.get(kindOf(step)) ?? 0) + 1);
  return [...counts]
    .sort((a, b) => b[1] - a[1])
    .map(([kind, n]) => `${n} ${words[kind][n === 1 ? 0 : 1]}`)
    .join(" · ");
}

export function turnLine(steps: Mark[]): string {
  const failed = steps.filter((step) => step.outcome === "failed").length;
  return failed === 0 ? tally(steps) : `${tally(steps)} · ${failed} failed`;
}

export function outcomeOf(step: Mark): string | undefined {
  if (step.outcome === "stopped") return "Stopped";
  if (step.outcome !== "failed") return undefined;
  return step.code == null ? "Failed" : `Exit ${step.code}`;
}

export const STEPS_KEPT = 200;

export function ago(at: number, now: number): string {
  const s = Math.floor((now - at) / 1000);
  if (s < 1) return "now";
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86_400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86_400)}d`;
}

const untilDate = new Intl.DateTimeFormat("en-GB", { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

export const untilText = (at: number): string => untilDate.format(at);

export function clock(ms: number): string {
  const at = new Date(ms);
  return `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`;
}

export function agoText(at: number, now: number): string {
  const short = ago(at, now);
  return short === "now" ? short : `${short} ago`;
}

export function inState(since: number, now: number): string {
  const m = Math.floor(Math.max(now - since, 0) / 60_000);
  if (m < 1) return "<1m";
  if (m < 60) return `${m}m`;
  if (m < 1440) return `${Math.floor(m / 60)}h ${m % 60}m`;
  return `${Math.floor(m / 1440)}d ${Math.floor((m % 1440) / 60)}h`;
}

export function took(ms: number): string {
  const s = Math.floor(ms / 1000);
  if (s < 1) return "<1s";
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}
