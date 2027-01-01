import { post, refused } from "./api";
import type { CouncilSaved } from "./generated/rest";
import type { AgentModel, CouncilLens, CouncilSeat, CouncilSettings, SeatAgent } from "./generated/wire";

export type SeatSent = Omit<CouncilSeat, "codex" | "agent"> & { codex?: AgentModel | null; agent?: SeatAgent | null };
export type CouncilBody = Record<string, SeatSent> | { seats: ({ lens: CouncilLens } & SeatSent)[] } | { members: CouncilSeat[] };

export async function saveCouncil(council: CouncilBody): Promise<CouncilSettings> {
  const { status, json } = await post("/api/council/settings", council);
  if (status !== 200) throw refused(status, json);
  return (json as unknown as CouncilSaved).settings;
}
