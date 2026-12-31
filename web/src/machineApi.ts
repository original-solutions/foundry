import { get, post, refused, type Limits } from "./api";
import type { MachineLink } from "./generated/rest";
import { plural } from "./labels";
import { limitFields, type LimitKey } from "./machineLimits";

export async function renameMachine({ id, name }: { id: string; name: string }): Promise<void> {
  const { status, json } = await post(`/api/machines/${id}/rename`, { name });
  if (status !== 204) throw refused(status, json);
}

const gbShown = (bytes: number) => Number((bytes / 1e9).toFixed(3));

const phrases: Record<LimitKey, (l: Limits) => string> = {
  max_sessions: (l) => `at most ${plural(l.max_sessions, "session")}`,
  max_load_per_core: (l) => `load ${l.max_load_per_core} per core`,
  min_free_disk_gb: (l) => `${gbShown(l.min_free_disk)} GB disk free`,
};

export const limitsText = (l: Limits) => {
  const set = limitFields.filter((f) => f.read(l) !== "").map((f) => phrases[f.key](l));
  if (set.length === 0) return "No limits";
  const text = set.join(" · ");
  return text[0].toUpperCase() + text.slice(1);
};

export const sessionsPaused = (l: Limits | undefined) => l?.max_sessions === 0;

export const isPaused = (m: { paused?: boolean; limits?: Limits }) => m.paused === true || sessionsPaused(m.limits);

export async function pauseMachine({ id, paused }: { id: string; paused: boolean }): Promise<void> {
  const { status, json } = await post(`/api/machines/${id}/pause`, { paused });
  if (status !== 204) throw refused(status, json);
}

export type LimitNumbers = Record<LimitKey, number | null>;

export type LimitsAction = { fields: LimitNumbers } | "clear";

const asNumber = (text: string) => (text.trim() === "" ? null : Number(text));

export const limitNumbers = (t: Record<LimitKey, string>): LimitNumbers => ({ max_sessions: asNumber(t.max_sessions), max_load_per_core: asNumber(t.max_load_per_core), min_free_disk_gb: asNumber(t.min_free_disk_gb) });

export async function sendLimits({ id, action }: { id: string; action: LimitsAction }): Promise<void> {
  const { status, json } = action === "clear" ? await post(`/api/machines/${id}/limits/clear`) : await post(`/api/machines/${id}/limits`, action.fields);
  if (status !== 204) throw refused(status, json);
}

export async function sendFleetLimits(fields: LimitNumbers): Promise<void> {
  const { status, json } = await post("/api/machines/limits", fields);
  if (status !== 204) throw refused(status, json);
}

export async function removeMachine(id: string): Promise<void> {
  const { status, json } = await post(`/api/machines/${encodeURIComponent(id)}/remove`);
  if (status !== 204) throw refused(status, json);
}

export interface Added {
  name: string;
  command: string;
  expiresInSecs: number;
  address: string;
}

export async function addMachine(name: string): Promise<Added> {
  const { status, json } = await post("/api/machines/add", { name });
  if (status !== 201) throw refused(status, json);
  return { name, command: String(json.command), expiresInSecs: Number(json.expires_in_secs), address: String(json.address) };
}

export async function movePriority(order: string[]): Promise<void> {
  const { status, json } = await post("/api/machines/priority", { order });
  if (status !== 204) throw refused(status, json);
}

export async function machineLink(id: string): Promise<MachineLink> {
  return (await get(`/api/machines/${encodeURIComponent(id)}/link`)) as MachineLink;
}

export async function checkMachine(id: string): Promise<{ reached: boolean; why: string | null }> {
  const { status, json } = await post(`/api/machines/${encodeURIComponent(id)}/check`);
  if (status !== 200) throw refused(status, json);
  return { reached: json.reached === true, why: typeof json.why === "string" ? json.why : null };
}
