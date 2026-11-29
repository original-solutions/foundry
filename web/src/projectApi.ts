import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { HIDDEN, post, refused, setProjectFactory, type Priority, type ProjectFactory } from "./api";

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
export type FactoryEdit = Omit<ProjectFactory, "priority">;

/**
 * Saves a project's whole factory setting, with the login trimmed and a blank one sent as none,
 * which takes the coordinator's default; the setting the daemon answers it holds. The daemon hides
 * only strings, when its secret store cannot be read: the switch and pause it answers are what it
 * holds, and a hidden login is given as the one sent, blank when none was. A priority is sent only
 * when `priority` is given, so a save that leaves it out keeps the stored one.
 */
export async function saveProjectFactory(id: string, factory: FactoryEdit, priority?: Priority): Promise<ProjectFactory> {
  const login = factory.login.trim();
  const answer = await setProjectFactory(id, { on: factory.on, paused: factory.paused, login: login === "" ? null : login, ...(priority === undefined ? {} : { priority }) });
  return answer.login === HIDDEN ? { ...answer, login } : answer;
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
