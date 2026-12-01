import { answered, post, refused } from "./api";
import type { SkillUploaded } from "./generated/rest";

export async function uploadSkill(tar: Uint8Array<ArrayBuffer> | Blob): Promise<SkillUploaded> {
  const response = await fetch("/api/skills", { method: "POST", headers: { "content-type": "application/x-tar" }, body: tar });
  const { status, json } = await answered(response);
  if (status !== 201) throw refused(status, json);
  return json as SkillUploaded;
}

export async function removeSkill(id: string): Promise<void> {
  const { status, json } = await post(`/api/skills/${encodeURIComponent(id)}/remove`);
  if (status !== 204) throw refused(status, json);
}
