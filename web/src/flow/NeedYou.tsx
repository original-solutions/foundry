import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import type { SessionState } from "../api";
import { closable, dismissable, retryable, retryItem, settle, type AttentionItem } from "../attention/attention";
import { useShell } from "../pages";
import { flowAttentionKey } from "./attention";
import type { FlowCard as Placed, FlowWorkspace } from "./place";
import { stripLabel } from "./SlotsStrip";

export type Tone = "warn" | "err";

export interface Need {
  reason: string;
  tone: Tone;
}

const WARN = new Set(["session_waiting", "run_needs_info", "keyboard_held", "disk_low", "update_refused", "placement_waiting", "setting_overwritten"]);

const FACTORY_SETTINGS = new Set(["factory_idle", "gate_infra", "foreign_claim"]);
const MACHINE_SETTINGS = new Set(["machine_offline", "disk_low", "update_refused", "claude_logged_out", "gateway_unhealthy", "skill_missing"]);
const FLEET = new Set(["placement_waiting", "setting_overwritten"]);

const NEEDING: Partial<Record<SessionState, { label: string; tone: Tone }>> = {
  waiting_for_you: { label: "Waiting for you", tone: "warn" },
  stuck: { label: "Stuck", tone: "err" },
  failed: { label: "Failed", tone: "err" },
};

export const TONE: Record<Tone, string> = { warn: "text-(--flow-warn)", err: "text-(--flow-err)" };

export function splitWhat(what: string): { title: string; detail: string } {
  const at = what.indexOf(": ");
  return at < 0 ? { title: what, detail: what } : { title: what.slice(0, at), detail: what.slice(at + 2) };
}

export const kindWord = (item: AttentionItem): "project" | "machine" | "fleet" => (item.project ? "project" : FLEET.has(item.kind) ? "fleet" : "machine");

const firstParagraph = (text: string) => text.split(/\n\s*\n/)[0].trim();

const sessionsOf = (card: Placed) => card.workspaces.flatMap((w) => w.workspace.sessions);

const leadSession = (card: Placed) => {
  const lead = card.lead?.kind === "session" ? card.lead : undefined;
  return lead && { row: lead, view: sessionsOf(card).find((s) => s.id === lead.session) };
};

function itemReason(card: Placed, item: AttentionItem): string {
  if (item.kind === "session_waiting") {
    const said = (sessionsOf(card).find((s) => item.terminal !== null && s.terminal === item.terminal) ?? leadSession(card)?.view)?.said;
    return said && firstParagraph(said) ? firstParagraph(said) : item.what;
  }
  if ((item.kind === "run_stuck" || item.kind === "run_needs_info") && card.run?.held !== undefined) return card.run.item.reason;
  return splitWhat(item.what).detail;
}

export function needOf(card: Placed): Need | undefined {
  const item = card.items[0];
  if (item) return { reason: itemReason(card, item), tone: WARN.has(item.kind) ? "warn" : "err" };
  const lead = leadSession(card);
  const needing = lead && NEEDING[lead.row.state];
  if (lead && needing) {
    const said = lead.row.state === "waiting_for_you" && lead.view?.said ? firstParagraph(lead.view.said) : "";
    return { reason: said || needing.label, tone: needing.tone };
  }
  if (card.run?.held !== undefined) return { reason: card.run.item.reason, tone: card.run.held === "stuck" ? "err" : "warn" };
  return undefined;
}

export function needTitle(card: Placed): string {
  const item = card.items[0];
  return item ? splitWhat(item.what).title : card.title;
}

const CHIP = "rounded px-1 font-flow-mono text-[10px] font-medium";

export function AlertHead({ item, projectChip }: { item: AttentionItem; projectChip: ReactNode }) {
  return (
    <div className="flex items-center gap-2">
      {item.project ? projectChip : <span className={`${CHIP} bg-(--flow-raised) text-(--flow-muted)`}>{stripLabel(item.machine_name)}</span>}
      <span className="text-[11px] text-(--flow-muted)">{kindWord(item)}</span>
    </div>
  );
}

const BUTTON = "inline-flex h-[26px] items-center rounded-[5px] px-2.5 text-xs font-semibold";
const look = (primary: boolean) => `${BUTTON} ${primary ? "bg-(--flow-accent) text-(--flow-on-accent)" : "bg-(--flow-raised) text-(--flow-text)"}`;

const fleetWorkspace = (card: Placed): FlowWorkspace | undefined => card.workspaces.find((w) => w.machine?.workspaces.some((x) => x.id === w.workspace.id) === true);

function useSettle(run: (item: AttentionItem) => Promise<void>) {
  const client = useQueryClient();
  return useMutation({ mutationFn: run, onSettled: () => client.invalidateQueries({ queryKey: flowAttentionKey }) });
}

export function NeedActions({ card }: { card: Placed }) {
  const { openChanges } = useShell();
  const settling = useSettle(settle);
  const retrying = useSettle((item) => retryItem(item.id));
  const item = card.items[0];
  const kind = item?.kind;
  const terminal = item?.terminal ?? card.lead?.terminal;
  const workspace = kind === "run_stuck" || kind === "run_needs_info" ? fleetWorkspace(card) : undefined;
  const retry = item !== undefined && retryable(item);
  const settings = kind === undefined ? undefined : FACTORY_SETTINGS.has(kind) ? "factory" : MACHINE_SETTINGS.has(kind) ? "machine" : kind === "setting_overwritten" ? "fleet" : undefined;
  const machines = kind === "placement_waiting";
  const changesPrimary = kind === "run_needs_info";
  const otherPrimary = retry || settings !== undefined || machines || (changesPrimary && workspace !== undefined);
  const busy = settling.isPending || retrying.isPending;
  const parts: ReactNode[] = [];
  if (terminal)
    parts.push(
      <Link key="open" to="/terminals/$terminalId" params={{ terminalId: terminal }} className={look(!otherPrimary)}>
        Open
      </Link>,
    );
  if (retry)
    parts.push(
      <button key="retry" type="button" disabled={busy} onClick={() => retrying.mutate(item)} className={look(true)}>
        Retry
      </button>,
    );
  if (workspace)
    parts.push(
      <button key="changes" type="button" onClick={() => openChanges(workspace.workspace.id)} className={look(changesPrimary)}>
        Changes
      </button>,
    );
  if (item && settings === "factory")
    parts.push(
      <Link key="settings" to="/settings/$category" params={{ category: "factory" }} className={look(true)}>
        Open Settings
      </Link>,
    );
  if (item && settings === "machine")
    parts.push(
      <Link key="settings" to="/settings/machines/$machine" params={{ machine: item.machine }} className={look(true)}>
        Open Settings
      </Link>,
    );
  if (settings === "fleet")
    parts.push(
      <Link key="settings" to="/settings" className={look(true)}>
        Open Settings
      </Link>,
    );
  if (machines)
    parts.push(
      <Link key="machines" to="/machines" className={look(true)}>
        Open Machines
      </Link>,
    );
  if (item && closable(item))
    parts.push(
      <button key="close" type="button" disabled={busy} onClick={() => settling.mutate(item)} className={look(false)}>
        Close terminal
      </button>,
    );
  if (item && dismissable(item))
    parts.push(
      <button key="dismiss" type="button" disabled={busy} onClick={() => settling.mutate(item)} className={look(false)}>
        Dismiss
      </button>,
    );
  if (parts.length === 0) return null;
  return (
    <div data-actions className="flex flex-wrap gap-1.5 pt-1">
      {parts}
    </div>
  );
}
