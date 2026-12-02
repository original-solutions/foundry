import { get, post, refused } from "./api";
import type { HeldLesson } from "./generated/rest";

export const EXPORT_BATCH = 500;

export async function listLessons(): Promise<HeldLesson[]> {
  const json = await get("/api/lessons");
  return Array.isArray(json.lessons) ? (json.lessons as HeldLesson[]) : [];
}

export async function exportLessons(ids: string[]): Promise<void> {
  for (let from = 0; from < ids.length; from += EXPORT_BATCH) {
    const { status, json } = await post("/api/lessons/exported", { ids: ids.slice(from, from + EXPORT_BATCH) });
    if (status !== 204) throw refused(status, json);
  }
}

export async function removeLesson(id: string): Promise<void> {
  const { status, json } = await post(`/api/lessons/${encodeURIComponent(id)}/remove`);
  if (status !== 204) throw refused(status, json);
}
