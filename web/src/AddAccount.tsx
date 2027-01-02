import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Dialog } from "radix-ui";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { about, BackTo, body, cancelButton, codeButton, Field, focusRing, Foot, note, otherButton, outlined, primaryButton, Select, shadow, Shell, usePhone, whole, type Option } from "./AccountDialog";
import { AlertCircleIcon, CheckCircleIcon, XIcon } from "./accountIcons";
import { ApiError } from "./api";
import { Unconfirmed } from "./machineSecrets";
import { useReturnFocus } from "./Modal";
import { rove } from "./roving";
import { addKey, ANTIGRAVITY_ACCOUNT_HELP, antigravityAccountsOn, cancelSignIn, codexOn, GROK_HELP, grokOn, installsClis, installsGrok, machineLoginTaken, olderForAntigravityAccounts, olderForGrok, planName, providerLabel, signInOutcome, startSignIn, type AgentFleet, type AntigravityAccountsOn, type SignInOutcome, type SignInRequest, type SignInStarted } from "./accounts";
import type { MachineView } from "./fleet";
import { ANTIGRAVITY_ACCOUNTS_OPEN } from "./generated/limits";
import { newId } from "./projectApi";
import { TerminalPane } from "./TerminalPane";

export { outlined, shadow };

export type AddProvider = "claude" | "codex";
export type SignInProvider = AddProvider | "grok" | "antigravity";

const keyless = (provider: SignInProvider): provider is "grok" | "antigravity" => provider === "grok" || provider === "antigravity";
export type AddMethod = "sign_in" | "api_key" | "endpoint";

export interface AddAccountOpen {
  provider?: SignInProvider;
  method?: AddMethod;
  id?: string;
  selected?: string;
  held?: string[];
  email?: string;
}

export const scrim = "absolute inset-0 z-50 bg-(--set-scrim)";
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

function Done() {
  return <Dialog.Close className={primaryButton}>Done</Dialog.Close>;
}

interface CliOn {
  words: string;
  usable: boolean;
}

function machineOption(machine: MachineView, held: boolean, cli: CliOn): Option<string> {
  const online = machine.status === "online";
  const words = !online ? "Offline" : held ? "signed in" : cli.words;
  return { value: machine.id, label: machine.name, status: { words, ok: online && (held || cli.usable) }, disabled: !online || held || !cli.usable };
}

const most = 64;
const labelled = (label: string) => label !== "" && [...label].length <= most;
const labelRule = `Type a label of 1 to ${most} characters`;

