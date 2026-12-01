import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { post, refused, setProjectFactory, setProjectHost, type Priority, type ProjectFactory, type ProjectHost, type ProjectHostEdit } from "./api";

/**
 * Adds a project through the daemon, which sends it to the acting coordinator, under `id`; its
 * id as the daemon answers it.
 */
export async function addProject({ name, repo, id }: { name: string; repo: string; id: string }): Promise<string> {
  const { status, json } = await post("/api/projects", { name, repo, id });
  if (status !== 201) throw refused(status, json);
  return String(json.id);
}

/** Removes a project; the daemon refuses while a live workspace it knows of was made from it. */
export async function removeProject(id: string): Promise<void> {
  const { status, json } = await post(`/api/projects/${id}/remove`);
  if (status !== 204) throw refused(status, json);
}

/** A project's factory setting as a save sends it: with no priority, so the daemon keeps the stored one. */
export interface FactoryEdit {
  on: boolean;
  paused: boolean;
  logins: string[];
}

/** The logins typed in a text field: split on commas and whitespace, blanks dropped, in order. */
export function parseLogins(text: string): string[] {
  return text.split(/[\s,]+/).filter((login) => login !== "");
}

/** The logins as one text field shows them, in order. */
export const showLogins = (logins: string[]): string => logins.join(", ");

/** Whether two lists name the same logins in the same order. */
export const sameLogins = (a: string[], b: string[]): boolean => a.length === b.length && a.every((login, i) => login === b[i]);

/**
 * Saves a project's whole factory setting, with each login trimmed and blanks dropped. No login at
 * all is sent as no `logins` field, which takes the coordinator's default: a turn-on that names none
 * is carried to the coordinator as it was sent, and one on the previous release refuses a field it
 * does not know. The setting the daemon answers it holds. The daemon
 * gives only strings as unreadable, and says so (`unreadable`), when its secret store cannot be read:
 * the switch and pause it answers are what it holds, and each login is then the one sent at its
 * position, none when none was, and the default login the daemon named (which is no secret) when a
 * turn-on sent none. A priority is sent only when `priority` is given, so a save that leaves it out
 * keeps the stored one. `held` is the priority the caller holds for the project; it is used only
 * when the answer is unreadable and no priority was sent, and the priority then given back is the
 * one sent, else `held`, else the answer's.
 */
export async function saveProjectFactory(id: string, factory: FactoryEdit, priority?: Priority, held?: Priority): Promise<ProjectFactory> {
  const logins = factory.logins.map((login) => login.trim()).filter((login) => login !== "");
  const { factory: answer, unreadable, defaultLogin } = await setProjectFactory(id, { on: factory.on, paused: factory.paused, ...(logins.length === 0 ? {} : { logins }), ...(priority === undefined ? {} : { priority }) });
  if (!unreadable) return answer;
  const shown = logins.length === 0 && defaultLogin !== undefined ? [defaultLogin] : answer.logins.map((_, i) => logins[i] ?? "").filter((login) => login !== "");
  return { ...answer, logins: shown, login: shown[0] ?? "", priority: priority ?? held ?? answer.priority };
}

/** The field of a project's factory setting a refusal is shown beside. */
export type FactoryField = "logins" | "on" | "paused" | "priority";

/**
 * The field of the project's factory setting a refusal belongs beside, from the key of the field
 * the daemon says it names (`ApiError.field`). Never from the refusal's words. A refusal that names
 * no field (a coordinator that predates it, or a refusal such as a 503 that is no setting's) or one
 * this setting has no field for is `undefined`.
 */
export function factoryRefusalField(field: string | undefined): FactoryField | undefined {
  switch (field) {
    case "logins":
    case "login":
      return "logins";
    case "on":
    case "paused":
    case "priority":
      return field;
    default:
      return undefined;
  }
}

/** A project's host as the Projects page reads it from its two switches: the fleet's `factory:<project>` and Vims's `host:<project>`. */
export type Host = "fleet" | "Vims" | "none" | "both";

/** The host the two switches say; it is stored nowhere. */
export function projectHost(fleetOn: boolean, vimsOn: boolean): Host {
  if (fleetOn && vimsOn) return "both";
  return fleetOn ? "fleet" : vimsOn ? "Vims" : "none";
}

/** Saves a project's whole Vims host setting, with the templates trimmed and no login (the coordinator writes it at turn-on and refuses an edited one). The setting the coordinator answers it holds. */
export async function saveProjectHost(id: string, edit: ProjectHostEdit): Promise<ProjectHost> {
  return setProjectHost(id, { ...edit, template: edit.template.trim(), gate_template: edit.gate_template.trim() });
}

/** The field of a project's Vims block a coordinator refusal is shown beside. */
export type HostField = "gate" | "template" | "fleet" | "login" | "vims" | "paused";

/**
 * The field of the project's Vims block a refusal belongs beside, from the key of the field the
 * daemon says it names (`ApiError.field`). Never from the refusal's words. A refusal that names no
 * field, or one this block has no row for (a coordinator on protocol 9 or older names none), is
 * `undefined`, and the page shows it at the top of the block.
 */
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

/**
 * A new random v4 UUID. Made from `crypto.getRandomValues`, since `crypto.randomUUID` exists only
 * in a secure context, and the UI opened over a machine's plain-http Tailscale address is not one.
 */
export function newId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

/**
 * A list's Remove, which asks once more before it sends: the project whose Remove was clicked once
 * and waits to be confirmed, and the remove itself, which ends the asking however it ends.
 */
export function useRemoval() {
  const [confirming, setConfirming] = useState<string | null>(null);
  const remove = useMutation({ mutationFn: removeProject, onSettled: () => setConfirming(null) });
  return { confirming, setConfirming, remove };
}

/** A list's Remove in hand. */
export type Removal = ReturnType<typeof useRemoval>;
