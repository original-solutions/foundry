import type { ErrorComponentProps } from "@tanstack/react-router";
import { button } from "./Modal";

export function PageError({ error, reset }: ErrorComponentProps) {
  return (
    <div role="alert" className="flex h-full w-full flex-col items-start gap-2 bg-neutral-950 p-6 text-sm text-neutral-300">
      <p>This part of the page could not be drawn.</p>
      <p className="font-mono text-xs break-words text-neutral-400">{error instanceof Error ? error.message : String(error)}</p>
      <button type="button" onClick={reset} className={button}>
        Try again
      </button>
    </div>
  );
}
