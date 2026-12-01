import type { QueryClient } from "@tanstack/react-query";
import { AnswerCutOff, ApiError, createWorkspace, placementsKey, sendWorkspaceFile, startSession, type Placing, type Where } from "./api";

/** The workspace was made, but its session did not start. */
export class SessionNotStarted extends ApiError {}

/**
 * What a new workspace is made from: its project, base, name and where it goes (this machine, a
 * machine, or wherever Foundry picks), then its session's model and first prompt.
 */
export interface CreateInput {
  project: string;
  base: string;
  name: string;
  where: Placing;
  model: string;
  prompt?: string;
  /** Files sent to the new workspace before its session starts, their paths put after the prompt. Never sent for a create that waits for a machine. */
  files?: File[];
  /** Names to try in turn while the daemon refuses the one before as taken (409): none for a typed name. */
  then?: string[];
}

/** Where a task box's machine sends a workspace: absent for this machine, "choose" to let Foundry pick, or a machine's id. */
export function whereOf(machine: string | undefined): Placing {
  if (machine === undefined) return { on: "here" };
  return machine === "choose" ? { on: "choose" } : { on: "machine", machine };
}

/** The task with the paths of the files sent beside it: a blank line, then the paths one space apart. */
export function withPaths(task: string, paths: string[]): string {
  return paths.length === 0 ? task : `${task}\n\n${paths.join(" ")}`;
}

/** A create that waits for a machine: the waiting list is read again to show it, and no session starts here. */
async function waiting(client: QueryClient): Promise<{ session: null; warning: null }> {
  await client.invalidateQueries({ queryKey: placementsKey });
  return { session: null, warning: null };
}

/**
 * Makes a workspace, then starts a session in it. The workspace is made under the first of the
 * input's names (`name`, then `then`) the daemon does not refuse as taken, `onName` hearing each
 * before it is sent, and `onSession` once the session is being started. Letting Foundry choose
 * sends the model and first prompt along: when no machine qualifies the request waits (`session`
 * is null), and the waiting list is read again to show it, Foundry starting the session once it is
 * placed. A session that did not start throws `SessionNotStarted`, since the workspace exists and
 * a second try would only find its name taken. Files are sent to the workspace, in order, before
 * its session starts, and one that cannot be sent starts no session. A create whose answer breaks
 * off after a 201 throws `SessionNotStarted` too, and after a 202 reads the waiting list again.
 */
export async function makeWorkspace(
  input: CreateInput,
  client: QueryClient,
  { onName = () => {}, onSession = () => {} }: { onName?: (name: string) => void; onSession?: () => void } = {},
): Promise<{ session: string | null; warning: string | null }> {
  const where: Where = input.where.on === "choose" ? { on: "choose", model: input.model, prompt: input.prompt } : input.where;
  const names = [input.name, ...(input.then ?? [])];
  let workspace: Awaited<ReturnType<typeof createWorkspace>> | undefined;
  for (const [i, name] of names.entries()) {
    onName(name);
    try {
      workspace = await createWorkspace({ project: input.project, base: input.base, name, where });
      break;
    } catch (error) {
      // An answer that broke off after a 201 or 202 may have made the workspace or the request: no other name is tried.
      if (error instanceof AnswerCutOff && error.status === 201) throw new SessionNotStarted(`The workspace was made, but the answer to its create broke off: ${error.message}. Its session did not start.`);
      if (error instanceof AnswerCutOff && error.status === 202) return waiting(client);
      // A refused try made nothing, so the next name is tried in its place.
      if (!(error instanceof ApiError && error.status === 409) || i === names.length - 1) throw error;
    }
  }
  if (!workspace) throw new Error("no workspace name to try");
  if ("request" in workspace) return waiting(client);
  onSession();
  // The workspace is usable when its setup did not start, so its session is started all the same.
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
