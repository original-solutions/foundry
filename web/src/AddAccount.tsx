import { useMutation, useQuery } from "@tanstack/react-query";
import { Dialog } from "radix-ui";
import { useEffect, useState, type ReactNode } from "react";
import { AlertCircleIcon, CheckCircleIcon, XIcon } from "./accountIcons";
import { ApiError } from "./api";
import { useReturnFocus } from "./Modal";
import { rove } from "./roving";
import { planName, signInOutcome, startSignIn, type SignInOutcome, type SignInStarted } from "./accounts";
import type { MachineView } from "./fleet";
import { TerminalPane } from "./TerminalPane";

export interface AddAccountOpen {
  selected?: string;
  held?: string[];
  email?: string;
}

export const outlined = "outline-1 outline-offset-[-0.5px] outline-(--set-border) outline-solid";
export const scrim = "absolute inset-0 z-50 bg-(--set-scrim)";
export const shadow = "shadow-[0_16px_48px_var(--set-shadow)]";
const card = `absolute top-[max(16px,calc(50vh-220px))] left-1/2 z-50 flex max-w-[calc(100vw-32px)] -translate-x-1/2 flex-col items-start overflow-hidden rounded-[10px] bg-(--set-card) font-flow leading-[normal] ${shadow} ${outlined}`;
export const buttonText = "text-[12px] font-semibold whitespace-nowrap";
export const accentButton = `flex h-[30px] shrink-0 items-center rounded-md bg-(--set-accent) px-3 text-(--set-on-accent) disabled:opacity-50 ${buttonText}`;
export const plainButton = `flex h-[30px] shrink-0 items-center rounded-md px-3 text-(--set-text) ${outlined} ${buttonText}`;

export function DialogHead({ title, className = "", closable = true }: { title: string; className?: string; closable?: boolean }) {
  return (
    <div className={`flex w-full shrink-0 items-center px-5 pt-[18px] ${className}`}>
      <Dialog.Title className="flex-1 text-[15px] font-semibold text-(--set-text)">{title}</Dialog.Title>
      {closable && (
        <Dialog.Close aria-label="Close" className="flex">
          <XIcon className="text-(--set-dim)" />
        </Dialog.Close>
      )}
    </div>
  );
}

function Footer({ children }: { children: ReactNode }) {
  return <div className="flex w-full shrink-0 items-center justify-end gap-2 border-t border-(--set-border) px-5 py-3">{children}</div>;
}

function Done() {
  return (
    <Dialog.Close className={accentButton}>Done</Dialog.Close>
  );
}

function Status({ online, held }: { online: boolean; held: boolean }) {
  return (
    <span className="flex shrink-0 items-center gap-1.5">
      <span aria-hidden="true" className={`size-1.5 rounded-[3px] ${online ? "bg-(--set-ok)" : "bg-(--set-dim)"}`} />
      <span className="text-[12px] whitespace-nowrap text-(--set-muted)">{!online ? "Offline" : held ? "signed in" : "online"}</span>
    </span>
  );
}

function MachineRow({ machine, checked, stop, held, last, onPick }: { machine: MachineView; checked: boolean; stop: boolean; held: boolean; last: boolean; onPick: () => void }) {
  const online = machine.status === "online";
  const shape = last ? "w-full" : "w-full border-b border-(--set-border)";
  return (
    <button
      type="button"
      role="radio"
      aria-checked={checked}
      aria-label={machine.name}
      tabIndex={stop ? 0 : -1}
      disabled={!online || held}
      onClick={onPick}
      className={`flex shrink-0 items-center gap-2.5 px-3 py-[11px] text-left disabled:cursor-not-allowed disabled:opacity-50 ${shape} ${checked ? "bg-(--set-raised)" : ""}`}
    >
      <span
        aria-hidden="true"
        className={`size-3.5 shrink-0 rounded-[7px] outline-solid ${checked ? "outline-4 outline-offset-[-2px] outline-(--set-accent)" : "outline-1 outline-offset-[-0.5px] outline-(--set-dim)"}`}
      />
      <span className="flex-1 font-flow-mono text-[13px] text-(--set-text)">{machine.name}</span>
      <Status online={online} held={held} />
    </button>
  );
}

