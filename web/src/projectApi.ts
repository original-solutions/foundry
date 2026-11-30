import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { HIDDEN, post, refused, setProjectFactory, setProjectHost, type Priority, type ProjectFactory, type ProjectHost, type ProjectHostEdit } from "./api";

export async function addProject({ name, repo, id }: { name: string; repo: string; id: string }): Promise<string> {
  const { status, json } = await post("/api/projects", { name, repo, id });
  if (status !== 201) throw refused(status, json);
  return String(json.id);
}

export async function removeProject(id: string): Promise<void> {
  const { status, json } = await post(`/api/projects/${id}/remove`);
  if (status !== 204) throw refused(status, json);
}

export interface FactoryEdit {
  on: boolean;
  paused: boolean;
  logins: string[];
}

export function parseLogins(text: string): string[] {
  return text.split(/[\s,]+/).filter((login) => login !== "");
}

export const showLogins = (logins: string[]): string => logins.join(", ");

export const sameLogins = (a: string[], b: string[]): boolean => a.length === b.length && a.every((login, i) => login === b[i]);

export async function saveProjectFactory(id: string, factory: FactoryEdit, priority?: Priority): Promise<ProjectFactory> {
  const logins = factory.logins.map((login) => login.trim()).filter((login) => login !== "");
  const answer = await setProjectFactory(id, { on: factory.on, paused: factory.paused, ...(logins.length === 0 ? {} : { logins }), ...(priority === undefined ? {} : { priority }) });
  if (!answer.logins.includes(HIDDEN) && answer.login !== HIDDEN) return answer;
  const shown = answer.logins.map((login, i) => (login === HIDDEN ? (logins[i] ?? "") : login)).filter((login) => login !== "");
  return { ...answer, logins: shown, login: shown[0] ?? "" };
}

export type Host = "fleet" | "Vims" | "none" | "both";

export function projectHost(fleetOn: boolean, vimsOn: boolean): Host {
  if (fleetOn && vimsOn) return "both";
  return fleetOn ? "fleet" : vimsOn ? "Vims" : "none";
}

export async function saveProjectHost(id: string, edit: ProjectHostEdit): Promise<ProjectHost> {
  return setProjectHost(id, { ...edit, template: edit.template.trim(), gate_template: edit.gate_template.trim() });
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
