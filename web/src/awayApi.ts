import { post, refused } from "./api";
import type { AwaySaved } from "./generated/rest";
import type { AwaySettings } from "./generated/wire";

export async function saveAway(away: AwaySettings): Promise<AwaySettings> {
  const { status, json } = await post("/api/away/settings", away);
  if (status !== 200) throw refused(status, json);
  return (json as unknown as AwaySaved).settings;
}
