import type { QueryClient } from "@tanstack/react-query";
import { EFFORTS, type SessionProvider } from "./accounts";
import { ApiError, createWorkspace, sendWorkspaceFile, startSession, startShell, type Capabilities, type MachineHeld, type SessionPick, type Placing, type SharedSettings, type Where } from "./api";
import type { IdentityKey } from "./generated/wire";
import { onGithub } from "./integrations";
import { takesStartChoices } from "./machineAccess";
import { placementsKey } from "./placement/placementsRead";

export class SessionNotStarted extends ApiError {}

export class FileNotSent extends Error {}

export interface CreateInput {
  project: string;
  base: string;
  name: string;
  where: Placing;
  model: string;
  prompt?: string;
  files?: File[];
  then?: string[];
  pr?: number;
  effort?: string;
  provider?: SessionProvider;
  account?: IdentityKey;
  tryAgain?: boolean;
  capabilities?: Record<string, Capabilities>;
  here?: string;
}

export function effortTaken(machine: string | undefined, { capabilities = {}, here }: { capabilities?: Record<string, Capabilities>; here?: string }): boolean {
  if (machine === undefined || machine === "choose") return true;
  return machine !== "vims" && takesStartChoices({ id: machine }, capabilities, here);
}

function knownEffort(effort: string | undefined): string | undefined {
  return effort !== undefined && EFFORTS.includes(effort) ? effort : undefined;
}

const startsOn = (input: CreateInput): Exclude<SessionProvider, "claude"> | undefined => (input.provider !== "claude" && (input.where.on === "here" || input.where.on === "machine") ? input.provider : undefined);

function effortOn(input: CreateInput, chosen: string | undefined): string | undefined {
  const provider = startsOn(input);
  if (provider !== undefined) return provider === "antigravity" ? undefined : input.effort;
  const effort = knownEffort(input.effort);
  if (input.where.on === "choose") return chosen !== undefined && effortTaken(chosen, input) ? effort : undefined;
  const machine = input.where.on === "here" ? undefined : input.where.on === "vims" ? "vims" : input.where.machine;
  return effortTaken(machine, input) ? effort : undefined;
}

export function whereOf(machine: string | undefined): Placing {
  if (machine === undefined) return { on: "here" };
  if (machine === "vims") return { on: "vims" };
  return machine === "choose" ? { on: "choose" } : { on: "machine", machine };
}

export function vimsOffered(project: { id: string; repo: string }, settings: SharedSettings | undefined, held: MachineHeld | undefined): boolean {
  if (!settings || held?.vims !== true) return false;
  if (!settings.project_host?.[project.id]?.template?.trim()) return false;
  return onGithub(project.repo);
}

export function withPaths(task: string, paths: string[]): string {
  if (paths.length === 0) return task;
  return task === "" ? paths.join(" ") : `${task}\n\n${paths.join(" ")}`;
}

function saidAbout(workspace: { error?: string; warning?: string }): string[] {
  return [workspace.error, workspace.warning].filter((said): said is string => Boolean(said));
}

function alsoSaid(said: string[]): string {
  return said.map((s) => ` Also: ${s}`).join("");
}

function reachIt(name: string): string {
  return ` To archive it or open a shell in it, type ${name} in Jump to anything.`;
}

function reasonOf(error: unknown): string {
  return (error instanceof Error ? error.message : String(error)).trim().replace(/\.$/, "");
}

export async function sendThenStart(workspace: string, pick: SessionPick, prompt: string | undefined, files: File[], signal?: AbortSignal): Promise<string> {
  const paths: string[] = [];
  for (const file of files) {
    signal?.throwIfAborted();
    try {
      paths.push(await sendWorkspaceFile(workspace, file, signal));
    } catch (error) {
      if (signal?.aborted) throw error;
      throw new FileNotSent(`${file.name} could not be sent: ${reasonOf(error)}`);
    }
  }
  signal?.throwIfAborted();
  return startSession(workspace, pick, paths.length > 0 ? withPaths(prompt ?? "", paths) : prompt);
}

async function firstFree<T>(names: string[], make: (name: string) => Promise<T>): Promise<T> {
  for (const [i, name] of names.entries()) {
    try {
      return await make(name);
    } catch (error) {
      if (!(error instanceof ApiError && error.status === 409) || i === names.length - 1) throw error;
    }
  }
  throw new Error("no workspace name to try");
}

const SHELL_NAME_TRIES = 5;

export interface ShellFrom {
  project: string;
  name: string;
  pr?: number;
}

export class ShellNotStarted extends Error {}

export async function shellFrom({ project, name, pr }: ShellFrom, find: (project: string, name: string) => Promise<string | undefined> = async () => undefined): Promise<{ shell: string; warning: string | null }> {
  const there = await find(project, name);
  if (there !== undefined) return { shell: await startShell(there), warning: null };
  const names = pr !== undefined ? [name] : Array.from({ length: SHELL_NAME_TRIES }, (_, i) => (i === 0 ? name : `${name}-${i + 1}`));
  let made = name;
  const workspace = await firstFree(names, (next) => {
    made = next;
    return createWorkspace({ project, base: "", name: next, where: { on: "here" }, pr });
  });
  if ("request" in workspace) throw new Error("the workspace waits for a machine");
  const said = saidAbout(workspace);
  try {
    return { shell: await startShell(workspace.id), warning: said.join(" ") || null };
  } catch (error) {
    throw new ShellNotStarted(`The workspace ${made} was made, but its shell did not start: ${reasonOf(error)}.${reachIt(made)}${alsoSaid(said)}`);
  }
}

export async function makeWorkspace(
  input: CreateInput,
  client: QueryClient,
  { onName = () => {}, onSession = () => {} }: { onName?: (name: string) => void; onSession?: () => void } = {},
): Promise<{ session: string | null; warning: string | null }> {
  const where: Where =
    input.where.on === "choose"
      ? { on: "choose", model: input.model, prompt: input.prompt, effort: knownEffort(input.effort) }
      : input.where.on === "vims"
        ? { on: "vims", model: input.model, prompt: input.prompt }
        : input.where;
  const names = input.pr !== undefined ? [input.name] : [input.name, ...(input.then ?? [])];
  let made = input.name;
  const workspace = await firstFree(names, (name) => {
    made = name;
    onName(name);
    return createWorkspace({ project: input.project, base: input.base, name, where, pr: input.pr });
  });
  if ("request" in workspace) {
    await client.invalidateQueries({ queryKey: placementsKey });
    return { session: null, warning: null };
  }
  const said = saidAbout(workspace);
  if (input.where.on === "vims") return { session: null, warning: said.join(" ") || null };
  onSession();
  const after = `${reachIt(made)}${alsoSaid(said)}`;
  let started: string;
  try {
    const effort = effortOn(input, "machine" in workspace ? workspace.machine : undefined);
    const provider = startsOn(input);
    const pick: SessionPick = {
      model: input.model,
      ...(provider === undefined ? {} : { provider }),
      ...(effort === undefined ? {} : { effort }),
      ...((provider === "codex" || provider === "antigravity") && input.account !== undefined ? { account: input.account } : {}),
      ...(provider === "grok" ? { account: input.account, try_again: input.tryAgain } : {}),
    };
    started = await sendThenStart(workspace.id, pick, input.prompt, input.files ?? []);
  } catch (error) {
    if (error instanceof FileNotSent) throw new SessionNotStarted(`The workspace was made, but ${error.message}. Its session did not start.${after}`);
    throw new SessionNotStarted(`The workspace was made, but its session did not start: ${reasonOf(error)}.${after}`);
  }
  return { session: started, warning: said.join(" ") || null };
}