function Pick({ open, title, machines, onStarted }: { open: AddAccountOpen; title: string; machines: MachineView[]; onStarted: (machine: string, started: SignInStarted) => void }) {
  const held = new Set(open.held ?? []);
  const choosable = (id: string | undefined) => id !== undefined && !held.has(id) && machines.some((m) => m.id === id && m.status === "online");
  const online = machines.filter((m) => m.status === "online");
  const only = held.size === 0 && online.length === 1 ? online[0].id : undefined;
  const [selected, setSelected] = useState(() => (choosable(open.selected) ? open.selected : only));
  const stop = choosable(selected) ? selected : machines.find((m) => choosable(m.id))?.id;
  const focus = useReturnFocus();
  const start = useMutation({
    mutationFn: (machine: string) => startSignIn(machine),
    onSuccess: (started, machine) => onStarted(machine, started),
  });
  const choose = (event: Event) => {
    const radio = event.currentTarget instanceof HTMLElement ? event.currentTarget.querySelector<HTMLElement>('[role=radio][tabindex="0"]') : null;
    if (!radio) return;
    event.preventDefault();
    radio.focus();
  };
  return (
    <Dialog.Content data-testid="add-claude-account-modal" aria-describedby={undefined} className={`${card} w-[500px]`} {...focus} onOpenAutoFocus={choose}>
      <DialogHead title={title} />
      <div className="flex w-full shrink-0 flex-col items-start gap-4 px-5 pt-2.5 pb-5">
        <p className="w-full text-[13px] leading-[19px] text-(--set-muted)">
          Pick the machine to sign in on. A terminal opens there running claude auth login. Finish the sign-in in your browser, in Anthropic's own flow. Foundry never sees your token.
        </p>
        <div role="radiogroup" aria-label="Machine" onKeyDown={(event) => rove(event, "[role=radio]:not(:disabled)")?.click()} className={`flex w-full shrink-0 flex-col items-start overflow-hidden rounded-lg ${outlined}`}>
          {machines.map((m, at) => (
            <MachineRow key={m.id} machine={m} checked={m.id === selected} stop={m.id === stop} held={held.has(m.id)} last={at === machines.length - 1} onPick={() => setSelected(m.id)} />
          ))}
        </div>
        {start.error && (
          <p role="alert" className="text-[12px] text-(--set-err)">
            {start.error.message}
          </p>
        )}
      </div>
      <Footer>
        <Dialog.Close className={plainButton}>Cancel</Dialog.Close>
        <button type="button" disabled={!choosable(selected) || start.isPending} title={choosable(selected) ? undefined : "Pick a machine to sign in on"} onClick={() => selected !== undefined && choosable(selected) && start.mutate(selected)} className={accentButton}>
          Open sign-in terminal
        </button>
      </Footer>
    </Dialog.Content>
  );
}

export interface Running {
  machine: string;
  sign_in: string;
  terminal: string;
}

export function Result({ testId, title, ok, children }: { testId: string; title: string; ok: boolean; children: ReactNode }) {
  const focus = useReturnFocus();
  return (
    <Dialog.Content data-testid={testId} aria-describedby={undefined} className={`${card} max-h-[calc(100dvh-max(16px,calc(50vh-220px))-16px)] w-[420px]`} {...focus}>
      <DialogHead title={title} />
      <div className="flex min-h-0 w-full items-start gap-2.5 overflow-y-auto px-5 pt-3 pb-5">
        {ok ? <CheckCircleIcon className="text-(--set-ok)" /> : <AlertCircleIcon className="text-(--set-err)" />}
        <div className="min-w-0 flex-1 text-[13px] leading-[19px] text-(--set-text)">{children}</div>
      </div>
      <Footer>
        <Done />
      </Footer>
    </Dialog.Content>
  );
}

function outcomeShown(outcome: SignInOutcome, name: string, title: string) {
  switch (outcome.state) {
    case "signed_in":
      return (
        <Result testId="signed-in-modal" title={title} ok>
          {`Signed in as ${outcome.email}${outcome.plan ? ` (${planName(outcome.plan)})` : ""} on ${name}.`}
        </Result>
      );
    case "duplicate":
      return <Result testId="already-signed-in-modal" title={title} ok={false}>{`${outcome.email} is already signed in on ${name}. The new sign-in was discarded.`}</Result>;
    case "failed":
      return <Result testId="sign-in-failed-modal" title={title} ok={false}>{outcome.reason}</Result>;
    case "pending":
      return undefined;
  }
}

export const settled = (outcome: { state: string } | undefined) => outcome !== undefined && outcome.state !== "pending";

