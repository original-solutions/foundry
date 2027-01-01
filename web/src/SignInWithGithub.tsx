import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Dialog } from "radix-ui";
import { useEffect, useRef, useState } from "react";
import { Result, scrim, settled, Signing, type Running } from "./AddAccount";
import { cancelAt, type SignInStarted } from "./accounts";
import { get, post, refused } from "./api";
import type { MachineView } from "./fleet";
import { primaryButton } from "./Modal";

const TITLE = "Sign in with GitHub";
const OWNER = "If the repo belongs to an organisation, an owner may need to give this account access or approve GitHub CLI.";

interface Repo {
  project: string;
  repo: string;
}

type Outcome = { state: "pending" } | { state: "signed_in"; login: string; no_push: Repo[]; unchecked: Repo[] } | { state: "failed"; reason: string };

const signIns = (machine: string) => `/api/machines/${encodeURIComponent(machine)}/github/sign-in`;
const one = ({ machine, sign_in }: Running) => `${signIns(machine)}/${encodeURIComponent(sign_in)}`;
const keyOf = ({ machine, sign_in }: Running) => ["github-sign-in", machine, sign_in];

async function start(machine: string): Promise<Running> {
  const { status, json } = await post(signIns(machine));
  if (status !== 200) throw refused(status, json);
  const { sign_in, terminal } = json as Partial<SignInStarted>;
  return { machine, sign_in: String(sign_in), terminal: String(terminal) };
}

const ask = async (running: Running) => (await get(one(running))) as unknown as Outcome;

function Repos({ title, repos }: { title: string; repos: Repo[] }) {
  if (repos.length === 0) return null;
  return (
    <div className="mt-3">
      <p>{title}:</p>
      <ul aria-label={title} className="mt-1 list-disc pl-5">
        {repos.map(({ project, repo }) => (
          <li key={`${project} ${repo}`} className="break-words">{`${project} (${repo})`}</li>
        ))}
      </ul>
    </div>
  );
}

function shown(outcome: Outcome, name: string) {
  switch (outcome.state) {
    case "signed_in":
      return (
        <Result testId="signed-in-modal" title={TITLE} ok>
          <p>{`Signed in as ${outcome.login} on ${name}.`}</p>
          <Repos title={`${outcome.login} cannot push to`} repos={outcome.no_push} />
          <Repos title="Could not be checked" repos={outcome.unchecked} />
          {outcome.no_push.length + outcome.unchecked.length > 0 && <p className="mt-3">{OWNER}</p>}
        </Result>
      );
    case "failed":
      return <Result testId="sign-in-failed-modal" title={TITLE} ok={false}>{outcome.reason}</Result>;
    case "pending":
      return undefined;
  }
}

export interface FirstSignIn {
  onSignedIn: (login: string) => void;
  onOpen: (open: boolean) => void;
}

export function SignInWithGithub({ machine, editable, here, first }: { machine: MachineView; editable: boolean; here?: string; first?: FirstSignIn }) {
  const [running, setRunning] = useState<Running>();
  const client = useQueryClient();
  const shows = useRef(false);
  useEffect(() => {
    shows.current = true;
    return () => {
      shows.current = false;
    };
  }, []);
  const ending = useMutation({ mutationFn: (running: Running) => cancelAt(one(running)), retry: 2 });
  const { mutate: end } = ending;
  const opening = useMutation({ mutationFn: start, onSuccess: (running) => (shows.current ? show(running) : end(running)) });
  const show = (next: Running | undefined) => {
    setRunning(next);
    first?.onOpen(next !== undefined);
  };
  const signedIn = (running: Running) => {
    const outcome = client.getQueryData<Outcome>(keyOf(running));
    if (outcome?.state !== "signed_in") return;
    show(undefined);
    first?.onSignedIn(outcome.login);
  };
  useEffect(() => {
    if (!running) return;
    return () => {
      if (!settled(client.getQueryData<Outcome>(keyOf(running)))) end(running);
    };
  }, [client, end, running]);
  const begin = () => {
    if (ending.isError) ending.reset();
    opening.mutate(machine.id);
  };
  const error = opening.error ?? ending.error;
  return (
    <>
      {editable && (
        <div className="mt-2">
          <button type="button" className={primaryButton} disabled={opening.isPending} autoFocus={first !== undefined} onClick={begin}>
            Sign in with GitHub
          </button>
          <p className="mt-1 text-xs text-neutral-400">GitHub's own sign-in, in a terminal on {machine.name}. There is no token to make.{!first && " To use a token made by hand, paste it below."}</p>
        </div>
      )}
      {error && (
        <p role="alert" className="mt-1 text-xs text-red-300">
          {error.message}
        </p>
      )}
      <Dialog.Root open={running !== undefined} onOpenChange={(open) => !open && show(undefined)}>
        <Dialog.Portal>
          <div>
            <Dialog.Overlay className={scrim} />
            {running && (
              <Signing
                key={running.sign_in}
                running={running}
                name={machine.name}
                title={TITLE}
                here={here}
                queryKey={keyOf(running)}
                ask={() => ask(running)}
                show={(outcome) => (first && outcome.state === "signed_in" ? undefined : shown(outcome, machine.name))}
                onSignedIn={first && (() => signedIn(running))}
              />
            )}
          </div>
        </Dialog.Portal>
      </Dialog.Root>
    </>
  );
}
