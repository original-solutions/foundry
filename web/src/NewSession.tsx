import { useMutation } from "@tanstack/react-query";
import { useContext, useRef, useState, type ReactElement, type ReactNode } from "react";
import { Dialog, Popover } from "radix-ui";
import { CheckIcon, ChevronDownSmallIcon, ChevronIcon, ChevronUpIcon, FolderGitIcon, PencilIcon, SearchIcon, XIcon } from "./accountIcons";
import { dots, EFFORTS, groupAccounts, MODELS, providerLabel, sessionDefaults, tones, words } from "./accounts";
import type { SessionPick } from "./api";
import { AttachButton, addFiles, FileChips } from "./Attachments";
import { FleetViewContext } from "./FleetView";
import { promptOf } from "./FirstPrompt";
import type { AccountStatus, IdentityKey } from "./generated/wire";
import { couldNot } from "./labels";
import { FileNotSent, sendThenStart } from "./launch";
import { button, useReturnFocus } from "./Modal";

const outlined = "outline-1 outline-offset-[-0.5px] outline-(--set-border) outline-solid";
const scrim = "absolute inset-0 z-50 bg-(--set-scrim)";
const shadow = "shadow-[0_16px_48px_var(--set-shadow)]";
const card = `absolute top-[max(16px,calc(50vh-262px))] inset-x-0 mx-auto z-50 flex w-[560px] max-w-[calc(100vw-32px)] max-h-[calc(100dvh-32px)] flex-col items-start overflow-hidden rounded-[10px] bg-(--set-card) font-flow leading-[normal] ${shadow} ${outlined}`;
const popover = `z-50 flex items-start overflow-hidden rounded-[10px] bg-(--set-card) font-flow leading-[normal] ${shadow} ${outlined}`;
const buttonText = "text-[12px] font-semibold whitespace-nowrap";
const accentButton = `flex h-[30px] shrink-0 items-center rounded-md bg-(--set-accent) px-3 text-(--set-on-accent) disabled:opacity-50 ${buttonText}`;
const plainButton = `flex h-[30px] shrink-0 items-center rounded-md px-3 text-(--set-text) ${outlined} ${buttonText}`;
const label = "text-[12px] font-medium whitespace-nowrap text-(--set-text)";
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
      <span className={label}>{title}</span>
      {children}
    </div>
  );
}

