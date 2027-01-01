import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Dialog } from "radix-ui";
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { AlertCircleIcon, CheckCircleIcon, XIcon } from "./accountIcons";
import { ApiError } from "./api";
import { Unconfirmed } from "./machineSecrets";
import { fieldLook, useReturnFocus } from "./Modal";
import { rove } from "./roving";
import { addKey, cancelSignIn, codexOn, GROK_HELP, grokOn, installsClis, installsGrok, olderForGrok, planName, providerLabel, signInOutcome, startSignIn, type AgentFleet, type SignInOutcome, type SignInRequest, type SignInStarted } from "./accounts";
import type { MachineView } from "./fleet";
import { newId } from "./projectApi";
import { TerminalPane } from "./TerminalPane";

export type AddProvider = "claude" | "codex";
export type SignInProvider = AddProvider | "grok";
export type AddMethod = "sign_in" | "api_key" | "endpoint";

export interface AddAccountOpen {
  provider?: SignInProvider;
  method?: AddMethod;
  id?: string;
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

const pinnedFooter = "sticky bottom-0 flex-wrap rounded-b-[10px] border-x border-b border-x-transparent border-b-transparent bg-(--set-card) bg-clip-padding";

function Footer({ pinned = false, children }: { pinned?: boolean; children: ReactNode }) {
  return <div className={`flex w-full shrink-0 items-center justify-end gap-2 border-t border-t-(--set-border) px-5 py-3 ${pinned ? pinnedFooter : ""}`}>{children}</div>;
}

function Done() {
  return (
    <Dialog.Close className={accentButton}>Done</Dialog.Close>
  );
}

interface CliOn {
  words: string;
  usable: boolean;
}

function Status({ online, held, cli }: { online: boolean; held: boolean; cli: CliOn }) {
  const words = !online ? "Offline" : held ? "signed in" : cli.words;
  return (
    <span className="flex shrink-0 items-center gap-1.5">
      <span aria-hidden="true" className={`size-1.5 rounded-[3px] ${online && (held || cli.usable) ? "bg-(--set-ok)" : "bg-(--set-dim)"}`} />
      <span className="text-[12px] whitespace-nowrap text-(--set-muted)">{words}</span>
    </span>
  );
}

function MachineRow({ machine, checked, stop, held, cli, last, onPick }: { machine: MachineView; checked: boolean; stop: boolean; held: boolean; cli: CliOn; last: boolean; onPick: () => void }) {
  const online = machine.status === "online";
  const shape = last ? "w-full" : "w-full border-b border-(--set-border)";
  return (
    <button
      type="button"
      role="radio"
      aria-checked={checked}
      aria-label={machine.name}
      tabIndex={stop ? 0 : -1}
      disabled={!online || held || !cli.usable}
      onClick={onPick}
      className={`flex shrink-0 items-center gap-2.5 px-3 py-[11px] text-left disabled:cursor-not-allowed disabled:opacity-50 ${shape} ${checked ? "bg-(--set-raised)" : ""}`}
    >
      <span
        aria-hidden="true"
        className={`size-3.5 shrink-0 rounded-[7px] outline-solid ${checked ? "outline-4 outline-offset-[-2px] outline-(--set-accent)" : "outline-1 outline-offset-[-0.5px] outline-(--set-dim)"}`}
      />
      <span className="flex-1 font-flow-mono text-[13px] text-(--set-text)">{machine.name}</span>
      <Status online={online} held={held} cli={cli} />
    </button>
  );
}

const most = 64;
const labelled = (label: string) => label !== "" && [...label].length <= most;
const labelRule = `Type a label of 1 to ${most} characters`;

const muted = "w-full text-[12px] leading-[17px] text-(--set-muted)";

function Field({ label, value, onChange, type = "text", readOnly, placeholder }: { label: string; value: string; onChange: (value: string) => void; type?: "text" | "url" | "password"; readOnly?: boolean; placeholder?: string }) {
  return (
    <label className="flex w-full shrink-0 flex-col gap-1.5 text-[12px] font-medium text-(--set-text)">
      {label}
      <input
        type={type}
        value={value}
        readOnly={readOnly}
        placeholder={placeholder}
        autoComplete={type === "password" ? "new-password" : "off"}
        spellCheck={false}
        onChange={(event) => onChange(event.target.value)}
        className={`h-8 w-full rounded-md px-2.5 text-[13px] font-normal read-only:opacity-60 ${fieldLook}`}
      />
    </label>
  );
}

const signInWords: Record<SignInProvider, string> = {
  claude: "Pick the machine to sign in on. A terminal opens there running claude auth login. Finish the sign-in in your browser, in Anthropic's own flow. Foundry never sees your token.",
  codex: "Pick the machine to sign in on. A terminal opens there running codex login. Finish the sign-in in your browser, in OpenAI's own flow. Foundry never sees your token.",
  grok: GROK_HELP,
};

const codeLook = "whitespace-nowrap rounded px-1 py-px font-mono";

export function Words({ surface = "bg-(--set-raised)", children }: { surface?: string; children: string }) {
  return children.split("`").map((part, at) =>
    at % 2 === 0 ? (
      part
    ) : (
      <code key={at} className={`${codeLook} ${surface}`}>
        {part}
      </code>
    ),
  );
}

function cliOn(provider: SignInProvider, fleet: AgentFleet | undefined, here: string | undefined, machine: string): CliOn {
  const on = provider === "codex" ? codexOn(fleet, here, machine) : provider === "grok" ? grokOn(fleet, here, machine) : undefined;
  if (on === "older") return { words: "older Foundry", usable: false };
  if (on !== "missing") return { words: "online", usable: true };
  const name = providerLabel(provider);
  const installs = provider === "grok" ? installsGrok : installsClis;
  return installs(fleet, here, machine) ? { words: `online, installs ${name}`, usable: true } : { words: `${name} not installed`, usable: false };
}

type OnStarted = (machine: string, started: SignInStarted) => void;

interface Starts {
  onStarted: OnStarted;
  onLate: OnStarted;
}

function SignInForm({ provider, open, machines: all, fleet, here, pinned, onStarted, onLate }: { provider: SignInProvider; open: AddAccountOpen; machines: MachineView[]; fleet?: AgentFleet; here?: string; pinned?: boolean } & Starts) {
  const machines = provider === "grok" && open.email !== undefined && open.selected !== undefined ? all.filter((m) => m.id === open.selected) : all;
  const held = new Set(open.held ?? []);
  const cliAt = (id: string) => cliOn(provider, fleet, here, id);
  const older = provider === "grok" ? machines.filter((m) => m.status === "online" && grokOn(fleet, here, m.id) === "older") : [];
  const choosable = (id: string | undefined) => id !== undefined && !held.has(id) && cliAt(id).usable && machines.some((m) => m.id === id && m.status === "online");
  const online = machines.filter((m) => m.status === "online");
  const only = held.size === 0 && online.length === 1 && choosable(online[0].id) ? online[0].id : undefined;
  const [selected, setSelected] = useState(() => (choosable(open.selected) ? open.selected : only));
  const [typed, setTyped] = useState("");
  const stop = choosable(selected) ? selected : machines.find((m) => choosable(m.id))?.id;
  const label = open.email ?? typed.trim();
  const shows = useRef(false);
  useEffect(() => {
    shows.current = true;
    return () => {
      shows.current = false;
    };
  }, []);
  const start = useMutation({
    mutationFn: ({ machine, request }: { machine: string; request: SignInRequest }) => startSignIn(machine, request),
    onSuccess: (started, { machine }) => (shows.current ? onStarted : onLate)(machine, started),
  });
  const missing = provider !== "claude" && !labelled(label) ? labelRule : choosable(selected) ? undefined : "Pick a machine to sign in on";
  const go = (device: boolean) => {
    if (selected === undefined || missing !== undefined) return;
    start.mutate({ machine: selected, request: provider === "claude" ? { provider } : { provider, label, ...(device ? { device_auth: true } : {}) } });
  };
  return (
    <>
      <div className="flex w-full shrink-0 flex-col items-start gap-4 px-5 pt-2.5 pb-5">
        {provider !== "claude" && open.email === undefined && <Field label="Label" value={typed} onChange={setTyped} placeholder="Work" />}
        {provider === "codex" && (
          <>
            <p className={muted}>Use the same name on each machine for the same ChatGPT account.</p>
            <p className={muted}>A ChatGPT plan runs your sessions, builds and council seats. OpenAI recommends an API key for automated work, and its plan exception is for private repositories and one job at a time.</p>
          </>
        )}
        <p className="w-full text-[13px] leading-[19px] text-(--set-muted)">{signInWords[provider]}</p>
        <div role="radiogroup" aria-label="Machine" onKeyDown={(event) => rove(event, "[role=radio]:not(:disabled)")?.click()} className={`flex w-full shrink-0 flex-col items-start overflow-hidden rounded-lg ${outlined}`}>
          {machines.map((m, at) => (
            <MachineRow key={m.id} machine={m} checked={m.id === selected} stop={m.id === stop} held={held.has(m.id)} cli={cliAt(m.id)} last={at === machines.length - 1} onPick={() => setSelected(m.id)} />
          ))}
        </div>
        {older.map((m) => (
          <p key={m.id} className={muted}>
            {olderForGrok(m.name)}
          </p>
        ))}
        {start.error && (
          <p role="alert" className="text-[12px] text-(--set-err)">
            {start.error.message}
          </p>
        )}
      </div>
      <Footer pinned={pinned}>
        <Dialog.Close className={plainButton}>Cancel</Dialog.Close>
        {provider !== "claude" && (
          <button type="button" disabled={missing !== undefined || start.isPending} title={missing} onClick={() => go(true)} className={`${plainButton} disabled:opacity-50`}>
            Sign in with a device code
          </button>
        )}
        <button type="button" disabled={missing !== undefined || start.isPending} title={missing} onClick={() => go(false)} className={accentButton}>
          Open sign-in terminal
        </button>
      </Footer>
    </>
  );
}

function chooseFirst(event: Event) {
  const first = event.currentTarget instanceof HTMLElement ? event.currentTarget.querySelector<HTMLElement>('[role=radio][tabindex="0"], input:not(:disabled)') : null;
  if (!first) return;
  event.preventDefault();
  first.focus();
}

function Pick({ open, title, machines, ...starts }: { open: AddAccountOpen; title: string; machines: MachineView[] } & Starts) {
  const focus = useReturnFocus();
  return (
    <Dialog.Content data-testid="add-claude-account-modal" aria-describedby={undefined} className={`${card} w-[500px]`} {...focus} onOpenAutoFocus={chooseFirst}>
      <DialogHead title={title} />
      <SignInForm provider="claude" open={open} machines={machines} {...starts} />
    </Dialog.Content>
  );
}

type KeyOutcome = { state: "storing" | "stored" | "unconfirmed" } | { state: "refused"; message: string };

const outcomeTone: Record<KeyOutcome["state"], string> = {
  storing: "text-(--set-muted)",
  stored: "text-(--set-ok)",
  unconfirmed: "text-(--set-warn)",
  refused: "text-(--set-err)",
};

function outcomeWords(outcome: KeyOutcome, machine: string, endpoint: boolean) {
  switch (outcome.state) {
    case "storing":
      return "Storing…";
    case "stored":
      return endpoint ? "Endpoint stored." : "Key stored.";
    case "unconfirmed":
      return `Foundry could not confirm that ${machine} stored it. Check whether the account's row shows ${machine} before you add it there again.`;
    case "refused":
      return outcome.message;
  }
}

const mayAlreadyHold = (machine: string) => `An earlier try may have stored it. Check whether the account's row shows ${machine} before you remove it or add it there again.`;

const wentOffline = (machine: string) => `${machine} went offline before the key was sent, so it is not stored there.`;

const firstUse = (machine: string) => `Before the factory can use this key on ${machine}, start one session there with it picked and choose Try again. Claude Code asks once whether to use the key. This costs one short model call.`;

function KeyMachine({ machine, held, ticked, outcome, doubted, sending, last, endpoint, first, onTick }: { machine: MachineView; held: boolean; ticked: boolean; outcome: KeyOutcome | undefined; doubted: boolean; sending: boolean; last: boolean; endpoint: boolean; first: boolean; onTick: (ticked: boolean) => void }) {
  const online = machine.status === "online";
  const stored = outcome?.state === "stored";
  const locked = !online || held;
  return (
    <li className={`flex w-full flex-col gap-1 px-3 py-[11px] ${last ? "" : "border-b border-(--set-border)"}`}>
      <label className={`flex items-center gap-2.5 ${locked ? "opacity-50" : ""}`}>
        <input type="checkbox" aria-label={machine.name} disabled={locked || stored || sending} checked={ticked} onChange={(event) => onTick(event.target.checked)} className="accent-(--set-accent)" />
        <span className="flex-1 font-flow-mono text-[13px] text-(--set-text)">{machine.name}</span>
        {locked && <span className="text-[12px] whitespace-nowrap text-(--set-muted)">{held ? "Already has it" : "Offline"}</span>}
      </label>
      {outcome && (
        <p role={outcome.state === "refused" || outcome.state === "unconfirmed" ? "alert" : "status"} className={`pl-[23px] text-[12px] leading-[17px] ${outcomeTone[outcome.state]}`}>
          {outcomeWords(outcome, machine.name, endpoint)}
          {outcome.state === "refused" && doubted && <span className="block text-(--set-warn)">{mayAlreadyHold(machine.name)}</span>}
        </p>
      )}
      {stored && first && <p className={`pl-[23px] ${muted}`}>{firstUse(machine.name)}</p>}
    </li>
  );
}

function KeyForm({ provider, endpoint, open, machines, sending, onSending }: { provider: AddProvider; endpoint: boolean; open: AddAccountOpen; machines: MachineView[]; sending: boolean; onSending: (sending: boolean) => void }) {
  const [id] = useState(() => open.id ?? newId());
  const [typed, setTyped] = useState("");
  const [address, setAddress] = useState("");
  const [secret, setSecret] = useState("");
  const [ticked, setTicked] = useState<Record<string, boolean>>({});
  const [doubted, setDoubted] = useState<Record<string, boolean>>({});
  const [outcomes, setOutcomes] = useState<Record<string, KeyOutcome>>({});
  const held = new Set(open.held ?? []);
  const label = open.email ?? typed.trim();
  const url = address.trim();
  const key = secret.trim();
  const stored = (machine: string) => outcomes[machine]?.state === "stored";
  const wanted = machines.filter((m) => ticked[m.id] && !stored(m.id) && !held.has(m.id));
  const targets = wanted.filter((m) => m.status === "online");
  const mayHaveIt = machines.some((m) => stored(m.id) || doubted[m.id]);
  const fixed = sending || mayHaveIt;
  const missing = !labelled(label) ? labelRule : endpoint && url === "" ? "Type the endpoint's URL" : key === "" ? "Paste the key" : targets.length === 0 ? "Tick a machine" : undefined;
  const send = async () => {
    onSending(true);
    const sent = await Promise.all(
      wanted.map(async ({ id: machine, name, status }) => {
        const settle = (outcome: KeyOutcome) => setOutcomes((now) => ({ ...now, [machine]: outcome }));
        const untick = () => setTicked((now) => ({ ...now, [machine]: false }));
        if (status !== "online") {
          if (doubted[machine]) untick();
          settle(doubted[machine] ? { state: "unconfirmed" } : { state: "refused", message: wentOffline(name) });
          return false;
        }
        settle({ state: "storing" });
        try {
          await addKey(machine, { provider, id, label, key, ...(endpoint ? { url } : {}) });
          settle({ state: "stored" });
          return true;
        } catch (error) {
          const unsure = error instanceof Unconfirmed;
          if (unsure || doubted[machine]) untick();
          if (unsure) {
            settle({ state: "unconfirmed" });
            setDoubted((now) => ({ ...now, [machine]: true }));
          } else settle({ state: "refused", message: error instanceof Error ? error.message : String(error) });
          return false;
        }
      }),
    );
    if (sent.every(Boolean)) setSecret("");
    onSending(false);
  };
  return (
    <form
      className="flex w-full shrink-0 flex-col"
      onSubmit={(event) => {
        event.preventDefault();
        if (missing === undefined && !sending) void send();
      }}
    >
      <div className="flex w-full flex-col items-start gap-4 px-5 pt-2.5 pb-5">
        {open.email === undefined && <Field label="Label" value={typed} onChange={setTyped} readOnly={fixed} />}
        {endpoint && (
          <>
            <Field label="Endpoint URL" type="url" value={address} onChange={setAddress} readOnly={fixed} placeholder="https://" />
            <p className={muted}>Codex needs an endpoint that speaks OpenAI's Responses API.</p>
            <p className={muted}>An endpoint is for upstreams you are permitted to call, and never for one that routes calls through a subscription. Foundry does not check what is behind it.</p>
          </>
        )}
        <Field label="API key" type="password" value={secret} onChange={setSecret} readOnly={sending} />
        <p className={muted}>Set a spending limit with the vendor. Factory builds in this fleet can reach this key.</p>
        <p className={muted}>A new key is used after every sign-in, until you move it in Settings.</p>
        <ul aria-label="Machines" className={`flex w-full shrink-0 flex-col items-start overflow-hidden rounded-lg ${outlined}`}>
          {machines.map((m, at) => (
            <KeyMachine
              key={m.id}
              machine={m}
              held={held.has(m.id)}
              ticked={ticked[m.id] ?? false}
              outcome={outcomes[m.id]}
              doubted={doubted[m.id] ?? false}
              sending={sending}
              last={at === machines.length - 1}
              endpoint={endpoint}
              first={provider === "claude"}
              onTick={(next) => setTicked((now) => ({ ...now, [m.id]: next }))}
            />
          ))}
        </ul>
      </div>
      <Footer pinned>
        <Dialog.Close disabled={sending} className={`${plainButton} disabled:opacity-50`}>
          {mayHaveIt ? "Done" : "Cancel"}
        </Dialog.Close>
        <button type="submit" disabled={missing !== undefined || sending} title={missing} className={accentButton}>
          {endpoint ? "Add endpoint" : "Add key"}
        </button>
      </Footer>
    </form>
  );
}

function Choice<T extends string>({ label, options, value, onChoose, disabled }: { label: string; options: { value: T; label: string }[]; value: T; onChoose: (value: T) => void; disabled: boolean }) {
  return (
    <div role="radiogroup" aria-label={label} onKeyDown={(event) => rove(event, "[role=radio]:not(:disabled)")?.click()} className={`flex shrink-0 items-center gap-0.5 rounded-md p-0.5 ${outlined}`}>
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          role="radio"
          aria-checked={option.value === value}
          tabIndex={option.value === value ? 0 : -1}
          disabled={disabled}
          onClick={() => onChoose(option.value)}
          className={`flex h-[26px] items-center rounded px-3 text-(--set-text) disabled:opacity-50 ${buttonText} ${option.value === value ? "bg-(--set-raised)" : ""}`}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

const providers: { value: SignInProvider; label: string }[] = (["claude", "codex", "grok"] as const).map((value) => ({ value, label: providerLabel(value) }));

const methods: { value: AddMethod; label: string }[] = [
  { value: "sign_in", label: "Sign-in" },
  { value: "api_key", label: "API key" },
  { value: "endpoint", label: "Endpoint" },
];

const tall: CSSProperties = { top: "max(16px, calc(50vh - 360px))", maxHeight: "calc(100dvh - max(16px, calc(50vh - 360px)) - 16px)" };

function Choose({ open, title, machines, fleet, here, ...starts }: { open: AddAccountOpen; title: string; machines: MachineView[]; fleet?: AgentFleet; here?: string } & Starts) {
  const [provider, setProvider] = useState<SignInProvider>(open.provider ?? "claude");
  const [method, setMethod] = useState<AddMethod>(open.method ?? "sign_in");
  const [sending, setSending] = useState(false);
  const focus = useReturnFocus();
  const pickProvider = (next: SignInProvider) => {
    setProvider(next);
    if (next === "claude" && method === "endpoint") setMethod("sign_in");
  };
  const stay = (event: Event) => {
    if (sending) event.preventDefault();
  };
  return (
    <Dialog.Content data-testid="add-account-modal" aria-describedby={undefined} className={`${card} w-[500px]`} style={tall} {...focus} onOpenAutoFocus={chooseFirst} onEscapeKeyDown={stay} onInteractOutside={stay}>
      <DialogHead title={title} closable={!sending} />
      <div className="flex min-h-0 w-full flex-col overflow-y-auto">
        {open.email === undefined && (
          <div className="flex w-full shrink-0 flex-wrap items-center gap-3 px-5 pt-3 pb-1.5">
            <Choice label="Provider" options={providers} value={provider} onChoose={pickProvider} disabled={sending} />
            {provider !== "grok" && <Choice label="Account type" options={provider === "codex" ? methods : methods.filter((m) => m.value !== "endpoint")} value={method} onChoose={setMethod} disabled={sending} />}
          </div>
        )}
        {method === "sign_in" || provider === "grok" ? (
          <SignInForm key={provider} provider={provider} open={open} machines={machines} fleet={fleet} here={here} pinned {...starts} />
        ) : (
          <KeyForm key={`${provider}-${method}`} provider={provider} endpoint={method === "endpoint"} open={open} machines={machines} sending={sending} onSending={setSending} />
        )}
      </div>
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
    case "signed_in": {
      const plan = planName(outcome.plan);
      return (
        <Result testId="signed-in-modal" title={title} ok>
          {`Signed in as ${outcome.email}${plan ? ` (${plan})` : ""} on ${name}.`}
        </Result>
      );
    }
    case "machine_signed_in":
      return (
        <Result testId="signed-in-modal" title={title} ok>
          {`Antigravity is signed in on ${name}.`}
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

export function Signing<O extends { state: string }>({ running, name, title, words, here, queryKey, ask, show, onSignedIn, onEnded }: {
  running: Running;
  name: string;
  title: string;
  words?: string;
  here?: string;
  queryKey: readonly string[];
  ask: () => Promise<O>;
  show: (outcome: O) => ReactNode;
  onSignedIn?: () => void;
  onEnded?: () => void;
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
  const signedIn = outcome.data?.state === "signed_in" || outcome.data?.state === "machine_signed_in";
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
    onEnded?.();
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
        <p className="w-full text-[13px] leading-[19px] text-(--set-muted)">
          <Words>{ended ? `Checking the sign-in on ${name}.` : (words ?? `Signing in on ${name}. Finish the sign-in in your browser.`)}</Words>
        </p>
        <div className={`h-[360px] w-full overflow-hidden rounded-lg bg-(--set-bg) ${outlined}`}>
          <TerminalPane id={running.terminal} running active machine={running.machine} here={running.machine === here} statusLine={false} onEnded={ending} />
        </div>
      </div>
    </Dialog.Content>
  );
}

const signInKey = (running: Running) => ["sign-in", running.machine, running.sign_in] as const;

function useSignInEnd(running: Running | undefined) {
  const queryClient = useQueryClient();
  const over = useRef<string>(undefined);
  const { mutate: end } = useMutation({ mutationFn: ({ machine, sign_in }: Running) => cancelSignIn(machine, sign_in), retry: 2 });
  useEffect(() => {
    if (!running) return;
    return () => {
      const finished = over.current === running.sign_in || settled(queryClient.getQueryData<SignInOutcome>(signInKey(running)));
      if (!finished) end(running);
    };
  }, [end, queryClient, running]);
  const ended = () => {
    over.current = running?.sign_in;
  };
  return { end, ended };
}

interface AddProps {
  open: AddAccountOpen | undefined;
  onClose: () => void;
  onSignedIn?: () => void;
  machines: MachineView[];
  here?: string;
  fleet?: AgentFleet;
}

function SignInDialog({ open, onClose, onSignedIn, machines, here, title, children }: AddProps & { title: string; children: (open: AddAccountOpen, starts: Starts) => ReactNode }) {
  const [running, setRunning] = useState<Running>();
  const { end, ended } = useSignInEnd(running);
  const close = () => {
    setRunning(undefined);
    onClose();
  };
  const nameOf = (id: string) => machines.find((m) => m.id === id)?.name ?? id;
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
              queryKey={signInKey(running)}
              ask={() => signInOutcome(running.machine, running.sign_in)}
              show={(outcome) => outcomeShown(outcome, nameOf(running.machine), title)}
              onSignedIn={onSignedIn}
              onEnded={ended}
            />
          ) : (
            children(open, {
              onStarted: (machine, started) => setRunning({ machine, ...started }),
              onLate: (machine, started) => end({ machine, ...started }),
            })
          ))}
      </Dialog.Portal>
    </Dialog.Root>
  );
}

export function AddClaudeAccount(props: AddProps) {
  const title = props.open?.email ? `Sign in as ${props.open.email}` : "Add Claude account";
  return (
    <SignInDialog {...props} title={title}>
      {(open, starts) => <Pick open={open} title={title} machines={props.machines} {...starts} />}
    </SignInDialog>
  );
}

function addTitle(open: AddAccountOpen | undefined) {
  if (open?.email === undefined) return "Add account";
  return (open.method ?? "sign_in") === "sign_in" ? `Sign in as ${open.email}` : `Add ${open.email} to another machine`;
}

export function AddAccount(props: AddProps) {
  const title = addTitle(props.open);
  return (
    <SignInDialog {...props} title={title}>
      {(open, starts) => <Choose open={open} title={title} machines={props.machines} fleet={props.fleet} here={props.here} {...starts} />}
    </SignInDialog>
  );
}

const antigravityTitle = "Sign in to Antigravity";
const antigravityWords = "Sign in, finish the setup, then type `/exit`.";

function Opening({ name, error }: { name: string; error: Error | null }) {
  const focus = useReturnFocus();
  return (
    <Dialog.Content aria-describedby={undefined} className={`${card} w-[420px]`} {...focus}>
      <DialogHead title={antigravityTitle} />
      <div className="flex w-full shrink-0 flex-col items-start px-5 pt-2.5 pb-5">
        {error ? (
          <p role="alert" className="text-[12px] text-(--set-err)">
            {error.message}
          </p>
        ) : (
          <p role="status" className="w-full text-[13px] leading-[19px] text-(--set-muted)">{`Opening a terminal on ${name}.`}</p>
        )}
      </div>
      <Footer>
        <Dialog.Close className={plainButton}>Cancel</Dialog.Close>
      </Footer>
    </Dialog.Content>
  );
}

export function useAntigravitySignIn({ here, onSignedIn }: { here?: string; onSignedIn?: () => void }) {
  const [machine, setMachine] = useState<{ id: string; name: string }>();
  const [running, setRunning] = useState<Running>();
  const attempt = useRef(0);
  const { end } = useSignInEnd(running);
  const start = useMutation({
    mutationFn: (asked: { machine: string; attempt: number }) => startSignIn(asked.machine, { provider: "antigravity" }),
    onSuccess: (started, asked) => {
      const opened = { machine: asked.machine, ...started };
      if (asked.attempt === attempt.current) setRunning(opened);
      else end(opened);
    },
  });
  useEffect(
    () => () => {
      attempt.current += 1;
    },
    [],
  );
  const signIn = (on: { id: string; name: string }) => {
    attempt.current += 1;
    setMachine(on);
    start.mutate({ machine: on.id, attempt: attempt.current });
  };
  const close = () => {
    attempt.current += 1;
    setMachine(undefined);
    setRunning(undefined);
    start.reset();
  };
  const dialog = (
    <Dialog.Root open={machine !== undefined} onOpenChange={(next) => !next && close()}>
      <Dialog.Portal>
        <Dialog.Overlay className={scrim} />
        {machine &&
          (running ? (
            <Signing
              key={running.sign_in}
              running={running}
              name={machine.name}
              title={antigravityTitle}
              words={antigravityWords}
              here={here}
              queryKey={signInKey(running)}
              ask={() => signInOutcome(running.machine, running.sign_in)}
              show={(outcome) => outcomeShown(outcome, machine.name, antigravityTitle)}
              onSignedIn={onSignedIn}
            />
          ) : (
            <Opening name={machine.name} error={start.error} />
          ))}
      </Dialog.Portal>
    </Dialog.Root>
  );
  return { signIn, dialog };
}
