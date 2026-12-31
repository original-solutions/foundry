import type { IssueKey, Project } from "../api";
import { retryable } from "../attention/attention";
import { issueShown } from "../factory";
import { rowLook } from "./cardText";
import { kindWord, rowOf, type Tone } from "./needText";
import { blockersOf, type FlowCard, QUIET } from "./place";

export function heldBackBy(card: FlowCard, next: FlowCard[], projects: Project[]): FlowCard[] {
  if (card.issue === undefined || card.project === undefined) return [];
  const key = `${card.project}#${card.issue}`;
  return next.filter((one) => blockersOf(one, projects).has(key));
}

const HELD = { stuck: { text: "Stuck", tone: "err" }, needs_info: { text: "Needs info", tone: "warn" } } as const;

export function askWord(card: FlowCard): { text: string; tone: Tone | undefined } {
  if (card.run?.held !== undefined) return HELD[card.run.held];
  const item = card.items[0];
  if (card.lead) {
    const { label } = rowLook(card.lead, card, 0);
    const state = card.lead.state;
    return { text: label, tone: state === "failed" || state === "stuck" ? "err" : state === "waiting_for_you" ? "warn" : undefined };
  }
  if (item === undefined) return { text: "Idle", tone: undefined };
  const word = kindWord(item);
  return { text: word.charAt(0).toUpperCase() + word.slice(1), tone: rowOf(item.kind).tone };
}

export const isQuiet = (card: FlowCard): boolean => card.kind === "manual" && card.items.length === 0 && card.lead?.kind === "session" && QUIET.includes(card.lead.state);

export function todosOf(card: FlowCard): string[] {
  if (isQuiet(card) && card.unlistedPrOpen) return ["No run lists this factory workspace; its pull request is still open."];
  if (isQuiet(card)) return ["Nothing runs here, and no pull request is ready for review."];
  return [...new Set(card.items.map((item) => item.todo).filter((todo) => todo !== ""))];
}

export function answerAt(card: FlowCard): { issue: IssueKey; url: string; words: string } | undefined {
  const held = card.run?.held;
  if (held === undefined || card.issue === undefined || card.issueUrl === undefined || card.items.some(retryable)) return undefined;
  return { issue: card.issue, url: card.issueUrl, words: `${held === "needs_info" ? "Answer on" : "Open"} ${issueShown(card.issue)}` };
}

export function stepFrom(need: FlowCard[], at: string, spot: number, by: 1 | -1): FlowCard | undefined {
  const here = need.findIndex((card) => card.key === at);
  if (here >= 0) return need[here + by];
  if (need.length === 0) return undefined;
  return by === 1 ? need[Math.min(spot, need.length - 1)] : need[Math.min(spot, need.length) - 1];
}
