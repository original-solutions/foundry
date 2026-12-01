import { useEffect, useState } from "react";
import { MAX_FILE } from "./api";

/** The most files a task is sent with. */
export const MOST_FILES = 10;

/**
 * `added` after `kept`, each file over `MAX_FILE` refused by name and, once `MOST_FILES` are kept,
 * every further one refused with a single line.
 */
export function addFiles(
  kept: File[],
  added: File[],
): { files: File[]; refused: string[] } {
  const files = [...kept];
  const refused: string[] = [];
  for (const file of added) {
    if (file.size > MAX_FILE) {
      const big = `${file.name} is over ${MAX_FILE >> 20} MB`;
      if (!refused.includes(big)) refused.push(big);
    } else if (files.length >= MOST_FILES) {
      const full = `At most ${MOST_FILES} files`;
      if (!refused.includes(full)) refused.push(full);
    } else files.push(file);
  }
  return { files, refused };
}

/** A size as people read it: `512 B`, `340 KB`, `1.2 MB`, one decimal under 10 MB and whole above. */
export function sizeText(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  const mb = bytes / (1024 * 1024);
  return mb < 10 ? `${mb.toFixed(1)} MB` : `${Math.round(mb)} MB`;
}

/** The paperclip button: it opens the file picker, which on a phone offers Photos, Camera and Files. */
export function AttachButton({
  onFiles,
  disabled = false,
}: {
  onFiles: (files: File[]) => void;
  disabled?: boolean;
}) {
  return (
    <label
      title="Attach files"
      className={`m-2 grid size-9 shrink-0 place-items-center rounded-full text-neutral-400 has-[:focus-visible]:ring-2 has-[:focus-visible]:ring-neutral-400 ${
        disabled
          ? "opacity-50"
          : "cursor-pointer hover:bg-neutral-800 hover:text-neutral-100"
      }`}
    >
      <input
        type="file"
        multiple
        disabled={disabled}
        aria-label="Attach files"
        className="sr-only"
        onChange={(e) => {
          onFiles(Array.from(e.target.files ?? []));
          // So the same file can be picked again.
          e.target.value = "";
        }}
      />
      <svg viewBox="0 0 16 16" className="size-4" aria-hidden="true">
        <path
          d="M10.5 4.5 5.8 9.2a1.4 1.4 0 0 0 2 2l5-5a2.8 2.8 0 0 0-4-4l-5 5a4.2 4.2 0 0 0 6 6l4.2-4.2"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    </label>
  );
}

/** An image's small preview. Its object URL is made on mount and released when the chip goes. */
function Thumbnail({ file }: { file: File }) {
  const [url, setUrl] = useState<string>();
  useEffect(() => {
    const made = URL.createObjectURL(file);
    // The URL exists only once the chip is on screen, so it is released when the chip goes.
    // eslint-disable-next-line react-hooks/set-state-in-effect
    setUrl(made);
    return () => URL.revokeObjectURL(made);
  }, [file]);
  return url ? (
    <img src={url} alt="" className="size-8 rounded object-cover" />
  ) : (
    <span className="size-8 rounded bg-neutral-800" />
  );
}

/** A key per file, so a chip keeps its key, and its thumbnail, when a chip before it is removed. */
const fileKeys = new WeakMap<File, number>();
let lastFileKey = 0;
function keyOf(file: File): number {
  let key = fileKeys.get(file);
  if (key === undefined) {
    key = ++lastFileKey;
    fileKeys.set(file, key);
  }
  return key;
}

/** The files attached, one chip each with its name, size and a button that removes it. */
export function FileChips({
  files,
  onRemove,
  disabled = false,
}: {
  files: File[];
  onRemove: (file: File) => void;
  disabled?: boolean;
}) {
  return (
    <ul aria-label="Attached files" className="flex flex-wrap gap-2 px-1">
      {files.map((file) => (
        <li
          key={keyOf(file)}
          className="flex max-w-full items-center gap-2 rounded-lg border border-neutral-700 bg-neutral-900 py-1 pr-1 pl-1 text-xs text-neutral-300"
        >
          {file.type.startsWith("image/") ? (
            <Thumbnail file={file} />
          ) : (
            <svg
              viewBox="0 0 16 16"
              className="size-8 shrink-0 p-1.5 text-neutral-500"
              aria-hidden="true"
            >
              <path
                d="M4 1.5h5l3 3v10H4z M9 1.5v3h3"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.2"
                strokeLinejoin="round"
              />
            </svg>
          )}
          <span title={file.name} className="min-w-0 max-w-40 truncate">
            {file.name}
          </span>
          <span className="shrink-0 text-neutral-500">
            {sizeText(file.size)}
          </span>
          <button
            type="button"
            aria-label={`Remove ${file.name}`}
            disabled={disabled}
            onClick={() => onRemove(file)}
            className="grid size-6 shrink-0 place-items-center rounded-full text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100 disabled:opacity-50"
          >
            ×
          </button>
        </li>
      ))}
    </ul>
  );
}
