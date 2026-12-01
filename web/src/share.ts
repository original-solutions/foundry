/**
 * A phone's share: what its share sheet handed the daemon's `POST /share`, kept for a day on the
 * machine the phone reached, which sends the browser to `/?share=<id>`. The app opens New task
 * with it there.
 */

/** What New task says when the share the address names is not kept any more. */
export const SHARE_GONE = "That share is gone. Shares are kept for a day.";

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
 * Share `id`'s task and its files, each read into a `File` with its name and type, or nothing when
 * the share, or any of its files, is gone or cannot be read.
 */
export async function readShare(id: string): Promise<{ task: string; files: File[] } | undefined> {
  const base = `/api/shares/${encodeURIComponent(id)}`;
  try {
    const response = await fetch(base);
    if (!response.ok) return undefined;
    const share = (await response.json()) as Share;
    const files = await Promise.all(
      share.files.map(async (file, n) => {
        const read = await fetch(`${base}/files/${n}`);
        if (!read.ok) throw new Error(`file ${n} of the share is gone`);
        return new File([await read.blob()], file.name, { type: file.type });
      }),
    );
    return { task: taskFromShare(share), files };
  } catch {
    return undefined;
  }
}
