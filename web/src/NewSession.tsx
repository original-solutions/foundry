import { useMutation } from "@tanstack/react-query";
import { useContext, useRef, useState, type ReactElement, type ReactNode } from "react";
import { Dialog, DropdownMenu, Popover } from "radix-ui";
import { CheckIcon, ChevronDownSmallIcon, ChevronIcon, ChevronUpIcon, FolderGitIcon, LogOutIcon, PencilIcon, SearchIcon, TriangleAlertIcon } from "./accountIcons";
import { dots, EFFORTS, groupAccounts, MODELS, providerLabel, sessionDefaults, tones, words } from "./accounts";
import { accentButton, AddClaudeAccount, DialogHead, outlined, plainButton, scrim, shadow, type AddAccountOpen } from "./AddAccount";
import { ApiError, type SessionPick } from "./api";
import { AttachButton, addFiles, FileChips, removeFile } from "./Attachments";
import { FleetViewContext } from "./FleetView";
import { FirstPrompt, promptLabel, promptOf } from "./FirstPrompt";
import type { AccountStatus, IdentityKey } from "./generated/wire";
import { couldNot } from "./labels";
import { FileNotSent, sendThenStart } from "./launch";
import { takesStartChoices } from "./machineAccess";
import { button, useReturnFocus } from "./Modal";

const card = `absolute top-[max(16px,calc(50vh-262px))] inset-x-0 mx-auto z-50 flex w-[560px] max-w-[calc(100vw-32px)] max-h-[calc(100dvh-32px)] flex-col items-start overflow-clip rounded-[10px] bg-(--set-card) font-flow leading-[normal] ${shadow} ${outlined}`;
const popover = `z-50 flex items-start overflow-hidden rounded-[10px] bg-(--set-card) font-flow leading-[normal] ${shadow} ${outlined}`;
const field = `flex h-[34px] w-full shrink-0 items-center gap-2 rounded-md bg-(--set-raised) px-2.5 ${outlined}`;

interface Where {
  id: string;
  name: string;
}

interface Signed {
  identity: IdentityKey;
  email: string;
  status: AccountStatus;
}

function Field({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="flex w-full shrink-0 flex-col items-start gap-1.5">
      <span className={promptLabel}>{title}</span>
      {children}
    </div>
  );
}

function Efforts({ value, takes, onPick }: { value?: string; takes: boolean; onPick: (effort: string) => void }) {
  return (
    <div className="mt-[-0.5px] box-content flex h-[73.5px] w-[340px] shrink-0 flex-col items-start gap-2 border-t border-(--set-border) px-3 pt-2.5 pb-3 max-md:h-auto max-md:w-[calc(100%-24px)]">
      <span className="text-[11px] whitespace-nowrap text-(--set-dim)">Effort</span>
      <div role="radiogroup" aria-label="Effort" className={`flex w-fit shrink-0 items-start gap-0.5 rounded-lg bg-(--set-raised) p-[3px] max-md:flex-wrap ${outlined}`}>
        {EFFORTS.map((effort) => (
          <button
            key={effort}
            type="button"
            role="radio"
            aria-checked={effort === value}
            disabled={!takes}
            onClick={() => onPick(effort)}
            className={`flex w-fit shrink-0 items-start rounded-md px-2.5 py-[5px] text-[12px] whitespace-nowrap disabled:cursor-not-allowed disabled:opacity-50 ${effort === value ? "bg-(--set-card) font-semibold text-(--set-text)" : "text-(--set-muted)"}`}
          >
            {effort}
          </button>
        ))}
      </div>
    </div>
  );
}

