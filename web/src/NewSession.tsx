import { useMutation } from "@tanstack/react-query";
import { useContext, useRef, useState, type ReactElement, type ReactNode } from "react";
import { Dialog, DropdownMenu } from "radix-ui";
import { CheckIcon, ChevronDownSmallIcon, ChevronIcon, ChevronUpIcon, FolderGitIcon, LogOutIcon, TriangleAlertIcon } from "./accountIcons";
import { accountsRead, addedLogin, agentsOn, ANTIGRAVITY_OWN_SETTINGS, ANTIGRAVITY_SKILLS, antigravityLogin, antigravityLogins, antigravityPays, antigravityPick, antigravityRefusal, CODEX_SKILLS, codexPick, defaultAccount, defaultProvider, dots, GROK_BUTTONS, GROK_SKILLS, grokAccounts, grokPick, grokRefusal, groupAccounts, isKey, payLabel, providerLabel, providerOn, sessionDefaults, startEffort, takesAntigravityAccounts, tones, words, type AntigravityRefusal, type GrokRefusal, usesGateway, type SessionProvider } from "./accounts";
import { accentButton, AddAccount, AddClaudeAccount, DialogHead, outlined, plainButton, scrim, shadow, useAntigravitySignIn, Words, type AddAccountOpen } from "./AddAccount";
import { ApiError, type SessionPick } from "./api";
import { EffortPicker } from "./EffortPicker";
import { AttachButton, addFiles, FileChips, removeFile } from "./Attachments";
import { FleetViewContext } from "./FleetView";
import { FirstPrompt, promptLabel, promptOf } from "./FirstPrompt";
import { useAllAttention } from "./flow/attention";
import type { AccountKind, AccountStatus, IdentityKey } from "./generated/wire";
import { couldNot } from "./labels";
import { FileNotSent, sendThenStart } from "./launch";
import { takesStartChoices } from "./machineAccess";
import { ModelPicker, popover, type ProviderChoice } from "./ModelPicker";
import { button, useReturnFocus } from "./Modal";

const card = `absolute top-[max(16px,calc(50vh-262px))] inset-x-0 mx-auto z-50 flex w-[560px] max-w-[calc(100vw-32px)] max-h-[calc(100dvh-32px)] flex-col items-start overflow-clip rounded-[10px] bg-(--set-card) font-flow leading-[normal] ${shadow} ${outlined}`;
const field = `flex h-[34px] w-full shrink-0 items-center gap-2 rounded-md bg-(--set-raised) px-2.5 ${outlined}`;

interface Where {
  id: string;
  name: string;
}

