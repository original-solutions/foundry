import { useMutation } from "@tanstack/react-query";
import { tryMergeQueueAgain } from "../api";
import { look } from "./look";
import { TONE } from "./needText";
import type { HeadLine } from "./queueLine";

function TryAgain({ project, name, seen }: HeadLine) {
  const send = useMutation<void, Error, string>({ mutationFn: () => tryMergeQueueAgain(project) });
  const busy = send.isPending || (send.isSuccess && send.variables === seen);
  const label = busy ? "Trying again…" : "Try again";
  return (
    <>
      <div className="flex w-full">
        <button type="button" aria-label={name === undefined ? undefined : `${label}: ${name}`} disabled={busy} onClick={() => send.mutate(seen)} className={`${look(true)} disabled:opacity-60`}>
          {label}
        </button>
      </div>
      {send.isError && (
        <p role="alert" className={`min-w-0 text-xs wrap-anywhere ${TONE.err}`}>
          {send.error.message}
        </p>
      )}
    </>
  );
}

export function QueueLines({ lines }: { lines: HeadLine[] }) {
  if (lines.length === 0) return null;
  return (
    <div data-queue-head className="flex flex-col gap-2 px-0.5 pt-1">
      {lines.map((head) => (
        <div key={head.project} className="flex flex-col items-start gap-1.5">
          {(head.line || head.name !== undefined) && <p className={`min-w-0 text-xs leading-[17px] wrap-anywhere ${TONE.warn}`}>{[head.name, head.line].filter(Boolean).join(": ")}</p>}
          {head.again && <TryAgain {...head} />}
        </div>
      ))}
    </div>
  );
}
