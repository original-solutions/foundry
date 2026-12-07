import type { QueryClient } from "@tanstack/react-query";
import { ApiError, createWorkspace, placementsKey, sendWorkspaceFile, startSession, type MachineHeld, type Placing, type SharedSettings, type Where } from "./api";
import { repoOwner, vimsSettings } from "./integrations";

export class SessionNotStarted extends ApiError {}

export interface CreateInput {
  project: string;
  base: string;
  name: string;
  where: Placing;
  model: string;
  prompt?: string;
  files?: File[];
  then?: string[];
}

export function whereOf(machine: string | undefined): Placing {
  if (machine === undefined) return { on: "here" };
  if (machine === "vims") return { on: "vims" };
  return machine === "choose" ? { on: "choose" } : { on: "machine", machine };
}

export function vimsOffered(project: { id: string; repo: string }, settings: SharedSettings | undefined, held: MachineHeld | undefined): boolean {
  if (!settings || held?.vims !== true) return false;
  if (!settings.project_host?.[project.id]?.template?.trim()) return false;
  const owner = repoOwner(project.repo)?.toLowerCase();
  return owner !== undefined && vimsSettings(settings.host).owners.some((o) => o.trim().toLowerCase() === owner);
}

export function withPaths(task: string, paths: string[]): string {
  return paths.length === 0 ? task : `${task}\n\n${paths.join(" ")}`;
}

export async function makeWorkspace(
  input: CreateInput,
  client: QueryClient,
  { onName = () => {}, onSession = () => {} }: { onName?: (name: string) => void; onSession?: () => void } = {},
): Promise<{ session: string | null; warning: string | null }> {
  const where: Where = input.where.on === "choose" || input.where.on === "vims" ? { on: input.where.on, model: input.model, prompt: input.prompt } : input.where;
  const names = [input.name, ...(input.then ?? [])];
  let workspace: Awaited<ReturnType<typeof createWorkspace>> | undefined;
  for (const [i, name] of names.entries()) {
    onName(name);
    try {
      workspace = await createWorkspace({ project: input.project, base: input.base, name, where });
      break;
    } catch (error) {
      if (!(error instanceof ApiError && error.status === 409) || i === names.length - 1) throw error;
    }
  }
  if (!workspace) throw new Error("no workspace name to try");
  if ("request" in workspace) {
    await client.invalidateQueries({ queryKey: placementsKey });
    return { session: null, warning: null };
  }
  if (input.where.on === "vims") return { session: null, warning: [workspace.error, workspace.warning].filter(Boolean).join(" ") || null };
  onSession();
  const also = [workspace.error, workspace.warning].filter(Boolean).map((said) => ` Also: ${said}`).join("");
  const paths: string[] = [];
  for (const file of input.files ?? []) {
    try {
      paths.push(await sendWorkspaceFile(workspace.id, file));
    } catch (error) {
      throw new SessionNotStarted(`The workspace was made, but ${file.name} could not be sent: ${error instanceof Error ? error.message : error}. Its session did not start.${also}`);
    }
  }
  let started: string;
  try {
    started = await startSession(workspace.id, input.model, paths.length > 0 ? withPaths(input.prompt ?? "", paths) : input.prompt);
  } catch (error) {
    throw new SessionNotStarted(`The workspace was made, but its session did not start: ${error instanceof Error ? error.message : error}.${also}`);
  }
  return { session: started, warning: [workspace.error, workspace.warning].filter(Boolean).join(" ") || null };
}