interface Signed {
  identity: IdentityKey;
  kind: AccountKind;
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

function EffortSection({ value, takes, efforts, unset, onPick }: { value?: string; takes: boolean; efforts?: readonly string[]; unset?: string; onPick: (effort: string) => void }) {
  return (
    <div className="flex w-full shrink-0 flex-col items-start gap-2 border-t border-(--set-border) px-3 pt-2.5 pb-3">
      <span className="text-[11px] whitespace-nowrap text-(--set-dim)">Effort</span>
      <EffortPicker aria-label="Effort" value={value} efforts={efforts} unset={unset} disabled={!takes} onChange={onPick} className={`h-8 w-full shrink-0 rounded-md bg-(--set-raised) text-[12px] text-(--set-text) ${outlined}`} />
    </div>
  );
}

function triggerWords(provider: SessionProvider, model: string, effort = "auto") {
  if (provider === "claude") return `${providerLabel(provider)} · ${model} · ${effort}`;
  if (provider === "grok") return `${providerLabel(provider)} · ${model.trim() || "default"} · ${effort}`;
  return [providerLabel(provider), model.trim(), ...(provider === "codex" ? [effort] : [])].filter((part) => part !== "").join(" · ");
}

function ModelAndEffort({
  model,
  models,
  effort,
  efforts,
  takesEffort,
  providers,
  onModel,
  onEffort,
}: {
  model: string;
  models?: string[];
  effort?: string;
  efforts?: readonly string[];
  takesEffort: boolean;
  providers: ProviderChoice;
  onModel: (model: string) => void;
  onEffort: (effort: string) => void;
}) {
  return (
    <ModelPicker
      model={model}
      models={models}
      providers={providers}
      onModel={onModel}
      keepOpen
      trigger={(open) => (
        <button
          type="button"
          className={`flex h-[34px] w-fit shrink-0 items-center gap-2 rounded-md bg-(--set-raised) px-2.5 outline-1 outline-offset-[-0.5px] outline-solid ${open ? "outline-(--set-accent)" : "outline-(--set-border)"}`}
        >
          <span className="text-[13px] font-medium whitespace-nowrap text-(--set-text)">{triggerWords(providers.current, model, effort)}</span>
          {open ? <ChevronUpIcon className="text-(--set-muted)" /> : <ChevronIcon className="text-(--set-muted)" />}
        </button>
      )}
    >
      {providers.current !== "antigravity" && <EffortSection value={effort} takes={takesEffort} efforts={efforts} unset={providers.current === "claude" ? undefined : "auto"} onPick={onEffort} />}
    </ModelPicker>
  );
}

function AccountMenu({
  machine,
  signed,
  current,
  pays,
  automatic,
  open,
  disabled,
  onOpenChange,
  onPick,
}: {
  machine: string;
  signed: Signed[];
  current?: Signed;
  pays?: string;
  automatic: boolean;
  open: boolean;
  disabled: boolean;
  onOpenChange: (open: boolean) => void;
  onPick: (identity: IdentityKey) => void;
}) {
  return (
    <DropdownMenu.Root modal={false} open={open} onOpenChange={onOpenChange}>
      <DropdownMenu.Trigger disabled={disabled} className="flex w-fit shrink-0 items-center gap-1.5 pt-0.5 disabled:opacity-50">
        <span className="text-[12px] whitespace-nowrap text-(--set-dim)">Account</span>
        <span className="text-[12px] font-medium whitespace-nowrap text-(--set-text)">{current === undefined ? "Pick an account" : automatic ? `${current.email} (automatic)` : current.email}</span>
        {pays && <span className="text-[12px] whitespace-nowrap text-(--set-dim)">{pays}</span>}
        <ChevronDownSmallIcon className="text-(--set-muted)" />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content data-page-anchored="" data-testid="account-menu" side="bottom" align="start" sideOffset={3} collisionPadding={8} style={{ outline: undefined }} className={`${popover} w-[340px] max-w-[calc(100vw-16px)] flex-col gap-px p-1.5`}>
          <DropdownMenu.Label className="flex w-full shrink-0 items-start px-2.5 pt-1.5 pb-2">
            <span className="text-[11px] whitespace-nowrap text-(--set-dim)">{`Signed in on ${machine}`}</span>
          </DropdownMenu.Label>
          <DropdownMenu.RadioGroup value={current?.identity ?? ""} onValueChange={(identity) => onPick(identity as IdentityKey)} className="flex w-full flex-col gap-px">
            {signed.map((entry) => {
              const on = entry.identity === current?.identity;
              return (
                <DropdownMenu.RadioItem
                  key={entry.identity}
                  value={entry.identity}
                  disabled={disabled}
                  className="flex w-full shrink-0 cursor-default items-center gap-2 rounded-md px-2.5 py-2 text-left outline-none select-none data-disabled:opacity-50 data-highlighted:bg-(--set-raised) data-[state=checked]:bg-(--set-raised)"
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

type Refusal = "account_at_limit" | "account_signed_out" | "account_failed" | "account_turn_failed" | "no_account";

const REFUSALS: readonly Refusal[] = ["account_at_limit", "account_signed_out", "account_failed", "account_turn_failed", "no_account"];

function refusalOf(error: unknown): { reason: Refusal; message: string } | undefined {
  if (!(error instanceof ApiError)) return undefined;
  const reason = REFUSALS.find((r) => r === error.reason);
  if (reason === undefined) return undefined;
  return { reason, message: error.message };
}

const action = "text-[12px] font-semibold whitespace-nowrap disabled:opacity-50";

function Notice({ testId, icon: Icon, warn = false, layout, message, children }: { testId?: string; icon: typeof LogOutIcon; warn?: boolean; layout: string; message: ReactNode; children: ReactNode }) {
  return (
    <div data-testid={testId} className={`flex w-full shrink-0 items-start gap-2.5 rounded-lg bg-(--set-raised) px-3 py-2.5 outline-1 outline-offset-[-0.5px] outline-solid ${warn ? "outline-(--set-warn)" : "outline-(--set-err)"}`}>
      <Icon className={warn ? "text-(--set-warn)" : "text-(--set-err)"} />
      <div className={`flex min-w-0 flex-1 ${layout}`}>
        <p role="alert" className="text-[13px] leading-[19px] text-(--set-text)">
          {message}
        </p>
        {children}
      </div>
    </div>
  );
}

function RefusedNotice({ reason, message, onTryAgain, onSignIn, onPick }: { reason: Refusal; message: string; onTryAgain: () => void; onSignIn?: () => void; onPick?: () => void }) {
  const atLimit = reason === "account_at_limit";
  const signedOut = reason === "account_signed_out";
  const testId = atLimit ? "usage-limit-notice" : signedOut ? "signed-out-notice" : "account-refused-notice";
  const tone = atLimit ? "text-(--set-warn)" : "text-(--set-err)";
  return (
    <Notice testId={testId} icon={signedOut ? LogOutIcon : TriangleAlertIcon} warn={atLimit} layout="flex-col items-start gap-2" message={message}>
      <div className="flex w-fit shrink-0 items-start gap-3.5">
        {(atLimit || reason === "account_turn_failed") && (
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
    </Notice>
  );
}

function AntigravityNotice({ refusal, again, onSignIn }: { refusal: AntigravityRefusal; again: boolean; onSignIn: () => void }) {
  return (
    <Notice icon={refusal.signIn ? LogOutIcon : TriangleAlertIcon} layout="flex-wrap items-baseline justify-between gap-x-3.5 gap-y-2" message={<Words surface="bg-(--set-card)">{refusal.words}</Words>}>
      {refusal.signIn && (
        <button type="button" onClick={onSignIn} className={`${action} text-(--set-err)`}>
          {again ? GROK_BUTTONS.sign_in : "Sign in"}
        </button>
      )}
    </Notice>
  );
}

function GrokNotice({ refusal, disabled, onPress }: { refusal: GrokRefusal; disabled: boolean; onPress: (button: NonNullable<GrokRefusal["button"]>) => void }) {
  const { words: said, button: offers } = refusal;
  return (
    <Notice icon={offers === "sign_in" ? LogOutIcon : TriangleAlertIcon} layout="flex-wrap items-baseline justify-between gap-x-3.5 gap-y-2" message={<Words surface="bg-(--set-card)">{said}</Words>}>
      {offers && (
        <button type="button" disabled={disabled} onClick={() => onPress(offers)} className={`${action} text-(--set-err)`}>
          {GROK_BUTTONS[offers]}
        </button>
      )}
    </Notice>
  );
}

function StaticAccount({ pays, children }: { pays?: string; children: ReactNode }) {
  return (
    <div className="flex w-fit shrink-0 items-center gap-1.5 pt-0.5">
      <span className="text-[12px] whitespace-nowrap text-(--set-dim)">Account</span>
      <span className="text-[12px] font-medium whitespace-nowrap text-(--set-text)">{children}</span>
      {pays && <span className="text-[12px] whitespace-nowrap text-(--set-dim)">{pays}</span>}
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
  const [wanted, setWanted] = useState<SessionProvider>();
  const [codexModel, setCodexModel] = useState<string>();
  const [codexEffort, setCodexEffort] = useState<string>();
  const [antigravityModel, setAntigravityModel] = useState<string>();
  const [grokModel, setGrokModel] = useState<string>();
  const [grokEffort, setGrokEffort] = useState<string>();
  const [account, setAccount] = useState<{ provider: SessionProvider; identity: IdentityKey }>();
  const [menuOpen, setMenuOpen] = useState(false);
  const [signingIn, setSigningIn] = useState<AddAccountOpen>();
  const sending = useRef<AbortController>(null);
  const attachInput = useRef<HTMLInputElement>(null);
  const focus = useReturnFocus();
  const start = useMutation({
    mutationFn: (input: { pick: SessionPick; prompt?: string; files: File[]; signal: AbortSignal }) => sendThenStart(workspace, input.pick, input.prompt, input.files, input.signal),
  });
  const antigravitySignIn = useAntigravitySignIn({ here: view?.here, onSignedIn: start.reset });
  const locked = start.isPending;
  const on = agentsOn(fleet, view?.here, machine?.id, machine?.name ?? "");
  const attention = useAllAttention(on.offered.length > 0 && wanted === undefined);
  const gateway = machine === undefined ? undefined : fleet?.held[machine.id]?.gateway?.url;
  const starts = { on, here: view?.here, machine: machine?.id, name: machine?.name ?? "", accounts: accountsRead(fleet), settings: fleet?.settings.accounts, gateway, attention };
  const unpicked = defaultProvider(starts);
  const provider = providerOn(on, wanted ?? unpicked);
  const codex = provider === "codex" ? codexPick(on.agents.codex?.models, codexModel, codexEffort) : undefined;
  const antigravity = provider === "antigravity" ? on.agents.antigravity : undefined;
  const grok = provider === "grok" ? on.agents.grok : undefined;
  const agent = antigravity ? antigravityPick(antigravity.models, antigravityModel) : grok ? grokPick(grok.models, grokModel, grokEffort) : codex;
  const chosenModel = agent?.model ?? model ?? defaults.model;
  const choosing = agent !== undefined || (machine !== undefined && takesStartChoices(machine, fleet?.capabilities ?? {}, view?.here));
  const chosenEffort = agent ? agent.effort : choosing ? (effort ?? startEffort(defaults.effort)) : undefined;
  const nameless = agent !== undefined && !grok && agent.model.trim() === "";

  const grokHeld = grok && machine ? grokAccounts(fleet?.accounts, machine.id) : [];
  const logins = antigravity && machine ? antigravityLogins(accountsRead(fleet), antigravity, machine.id) : [];
  const login = antigravityLogin(logins, account?.provider === "antigravity" ? account.identity : undefined);
  const added = addedLogin(login);
  const signed: Signed[] =
    machine === undefined
      ? []
      : antigravity
        ? logins.map(({ identity, email, status }) => ({ identity, kind: "subscription", email, status }))
        : grok
          ? grokHeld.map(({ identity, kind = "subscription", email, status }) => ({ identity, kind, email, status }))
          : groupAccounts(fleet?.accounts, fleet?.settings.accounts, undefined, provider).enabled.flatMap((identity) => {
              const record = identity.signins.find((s) => s.machine === machine.id)?.record;
              return record ? [{ identity: identity.identity, kind: identity.kind, email: identity.email, status: record.status }] : [];
            });
  const gatewayed = provider === "claude" && usesGateway(gateway);
  const picked = signed.find((s) => s.identity === account?.identity);
  const ruled = antigravity ? login?.identity : defaultAccount(provider, unpicked, starts)?.identity;
  const named = picked ?? signed.find((s) => s.identity === ruled);
  const current = named ?? (antigravity ? undefined : signed[0]);
  const antigravityBlocked = antigravity && machine && antigravityRefusal(antigravity, machine.name, login);
  const grokBlocked = grok && machine && grokRefusal(grok, machine.name, grokHeld.find((record) => record.identity === current?.identity));
  const blocked = antigravityBlocked ?? grokBlocked;
  const claudeOrder = fleet?.settings.accounts?.providers?.claude?.order ?? [];
  const unsure = provider === "claude" && picked === undefined && current !== undefined && isKey(current.kind) && !claudeOrder.includes(current.identity) ? current : undefined;
  const pays = current !== undefined && !unsure && !antigravity ? payLabel(current.kind) : undefined;
  const hub = agent !== undefined && machine !== undefined && (fleet?.held[machine.id]?.hub ?? []).length > 0;
  const menu = !gatewayed && current !== undefined && machine !== undefined && choosing;
  const refusal = antigravity ? undefined : refusalOf(start.error);
  const SignInAgain = codex || grok || antigravity ? AddAccount : AddClaudeAccount;

  const change = (next: boolean) => {
    sending.current?.abort();
    setOpen(next);
    if (next) {
      setPrompt("");
      setFiles([]);
      setRefusals([]);
      setModel(undefined);
      setEffort(undefined);
      setWanted(undefined);
      setCodexModel(undefined);
      setCodexEffort(undefined);
      setAntigravityModel(undefined);
      setGrokModel(undefined);
      setGrokEffort(undefined);
      setAccount(undefined);
    } else onClose?.();
    setMenuOpen(false);
    setSigningIn(undefined);
    start.reset();
  };
  const pinShown = () => {
    setWanted(provider);
    if (named && (!antigravity || takesAntigravityAccounts(antigravity))) setAccount({ provider, identity: named.identity });
  };
  const send = (tryAgain: boolean) => {
    if (start.isPending || nameless || antigravityBlocked) return;
    if (grokBlocked && !(tryAgain && grokBlocked.button === "try_again")) return;
    const pick: SessionPick = {
      model: agent ? agent.model.trim() : chosenModel,
      ...(agent ? { provider } : {}),
      ...(chosenEffort === undefined ? {} : { effort: chosenEffort }),
      ...(named === undefined || gatewayed || !choosing || (antigravity && !added) ? {} : { account: named.identity }),
      ...(tryAgain && choosing && !gatewayed ? { try_again: true } : {}),
    };
    pinShown();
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
  const pickModel = (next: string) => {
    pinShown();
    ({ claude: setModel, codex: setCodexModel, antigravity: setAntigravityModel, grok: setGrokModel })[provider](next);
  };
  const pickProvider = (next: SessionProvider) => {
    if (locked) return;
    if (next === provider) return pinShown();
    setWanted(next);
    const agy = next === "antigravity" ? on.agents.antigravity : undefined;
    const listed = agy && machine && takesAntigravityAccounts(agy) ? antigravityLogins(accountsRead(fleet), agy, machine.id) : undefined;
    if ((next !== "antigravity" || listed) && account?.provider !== next) {
      const identity = listed ? antigravityLogin(listed, undefined)?.identity : defaultAccount(next, unpicked, starts)?.identity;
      setAccount(identity === undefined ? undefined : { provider: next, identity });
    }
    start.reset();
  };
  const pickAccount = (identity: IdentityKey) => {
    if (locked) return;
    setWanted(provider);
    setAccount({ provider, identity });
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
                <ModelAndEffort
                  model={chosenModel}
                  models={agent?.models}
                  effort={chosenEffort}
                  efforts={agent?.efforts}
                  takesEffort={agent ? agent.efforts.length > 0 : choosing}
                  providers={{ current: provider, offered: on.offered, missing: on.missing, disabled: locked, onPick: pickProvider }}
                  onModel={pickModel}
                  onEffort={codex ? setCodexEffort : grok ? setGrokEffort : setEffort}
                />
                {antigravity && machine && login && !takesAntigravityAccounts(antigravity) ? (
                  <StaticAccount>{antigravityPays(machine.name)}</StaticAccount>
                ) : gatewayed ? (
                  <StaticAccount>Gateway</StaticAccount>
                ) : current && machine && !choosing ? (
                  !unsure && <StaticAccount pays={pays}>{`${current.email} (automatic)`}</StaticAccount>
                ) : (current || antigravity) && machine ? (
                  <AccountMenu machine={machine.name} signed={signed} current={unsure ? undefined : current} pays={pays} automatic={!grok && !antigravity && picked === undefined} open={menuOpen} disabled={locked} onOpenChange={setMenuOpen} onPick={pickAccount} />
                ) : machine && !grok ? (
                  <StaticAccount>{`None signed in on ${machine.name}`}</StaticAccount>
                ) : null}
                {unsure && !gatewayed && (
                  <p className="w-full text-[12px] leading-[17px] text-(--set-muted)">{`This machine's own Claude login if it has one that is not disabled or removed in Foundry, otherwise ${unsure.email} (API key).${choosing ? " Pick an account to be sure." : ""}`}</p>
                )}
                {added && <p className="w-full text-[12px] leading-[17px] text-(--set-muted)">{ANTIGRAVITY_OWN_SETTINGS}</p>}
                {hub && <p className="w-full text-[12px] leading-[17px] text-(--set-muted)">{antigravity ? ANTIGRAVITY_SKILLS : grok ? GROK_SKILLS : CODEX_SKILLS}</p>}
              </Field>
              {antigravityBlocked && machine && (
                <AntigravityNotice
                  refusal={antigravityBlocked}
                  again={added !== undefined}
                  onSignIn={() => (added ? setSigningIn({ provider: "antigravity", selected: machine.id, email: added.email }) : antigravitySignIn.signIn(machine))}
                />
              )}
              {grokBlocked && machine && !refusal && (
                <GrokNotice
                  refusal={grokBlocked}
                  disabled={start.isPending}
                  onPress={(pressed) => (pressed === "try_again" ? send(true) : setSigningIn({ provider: "grok", selected: machine.id, ...(pressed === "sign_in" ? { email: current?.email } : {}) }))}
                />
              )}
              {refusal ? (
                <RefusedNotice
                  reason={refusal.reason}
                  message={refusal.message}
                  onTryAgain={() => send(true)}
                  onSignIn={machine ? () => setSigningIn({ provider: codex ? "codex" : grok ? "grok" : undefined, selected: machine.id, email: codex || grok ? current?.email : picked?.email }) : undefined}
                  onPick={menu ? () => setMenuOpen(true) : undefined}
                />
              ) : start.isError && (
                <p role="alert" className="text-[12px] text-(--set-err)">
                  {start.error instanceof FileNotSent ? `${start.error.message}. The session did not start.` : couldNot(`start a session in ${name ?? project}`, start.error)}
                </p>
              )}
            </div>
            <div className="flex w-full shrink-0 items-center justify-end gap-2 border-t border-(--set-border) px-5 py-3">
              <Dialog.Close className={plainButton}>Cancel</Dialog.Close>
              <button type="submit" disabled={start.isPending || nameless || blocked !== undefined} className={accentButton}>
                Start session
              </button>
            </div>
          </form>
          <SignInAgain open={signingIn} onClose={() => setSigningIn(undefined)} onSignedIn={start.reset} machines={view?.machines ?? []} here={view?.here} fleet={fleet} />
          {antigravitySignIn.dialog}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
