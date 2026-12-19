import { post, refused } from "./api";
import { DIRECTOR_DEFAULTS } from "./generated/limits";
import type { DirectorSettings } from "./generated/wire";

export const directorDefaults: DirectorSettings = DIRECTOR_DEFAULTS;

export async function saveDirector(settings: DirectorSettings, loaded: DirectorSettings): Promise<DirectorSettings> {
  const { status, json } = await post("/api/director/settings", { ...settings, loaded });
  if (status !== 200) throw refused(status, json);
  return json.settings as DirectorSettings;
}
