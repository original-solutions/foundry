import { get, post, refused } from "./api";
import type { HeldLesson } from "./generated/rest";

export async function listLessons(): Promise<HeldLesson[]> {
  const json = await get("/api/lessons");
  return Array.isArray(json.lessons) ? (json.lessons as HeldLesson[]) : [];
}

export async function removeLesson(id: string): Promise<void> {
  const { status, json } = await post(`/api/lessons/${encodeURIComponent(id)}/remove`);
  if (status !== 204) throw refused(status, json);
}
