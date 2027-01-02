import { useQuery } from "@tanstack/react-query";
import { Dialog } from "radix-ui";
import { useState } from "react";
import { BackTo, compactCancelButton, compactPrimaryButton, focusRing, Foot, Shell } from "./AccountDialog";
import { councilDecides } from "./councilSave";
import { inWords } from "./gateSeats";
import type { CouncilDecides, DecidesFor } from "./generated/rest";
import { accentLink, Alert, small } from "./memberParts";
import { useReturnFocus } from "./Modal";
import { repoAddress } from "./repoAddress";
import type { Project } from "./api";

const NOT_READ = "The pull requests could not be read.";
const NOT_SAVED = "Council was not made the only gate.";

const stays = [
  { of: "passed", title: "Passed by Review Gate", text: "These can still merge on that pass." },
  { of: "open_finding", title: "With an open finding", text: "These go back to Review Gate." },
  { of: "in_review", title: "In Review Gate now", text: "These finish with Review Gate." },
] as const;

async function decidesOf(ids: string[] | undefined): Promise<CouncilDecides> {
  if (!ids) return councilDecides();
  const answers = await Promise.all(ids.map((id) => councilDecides(id)));
  return {
    projects: answers.flatMap((answer) => answer.projects),
    left: answers.flatMap((answer) => answer.left ?? []),
    refused: answers.find((answer) => answer.refused)?.refused,
  };
}

function Pulls({ project, repo }: { project: DecidesFor; repo: string }) {
  const listed = stays.filter(({ of }) => project[of]?.length);
  return (
    <li className="border-t border-(--set-border) py-3.5 first:border-t-0">
      <h3 className="text-[14px] leading-[18px] font-semibold break-words text-(--set-text)">{project.name}</h3>
      {listed.length === 0 && <p className={`mt-1 leading-[18px] ${small}`}>No pull request stays with Review Gate.</p>}
      {listed.map(({ of, title, text }) => (
        <div key={of} className="mt-2">
          <p className={`leading-[18px] ${small}`}>
            <span className="font-semibold text-(--set-text)">{title}.</span> {text}
          </p>
          <ul aria-label={`${title} on ${project.name}`} className="mt-1 flex flex-wrap gap-x-3 gap-y-1 text-[13px] leading-[18px]">
            {project[of]!.map((pr) => (
              <li key={pr}>
                <a href={`${repoAddress(repo)}/pull/${pr}`} target="_blank" rel="noreferrer" className={`rounded-sm ${accentLink} ${focusRing}`}>
                  #{pr}
                </a>
              </li>
            ))}
          </ul>
        </div>
      ))}
    </li>
  );
}

interface DecidesDialogProps {
  projects: Project[];
  of?: string[];
  back: string;
  onConfirm: (ids: string[]) => Promise<void>;
  onClose: () => void;
}

export function DecidesDialog({ projects, of, back, onConfirm, onClose }: DecidesDialogProps) {
  const returnFocus = useReturnFocus();
  const [pending, setPending] = useState(false);
  const [problem, setProblem] = useState<string>();
  const read = useQuery({ queryKey: ["council-decides", of ?? "all"], queryFn: () => decidesOf(of), retry: false, gcTime: 0, staleTime: Infinity, refetchOnMount: "always", refetchOnWindowFocus: false, refetchOnReconnect: false });
  const answer = read.isFetching ? undefined : read.data;
  const chosen = answer?.projects ?? [];
  const left = answer?.left ?? [];
  const ready = !answer?.refused && chosen.length > 0 && !(of && left.length > 0);

  const confirm = async () => {
    setPending(true);
    setProblem(undefined);
    try {
      await onConfirm(chosen.map((project) => project.id));
    } catch (error) {
      setProblem(error instanceof Error && error.message ? error.message : NOT_SAVED);
      setPending(false);
    }
  };

  return (
    <Dialog.Root open onOpenChange={(open) => !open && !pending && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="absolute inset-0 z-50 bg-(--set-backdrop)" />
        <BackTo value={back}>
          <Shell {...returnFocus} data-testid="decides-dialog" look="compact" width="md:w-[564px]" title="Make Council the only gate?" words="A Council finding then sends the pull request back.">
            <div className="flex min-h-0 grow flex-col overflow-y-auto max-md:px-4 max-md:pb-6">
              <div className="mt-5 flex flex-col md:px-[26px]">
                {read.isFetching && (
                  <p role="status" className={`leading-[18px] ${small}`}>
                    Reading the pull requests…
                  </p>
                )}
                {!read.isFetching && read.isError && (
                  <Alert>
                    {read.error.message || NOT_READ}{" "}
                    <button type="button" onClick={() => void read.refetch()} className={`rounded-sm ${accentLink} ${focusRing}`}>
                      Try again
                    </button>
                  </Alert>
                )}
                {answer?.refused && <Alert>{answer.refused}</Alert>}
                {chosen.length > 0 && !answer?.refused && (
                  <>
                    <p className="text-[13px] leading-[19px] break-words text-(--set-text)">Review Gate stops running on {inWords(chosen.map((project) => project.name))}, except on the pull requests that stay with it.</p>
                    <ul aria-label="Projects Council will decide for" className="mt-2">
                      {chosen.map((project) => (
                        <Pulls key={project.id} project={project} repo={projects.find(({ id }) => id === project.id)?.repo ?? ""} />
                      ))}
                    </ul>
                  </>
                )}
                {answer && !answer.refused && chosen.length === 0 && left.length === 0 && <p className={`leading-[18px] ${small}`}>Council advises on no project it can decide for. Choose Advises first.</p>}
                {left.length > 0 && (
                  <section aria-label="Not changed" className="mt-3 border-t border-(--set-border) pt-3.5">
                    <h3 className="text-[13px] leading-[18px] font-semibold text-(--set-text)">Not changed</h3>
                    <ul className={`mt-1 leading-[18px] break-words ${small}`}>
                      {left.map((project) => (
                        <li key={project.id}>{project.why}</li>
                      ))}
                    </ul>
                  </section>
                )}
                {problem && <Alert className="mt-3">{problem}</Alert>}
              </div>
              <Foot look="compact">
                <Dialog.Close disabled={pending} className={compactCancelButton}>
                  Cancel
                </Dialog.Close>
                <button type="button" disabled={pending || !ready} onClick={() => void confirm()} className={`${compactPrimaryButton} disabled:opacity-50`}>
                  Let Council decide
                </button>
              </Foot>
            </div>
          </Shell>
        </BackTo>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
