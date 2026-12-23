import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { directorLearningsKey, saveProposal } from "./directorApi";
import type { Stamp } from "./generated/wire";
import { button, lostFocus } from "./Modal";

type Proposal = { project: string; project_name: string; text: string; events: string[]; saved: boolean };

export type SummaryEntry = { kind: "summary"; stamp: Stamp; text: string; learnings: Proposal[] };

export function DirectorProposals({ summary }: { summary: SummaryEntry }) {
  const { stamp, learnings } = summary;
  if (learnings.length === 0) return null;
  return (
    <section aria-label="Proposed learnings" className="mt-3">
      <h4 className="text-xs font-semibold text-(--set-muted)">Proposed learnings</h4>
      <ul className="mt-2 divide-y divide-(--set-border)">
        {learnings.map((proposal, index) => (
          <Proposed key={`${stamp.seq}/${stamp.by}/${index}`} summary={stamp} index={index} proposal={proposal} />
        ))}
      </ul>
    </section>
  );
}

function Proposed({ summary, index, proposal }: { summary: Stamp; index: number; proposal: Proposal }) {
  const client = useQueryClient();
  const save = useMutation({
    mutationFn: () => saveProposal(summary, index),
    onSuccess: () => client.invalidateQueries({ queryKey: directorLearningsKey }),
  });
  const said = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (save.isSuccess && lostFocus()) said.current?.focus();
  }, [save.isSuccess]);
  const pressed = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (save.isError && lostFocus()) pressed.current?.focus();
  }, [save.isError]);
  return (
    <li className="flex flex-wrap items-start gap-x-3 gap-y-2 py-3 text-[13px]">
      <div className="min-w-0 flex-1 basis-56">
        <p className="text-xs text-(--set-dim)">{proposal.project_name}</p>
        <p className="whitespace-pre-wrap break-words text-(--set-text)">{proposal.text}</p>
        <ul aria-label="Rests on" className="mt-1 space-y-1 border-l-2 border-(--set-border) pl-2 text-xs text-(--set-muted)">
          {proposal.events.map((event, at) => (
            <li key={at} className="whitespace-pre-wrap break-words">
              {event}
            </li>
          ))}
        </ul>
      </div>
      {proposal.saved || save.data ? (
        <span ref={said} tabIndex={-1} role="status" className="text-xs outline-none text-(--set-muted)">
          Saved
        </span>
      ) : (
        <button ref={pressed} type="button" aria-label={`Save the learning: ${proposal.text}`} onClick={() => save.mutate()} disabled={save.isPending} className={button}>
          Save
        </button>
      )}
      {save.isError && (
        <p role="alert" className="basis-full text-xs text-(--set-err)">
          {save.error.message}
        </p>
      )}
    </li>
  );
}
