import type { QueryClient } from "@tanstack/react-query";
import { ApiError, createWorkspace, placementsKey, startSession } from "./api";

export class SessionNotStarted extends ApiError {}

export interface CreateInput {
  project: string;
  base: string;
  name: string;
  machine?: string;
  model: string;
  prompt?: string;
  then?: string[];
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
  let started: string;
  try {
    started = await startSession(workspace.id, input.model, input.prompt);
  } catch (error) {
    const also = [workspace.error, workspace.warning].filter(Boolean).map((said) => ` Also: ${said}`).join("");
    throw new SessionNotStarted(`The workspace was made, but its session did not start: ${error instanceof Error ? error.message : error}.${also}`);
  }
  return { session: started, warning: [workspace.error, workspace.warning].filter(Boolean).join(" ") || null };
}
