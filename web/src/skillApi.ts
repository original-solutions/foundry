import { answered, post, reach, refused } from "./api";
import type { SkillUploaded } from "./generated/rest";

const UPLOAD_WAIT_MS = 120_000;

export async function uploadSkill(tar: Uint8Array<ArrayBuffer> | Blob): Promise<SkillUploaded> {
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), UPLOAD_WAIT_MS);
  try {
    const response = await reach("/api/skills", { method: "POST", headers: { "content-type": "application/x-tar" }, body: tar, signal: stop.signal });
    const { status, json } = await answered(response);
    if (status !== 201) throw refused(status, json);
    return json as SkillUploaded;
  } catch (error) {
    if (stop.signal.aborted) throw new Error("The machine did not answer within 2 minutes. The skill may still have been added, but this browser did not keep its folder: import it again.", { cause: error });
    throw error;
  } finally {
    clearTimeout(timer);
  }
}

export async function removeSkill(id: string): Promise<void> {
  const { status, json } = await post(`/api/skills/${encodeURIComponent(id)}/remove`);
  if (status !== 204) throw refused(status, json);
}