const linkDownFor = 30000;
const checkHeldFor = 180000;
const linkDown = (error: Error) => !(error instanceof ApiError) || error.status === 502 || error.status === 503 || error.status === 504;

function failedAfter(state: { status: string; error: Error | null; errorUpdatedAt: number }, endedAt: number | undefined) {
  if (state.status !== "error" || state.error === null || endedAt === undefined || state.errorUpdatedAt < endedAt) return undefined;
  return !linkDown(state.error) || state.errorUpdatedAt - endedAt >= linkDownFor ? state.error : undefined;
}

export function Signing<O extends { state: string }>({ running, name, title, here, queryKey, ask, show, onSignedIn }: {
  running: Running;
  name: string;
  title: string;
  here?: string;
  queryKey: readonly string[];
  ask: () => Promise<O>;
  show: (outcome: O) => ReactNode;
  onSignedIn?: () => void;
}) {
  const [endedAt, setEndedAt] = useState<number>();
  const [releasedAt, setReleasedAt] = useState<number>();
  const ended = endedAt !== undefined;
  const focus = useReturnFocus();
  const outcome = useQuery({
    queryKey,
    queryFn: ask,
    retry: 2,
    staleTime: Infinity,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
    refetchInterval: (query) => (settled(query.state.data) || failedAfter(query.state, endedAt) ? false : 1000),
  });
  const signedIn = outcome.data?.state === "signed_in";
  useEffect(() => {
    if (signedIn) onSignedIn?.();
  }, [signedIn, onSignedIn]);
  useEffect(() => {
    if (endedAt === undefined) return;
    const timer = setTimeout(() => setReleasedAt(endedAt), Math.max(0, endedAt + checkHeldFor - Date.now()));
    return () => clearTimeout(timer);
  }, [endedAt]);
  const shown = outcome.data && show(outcome.data);
  if (shown) return shown;
  const failed = failedAfter(outcome, endedAt);
  if (failed) return <Result testId="sign-in-failed-modal" title={title} ok={false}>{failed.message}</Result>;
  const ending = () => {
    setEndedAt(Date.now());
    void outcome.refetch();
  };
  return (
    <Dialog.Content
      data-testid="sign-in-terminal-modal"
      aria-describedby={undefined}
      onEscapeKeyDown={(event) => event.preventDefault()}
      onInteractOutside={(event) => event.preventDefault()}
      className={`${card} w-[720px]`}
      {...focus}
    >
      <DialogHead title={title} closable={!ended || releasedAt === endedAt} />
      <div className="flex w-full shrink-0 flex-col items-start gap-3 px-5 pt-2.5 pb-5">
        <p className="w-full text-[13px] leading-[19px] text-(--set-muted)">{ended ? `Checking the sign-in on ${name}.` : `Signing in on ${name}. Finish the sign-in in your browser.`}</p>
        <div className={`h-[360px] w-full overflow-hidden rounded-lg bg-(--set-bg) ${outlined}`}>
          <TerminalPane id={running.terminal} running active machine={running.machine} here={running.machine === here} statusLine={false} onEnded={ending} />
        </div>
      </div>
    </Dialog.Content>
  );
}

export function AddClaudeAccount({ open, onClose, onSignedIn, machines, here }: { open: AddAccountOpen | undefined; onClose: () => void; onSignedIn?: () => void; machines: MachineView[]; here?: string }) {
  const [running, setRunning] = useState<Running>();
  const close = () => {
    setRunning(undefined);
    onClose();
  };
  const nameOf = (id: string) => machines.find((m) => m.id === id)?.name ?? id;
  const title = open?.email ? `Sign in as ${open.email}` : "Add Claude account";
  return (
    <Dialog.Root open={open !== undefined} onOpenChange={(next) => !next && close()}>
      <Dialog.Portal>
        <Dialog.Overlay className={scrim} />
        {open !== undefined &&
          (running ? (
            <Signing
              key={running.sign_in}
              running={running}
              name={nameOf(running.machine)}
              title={title}
              here={here}
              queryKey={["sign-in", running.machine, running.sign_in]}
              ask={() => signInOutcome(running.machine, running.sign_in)}
              show={(outcome) => outcomeShown(outcome, nameOf(running.machine), title)}
              onSignedIn={onSignedIn}
            />
          ) : (
            <Pick open={open} title={title} machines={machines} onStarted={(machine, started) => setRunning({ machine, ...started })} />
          ))}
      </Dialog.Portal>
    </Dialog.Root>
  );
}
