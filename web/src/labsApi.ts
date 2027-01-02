import { post, refused } from "./api";

export async function setDetailedSessions(on: boolean): Promise<void> {
  const { status, json } = await post("/api/labs/detailed-sessions", { on });
  if (status !== 204) throw refused(status, json);
}
