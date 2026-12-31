import type { SessionState } from "../api";
import type { AttentionItem, AttentionKind } from "../attention/attention";
import type { SessionView } from "../fleet";
import type { FlowCard as Placed } from "./place";

export type Tone = "warn" | "err";

interface Need {
  reason: string;
  tone: Tone;
}

export type Goes = "factory" | "machine" | "storage" | "fleet" | "machines" | "settings_machines" | "settings_accounts";

interface Row {
  tone: Tone;
  word?: "project" | "machine" | "fleet";
  opens?: "lead" | "never";
  changes?: "primary" | "secondary";
  goes?: Goes;
}

const NEED: Record<AttentionKind, Row> = {
  session_waiting: { tone: "warn", opens: "lead" },
  session_stuck: { tone: "err", opens: "lead" },
  session_failed: { tone: "err", opens: "lead" },
  scheduled_over_limit: { tone: "warn", opens: "lead" },
  run_stuck: { tone: "err", opens: "never", changes: "secondary" },
  run_needs_info: { tone: "warn", opens: "never", changes: "primary" },
  setup_failed: { tone: "err", opens: "lead" },
  keyboard_held: { tone: "warn", opens: "lead" },
  factory_idle: { tone: "err", word: "project", goes: "factory" },
  gate_infra: { tone: "err", word: "project", opens: "lead" },
  foreign_claim: { tone: "err", word: "project", goes: "factory" },
  director_token_missing: { tone: "warn", word: "project", goes: "settings_machines" },
  machine_offline: { tone: "err", word: "machine", goes: "machine" },
  disk_low: { tone: "warn", word: "machine", goes: "machine" },
  cleanup_failed: { tone: "warn", word: "machine", goes: "storage" },
  update_refused: { tone: "warn", word: "machine", goes: "machine" },
  claude_logged_out: { tone: "err", word: "machine", goes: "settings_accounts" },
  gateway_unhealthy: { tone: "err", word: "machine", goes: "machine" },
  gateway_refuses_keys: { tone: "err", word: "machine", goes: "machine" },
  static_key_in_use: { tone: "err", word: "machine", goes: "machine" },
  placement_waiting: { tone: "warn", word: "fleet", goes: "machines" },
  setting_overwritten: { tone: "warn", word: "fleet", goes: "fleet" },
  removed_machine_not_revoked: { tone: "err", word: "machine", goes: "machine" },
  webhook_failing: { tone: "warn", word: "machine", goes: "machine" },
  script_failing: { tone: "warn", word: "machine", goes: "machine" },
  script_dropped: { tone: "warn", word: "machine", goes: "machine" },
};

export const rowOf = (kind: string): Row => (NEED as Partial<Record<string, Row>>)[kind] ?? { tone: "err" };

const NEEDING: Partial<Record<SessionState, { label: string; tone: Tone }>> = {
  waiting_for_you: { label: "Waiting for you", tone: "warn" },
  stuck: { label: "Stuck", tone: "err" },
  failed: { label: "Failed", tone: "err" },
};

export const TONE: Record<Tone, string> = { warn: "text-(--flow-warn)", err: "text-(--flow-err)" };

function splitWhat(what: string): { title: string; detail: string } {
  const at = what.indexOf(": ");
  return at < 0 ? { title: what, detail: what } : { title: what.slice(0, at), detail: what.slice(at + 2) };
}

export const kindWord = (item: AttentionItem) => rowOf(item.kind).word ?? (item.project ? "project" : "machine");

const firstParagraph = (text: string) => text.split(/\n\s*\n/)[0].trim();

const sessionsOf = (card: Placed) => card.workspaces.flatMap((w) => w.workspace.sessions);

const leadSession = (card: Placed) => {
  const lead = card.lead?.kind === "session" ? card.lead : undefined;
  return lead && { row: lead, view: sessionsOf(card).find((s) => s.id === lead.session) };
};

function questionOf(session: SessionView | undefined): string {
  const said = session?.said ? firstParagraph(session.said) : "";
  return said || (session?.now?.kind === "ask" ? session.now.text.trim() : "");
}

function itemReason(card: Placed, item: AttentionItem): string | undefined {
  if (item.kind === "session_waiting") {
    return questionOf(sessionsOf(card).find((s) => item.terminal !== null && s.terminal === item.terminal) ?? leadSession(card)?.view) || item.what;
  }
  if ((item.kind === "run_stuck" || item.kind === "run_needs_info") && card.run?.held !== undefined) return card.run.item.reason;
  if (item.title === undefined) return splitWhat(item.what).detail;
  return item.detail ?? (card.kind === "alert" ? undefined : item.what);
}

export function needOf(card: Placed): Need | undefined {
  const item = card.items[0];
  if (item) {
    const reason = itemReason(card, item);
    return reason === undefined ? undefined : { reason, tone: rowOf(item.kind).tone };
  }
  const lead = leadSession(card);
  const needing = lead && NEEDING[lead.row.state];
  const question = lead?.row.state === "waiting_for_you" ? questionOf(lead.view) : "";
  if (needing && question) return { reason: question, tone: needing.tone };
  if (card.run?.held !== undefined) return { reason: card.run.item.reason, tone: card.run.held === "stuck" ? "err" : "warn" };
  if (needing) return { reason: needing.label, tone: needing.tone };
  return undefined;
}

export function needTitle(card: Placed): string {
  const item = card.items[0];
  return item ? (item.title ?? splitWhat(item.what).title) : card.title;
}