const signInWords: Record<SignInProvider, string> = {
  claude: "Pick the machine to sign in on. A terminal opens there running claude auth login. Finish the sign-in in your browser, in Anthropic's own flow. Foundry never sees your token.",
  codex: "Pick the machine to sign in on. A terminal opens there running codex login --device-auth. It shows a link and a code. Open the link in any browser and enter the code, in OpenAI's own flow. Foundry never sees your token.",
  grok: GROK_HELP,
  antigravity: ANTIGRAVITY_ACCOUNT_HELP,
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

const notOpen = "Antigravity accounts are not open in this Foundry yet.";
const macPause = "On a Mac: Antigravity can pause for a few seconds after you sign in.";

const antigravityCli: Record<AntigravityAccountsOn, CliOn> = {
  older: { words: "older Foundry", usable: false },
  missing: { words: "Antigravity not installed", usable: false },
  closed: { words: "accounts not open", usable: false },
  open: { words: "online", usable: true },
};

function cliOn(provider: SignInProvider, fleet: AgentFleet | undefined, here: string | undefined, machine: string): CliOn {
  if (provider === "antigravity") return antigravityCli[antigravityAccountsOn(fleet, here, machine)];
  const on = provider === "codex" ? codexOn(fleet, here, machine) : provider === "grok" ? grokOn(fleet, here, machine) : undefined;
  if (on === "older") return { words: "older Foundry", usable: false };
  if (on !== "missing") return { words: "online", usable: true };
  const name = providerLabel(provider);
  const installs = provider === "grok" ? installsGrok : installsClis;
  return installs(fleet, here, machine) ? { words: `online, installs ${name}`, usable: true } : { words: `${name} not installed`, usable: false };
}

type OnStarted = (machine: string, started: SignInStarted, title: string, request: SignInRequest) => void;

interface Starts {
  onStarted: OnStarted;
  onLate: OnStarted;
}

const cliCommand: Record<SignInProvider, string> = { claude: "claude auth login", codex: "codex login --device-auth", grok: "grok login", antigravity: "agy" };

const noteGap: Record<SignInProvider, string> = { claude: "md:mt-[34px]", codex: "md:mt-[45px]", grok: "md:mt-[55px]", antigravity: "md:mt-[34px]" };

function SignInForm({ provider, open, machines: all, fleet, here, title, onStarted, onLate }: { provider: SignInProvider; open: AddAccountOpen; machines: MachineView[]; fleet?: AgentFleet; here?: string; title: string } & Starts) {
  const machines = keyless(provider) && open.email !== undefined && open.selected !== undefined ? all.filter((m) => m.id === open.selected) : all;
  const phone = usePhone();
  const held = new Set(open.held ?? []);
  const cliAt = (id: string) => cliOn(provider, fleet, here, id);
  const choosable = (id: string | undefined) => id !== undefined && !held.has(id) && cliAt(id).usable && machines.some((m) => m.id === id && m.status === "online");
  const online = machines.filter((m) => m.status === "online");
  const older = provider === "grok" ? online.filter((m) => grokOn(fleet, here, m.id) === "older").map((m) => olderForGrok(m.name)) : [];
  const accountsOn = provider === "antigravity" ? online.map((m) => ({ name: m.name, on: antigravityAccountsOn(fleet, here, m.id) })) : [];
  const only = held.size === 0 && online.length === 1 && choosable(online[0].id) ? online[0].id : undefined;
  const [selected, setSelected] = useState(() => (choosable(open.selected) ? open.selected : only));
  const [typed, setTyped] = useState("");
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
    onSuccess: (started, { machine, request }) => (shows.current ? onStarted : onLate)(machine, started, title, request),
  });
  const taken = provider === "antigravity" && open.email === undefined ? machineLoginTaken(label) : undefined;
  const missing = provider !== "claude" && !labelled(label) ? labelRule : (taken ?? (choosable(selected) ? undefined : "Pick a machine to sign in on"));
  const go = (device: boolean) => {
    if (selected === undefined || missing !== undefined) return;
    start.mutate({ machine: selected, request: provider === "claude" ? { provider } : provider === "antigravity" ? { provider, label } : { provider, label, ...(device ? { device_auth: true } : {}) } });
  };
  const options = machines.map((m) => machineOption(m, held.has(m.id), cliAt(m.id)));
  const chosen = all.find((m) => m.id === selected)?.name;
  const where = choosable(selected) ? chosen : undefined;
  const lost = where === undefined ? options.find((o) => o.value === selected)?.status?.words : undefined;
  const named = provider !== "claude" && open.email === undefined && <Field label="Label" value={typed} onChange={setTyped} placeholder="Work" />;
  const machine = (
    <Select
      label="Machine"
      shown={lost === undefined ? chosen : `${chosen} · ${lost}`}
      empty="Pick a machine"
      options={options}
      picked={selected === undefined ? [] : [selected]}
      half={keyless(provider) && open.email === undefined}
      onPick={setSelected}
    />
  );
  const machineFirst = keyless(provider) && !phone;
  const blocked = missing !== undefined || start.isPending;
  const place = where ?? "the machine you pick";
  const fields = (
    <>
      {machineFirst && machine}
      {named}
      {!machineFirst && machine}
      {provider === "codex" && (
        <div className={`${whole} flex gap-x-4 gap-y-2 max-md:mt-4 max-md:flex-col md:mt-[45px] md:items-center`}>
          <button type="button" disabled={blocked} title={missing} onClick={() => go(false)} className={otherButton}>
            Use this computer's browser
          </button>
          <p className={`${note} md:leading-[17px]`}>{`Only works when this browser runs on ${place}. OpenAI sends the sign-in back to that computer.`}</p>
        </div>
      )}
      {provider === "grok" && (
        <button type="button" disabled={blocked} title={missing} onClick={() => go(true)} className={`${codeButton} md:mt-6`}>
          Sign in with a device code
        </button>
      )}
      {taken !== undefined && (
        <p role="alert" className={`${whole} mt-4 text-[13px] text-(--set-err)`}>
          {taken}
        </p>
      )}
      {start.error && (
        <p role="alert" className={`${whole} mt-4 text-[13px] text-(--set-err)`}>
          {start.error.message}
        </p>
      )}
      <div role="note" aria-label="About this sign-in" className={about}>
        {provider === "codex" && (
          <>
            <p>Use the same name on each machine for the same ChatGPT account.</p>
            <p>A ChatGPT plan runs your sessions, builds and council seats. OpenAI recommends an API key for automated work, and its plan exception is for private repositories and one job at a time.</p>
            <p>ChatGPT may ask you to turn on device code sign-in in its security settings first.</p>
          </>
        )}
        <p>{signInWords[provider]}</p>
        {provider === "antigravity" && <p>{macPause}</p>}
        {[...older, ...accountsOn.filter((m) => m.on === "older").map((m) => olderForAntigravityAccounts(m.name)), ...(accountsOn.some((m) => m.on === "closed") ? [notOpen] : [])].map((words) => (
          <p key={words}>{words}</p>
        ))}
      </div>
      {!(phone && provider === "grok") && (
        <p className={`${whole} ${note} mt-2.5 ${noteGap[provider]}`}>{provider === "grok" ? "Return here after signing in to check the connection." : `The terminal runs ${cliCommand[provider]} on ${place}.${provider === "codex" ? " It shows a link and a code." : ""}`}</p>
      )}
      <Foot>
        <Dialog.Close className={cancelButton}>Cancel</Dialog.Close>
        {provider === "codex" ? (
          <button type="submit" disabled={blocked} title={missing} className={`${primaryButton} max-md:min-w-max md:min-w-[196px]`}>
            Sign in with a device code
          </button>
        ) : (
          <button type="button" disabled={blocked} title={missing} onClick={() => go(false)} className={primaryButton}>
            {provider === "grok" ? "Sign in" : "Open terminal"}
          </button>
        )}
      </Foot>
    </>
  );
  if (provider !== "codex") return fields;
  return (
    <form
      className="contents"
      onSubmit={(event) => {
        event.preventDefault();
        go(true);
      }}
    >
      {fields}
    </form>
  );
}

