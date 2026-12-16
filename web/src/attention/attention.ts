import { closeTerminal, get, post, refused } from "../api";

export type AttentionKind =
  | "machine_offline"
  | "session_stuck"
  | "session_waiting"
  | "session_failed"
  | "keyboard_held"
  | "setup_failed"
  | "gateway_unhealthy"
  | "disk_low"
  | "placement_waiting"
  | "setting_overwritten"
  | "update_refused"
  | "run_stuck"
  | "run_needs_info"
  | "factory_idle"
  | "foreign_claim"
  | "gate_infra"
  | "skill_missing"
  | "claude_logged_out";

export interface AttentionItem {
  id: string;
  kind: AttentionKind | (string & {});
  project?: string | null;
  machine: string;
  machine_name: string;
  what: string;
  todo: string;
  terminal: string | null;
  issue_url: string | null;
  pr_url: string | null;
  retryable?: boolean;
}

export const dismissable = (item: AttentionItem) => item.kind === "setting_overwritten";

export const retryable = (item: AttentionItem) => item.kind === "run_stuck" && item.retryable === true;

export const closable = (item: AttentionItem): item is AttentionItem & { terminal: string } =>
  item.kind === "setup_failed" && item.terminal !== null;

export async function settle(item: AttentionItem): Promise<void> {
  if (closable(item)) return closeTerminal(item.terminal);
  if (retryable(item)) return retryItem(item.id);
  return dismissItem(item.id);
}

export async function allAttention(): Promise<AttentionItem[]> {
  const json = await get("/api/attention");
  return Array.isArray(json.items) ? (json.items as AttentionItem[]) : [];
}

export async function dismissItem(id: string): Promise<void> {
  const { status, json } = await post(`/api/attention/${encodeURIComponent(id)}/dismiss`);
  if (status !== 204) throw refused(status, json);
}

export async function retryItem(id: string): Promise<void> {
  const { status, json } = await post(`/api/attention/${encodeURIComponent(id)}/retry`);
  if (status !== 204) throw refused(status, json);
}
