import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { post, refused, refusedField, setProjectFactory, setProjectHost, type Priority, type ProjectFactory, type ProjectHost, type ProjectHostEdit } from "./api";
import type { FollowsAsk } from "./generated/rest";
import type { MergeQueue } from "./generated/wire";
import { repoAddress } from "./repoAddress";

export const repoUnread = (error: unknown): boolean => refusedField(error, ["repo"]) !== undefined;

export async function addProject({ name, repo, login, id, anyway, signal }: { name: string; repo: string; login?: string; id: string; anyway: boolean; signal?: AbortSignal }): Promise<string> {
  const { status, json } = await post("/api/projects", { name, repo: repoAddress(repo), id, ...(login !== undefined && { login }), ...(!anyway && { check: true }) }, { signal });
  if (status !== 201) throw refused(status, json);
  return String(json.id);
}

export async function downloadProject(id: string): Promise<void> {
  const { status, json } = await post(`/api/projects/${encodeURIComponent(id)}/download`);
  if (status !== 200) throw refused(status, json);
}

export async function removeProject(id: string): Promise<void> {
  const { status, json } = await post(`/api/projects/${id}/remove`);
  if (status !== 204) throw refused(status, json);
}

export async function renameProject(id: string, name: string): Promise<void> {
  const { status, json } = await post(`/api/projects/${id}/rename`, { name });
  if (status !== 204) throw refused(status, json);
}

export interface FactoryEdit {
  on: boolean;
  paused: boolean;
  logins: string[];
  director?: string;
  merge_queue?: MergeQueue;
  release_manager?: boolean;
  machines?: string[];
  model?: string;
  effort?: string;
  builder?: string;
  council_gate?: string;
  council_first?: boolean;
  follows?: FollowsAsk;
}

export function parseLogins(text: string): string[] {
  return text.split(/[\s,]+/).filter((login) => login !== "");
}

export const showLogins = (logins: string[]): string => logins.join(", ");

type Switch = { on: boolean; paused: boolean };

export const factoryReads = (f: Switch): boolean => f.on && !f.paused;

export const factorySwitch = (f: Switch, turnOn: boolean): Switch => (turnOn ? { on: true, paused: false } : { on: f.on, paused: true });

export const overflowReads = (h: Switch): boolean => h.on && !h.paused;

export const overflowSwitch = (turnOn: boolean): Switch => ({ on: turnOn, paused: false });

export const loginKey = (login: string) => login.trim().toLowerCase();

export const sameLogins = (a: string[], b: string[]): boolean => a.length === b.length && a.every((login, i) => loginKey(login) === loginKey(b[i]));

export type HeldFactory = { priority?: Priority; director?: string; merge_queue?: MergeQueue; machines?: string[]; model?: string; effort?: string; builder?: string; council_gate?: string; council_first?: boolean };

const kept = <K extends string>(key: K, known: string | undefined, masked: string | undefined): Partial<Record<K, string>> => {
  const value = known ?? (masked === undefined ? undefined : "");
  return value === undefined ? {} : ({ [key]: value } as Record<K, string>);
};

export async function saveProjectFactory(id: string, factory: FactoryEdit, priority?: Priority, held: HeldFactory = {}): Promise<ProjectFactory> {
  const logins = factory.logins.map((login) => login.trim()).filter((login) => login !== "");
  const director = factory.director?.trim();
  const model = factory.model?.trim();
  const effort = factory.effort?.trim();
  const { factory: answer, unreadable, default_login } = await setProjectFactory(id, {
    on: factory.on,
    paused: factory.paused,
    ...(logins.length === 0 ? {} : { logins }),
    ...(priority === undefined ? {} : { priority }),
    ...(director === undefined ? {} : { director }),
    ...(factory.merge_queue === undefined ? {} : { merge_queue: factory.merge_queue }),
    ...(factory.release_manager === undefined ? {} : { release_manager: factory.release_manager }),
    ...(factory.machines === undefined ? {} : { machines: factory.machines }),
    ...(model === undefined ? {} : { model }),
    ...(effort === undefined ? {} : { effort }),
    ...(factory.builder === undefined ? {} : { builder: factory.builder }),
    ...(factory.council_gate === undefined ? {} : { council_gate: factory.council_gate }),
    ...(factory.council_first === undefined ? {} : { council_first: factory.council_first }),
    ...(factory.follows === undefined ? {} : { follows: factory.follows }),
  });
  if (!unreadable) return answer;
  const shown = logins.length === 0 && default_login !== undefined ? [default_login] : answer.logins.map((_, i) => logins[i] ?? "").filter((login) => login !== "");
  const keptQueue = factory.merge_queue ?? held.merge_queue ?? (answer.merge_queue === undefined ? undefined : "off");
  const keptDirector = director ?? held.director ?? (answer.director === undefined ? undefined : "");
  const keptMachines = factory.machines ?? held.machines ?? answer.machines;
  const keptFirst = factory.council_first ?? held.council_first ?? answer.council_first;
  return {
    ...answer,
    logins: shown,
    login: shown[0] ?? "",
    priority: priority ?? held.priority ?? answer.priority,
    ...(keptDirector === undefined ? {} : { director: keptDirector }),
    ...(keptMachines === undefined ? {} : { machines: keptMachines }),
    ...kept("model", model ?? held.model, answer.model),
    ...kept("effort", effort ?? held.effort, answer.effort),
    ...kept("builder", factory.builder ?? held.builder, answer.builder),
    ...(kept("council_gate", factory.council_gate ?? held.council_gate, answer.council_gate) as Pick<ProjectFactory, "council_gate">),
    ...(keptFirst === undefined ? {} : { council_first: keptFirst }),
    ...(keptQueue === undefined ? {} : { merge_queue: keptQueue }),
  };
}

