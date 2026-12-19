import { get, post, refused } from "./api";
import type { DirectorLearning, DirectorLearnings } from "./generated/rest";
import type { DirectorSettings } from "./generated/wire";

export const directorDefaults: DirectorSettings = { needs_info: "off", stuck_retry: "off", answers_per_issue: 1, paused: false, disputed_finding: "off" };

export async function saveDirector(settings: DirectorSettings, loaded: DirectorSettings): Promise<DirectorSettings> {
  const { status, json } = await post("/api/director/settings", { ...settings, loaded });
  if (status !== 200) throw refused(status, json);
  return json.settings as DirectorSettings;
}

export async function listLearnings(project: string): Promise<DirectorLearning[]> {
  const json = await get(`/api/director/learnings?project=${encodeURIComponent(project)}`);
  return Array.isArray(json.learnings) ? (json.learnings as DirectorLearnings["learnings"]) : [];
}

export async function addLearning(project: string, text: string, id: string): Promise<void> {
  const { status, json } = await post("/api/director/learnings", { project, text, id });
  if (status !== 200) throw refused(status, json);
}

export async function changeLearning(project: string, number: number, text: string): Promise<void> {
  const { status, json } = await post(`/api/director/learnings/${encodeURIComponent(project)}/${number}`, { text });
  if (status !== 200) throw refused(status, json);
}

export async function removeLearning(project: string, number: number): Promise<void> {
  const { status, json } = await post(`/api/director/learnings/${encodeURIComponent(project)}/${number}/remove`);
  if (status !== 200) throw refused(status, json);
}
