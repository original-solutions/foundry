import { useEffect, useState } from "react";
import { MAX_FILE } from "./api";

export const MOST_FILES = 10;
const FULL = `At most ${MOST_FILES} files.`;

export function addFiles(
  kept: File[],
  added: File[],
): { files: File[]; refused: string[] } {
  const files = [...kept];
  const refused: string[] = [];
  const left: string[] = [];
  for (const file of added) {
    if (file.size > MAX_FILE) {
      const big = `${file.name} is over ${MAX_FILE >> 20} MB`;
      if (!refused.includes(big)) refused.push(big);
    } else if (files.length >= MOST_FILES) left.push(file.name);
    else files.push(file);
  }
  if (left.length > 0) refused.push(`${FULL} Left out ${left.join(", ")}.`);
  return { files, refused };
}

export function removeFile(
  files: File[],
  refused: string[],
  gone: File,
): { files: File[]; refused: string[] } {
  return {
    files: files.filter((f) => f !== gone),
    refused: refused.filter((r) => !r.startsWith(FULL)),
  };
}

export function sizeText(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  const mb = bytes / (1024 * 1024);
  return mb < 10 ? `${mb.toFixed(1)} MB` : `${Math.round(mb)} MB`;
}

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

function Thumbnail({ file }: { file: File }) {
  const [url, setUrl] = useState<string>();
  useEffect(() => {
    const made = URL.createObjectURL(file);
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
            onClick={(event) => {
              const chip = event.currentTarget.closest("li");
              const next =
                chip?.nextElementSibling ?? chip?.previousElementSibling;
              const after =
                next?.querySelector<HTMLElement>("button") ??
                event.currentTarget
                  .closest("form, [role=dialog]")
                  ?.querySelector<HTMLElement>(
                    'input[aria-label="Attach files"]',
                  );
              after?.focus();
              onRemove(file);
            }}
            className="grid size-6 shrink-0 place-items-center rounded-full text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100 disabled:opacity-50"
          >
            ×
          </button>
        </li>
      ))}
    </ul>
  );
}