export type FactoryField = "logins" | "on" | "paused" | "priority" | "director" | "merge_queue" | "release_manager" | "machines" | "model" | "effort" | "builder" | "council_gate" | "council_first" | "follows";

export function factoryRefusalField(field: string | undefined): FactoryField | undefined {
  switch (field) {
    case "logins":
    case "login":
      return "logins";
    case "on":
    case "paused":
    case "priority":
    case "director":
    case "merge_queue":
    case "release_manager":
    case "machines":
    case "model":
    case "effort":
    case "builder":
    case "council_gate":
    case "council_first":
    case "follows":
      return field;
    default:
      return undefined;
  }
}

export async function saveProjectHost(id: string, edit: ProjectHostEdit): Promise<ProjectHost> {
  return setProjectHost(id, { ...edit, template: edit.template.trim(), gate_template: edit.gate_template.trim() });
}

type Claims = { on: boolean; logins: string[] };

const vimsLoginAlone = (logins: string[], vimsLogin: string | undefined) =>
  vimsLogin !== undefined && loginKey(vimsLogin) !== "" && sameLogins(logins, [vimsLogin]);

export const pausedHostBlocks = (host: Switch | undefined, stored: Claims, next: Claims, vimsLogin?: string): boolean =>
  host !== undefined &&
  host.on &&
  !overflowReads(host) &&
  next.on &&
  !vimsLoginAlone(next.logins, vimsLogin) &&
  !(stored.on && sameLogins(stored.logins, next.logins));

export const pausedHostOff = (host: { template: string; gate_template: string }): ProjectHostEdit => ({ ...overflowSwitch(false), template: host.template, gate_template: host.gate_template });

export async function saveFactoryPastHost(id: string, host: ProjectHost | undefined, stored: Claims, next: FactoryEdit, held: HeldFactory = {}, vimsLogin?: string): Promise<ProjectFactory> {
  if (host && pausedHostBlocks(host, stored, next, vimsLogin)) await saveProjectHost(id, pausedHostOff(host));
  return saveProjectFactory(id, next, undefined, held);
}

export type HostField = "gate" | "template" | "fleet" | "login" | "vims" | "paused";

export function hostRefusalField(field: string | undefined): HostField | undefined {
  switch (field) {
    case "gate_template":
      return "gate";
    case "template":
      return "template";
    case "factory":
      return "fleet";
    case "login":
      return "login";
    case "on":
      return "vims";
    case "paused":
      return "paused";
    default:
      return undefined;
  }
}

export function newId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export function useRemoval() {
  const [confirming, setConfirming] = useState<string | null>(null);
  const remove = useMutation({ mutationFn: removeProject, onSettled: () => setConfirming(null) });
  return { confirming, setConfirming, remove };
}

export type Removal = ReturnType<typeof useRemoval>;

export function useRenaming() {
  const [renaming, setRenaming] = useState<string | null>(null);
  const [name, setName] = useState("");
  const rename = useMutation({ mutationFn: ({ id, name }: { id: string; name: string }) => renameProject(id, name), onSuccess: () => setRenaming(null) });
  return { renaming, setRenaming, name, setName, rename };
}

export type Renaming = ReturnType<typeof useRenaming>;