function ModelRows({ model, onPick }: { model: string; onPick: (model: string) => void }) {
  const [search, setSearch] = useState("");
  const [custom, setCustom] = useState(false);
  const needle = search.trim().toLowerCase();
  const catalogue = MODELS.includes(model) ? MODELS : [model, ...MODELS];
  const shown = catalogue.filter((m) => m.toLowerCase().includes(needle));
  return (
    <div className="flex min-w-0 flex-1 flex-col items-start max-md:w-full">
      <div className="mb-[-0.5px] box-content flex h-[35.5px] w-[340px] shrink-0 items-center gap-2 border-b border-(--set-border) px-3 py-2.5 max-md:w-[calc(100%-24px)]">
        <SearchIcon className="text-(--set-dim)" />
        <input
          aria-label="Search models"
          placeholder="Search models"
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          className="min-w-0 flex-1 bg-transparent text-[13px] text-(--set-text) outline-none placeholder:text-(--set-dim)"
        />
      </div>
      <div className="flex w-full shrink-0 flex-col items-start gap-px p-1.5">
        <div role="group" aria-label="Models" className="contents">
          {shown.map((m) => (
            <button
              key={m}
              type="button"
              aria-pressed={m === model}
              onClick={() => onPick(m)}
              className={`flex w-full shrink-0 items-center gap-2 rounded-md px-2.5 py-[7px] text-left text-[13px] text-(--set-text) ${m === model ? "bg-(--set-raised) font-semibold" : ""}`}
            >
              <span className="flex-1">{m}</span>
              {m === model && <CheckIcon className="text-(--set-accent-text)" />}
            </button>
          ))}
        </div>
        {custom ? (
          <div className="flex w-full shrink-0 items-center gap-2 rounded-md px-2.5 py-[3px]">
            <PencilIcon className="text-(--set-dim)" />
            <input
              autoFocus
              aria-label="Custom model"
              placeholder="Model name"
              onKeyDown={(event) => {
                if (event.key !== "Enter") return;
                event.preventDefault();
                const typed = event.currentTarget.value.trim();
                if (typed === "") return;
                onPick(typed);
                setCustom(false);
              }}
              className="min-w-0 flex-1 bg-transparent py-1 text-[13px] text-(--set-text) outline-none placeholder:text-(--set-dim)"
            />
          </div>
        ) : (
          <button type="button" onClick={() => setCustom(true)} className="flex w-full shrink-0 items-center gap-2 rounded-md px-2.5 py-[7px] text-left text-[13px] whitespace-nowrap text-(--set-muted)">
            <PencilIcon />
            Custom model…
          </button>
        )}
      </div>
    </div>
  );
}

