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

const kindName: Record<AttentionKind, [one: string, several: string]> = {
  machine_offline: ["Machine offline", "machines offline"],
  session_stuck: ["Session stuck", "sessions stuck"],
  session_waiting: ["Waiting for you", "sessions waiting for you"],
  session_failed: ["Session failed", "sessions failed"],
  keyboard_held: ["You hold the keyboard", "keyboards you hold"],
  setup_failed: ["Setup failed", "setups failed"],
  gateway_unhealthy: ["Gateway unhealthy", "gateways unhealthy"],
  disk_low: ["Disk low", "machines low on disk"],
  placement_waiting: ["Placement waiting", "placements waiting"],
  setting_overwritten: ["Setting overwritten", "settings overwritten"],
  update_refused: ["Update refused", "updates refused"],
  run_stuck: ["Run stuck", "runs stuck"],
  run_needs_info: ["Run needs info", "runs need info"],
  factory_idle: ["Factory idle", "factories idle"],
  foreign_claim: ["Foreign claim", "foreign claims"],
  gate_infra: ["Gate could not run", "gates could not run"],
  skill_missing: ["Skill missing", "skills missing"],
  claude_logged_out: ["Claude Code logged out", "machines logged out"],
};

export function heading(kind: string, count: number): string {
  const name = kindName[kind as AttentionKind] as [string, string] | undefined;
  if (count === 1) return name?.[0] ?? kind;
  return `${count} ${name?.[1] ?? kind}`;
}

export interface AttentionGroup {
  key: string;
  kind: string;
  items: AttentionItem[];
  todo: string | null;
  machine_name: string | null;
}

export function byTodo(items: AttentionItem[]): AttentionGroup[] {
  const groups = new Map<string, AttentionGroup>();
  for (const item of items) {
    const key = JSON.stringify([item.kind, item.todo]);
    const group = groups.get(key);
    if (group) group.items.push(item);
    else groups.set(key, { key, kind: item.kind, items: [item], todo: item.todo, machine_name: null });
  }
  return [...groups.values()].map((group) => ({ ...group, machine_name: shared(group.items.map((item) => item.machine_name)) }));
}

const shared = (values: string[]) => (values.every((value) => value === values[0]) ? values[0] : null);

export const firstLine = (text: string) => text.split("\n", 1)[0];

export function collapsed(text: string): string {
  const lines = text.split("\n");
  const head = lines[0];
  const colon = head.indexOf(": ");
  const blank = lines.findIndex((line, i) => i > 0 && line.trim() === "");
  const reason = blank < 0 ? undefined : lines.slice(blank + 1).find((line) => line.trim() !== "");
  return colon < 0 || reason === undefined ? head : head.slice(0, colon + 2) + reason.trim();
}

export const aboutASession = (item: AttentionItem) => item.kind === "session_waiting" || item.kind === "session_stuck" || item.kind === "session_failed";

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

export async function attentionItems(): Promise<AttentionItem[]> {
  return (await allAttention()).filter((item) => !aboutASession(item));
}

export async function dismissItem(id: string): Promise<void> {
  const { status, json } = await post(`/api/attention/${encodeURIComponent(id)}/dismiss`);
  if (status !== 204) throw refused(status, json);
}

export async function retryItem(id: string): Promise<void> {
  const { status, json } = await post(`/api/attention/${encodeURIComponent(id)}/retry`);
  if (status !== 204) throw refused(status, json);
}
