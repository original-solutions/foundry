import { ApiError, get } from "./api";

export const SHARE_GONE = "That share is gone. Shares are kept for a day.";

export const SHARE_FAILED = "That share could not be read. Reload to try again.";

export interface SharedText {
  title: string;
  text: string;
  url: string;
}

export interface Share extends SharedText {
  files: { name: string; type: string; size: number }[];
}

export function taskFromShare({ title, text, url }: SharedText): string {
  const [t, x, u] = [title.trim(), text.trim(), url.trim()];
  return [t, x, u && x.includes(u) ? "" : u].filter((line) => line !== "").join("\n");
}

export async function readShare(id: string): Promise<{ task: string; files: File[] } | "gone" | "failed"> {
  const base = `/api/shares/${encodeURIComponent(id)}`;
  try {
    const share = (await get(base)) as unknown as Share;
    const files = await Promise.all(
      share.files.map(async (file, n) => {
        const read = await fetch(`${base}/files/${n}`);
        if (!read.ok) throw new ApiError(`file ${n} of the share could not be read`, read.status);
        return new File([await read.arrayBuffer()], file.name, { type: file.type });
      }),
    );
    return { task: taskFromShare(share), files };
  } catch (error) {
    return error instanceof ApiError && error.status === 404 ? "gone" : "failed";
  }
}
