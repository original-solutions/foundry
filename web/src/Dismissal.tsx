import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useId, useState } from "react";
import { dismissItem, restoreItem } from "./attention/attention";
import { flowAttentionKey } from "./flow/attention";
import { button, dangerButton, Modal } from "./Modal";

export interface DismissedRow {
  key: string;
  name: string;
  lines: string[];
  cards: string[];
}

function useEach(send: (id: string) => Promise<void>, done?: () => void) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async (cards: string[]) => {
      for (const card of cards) await send(card);
    },
    onSuccess: done,
    onSettled: () => client.invalidateQueries({ queryKey: flowAttentionKey }),
  });
}

const quietButton = "group/dismiss opacity-0 group-hover/card:opacity-100 group-focus-within/card:opacity-100 max-md:opacity-100 pointer-coarse:opacity-100 data-[state=open]:opacity-100";
const quietText = "invisible group-hover/card:visible group-focus-within/card:visible max-md:visible pointer-coarse:visible group-data-[state=open]/dismiss:visible";

export function DismissButton({ cards, project = true, quiet = false, className = button }: { cards: string[]; project?: boolean; quiet?: boolean; className?: string }) {
  const [asked, setAsked] = useState<string[]>();
  const dismissing = useEach(dismissItem, () => setAsked(undefined));
  return (
    <Modal
      open={asked !== undefined}
      onOpenChange={(open) => {
        dismissing.reset();
        setAsked(open ? cards : undefined);
      }}
      trigger={
        <button type="button" data-dismissal aria-label="Dismiss" className={quiet ? `${className} ${quietButton}` : className}>
          <span className={quiet ? quietText : undefined}>Dismiss</span>
        </button>
      }
      title="Dismiss this permanently?"
      description={project ? "It won't come back for this project." : "It won't come back."}>
      {dismissing.error && (
        <p role="alert" className="mt-3 text-red-400">
          {dismissing.error.message}
        </p>
      )}
      <div className="mt-4 flex justify-end gap-2">
        <button type="button" className={button} onClick={() => setAsked(undefined)}>
          Cancel
        </button>
        <button type="button" className={dangerButton} disabled={dismissing.isPending} onClick={() => asked && dismissing.mutate(asked)}>
          Dismiss
        </button>
      </div>
    </Modal>
  );
}

function Restore({ row }: { row: DismissedRow }) {
  const restoring = useEach(restoreItem);
  return (
    <>
      <button type="button" data-dismissal aria-label={`Restore ${row.name}`} className={`${button} ml-auto shrink-0`} disabled={restoring.isPending} onClick={() => restoring.mutate(row.cards)}>
        Restore
      </button>
      {restoring.error && (
        <p role="alert" className="w-full text-xs text-red-400">
          {restoring.error.message}
        </p>
      )}
    </>
  );
}

export function Dismissed({ rows, className = "" }: { rows: DismissedRow[]; className?: string }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  if (rows.length === 0) return null;
  return (
    <div className={className}>
      <button type="button" data-dismissal aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => setOpen(!open)} className="text-xs text-neutral-500 hover:text-neutral-300">
        {`Dismissed (${rows.length})`}
      </button>
      {open && (
        <ul id={id} aria-label="Dismissed" className="mt-1.5 space-y-1.5">
          {rows.map((row) => (
            <li key={row.key} className="flex flex-wrap items-baseline gap-x-2 gap-y-1 rounded-md border border-neutral-800 px-2.5 py-2 text-sm text-neutral-400">
              <span className="min-w-0 flex-1">
                <span className="block text-neutral-300 wrap-anywhere">{row.name}</span>
                {row.lines.map((line) => (
                  <span key={line} className="block text-xs wrap-anywhere">
                    {line}
                  </span>
                ))}
              </span>
              <Restore row={row} />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
