import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { HIDDEN, post, refused, setProjectFactory, setProjectHost, type Priority, type ProjectFactory, type ProjectHost, type ProjectHostEdit } from "./api";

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
 * hides only strings, when its secret store cannot be read: the switch and pause it answers are
 * what it holds, and a hidden login is given as the one sent at its position, none when none was. A priority is sent only
 * when `priority` is given, so a save that leaves it out keeps the stored one.
 */
export async function saveProjectFactory(id: string, factory: FactoryEdit, priority?: Priority): Promise<ProjectFactory> {
  const logins = factory.logins.map((login) => login.trim()).filter((login) => login !== "");
  const answer = await setProjectFactory(id, { on: factory.on, paused: factory.paused, ...(logins.length === 0 ? {} : { logins }), ...(priority === undefined ? {} : { priority }) });
  if (!answer.logins.includes(HIDDEN) && answer.login !== HIDDEN) return answer;
  const shown = answer.logins.map((login, i) => (login === HIDDEN ? (logins[i] ?? "") : login)).filter((login) => login !== "");
  return { ...answer, logins: shown, login: shown[0] ?? "" };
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
export type HostField = "gate" | "template" | "fleet" | "login" | "vims";

/** What a host save changed and sent, which places a refusal that does not name its own field. */
export interface HostSave {
  /** The fields of the Vims block the save edited. */
  changed: { vims: boolean; template: boolean; gate: boolean };
  /** The templates sent, trimmed or not. */
  template: string;
  gate_template: string;
}

/**
 * The field a refusal belongs beside, from what its reason names and what the save changed. A
 * template name that starts with `-` is the sent one that does (the gate's first). A reason about
 * turning the host off or changing its templates is the switch's when the switch was flipped, else
 * the changed template's (the gate's first). Otherwise: the gate template, the template, the fleet
 * switch, the login; any other reason is the Vims switch's.
 */
export function hostRefusalField(reason: string, save: HostSave): HostField {
  const text = reason.toLowerCase();
  if (text.includes("a template name starts with `-`")) return save.gate_template.startsWith("-") ? "gate" : "template";
  if (text.includes("off or change its templates")) {
    if (save.changed.vims) return "vims";
    if (save.changed.gate) return "gate";
    return save.changed.template ? "template" : "vims";
  }
  if (text.includes("gate template")) return "gate";
  if (text.includes("template")) return "template";
  if (text.includes("fleet switch")) return "fleet";
  if (text.includes("login")) return "login";
  return "vims";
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
