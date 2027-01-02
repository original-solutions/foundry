import { get, post, refused } from "./api";
import type { CouncilDecides, CouncilSaved } from "./generated/rest";
import type { AgentModel, CouncilGate, CouncilLens, CouncilSeat, CouncilSettings, SeatAgent } from "./generated/wire";

export type SeatSent = Omit<CouncilSeat, "codex" | "agent"> & { codex?: AgentModel | null; agent?: SeatAgent | null };
export interface LensSent {
  id?: string;
  name: string;
  question: string;
}
export type CouncilBody = Record<string, SeatSent> | { seats: ({ lens: CouncilLens } & SeatSent)[] } | { members: CouncilSeat[] } | { lenses: LensSent[] } | { gate: CouncilGate };

export async function saveCouncil(council: CouncilBody): Promise<CouncilSettings> {
  const { status, json } = await post("/api/council/settings", council);
  if (status !== 200) throw refused(status, json);
  return (json as unknown as CouncilSaved).settings;
}

export async function councilDecides(project?: string): Promise<CouncilDecides> {
  const query = project ? `?project=${encodeURIComponent(project)}` : "";
  return (await get(`/api/council/decides${query}`)) as unknown as CouncilDecides;
}

export async function saveDecides(projects: string[]): Promise<void> {
  const { status, json } = await post("/api/council/decides", { projects });
  if (status !== 200) throw refused(status, json);
}
