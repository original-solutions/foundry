import type { QueryClient } from "@tanstack/react-query";
import { ApiError, createWorkspace, placementsKey, sendWorkspaceFile, startSession } from "./api";

export class SessionNotStarted extends ApiError {}

export interface CreateInput {
  project: string;
  base: string;
  name: string;
  machine?: string;
  model: string;
  prompt?: string;
  files?: File[];
  then?: string[];
}

export function withPaths(task: string, paths: string[]): string {
  return paths.length === 0 ? task : `${task}\n\n${paths.join(" ")}`;
}

export async function makeWorkspace(
  input: CreateInput,
  client: QueryClient,
  { onName = () => {}, onSession = () => {} }: { onName?: (name: string) => void; onSession?: () => void } = {},
): Promise<{ session: string | null; warning: string | null }> {
  const session = input.machine === "choose" ? { model: input.model, prompt: input.prompt } : {};
  const names = [input.name, ...(input.then ?? [])];
  let workspace: Awaited<ReturnType<typeof createWorkspace>> | undefined;
  for (const [i, name] of names.entries()) {
    onName(name);
    try {
      workspace = await createWorkspace({ project: input.project, base: input.base, name, machine: input.machine, ...session });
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