function Efforts({ value, onPick }: { value: string; onPick: (effort: string) => void }) {
  return (
    <div className="mt-[-0.5px] box-content flex h-[73.5px] w-[340px] shrink-0 flex-col items-start gap-2 border-t border-(--set-border) px-3 pt-2.5 pb-3">
      <span className="text-[11px] whitespace-nowrap text-(--set-dim)">Effort</span>
      <div role="radiogroup" aria-label="Effort" className={`flex w-fit shrink-0 items-start gap-0.5 rounded-lg bg-(--set-raised) p-[3px] ${outlined}`}>
        {EFFORTS.map((effort) => (
          <button
            key={effort}
            type="button"
            role="radio"
            aria-checked={effort === value}
            onClick={() => onPick(effort)}
            className={`flex w-fit shrink-0 items-start rounded-md px-2.5 py-[5px] text-[12px] whitespace-nowrap ${effort === value ? "bg-(--set-card) font-semibold text-(--set-text)" : "text-(--set-muted)"}`}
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
    <div className="flex min-w-0 flex-1 flex-col items-start">
      <div className="mb-[-0.5px] box-content flex h-[35.5px] w-[340px] shrink-0 items-center gap-2 border-b border-(--set-border) px-3 py-2.5">
        <SearchIcon className="text-(--set-dim)" />
        <input
          aria-label="Search models"
          placeholder="Search models"
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          className="min-w-0 flex-1 bg-transparent text-[13px] text-(--set-text) outline-none placeholder:text-(--set-dim)"
        />
      </div>
      <div role="listbox" aria-label="Models" className="flex w-full shrink-0 flex-col items-start gap-px p-1.5">
        {shown.map((m) => (
          <button
            key={m}
            type="button"
            role="option"
            aria-selected={m === model}
            onClick={() => onPick(m)}
            className={`flex w-full shrink-0 items-center gap-2 rounded-md px-2.5 py-[7px] text-left text-[13px] text-(--set-text) ${m === model ? "bg-(--set-raised) font-semibold" : ""}`}
          >
            <span className="flex-1">{m}</span>
            {m === model && <CheckIcon className="text-(--set-accent-text)" />}
          </button>
        ))}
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

function ModelPicker({ model, effort, onModel, onEffort }: { model: string; effort: string; onModel: (model: string) => void; onEffort: (effort: string) => void }) {
  const [open, setOpen] = useState(false);
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        className={`flex h-[34px] w-fit shrink-0 items-center gap-2 rounded-md bg-(--set-raised) px-2.5 outline-1 outline-offset-[-0.5px] outline-solid ${open ? "outline-(--set-accent)" : "outline-(--set-border)"}`}
      >
        <span className="text-[13px] font-medium whitespace-nowrap text-(--set-text)">{`${providerLabel("claude")} · ${model} · ${effort}`}</span>
        {open ? <ChevronUpIcon className="text-(--set-muted)" /> : <ChevronIcon className="text-(--set-muted)" />}
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content data-page-anchored="" data-testid="model-picker-popover" side="bottom" align="start" sideOffset={3} collisionPadding={8} className={`${popover} w-[460px] max-w-[calc(100vw-16px)]`}>
          <div className="mr-[-0.5px] box-content flex h-[245px] w-[119.5px] shrink-0 flex-col items-start gap-0.5 border-r border-(--set-border) p-1.5">
            <div data-testid="provider" className="flex w-full shrink-0 items-center gap-2 rounded-md bg-(--set-raised) px-2.5 py-[7px] text-[12px] font-semibold whitespace-nowrap text-(--set-text)">
              {providerLabel("claude")}
            </div>
          </div>
          <div className="flex min-w-0 flex-1 flex-col items-start">
            <ModelRows model={model} onPick={onModel} />
            <Efforts value={effort} onPick={onEffort} />
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

function AccountMenu({ machine, signed, current, automatic, onPick }: { machine: string; signed: Signed[]; current: Signed; automatic: boolean; onPick: (identity: IdentityKey) => void }) {
  const [open, setOpen] = useState(false);
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger className="flex w-fit shrink-0 items-center gap-1.5 pt-0.5">
        <span className="text-[12px] whitespace-nowrap text-(--set-dim)">Account</span>
        <span className="text-[12px] font-medium whitespace-nowrap text-(--set-text)">{automatic ? `${current.email} (automatic)` : current.email}</span>
        <ChevronDownSmallIcon className="text-(--set-muted)" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content data-page-anchored="" data-testid="account-menu" side="bottom" align="start" sideOffset={3} collisionPadding={8} className={`${popover} w-[340px] max-w-[calc(100vw-16px)] flex-col gap-px p-1.5`}>
          <div className="flex w-full shrink-0 items-start px-2.5 pt-1.5 pb-2">
            <span className="text-[11px] whitespace-nowrap text-(--set-dim)">{`Signed in on ${machine}`}</span>
          </div>
          <div role="listbox" aria-label="Accounts" className="flex w-full flex-col gap-px">
            {signed.map((entry) => {
              const on = entry.identity === current.identity;
              return (
                <button
                  key={entry.identity}
                  type="button"
                  role="option"
                  aria-selected={on}
                  onClick={() => {
                    onPick(entry.identity);
                    setOpen(false);
                  }}
                  className={`flex w-full shrink-0 items-center gap-2 rounded-md px-2.5 py-2 text-left ${on ? "bg-(--set-raised)" : ""}`}
                >
                  <span className="flex-1 font-flow-mono text-[12px] text-(--set-text)">{entry.email}</span>
                  <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-[3px] ${dots[entry.status]}`} />
                  <span className={`text-[11px] whitespace-nowrap ${tones[entry.status]}`}>{words[entry.status]}</span>
                  <span className="flex size-3.5 shrink-0">{on && <CheckIcon className="text-(--set-accent-text)" />}</span>
                </button>
              );
            })}
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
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
  project,
  branch,
  machine,
  trigger = "New session",
  onClose,
  onStarted,
}: {
  workspace: string;
  project: string;
  branch?: string | null;
  machine?: Where;
  trigger?: ReactElement | string;
  onClose?: () => void;
  onStarted?: (session: string) => void;
}) {
  const fleet = useContext(FleetViewContext)?.state;
  const defaults = sessionDefaults(fleet?.settings.accounts);
  const stored = fleet?.settings.accounts?.defaults?.effort;
  const [open, setOpen] = useState(!!onClose);
  const [prompt, setPrompt] = useState("");
  const [files, setFiles] = useState<File[]>([]);
  const [refusals, setRefusals] = useState<string[]>([]);
  const [model, setModel] = useState<string>();
  const [effort, setEffort] = useState<string>();
  const [account, setAccount] = useState<IdentityKey>();
  const sending = useRef<AbortController>(null);
  const focus = useReturnFocus();
  const start = useMutation({
    mutationFn: (input: { pick: SessionPick; prompt?: string; files: File[]; signal: AbortSignal }) => sendThenStart(workspace, input.pick, input.prompt, input.files, input.signal),
  });
  const chosenModel = model ?? defaults.model;
  const shownEffort = effort ?? defaults.effort;
  const sentEffort = effort ?? stored;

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
          <div className="flex w-full shrink-0 items-center px-5 pt-[18px] pb-1">
            <Dialog.Title className="flex-1 text-[15px] font-semibold text-(--set-text)">New session</Dialog.Title>
            <Dialog.Close aria-label="Close" className="flex">
              <XIcon className="text-(--set-dim)" />
            </Dialog.Close>
          </div>
          <form
            className="flex w-full min-h-0 flex-col items-start"
            onSubmit={(event) => {
              event.preventDefault();
              if (start.isPending) return;
              const pick: SessionPick = { model: chosenModel, ...(sentEffort === undefined ? {} : { effort: sentEffort }), ...(picked === undefined || gatewayed ? {} : { account: picked.identity }) };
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
            }}
          >
            <div className="flex w-full min-h-0 shrink-0 flex-col items-start gap-4 overflow-y-auto px-5 pt-3 pb-5">
              <Field title="Workspace">
                <div className={field}>
                  <FolderGitIcon className="text-(--set-muted)" />
                  <span className="flex-1 truncate text-[13px] text-(--set-text)">{where}</span>
                  <ChevronIcon className="text-(--set-muted)" />
                </div>
              </Field>
              <div className="flex w-full shrink-0 flex-col items-start gap-1.5">
                <label htmlFor={`first-prompt-${workspace}`} className={label}>
                  Prompt
                </label>
                <div className={`group relative h-[120px] w-full shrink-0 rounded-md bg-(--set-raised) px-3 py-2.5 ${outlined}`}>
                  <textarea
                    id={`first-prompt-${workspace}`}
                    name="prompt"
                    autoFocus
                    value={prompt}
                    onChange={(event) => setPrompt(event.target.value)}
                    onPaste={(event) => {
                      if (start.isPending || event.clipboardData.files.length === 0) return;
                      event.preventDefault();
                      attach(Array.from(event.clipboardData.files));
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                        event.preventDefault();
                        event.currentTarget.form?.requestSubmit();
                      }
                    }}
                    className="block size-full resize-none bg-transparent text-[13px] leading-[19px] text-(--set-text) outline-none placeholder:text-(--set-dim)"
                  />
                  <div className="absolute right-0 bottom-0 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100 pointer-coarse:opacity-100">
                    <AttachButton onFiles={attach} disabled={start.isPending} />
                  </div>
                </div>
                {files.length > 0 && (
                  <div className="min-w-0 py-1">
                    <FileChips files={files} disabled={start.isPending} onRemove={(gone) => setFiles(files.filter((f) => f !== gone))} />
                  </div>
                )}
                {refusals.map((refusal) => (
                  <p key={refusal} role="alert" className="text-[12px] text-(--set-err)">
                    {refusal}
                  </p>
                ))}
              </div>
              <Field title="Model">
                <ModelPicker model={chosenModel} effort={shownEffort} onModel={setModel} onEffort={setEffort} />
                {gatewayed ? (
                  <StaticAccount>Gateway</StaticAccount>
                ) : current && machine ? (
                  <AccountMenu machine={machine.name} signed={signed} current={current} automatic={picked === undefined} onPick={setAccount} />
                ) : machine ? (
                  <StaticAccount>{`None signed in on ${machine.name}`}</StaticAccount>
                ) : null}
              </Field>
              {start.isError && (
                <p role="alert" className="text-[12px] text-(--set-err)">
                  {start.error instanceof FileNotSent ? `${start.error.message}. The session did not start.` : couldNot(`start a session in ${project}`, start.error)}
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
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
