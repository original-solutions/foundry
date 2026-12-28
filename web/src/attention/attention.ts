import { closeTerminal, get, post, refused } from "../api";
import type { AttentionItem as GeneratedItem, AttentionKind } from "../generated/rest";
import { localTimes } from "../localTimes";

export type { AttentionKind } from "../generated/rest";

export type AttentionItem = Omit<GeneratedItem, "kind"> & { kind: AttentionKind | (string & {}) };

export const dismissable = (item: AttentionItem) => item.kind === "setting_overwritten";

export const retryable = (item: AttentionItem) => item.kind === "run_stuck" && item.retryable === true;

export function runOfItem(item: AttentionItem): string | undefined {
  const colon = item.id.indexOf(":");
  return colon < 0 ? undefined : item.id.slice(colon + 1).split(":")[0];
}

export const closable = (item: AttentionItem): item is AttentionItem & { terminal: string } =>
  item.kind === "setup_failed" && item.terminal !== null;

export async function settle(item: AttentionItem): Promise<void> {
  if (closable(item)) return closeTerminal(item.terminal);
  if (retryable(item)) return retryItem(item.id);
  return dismissItem(item.id);
}

export async function allAttention(): Promise<AttentionItem[]> {
  const json = await get("/api/attention");
  if (!Array.isArray(json.items)) return [];
  return (json.items as AttentionItem[]).map((item) => ({
    ...item,
    what: localTimes(item.what),
    todo: localTimes(item.todo),
    ...(item.title === undefined ? {} : { title: localTimes(item.title) }),
    ...(item.detail === undefined ? {} : { detail: localTimes(item.detail) }),
  }));
}

async function hold(id: string, verb: "dismiss" | "restore"): Promise<void> {
  const { status, json } = await post(`/api/attention/${encodeURIComponent(id)}/${verb}`);
  if (status !== 204) throw refused(status, json);
}

export const dismissItem = (id: string) => hold(id, "dismiss");

export const restoreItem = (id: string) => hold(id, "restore");

export const RETRY_SENT = "Retry sent. The factory takes the issue up on its next pass.";

export async function retryItem(id: string): Promise<void> {
  const { status, json } = await post(`/api/attention/${encodeURIComponent(id)}/retry`);
  if (status !== 204) throw refused(status, json);
}

export async function sendItem(id: string, text?: string): Promise<void> {
  const { status, json } = await post(`/api/attention/${encodeURIComponent(id)}/send`, text === undefined ? undefined : { text });
  if (status !== 204) throw refused(status, json);
}

export async function leaveItem(id: string): Promise<void> {
  const { status, json } = await post(`/api/attention/${encodeURIComponent(id)}/leave`);
  if (status !== 204) throw refused(status, json);
}
