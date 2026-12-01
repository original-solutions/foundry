/**
 * A phone's share: what its share sheet handed the daemon's `POST /share`, kept for a day on the
 * machine the phone reached, which sends the browser to `/?share=<id>`. The app opens New task
 * with it there.
 */

import { ApiError, get } from "./api";

/** What New task says when the share the address names is not kept any more. */
export const SHARE_GONE = "That share is gone. Shares are kept for a day.";

/** What New task says when the share the address names is kept but could not be read. */
export const SHARE_FAILED = "That share could not be read. Reload to try again.";

/** The texts of a share; one not shared is empty. */
export interface SharedText {
  title: string;
  text: string;
  url: string;
}

/** A share as `GET /api/shares/{id}` answers it. */
export interface Share extends SharedText {
  files: { name: string; type: string; size: number }[];
}

/**
 * The task a share starts: its title, text and link, each that is not blank, one per line. The
 * link is left out when the text already holds it, as a page shared from a browser often does.
 */
export function taskFromShare({ title, text, url }: SharedText): string {
  const [t, x, u] = [title.trim(), text.trim(), url.trim()];
  return [t, x, u && x.includes(u) ? "" : u].filter((line) => line !== "").join("\n");
}

/**
 * Share `id`'s task and its files, each read into a `File` with its name and type. `"gone"` when
 * the daemon does not keep the share or one of its files (`404`), and `"failed"` when it could not
 * be reached or could not read them, so the share may still be read later.
 */
export async function readShare(id: string): Promise<{ task: string; files: File[] } | "gone" | "failed"> {
  const base = `/api/shares/${encodeURIComponent(id)}`;
  try {
    const share = (await get(base)) as unknown as Share;
    const files = await Promise.all(
      share.files.map(async (file, n) => {
        const read = await fetch(`${base}/files/${n}`);
        if (!read.ok) throw new ApiError(`file ${n} of the share could not be read`, read.status);
        return new File([await read.blob()], file.name, { type: file.type });
      }),
    );
    return { task: taskFromShare(share), files };
  } catch (error) {
    return error instanceof ApiError && error.status === 404 ? "gone" : "failed";
  }
}
