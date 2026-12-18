import { post, refused } from "./api";
import type { DirectorSettings } from "./generated/wire";

export const directorDefaults: DirectorSettings = { needs_info: "off", stuck_retry: "off", answers_per_issue: 1, paused: false };

export async function saveDirector(settings: DirectorSettings, loaded?: DirectorSettings): Promise<DirectorSettings> {
  const { status, json } = await post("/api/director/settings", loaded ? { ...settings, loaded } : settings);
  if (status !== 200) throw refused(status, json);
  return json.settings as DirectorSettings;
}
