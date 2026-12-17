import { type MouseEvent, useEffect, useRef, useState } from "react";

type Said = "copied" | "failed";

const SAY_MS = 1500;

async function viaClipboard(url: string): Promise<boolean> {
  if (!navigator.clipboard) return false;
  return navigator.clipboard.writeText(url).then(
    () => true,
    () => false,
  );
}

function viaTextarea(url: string, beside: HTMLElement | undefined): boolean {
  const back = beside ?? (document.activeElement instanceof HTMLElement ? document.activeElement : undefined);
  const area = document.createElement("textarea");
  area.value = url;
  area.readOnly = true;
  area.setAttribute("aria-hidden", "true");
  area.style.position = "fixed";
  area.style.top = "0";
  area.style.left = "-9999px";
  if (beside) beside.after(area);
  else document.body.append(area);
  area.select();
  const done = execCopy();
  back?.focus();
  area.remove();
  return done;
}

function execCopy(): boolean {
  try {
    return document.execCommand("copy");
  } catch {
    return false;
  }
}

export async function copyText(text: string, beside?: HTMLElement): Promise<boolean> {
  return (await viaClipboard(text)) || viaTextarea(text, beside);
}

export function useCopied(url: string): { said: Said | undefined; copy: (event: MouseEvent<HTMLButtonElement>) => void } {
  const [said, setSaid] = useState<Said>();
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const copy = async (button: HTMLButtonElement) => {
    const done = await copyText(url, button);
    clearTimeout(timer.current);
    setSaid(done ? "copied" : "failed");
    timer.current = setTimeout(() => setSaid(undefined), SAY_MS);
  };
  return { said, copy: (event) => void copy(event.currentTarget) };
}

export function CopyLink({ url, what }: { url: string; what: string }) {
  const { said, copy } = useCopied(url);
  const name = said === "copied" ? `Copied link to ${what}` : said === "failed" ? `Could not copy link to ${what}` : `Copy link to ${what}`;
  const tone = said === "copied" ? " text-(--flow-ok)" : said === "failed" ? " text-(--flow-err)" : "";
  return (
    <button
      type="button"
      aria-label={name}
      title={name}
      onClick={copy}
      className="-my-1 hidden shrink-0 cursor-pointer items-center justify-center rounded p-1 text-(--flow-muted) group-hover/card:inline-flex group-hover/head:inline-flex group-focus-within/head:inline-flex hover:text-(--flow-text) pointer-coarse:-my-[14px] pointer-coarse:inline-flex pointer-coarse:size-10 pointer-coarse:p-0"
    >
      <svg viewBox="0 0 16 16" className={`size-3 pointer-coarse:size-3.5${tone}`} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        {said === "copied" ? (
          <path d="M3 8.5l3.25 3.25L13 5" />
        ) : (
          <>
            <rect x="5.5" y="5.5" width="8.5" height="8.5" rx="1.75" />
            <path d="M10.5 5.5V3.5A1.5 1.5 0 0 0 9 2H3.5A1.5 1.5 0 0 0 2 3.5V9a1.5 1.5 0 0 0 1.5 1.5h2" />
          </>
        )}
      </svg>
    </button>
  );
}