const firstField = "[aria-haspopup=menu]:not(:disabled), input:not(:disabled)";
const readySubmit = "button[type=submit]:not(:disabled)";

function choose(event: Event, ...selectors: string[]) {
  const dialog = event.currentTarget;
  if (!(dialog instanceof HTMLElement)) return;
  const target = selectors.map((selector) => dialog.querySelector<HTMLElement>(selector)).find((found) => found !== null);
  if (!target) return;
  event.preventDefault();
  target.focus();
}

const chooseFirst = (event: Event) => choose(event, firstField);
const chooseSubmit = (event: Event) => choose(event, readySubmit, firstField);

function subtitle(provider: SignInProvider, method: AddMethod, phone: boolean, again = false) {
  if (!keyless(provider) && method !== "sign_in") return phone || again ? undefined : ANTIGRAVITY_ACCOUNTS_OPEN ? "Connect Claude, Codex, Grok or Antigravity." : "Connect Claude, Codex or Grok. Antigravity uses the machine’s Google login.";
  if (phone) return "Finish signing in with the provider. Foundry never sees the token.";
  return keyless(provider) ? "Connect an account on the machine where sessions will run." : "Complete sign-in with the provider. Foundry never sees the token.";
}

function Pick({ open, title, machines, ...starts }: { open: AddAccountOpen; title: string; machines: MachineView[] } & Starts) {
  const focus = useReturnFocus();
  const phone = usePhone();
  return (
    <Shell data-testid="add-claude-account-modal" title={title} words={subtitle("claude", "sign_in", phone)} {...focus} onOpenAutoFocus={chooseFirst}>
      <div className={body}>
        <SignInForm provider="claude" open={open} machines={machines} title={title} {...starts} />
      </div>
    </Shell>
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

function KeyResult({ machine, outcome, doubted, endpoint, first }: { machine: MachineView; outcome: KeyOutcome; doubted: boolean; endpoint: boolean; first: boolean }) {
  return (
    <li className="flex flex-col gap-1 border-b border-(--set-border) px-3 py-2.5 text-[13px] leading-[18px] last:border-b-0">
      <span className="font-medium text-(--set-text)">{machine.name}</span>
      <p role={outcome.state === "refused" || outcome.state === "unconfirmed" ? "alert" : "status"} className={`break-words ${outcomeTone[outcome.state]}`}>
        {outcomeWords(outcome, machine.name, endpoint)}
        {outcome.state === "refused" && doubted && <span className="block text-(--set-warn)">{mayAlreadyHold(machine.name)}</span>}
      </p>
      {outcome.state === "stored" && first && <p className="text-(--set-muted)">{firstUse(machine.name)}</p>}
    </li>
  );
}

function keyOption(machine: MachineView, held: boolean, stored: boolean, endpoint: boolean, ticked: boolean): Option<string> {
  const online = machine.status === "online";
  const words = held ? "Already has it" : stored ? (endpoint ? "Endpoint stored" : "Key stored") : online ? "online" : "Offline";
  return { value: machine.id, label: machine.name, status: { words, ok: online || held || stored }, disabled: held || stored || (!online && !ticked) };
}

function keyNote(provider: AddProvider, bound: boolean) {
  const keeps = "Each machine keeps its own credentials.";
  if (bound) return keeps;
  return provider === "codex" ? `Choose Sign-in, API key or Endpoint. ${keeps}` : `Choose Sign-in or API key. ${keeps}`;
}

function KeyForm({ provider, endpoint, open, machines, sending, onSending }: { provider: AddProvider; endpoint: boolean; open: AddAccountOpen; machines: MachineView[]; sending: boolean; onSending: (sending: boolean) => void }) {
  const [id] = useState(() => open.id ?? newId());
  const [typed, setTyped] = useState("");
  const [address, setAddress] = useState("");
  const [secret, setSecret] = useState("");
  const [ticked, setTicked] = useState<Record<string, boolean>>(() => {
    const asked = machines.find((m) => m.id === open.selected && m.status === "online" && !open.held?.includes(m.id));
    return asked ? { [asked.id]: true } : {};
  });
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
  const missing = !labelled(label) ? labelRule : endpoint && url === "" ? "Type the endpoint's URL" : key === "" ? "Paste the key" : targets.length === 0 ? "Pick a machine" : undefined;
  const phone = usePhone();
  const chosen = machines.filter((m) => ticked[m.id]);
  const offline = wanted.length - targets.length;
  const count = chosen.length === 1 ? chosen[0].name : `${chosen.length} machines`;
  const lost = offline === 0 ? "" : chosen.length === 1 ? " · Offline" : ` · ${offline} offline`;
  const told = machines.filter((m) => outcomes[m.id]);
  const keeps = keyNote(provider, open.email !== undefined);
  const send = async () => {
    onSending(true);
    setSecret("");
    await Promise.all(
      wanted.map(async ({ id: machine, name, status }) => {
        const settle = (outcome: KeyOutcome) => setOutcomes((now) => ({ ...now, [machine]: outcome }));
        const untick = () => setTicked((now) => ({ ...now, [machine]: false }));
        if (status !== "online") {
          if (doubted[machine]) untick();
          settle(doubted[machine] ? { state: "unconfirmed" } : { state: "refused", message: wentOffline(name) });
          return;
        }
        settle({ state: "storing" });
        try {
          await addKey(machine, { provider, id, label, key, ...(endpoint ? { url } : {}) });
          settle({ state: "stored" });
        } catch (error) {
          const unsure = error instanceof Unconfirmed;
          if (unsure || doubted[machine]) untick();
          if (unsure) {
            settle({ state: "unconfirmed" });
            setDoubted((now) => ({ ...now, [machine]: true }));
          } else settle({ state: "refused", message: error instanceof Error ? error.message : String(error) });
        }
      }),
    );
    onSending(false);
  };
  return (
    <form
      className="contents"
      onSubmit={(event) => {
        event.preventDefault();
        if (missing === undefined && !sending) void send();
      }}
    >
      {open.email === undefined && <Field label="Label" value={typed} onChange={setTyped} readOnly={fixed} />}
      {endpoint && <Field label="Endpoint URL" type="url" value={address} onChange={setAddress} readOnly={fixed} placeholder="https://" />}
      <Field label="API key" type="password" value={secret} onChange={setSecret} readOnly={sending} half />
      <Select
        label="Machine"
        shown={chosen.length === 0 ? undefined : `${count}${lost}`}
        empty="Pick a machine"
        options={machines.map((m) => keyOption(m, held.has(m.id), stored(m.id), endpoint, ticked[m.id] ?? false))}
        picked={chosen.map((m) => m.id)}
        many
        disabled={sending}
        half
        onPick={(machine, on) => setTicked((now) => ({ ...now, [machine]: on }))}
      />
      {told.length > 0 && (
        <ul aria-label="Results" className={`${whole} mt-6 shrink-0 rounded-md max-md:mt-4 max-md:rounded-[9px] ${outlined}`}>
          {told.map((m) => (
            <KeyResult key={m.id} machine={m} outcome={outcomes[m.id]} doubted={doubted[m.id] ?? false} endpoint={endpoint} first={provider === "claude"} />
          ))}
        </ul>
      )}
      <div role="note" aria-label="About this key" className={about}>
        {endpoint && (
          <>
            <p>Codex needs an endpoint that speaks OpenAI's Responses API.</p>
            <p>An endpoint is for upstreams you are permitted to call, and never for one that routes calls through a subscription. Foundry does not check what is behind it.</p>
          </>
        )}
        <p>Set a spending limit with the vendor. Factory builds in this fleet can reach this key.</p>
        <p>A new key is used after every sign-in, until you move it in Settings.</p>
      </div>
      <p className={`${whole} ${note} mt-4 md:mt-[34px]`}>{!phone ? keeps : chosen.length > 1 ? "Each selected machine keeps this credential." : "The selected machine keeps this credential."}</p>
      <Foot>
        <Dialog.Close disabled={sending} className={cancelButton}>
          {mayHaveIt ? "Done" : "Cancel"}
        </Dialog.Close>
        <button type="submit" disabled={missing !== undefined || sending} title={missing} className={primaryButton}>
          Add account
        </button>
      </Foot>
    </form>
  );
}

export function Segments<T extends string>({
  label,
  options,
  value,
  onChoose,
  disabled = false,
  pending = false,
  className = "mt-4 -mb-0.5",
}: {
  label: string;
  options: { value: T; label: string }[];
  value: T | undefined;
  onChoose: (value: T) => void;
  disabled?: boolean;
  pending?: boolean;
  className?: string;
}) {
  const entry = value ?? options[0]?.value;
  return (
    <div className={`flex shrink-0 flex-col gap-[11px] ${className}`}>
      <span className="px-0.5 text-[15px] font-semibold text-(--set-text)">{label}</span>
      <div role="radiogroup" aria-label={label} aria-disabled={pending || undefined} onKeyDown={(event) => rove(event, "[role=radio]:not(:disabled)")?.click()} className={`flex h-[49px] rounded-[10px] bg-(--set-raised) p-1 aria-disabled:opacity-50 ${outlined}`}>
        {options.map((option) => (
          <button
            key={option.value}
            type="button"
            role="radio"
            aria-checked={option.value === value}
            tabIndex={option.value === entry ? 0 : -1}
            disabled={disabled}
            onClick={() => !pending && onChoose(option.value)}
            className={`flex flex-1 items-center justify-center rounded-[7px] text-[14px] font-semibold whitespace-nowrap disabled:opacity-50 ${focusRing} ${option.value === value ? "bg-(--set-accent) text-(--set-on-accent)" : "text-(--set-muted)"}`}
          >
            {option.label}
          </button>
        ))}
      </div>
    </div>
  );
}

const providers: { value: SignInProvider; label: string }[] = (["claude", "codex", "grok", ...(ANTIGRAVITY_ACCOUNTS_OPEN ? ["antigravity" as const] : [])] as const).map((value) => ({ value, label: providerLabel(value) }));

const methods: { value: AddMethod; label: string }[] = [
  { value: "sign_in", label: "Sign-in" },
  { value: "api_key", label: "API key" },
  { value: "endpoint", label: "Endpoint" },
];

function Choose({ open, machines, fleet, here, ...starts }: { open: AddAccountOpen; machines: MachineView[]; fleet?: AgentFleet; here?: string } & Starts) {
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
  const phone = usePhone();
  const keyedProvider = keyless(provider) || method === "sign_in" ? undefined : provider;
  const keyed = keyedProvider !== undefined;
  const title = addTitle(open, provider, keyed);
  const kinds = provider === "codex" ? methods : methods.filter((m) => m.value !== "endpoint");
  const kind = { label: "Account type", options: kinds, disabled: sending };
  return (
    <Shell data-testid="add-account-modal" title={title} words={subtitle(provider, method, phone, open.email !== undefined)} closable={!sending} {...focus} onOpenAutoFocus={provider === "codex" && !keyed && open.email !== undefined ? chooseSubmit : chooseFirst} onEscapeKeyDown={stay} onInteractOutside={stay}>
      <div className={body}>
        {open.email === undefined && (
          <>
            <Select label="Provider" shown={providerLabel(provider)} options={providers} picked={[provider]} disabled={sending} half onPick={pickProvider} />
            {!keyless(provider) &&
              (phone ? (
                <Segments {...kind} value={method} onChoose={setMethod} />
              ) : (
                <Select {...kind} shown={kinds.find((m) => m.value === method)?.label} picked={[method]} half onPick={setMethod} />
              ))}
          </>
        )}
        {keyedProvider ? (
          <KeyForm key={`${provider}-${method}`} provider={keyedProvider} endpoint={method === "endpoint"} open={open} machines={machines} sending={sending} onSending={setSending} />
        ) : (
          <SignInForm key={provider} provider={provider} open={open} machines={machines} fleet={fleet} here={here} title={title} {...starts} />
        )}
      </div>
    </Shell>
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
    <Shell data-testid={testId} title={title} width="md:w-[480px]" {...focus}>
      <div className="min-h-0 overflow-y-auto px-4 pt-6 md:px-[30px]">
        <div className="flex items-start gap-2.5">
          {ok ? <CheckCircleIcon className="text-(--set-ok)" /> : <AlertCircleIcon className="text-(--set-err)" />}
          <div className="min-w-0 flex-1 text-[14px] leading-5 break-words text-(--set-text)">{children}</div>
        </div>
      </div>
      <div className="shrink-0 px-4 max-md:pb-8 md:px-[30px]">
        <Foot>
          <Done />
        </Foot>
      </div>
    </Shell>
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

export function Signing<O extends { state: string }>({ running, name, title, words, advice, here, queryKey, ask, show, onSignedIn, onEnded, cancels = false }: {
  running: Running;
  name: string;
  title: string;
  words?: string;
  advice?: string;
  here?: string;
  queryKey: readonly string[];
  ask: () => Promise<O>;
  show: (outcome: O) => ReactNode;
  onSignedIn?: () => void;
  onEnded?: () => void;
  cancels?: boolean;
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
    <Shell
      data-testid="sign-in-terminal-modal"
      title={title}
      words={<Words>{ended ? `Checking the sign-in on ${name}.` : (words ?? `Signing in on ${name}. Finish the sign-in in your browser.`)}</Words>}
      closable={!cancels && (!ended || releasedAt === endedAt)}
      width="md:w-[720px]"
      onEscapeKeyDown={(event) => event.preventDefault()}
      onInteractOutside={(event) => event.preventDefault()}
      {...focus}
    >
      {advice !== undefined && !ended && <p className="shrink-0 px-4 pt-5 text-[13px] leading-[19px] text-(--set-text) md:px-[30px]">{advice}</p>}
      <div className="flex min-h-0 flex-1 px-4 py-6 md:px-[30px]">
        <div className={`w-full overflow-hidden rounded-md bg-(--set-bg) md:h-[360px] ${outlined}`}>
          <TerminalPane id={running.terminal} running active machine={running.machine} here={running.machine === here} statusLine={false} onEnded={ending} />
        </div>
      </div>
      {cancels && (
        <div className="shrink-0 px-4 max-md:pb-8 md:px-[30px]">
          <Foot>
            <Dialog.Close className={cancelButton}>Cancel</Dialog.Close>
          </Foot>
        </div>
      )}
    </Shell>
  );
}

const pageLost = (name: string) => `Page did not load? This browser is not on ${name}. Pasting its address here does nothing. Close this and sign in with a device code.`;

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
  back?: string;
}

function SignInDialog({ open, onClose, onSignedIn, machines, here, back, children }: AddProps & { children: (open: AddAccountOpen, starts: Starts) => ReactNode }) {
  const [running, setRunning] = useState<Running & { title: string; request: SignInRequest }>();
  const { end, ended } = useSignInEnd(running);
  const cancels = running?.request.provider === "antigravity";
  const close = () => {
    setRunning(undefined);
    onClose();
  };
  const nameOf = (id: string) => machines.find((m) => m.id === id)?.name ?? id;
  return (
    <Dialog.Root open={open !== undefined} onOpenChange={(next) => !next && close()}>
      <BackTo value={back ?? "Back"}>
        <Dialog.Portal>
          <Dialog.Overlay className={scrim} />
          {open !== undefined &&
            (running ? (
              <Signing
                key={running.sign_in}
                running={running}
                name={nameOf(running.machine)}
                title={running.title}
                words={cancels ? antigravityWords : undefined}
                advice={running.request.provider === "codex" && running.request.device_auth !== true ? pageLost(nameOf(running.machine)) : undefined}
                here={here}
                queryKey={signInKey(running)}
                ask={() => signInOutcome(running.machine, running.sign_in)}
                show={(outcome) => outcomeShown(outcome, nameOf(running.machine), running.title)}
                onSignedIn={onSignedIn}
                onEnded={cancels ? undefined : ended}
                cancels={cancels}
              />
            ) : (
              children(open, {
                onStarted: (machine, started, title, request) => setRunning({ machine, title, request, ...started }),
                onLate: (machine, started) => end({ machine, ...started }),
              })
            ))}
        </Dialog.Portal>
      </BackTo>
    </Dialog.Root>
  );
}

function addTitle(open: AddAccountOpen, provider: SignInProvider, keyed: boolean) {
  if (open.email !== undefined) return keyed ? `Add ${open.email} to another machine` : `Sign in as ${open.email}`;
  return keyed ? "Add account" : `Sign in to ${providerLabel(provider)}`;
}

export function AddClaudeAccount(props: AddProps) {
  return <SignInDialog {...props}>{(open, starts) => <Pick open={open} title={addTitle(open, "claude", false)} machines={props.machines} {...starts} />}</SignInDialog>;
}

export function AddAccount(props: AddProps) {
  return <SignInDialog {...props}>{(open, starts) => <Choose open={open} machines={props.machines} fleet={props.fleet} here={props.here} {...starts} />}</SignInDialog>;
}

const antigravityTitle = "Sign in to Antigravity";
const antigravityWords = "Sign in, finish the setup, then type `/exit`.";

function Opening({ name, error }: { name: string; error: Error | null }) {
  const focus = useReturnFocus();
  return (
    <Shell title={antigravityTitle} width="md:w-[480px]" {...focus}>
      <div className={body}>
        {error ? (
          <p role="alert" className={`${whole} mt-6 text-[14px] leading-5 text-(--set-err)`}>
            {error.message}
          </p>
        ) : (
          <p role="status" className={`${whole} mt-6 text-[14px] leading-5 text-(--set-muted)`}>{`Opening a terminal on ${name}.`}</p>
        )}
        <Foot>
          <Dialog.Close className={cancelButton}>Cancel</Dialog.Close>
        </Foot>
      </div>
    </Shell>
  );
}

export function useAntigravitySignIn({ here, back, onSignedIn }: { here?: string; back?: string; onSignedIn?: () => void }) {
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
      <BackTo value={back ?? "Back"}>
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
      </BackTo>
    </Dialog.Root>
  );
  return { signIn, dialog };
}
