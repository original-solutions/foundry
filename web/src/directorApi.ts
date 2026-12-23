import { get, post, refused } from "./api";
import { DIRECTOR_DEFAULTS } from "./generated/limits";
import type { DirectorCounts, DirectorLearningAdded, DirectorLearnings, DirectorProposalSaved } from "./generated/rest";
import type { DirectorLearning, DirectorSettings, Stamp } from "./generated/wire";

export const directorDefaults: DirectorSettings = DIRECTOR_DEFAULTS;

export const directorCountsKey = ["director-counts"];

export const directorLearningsKey = ["director-learnings"];

export async function saveDirector(settings: DirectorSettings, loaded: DirectorSettings): Promise<DirectorSettings> {
  const { status, json } = await post("/api/director/settings", { ...settings, loaded });
  if (status !== 200) throw refused(status, json);
  return json.settings as DirectorSettings;
}

export async function directorCounts(project: string): Promise<DirectorCounts> {
  return (await get(`/api/director/counts?project=${encodeURIComponent(project)}`)) as DirectorCounts;
}

export async function listLearnings(project: string): Promise<DirectorLearning[]> {
  const json = await get(`/api/director/learnings?project=${encodeURIComponent(project)}`);
  return Array.isArray(json.learnings) ? (json.learnings as DirectorLearnings["learnings"]) : [];
}

export async function addLearning(project: string, text: string, id: string): Promise<DirectorLearningAdded["number"]> {
  const { status, json } = await post("/api/director/learnings", { project, text, id });
  if (status !== 200) throw refused(status, json);
  return typeof json.number === "number" ? json.number : undefined;
}

export async function changeLearning(project: string, number: number, text: string): Promise<void> {
  const { status, json } = await post(`/api/director/learnings/${encodeURIComponent(project)}/${number}`, { text });
  if (status !== 200) throw refused(status, json);
}

export async function removeLearning(project: string, number: number): Promise<void> {
  const { status, json } = await post(`/api/director/learnings/${encodeURIComponent(project)}/${number}/remove`);
  if (status !== 200) throw refused(status, json);
}

export async function saveProposal(summary: Stamp, index: number): Promise<DirectorProposalSaved["saved"]> {
  const { status, json } = await post(`/api/director/summaries/${summary.seq}/${encodeURIComponent(summary.by)}/learnings/${index}/save`);
  if (status !== 200) throw refused(status, json);
  return json.saved === true;
}