function ModelPicker({ model, effort, takesEffort, onModel, onEffort }: { model: string; effort?: string; takesEffort: boolean; onModel: (model: string) => void; onEffort: (effort: string) => void }) {
  const [open, setOpen] = useState(false);
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        className={`flex h-[34px] w-fit shrink-0 items-center gap-2 rounded-md bg-(--set-raised) px-2.5 outline-1 outline-offset-[-0.5px] outline-solid ${open ? "outline-(--set-accent)" : "outline-(--set-border)"}`}
      >
        <span className="text-[13px] font-medium whitespace-nowrap text-(--set-text)">{`${providerLabel("claude")} · ${model} · ${effort ?? "auto"}`}</span>
        {open ? <ChevronUpIcon className="text-(--set-muted)" /> : <ChevronIcon className="text-(--set-muted)" />}
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content data-page-anchored="" data-testid="model-picker-popover" side="bottom" align="start" sideOffset={3} collisionPadding={8} className={`${popover} w-[460px] max-w-[calc(100vw-16px)] max-md:flex-col`}>
          <div className="mr-[-0.5px] box-content flex h-[245px] w-[119.5px] shrink-0 flex-col items-start gap-0.5 border-r border-(--set-border) p-1.5 max-md:mr-0 max-md:mb-[-0.5px] max-md:h-auto max-md:w-[calc(100%-12px)] max-md:border-r-0 max-md:border-b">
            <div data-testid="provider" className="flex w-full shrink-0 items-center gap-2 rounded-md bg-(--set-raised) px-2.5 py-[7px] text-[12px] font-semibold whitespace-nowrap text-(--set-text)">
              {providerLabel("claude")}
            </div>
          </div>
          <div className="flex min-w-0 flex-1 flex-col items-start max-md:w-full">
            <ModelRows model={model} onPick={onModel} />
            <Efforts value={effort} takes={takesEffort} onPick={onEffort} />
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

function AccountMenu({
  machine,
  signed,
  current,
  automatic,
  open,
  onOpenChange,
  onPick,
}: {
  machine: string;
  signed: Signed[];
  current: Signed;
  automatic: boolean;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onPick: (identity: IdentityKey) => void;
}) {
  return (
    <DropdownMenu.Root modal={false} open={open} onOpenChange={onOpenChange}>
      <DropdownMenu.Trigger className="flex w-fit shrink-0 items-center gap-1.5 pt-0.5">
        <span className="text-[12px] whitespace-nowrap text-(--set-dim)">Account</span>
        <span className="text-[12px] font-medium whitespace-nowrap text-(--set-text)">{automatic ? `${current.email} (automatic)` : current.email}</span>
        <ChevronDownSmallIcon className="text-(--set-muted)" />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content data-page-anchored="" data-testid="account-menu" side="bottom" align="start" sideOffset={3} collisionPadding={8} style={{ outline: undefined }} className={`${popover} w-[340px] max-w-[calc(100vw-16px)] flex-col gap-px p-1.5`}>
          <DropdownMenu.Label className="flex w-full shrink-0 items-start px-2.5 pt-1.5 pb-2">
            <span className="text-[11px] whitespace-nowrap text-(--set-dim)">{`Signed in on ${machine}`}</span>
          </DropdownMenu.Label>
          <DropdownMenu.RadioGroup value={current.identity} onValueChange={(identity) => onPick(identity as IdentityKey)} className="flex w-full flex-col gap-px">
            {signed.map((entry) => {
              const on = entry.identity === current.identity;
              return (
                <DropdownMenu.RadioItem
                  key={entry.identity}
                  value={entry.identity}
                  className="flex w-full shrink-0 cursor-default items-center gap-2 rounded-md px-2.5 py-2 text-left outline-none select-none data-highlighted:bg-(--set-raised) data-[state=checked]:bg-(--set-raised)"
                >
                  <span className="flex-1 font-flow-mono text-[12px] text-(--set-text)">{entry.email}</span>
                  <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-[3px] ${dots[entry.status]}`} />
                  <span className={`text-[11px] whitespace-nowrap ${tones[entry.status]}`}>{words[entry.status]}</span>
                  <span className="flex size-3.5 shrink-0">{on && <CheckIcon className="text-(--set-accent-text)" />}</span>
                </DropdownMenu.RadioItem>
              );
            })}
          </DropdownMenu.RadioGroup>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

type Refusal = "account_at_limit" | "account_signed_out" | "account_failed" | "no_account";

const REFUSALS: readonly Refusal[] = ["account_at_limit", "account_signed_out", "account_failed", "no_account"];

function refusalOf(error: unknown): { reason: Refusal; message: string } | undefined {
  if (!(error instanceof ApiError)) return undefined;
  const reason = REFUSALS.find((r) => r === error.reason);
  return reason ? { reason, message: error.message } : undefined;
}

const action = "text-[12px] font-semibold whitespace-nowrap disabled:opacity-50";

function RefusedNotice({ reason, message, onTryAgain, onSignIn, onPick }: { reason: Refusal; message: string; onTryAgain: () => void; onSignIn?: () => void; onPick?: () => void }) {
  const atLimit = reason === "account_at_limit";
  const signedOut = reason === "account_signed_out";
  const testId = atLimit ? "usage-limit-notice" : signedOut ? "signed-out-notice" : "account-refused-notice";
  const tone = atLimit ? "text-(--set-warn)" : "text-(--set-err)";
  return (
    <div data-testid={testId} className={`flex w-full shrink-0 items-start gap-2.5 rounded-lg bg-(--set-raised) px-3 py-2.5 outline-1 outline-offset-[-0.5px] outline-solid ${atLimit ? "outline-(--set-warn)" : "outline-(--set-err)"}`}>
      {signedOut ? <LogOutIcon className={tone} /> : <TriangleAlertIcon className={tone} />}
      <div className="flex min-w-0 flex-1 flex-col items-start gap-2">
        <p role="alert" className="w-full text-[13px] leading-[19px] text-(--set-text)">
          {message}
        </p>
        <div className="flex w-fit shrink-0 items-start gap-3.5">
          {atLimit && (
            <button type="button" onClick={onTryAgain} className={`${action} ${tone}`}>
              Try again
            </button>
          )}
          {signedOut && (
            <button type="button" onClick={onSignIn} disabled={onSignIn === undefined} className={`${action} ${tone}`}>
              Sign in again
            </button>
          )}
          <button type="button" onClick={onPick} disabled={onPick === undefined} className={`${action} text-(--set-muted)`}>
            Pick another account
          </button>
        </div>
      </div>
    </div>
  );
}

function StaticAccount({ children }: { children: ReactNode }) {
  return (
    <div className="flex w-fit shrink-0 items-center gap-1.5 pt-0.5">
      <span className="text-[12px] whitespace-nowrap text-(--set-dim)">Account</span>
      <span className="text-[12px] font-medium whitespace-nowrap text-(--set-text)">{children}</span>
    </div>
  );
}

export function NewSession({
  workspace,
  name,
  project,
  branch,
  machine,
  trigger = "New session",
  onClose,
  onStarted,
}: {
  workspace: string;
  name?: string;
  project: string;
  branch?: string | null;
  machine?: Where;
  trigger?: ReactElement | string;
  onClose?: () => void;
  onStarted?: (session: string) => void;
}) {
  const view = useContext(FleetViewContext);
  const fleet = view?.state;
  const defaults = sessionDefaults(fleet?.settings.accounts);
  const [open, setOpen] = useState(!!onClose);
  const [prompt, setPrompt] = useState("");
  const [files, setFiles] = useState<File[]>([]);
  const [refusals, setRefusals] = useState<string[]>([]);
  const [model, setModel] = useState<string>();
  const [effort, setEffort] = useState<string>();
  const [account, setAccount] = useState<IdentityKey>();
  const [menuOpen, setMenuOpen] = useState(false);
  const [signingIn, setSigningIn] = useState<AddAccountOpen>();
  const sending = useRef<AbortController>(null);
  const attachInput = useRef<HTMLInputElement>(null);
  const focus = useReturnFocus();
  const start = useMutation({
    mutationFn: (input: { pick: SessionPick; prompt?: string; files: File[]; signal: AbortSignal }) => sendThenStart(workspace, input.pick, input.prompt, input.files, input.signal),
  });
  const chosenModel = model ?? defaults.model;
  const choosing = machine !== undefined && takesStartChoices(machine, fleet?.capabilities ?? {}, view?.here);
  const chosenEffort = choosing ? (effort ?? defaults.effort) : undefined;

  const signed: Signed[] =
    machine === undefined
      ? []
      : groupAccounts(fleet?.accounts, fleet?.settings.accounts).enabled.flatMap((identity) => {
          const record = identity.signins.find((s) => s.machine === machine.id)?.record;
          return record ? [{ identity: identity.identity, email: identity.email, status: record.status }] : [];
        });
  const gateway = machine === undefined ? undefined : fleet?.held[machine.id]?.gateway?.url;
  const gatewayed = gateway === "stored" || gateway === "install";
  const picked = signed.find((s) => s.identity === account);
  const current = picked ?? signed[0];
  const menu = !gatewayed && current !== undefined && machine !== undefined && choosing;
  const refusal = refusalOf(start.error);

  const change = (next: boolean) => {
    sending.current?.abort();
    setOpen(next);
    if (next) {
      setPrompt("");
      setFiles([]);
      setRefusals([]);
      setModel(undefined);
      setEffort(undefined);
      setAccount(undefined);
    } else onClose?.();
    setMenuOpen(false);
    setSigningIn(undefined);
    start.reset();
  };
  const send = (tryAgain: boolean) => {
    if (start.isPending) return;
    const pick: SessionPick = {
      model: chosenModel,
      ...(chosenEffort === undefined ? {} : { effort: chosenEffort }),
      ...(picked === undefined || gatewayed || !choosing ? {} : { account: picked.identity }),
      ...(tryAgain && choosing && !gatewayed ? { try_again: true } : {}),
    };
    sending.current = new AbortController();
    start.mutate(
      { pick, prompt: promptOf(prompt), files, signal: sending.current.signal },
      {
        onSuccess: (session) => {
          onStarted?.(session);
          change(false);
        },
      },
    );
  };
  const pickAccount = (identity: IdentityKey) => {
    setAccount(identity);
    start.reset();
  };
  const attach = (added: File[]) => {
    if (added.length === 0) return;
    const next = addFiles(files, added);
    setRefusals(next.refused);
    setFiles(next.files);
  };
  const where = [project, branch, machine?.name].filter((part) => part).join(" · ");

  return (
    <Dialog.Root open={open} onOpenChange={change}>
      {onClose === undefined && (typeof trigger === "string" ? <Dialog.Trigger className={button}>{trigger}</Dialog.Trigger> : <Dialog.Trigger asChild>{trigger}</Dialog.Trigger>)}
      <Dialog.Portal>
        <Dialog.Overlay className={scrim} />
        <Dialog.Content data-testid="new-session-dialog" aria-describedby={undefined} {...(onClose ? focus : {})} className={card}>
          <DialogHead title="New session" className="pb-1" />
          <form
            className="flex w-full min-h-0 flex-col items-start"
            onSubmit={(event) => {
              event.preventDefault();
              send(false);
            }}
          >
            <div className="flex w-full min-h-0 flex-col items-start gap-4 overflow-y-auto px-5 pt-3 pb-5">
              <Field title="Workspace">
                <div className={field}>
                  <FolderGitIcon className="text-(--set-muted)" />
                  <span className="flex-1 truncate text-[13px] text-(--set-text)">{where}</span>
                  <ChevronIcon className="text-(--set-muted)" />
                </div>
              </Field>
              <FirstPrompt
                id={`first-prompt-${workspace}`}
                label="Prompt"
                value={prompt}
                onChange={setPrompt}
                autoFocus
                disabled={start.isPending}
                onFiles={attach}
                adornment={<AttachButton onFiles={attach} disabled={start.isPending} inputRef={attachInput} />}
              >
                {files.length > 0 && (
                  <div className="min-w-0 py-1">
                    <FileChips
                      files={files}
                      after={attachInput}
                      disabled={start.isPending}
                      onRemove={(gone) => {
                        const next = removeFile(files, refusals, gone);
                        setFiles(next.files);
                        setRefusals(next.refused);
                      }}
                    />
                  </div>
                )}
                {refusals.map((refusal) => (
                  <p key={refusal} role="alert" className="text-[12px] text-(--set-err)">
                    {refusal}
                  </p>
                ))}
              </FirstPrompt>
              <Field title="Model">
                <ModelPicker model={chosenModel} effort={chosenEffort} takesEffort={choosing} onModel={setModel} onEffort={setEffort} />
                {gatewayed ? (
                  <StaticAccount>Gateway</StaticAccount>
                ) : current && machine && !choosing ? (
                  <StaticAccount>{`${current.email} (automatic)`}</StaticAccount>
                ) : current && machine ? (
                  <AccountMenu machine={machine.name} signed={signed} current={current} automatic={picked === undefined} open={menuOpen} onOpenChange={setMenuOpen} onPick={pickAccount} />
                ) : machine ? (
                  <StaticAccount>{`None signed in on ${machine.name}`}</StaticAccount>
                ) : null}
              </Field>
              {refusal ? (
                <RefusedNotice
                  reason={refusal.reason}
                  message={refusal.message}
                  onTryAgain={() => send(true)}
                  onSignIn={machine ? () => setSigningIn({ selected: machine.id, email: picked?.email }) : undefined}
                  onPick={menu ? () => setMenuOpen(true) : undefined}
                />
              ) : start.isError && (
                <p role="alert" className="text-[12px] text-(--set-err)">
                  {start.error instanceof FileNotSent ? `${start.error.message}. The session did not start.` : couldNot(`start a session in ${name ?? project}`, start.error)}
                </p>
              )}
            </div>
            <div className="mt-[-0.5px] box-content flex h-[53.5px] w-full shrink-0 items-center justify-end gap-2 border-t border-(--set-border) px-5 py-3">
              <Dialog.Close className={plainButton}>Cancel</Dialog.Close>
              <button type="submit" disabled={start.isPending} className={accentButton}>
                Start session
              </button>
            </div>
          </form>
          <AddClaudeAccount open={signingIn} onClose={() => setSigningIn(undefined)} onSignedIn={start.reset} machines={view?.machines ?? []} here={view?.here} />
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
