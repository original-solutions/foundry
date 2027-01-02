import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { MachineGateway, urlSource } from "./MachineGateway";
import { ApiError, type Capabilities, type MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { hostTokenAccess, machineAccess } from "./machineAccess";
import { integrations } from "./integrations";
import { gatewayKeys } from "./landing";
import { clearSecret, failure, setDefaultLogin, storeSecret } from "./machineSecrets";
import { CircleDashedIcon, KeyRoundIcon } from "./machineIcons";
import { machineButton } from "./MachinesHead";
import { LOGIN_PATTERN, LOGIN_RULE } from "./generated/limits";
import { button, compactButton, compactDangerButton, lostFocus, primaryButton } from "./Modal";
import { SettingInput } from "./SettingSelect";
import { Section } from "./SettingsRow";
import { SignInWithGithub } from "./SignInWithGithub";

const LOGIN = new RegExp(LOGIN_PATTERN);

const SESSIONS = "Sessions started from now on use the new key, unless the gateway issues theirs. Running sessions keep the old one until they end. Revoke the old key at the gateway.";

type Result = { text: string; tone: "ok" | "refused" | "unconfirmed" } | null;

function useSend(name: string) {
  const [pending, setPending] = useState(false);
  const [result, setResult] = useState<Result>(null);
  async function run(clear: () => void, call: () => Promise<string>, verb: "save" | "clear" = "save") {
    setPending(true);
    setResult(null);
    clear();
    try {
      setResult({ text: await call(), tone: "ok" });
    } catch (error) {
      setResult(failure(error, name, verb));
    } finally {
      setPending(false);
    }
  }
  return { pending, result, run, forget: () => setResult(null) };
}

function Line({ result }: { result: Result }) {
  if (!result) return null;
  const tone = result.tone === "ok" ? "text-(--set-ok)" : result.tone === "unconfirmed" ? "text-(--set-warn)" : "text-(--set-err)";
  return (
    <p role={result.tone === "ok" ? "status" : "alert"} className={`mt-1 text-xs ${tone}`}>
      {result.text}
    </p>
  );
}

export function MachineKept(props: { machine: MachineView; held?: MachineHeld; capabilities: Record<string, Capabilities>; here?: string; login?: string; open?: string }) {
  const { machine, held, capabilities, here, login, open } = props;
  const access = machineAccess(machine, capabilities, here).kept;
  return (
    <Section title="Kept on this machine" sub={`Secrets stay on ${machine.name} and are never shared.`} className="[&>header]:pt-[3px] [&>header]:pb-2 [&>header_p]:leading-[15px]">
      {!access.editable && <Banner machine={machine} reason={access.reason} />}
      <Logins machine={machine} held={held} editable={access.editable} here={here} prefill={login} landed={open === "github"} />
      <Keys machine={machine} held={held} editable={access.editable} open={open} />
      <HostTokens machine={machine} held={held} capabilities={capabilities} here={here} open={open} />
      <NotifyWebhook machine={machine} held={held} editable={access.editable} capabilities={capabilities} here={here} />
      <Gateway machine={machine} held={held} capabilities={capabilities} here={here} />
      <p data-testid="kept-session-keys" className="pt-3 text-[12px] text-(--set-dim)">Session keys: {sessionKeysText(held?.session_keys)}</p>
    </Section>
  );
}

export function KeyIcon() {
  return (
    <svg aria-hidden="true" width="15" height="15" viewBox="0 0 15 15" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" strokeLinejoin="round" className="shrink-0 text-(--set-muted)">
      <circle cx="9.6" cy="5.4" r="3.9" />
      <path d="M6.8 8.2 1.5 13.5h2.6v-1.7h1.7v-1.7h1.1M10.6 4.4h.01" />
    </svg>
  );
}

function useDisclosed(landed: boolean) {
  const [open, setOpen] = useState(landed);
  const [was, setWas] = useState(landed);
  if (was !== landed) {
    setWas(landed);
    if (landed) setOpen(true);
  }
  return [open, setOpen] as const;
}

function KeptRow({ title, state, unset = false, testId, action, children }: { title: string; testId?: string; state: ReactNode; unset?: boolean; action?: ReactNode; children?: ReactNode }) {
  return (
    <div data-testid={testId} className="border-b border-(--set-border) pt-2.5 pb-[11px]">
      <div className="flex min-h-[30px] items-center gap-3">
        {unset ? <CircleDashedIcon className="text-(--set-warn)" /> : <KeyRoundIcon className="text-(--set-muted)" />}
        <span className="min-w-0 flex-1 text-[13px] leading-4 text-(--set-text) @3xl:w-[220px] @3xl:flex-none">{title}</span>
        <span className={`min-w-0 truncate font-flow-mono text-[12px] leading-4 @3xl:flex-1 ${unset ? "text-(--set-warn)" : "text-(--set-muted)"}`}>{state}</span>
        {action}
      </div>
      {children}
    </div>
  );
}

const panel = "pt-2 pl-[26px]";

const RowAction = ({ label, name, disabled, onClick }: { label: string; name?: string; disabled?: boolean; onClick: () => void }) => (
  <button type="button" aria-label={name} disabled={disabled} onClick={onClick} className={`${machineButton} bg-transparent!`}>
    {label}
  </button>
);

function Gateway({ machine, held, capabilities, here }: { machine: MachineView; held?: MachineHeld; capabilities: Record<string, Capabilities>; here?: string }) {
  const [open, setOpen] = useState(false);
  const url = urlSource(machine, held, here);
  const state = url === undefined ? "unknown" : url === "none" ? "off" : "on";
  return (
    <KeptRow title="Model gateway" testId="kept-model-gateway" state={state} action={<RowAction label={open ? "Close" : "Change"} name={open ? "Close model gateway" : "Change model gateway"} onClick={() => setOpen(!open)} />}>
      <div className={`${panel} empty:hidden`}>
        <MachineGateway machine={machine} held={held} capabilities={capabilities} here={here} open={open} />
      </div>
    </KeptRow>
  );
}

const olderText = (machine: MachineView) => `Changing this from here needs a newer Foundry on ${machine.name}.${machine.sample?.update_ready ? " Install the update above." : ""}`;

function Banner({ machine, reason }: { machine: MachineView; reason?: "offline" | "older" }) {
  const lead = reason === "older" ? olderText(machine) : `${machine.name} is offline. Its tokens and keys can be changed when it is back.`;
  return (
    <p role="status" data-land="locked" className="mt-2 rounded-md border border-(--set-border) bg-(--set-raised) px-[11px] py-2 text-[12px] text-(--set-warn)">
      {lead} What it keeps shows as last reported.
    </p>
  );
}

function Logins({ machine, held, editable, here, prefill, landed }: { machine: MachineView; held?: MachineHeld; editable: boolean; here?: string; prefill?: string; landed: boolean }) {
  const [open, setOpen] = useDisclosed(landed);
  const logins = held?.logins ?? [];
  const def = held?.default ?? null;
  const orphan = def !== null && !logins.includes(def) ? def : undefined;
  const none = held !== undefined && logins.length === 0;
  const state = !held ? "unknown" : none ? "not set" : [...logins].sort((a, b) => Number(b === def) - Number(a === def)).join(", ");
  const shown = editable && open;
  return (
    <KeptRow title="GitHub login" state={state} unset={none} action={editable && <RowAction label={open ? "Close" : "Add login"} name={open ? "Close GitHub login" : undefined} onClick={() => setOpen(!open)} />}>
      {(logins.length > 0 || orphan !== undefined) && (
        <ul aria-label="GitHub logins" className={`${panel} flex flex-col gap-1 empty:hidden`}>
          {logins.map((login) => (
            <LoginRow key={login} machine={machine} login={login} isDefault={def === login} editable={editable} listed={logins.length > 1 || shown || orphan !== undefined} />
          ))}
          {orphan !== undefined && (
            <li className="text-[12px] text-(--set-text)">
              <span className="font-flow-mono">{orphan}</span> <span className="text-(--set-muted)">default, no token held</span>
            </li>
          )}
        </ul>
      )}
      <div className={`${panel} empty:hidden`}>
        <SignInWithGithub machine={machine} editable={shown} here={here} />
        <AddToken machine={machine} editable={shown} logins={logins} defaultLogin={def} prefill={prefill} />
      </div>
    </KeptRow>
  );
}

function LoginRow({ machine, login, isDefault, editable, listed }: { machine: MachineView; login: string; isDefault: boolean; editable: boolean; listed: boolean }) {
  const send = useSend(machine.name);
  if (isDefault && send.result?.tone === "ok") send.forget();
  if (!listed && !send.result) return null;
  return (
    <li className="text-xs text-(--set-text)">
      <span className="font-flow-mono">{login}</span>
      {isDefault && <span className="ml-2 text-(--set-muted)">default</span>}
      {editable && listed && !isDefault && (
        <button
          type="button"
          className={`${button} ml-2`}
          aria-label={`Make ${login} default`}
          disabled={send.pending}
          onClick={() => void send.run(() => {}, async () => {
            await setDefaultLogin(machine.id, login);
            return `${login} is the default once ${machine.name} reports again.`;
          })}
        >
          Make default
        </button>
      )}
      <Line result={send.result} />
    </li>
  );
}

export function heldSpelling(logins: string[], defaultLogin: string | null, login: string): string | undefined {
  if (login === "") return undefined;
  if (logins.includes(login)) return login;
  if (login === defaultLogin) return undefined;
  const lower = login.toLowerCase();
  return [...logins].sort().find((held) => held.toLowerCase() === lower);
}

function AddToken({ machine, editable, logins, defaultLogin, prefill }: { machine: MachineView; editable: boolean; logins: string[]; defaultLogin: string | null; prefill?: string }) {
  const [typed, setLogin] = useState<string | null>(null);
  const [token, setToken] = useState("");
  const send = useSend(machine.name);
  if (!editable && (typed || token)) {
    setLogin(null);
    setToken("");
  }
  const login = typed ?? prefill ?? "";
  const names = login.trim();
  const bad = names !== "" && !LOGIN.test(names);
  const heldAs = bad ? undefined : heldSpelling(logins, defaultLogin, names);
  const line = <Line result={send.result} />;
  if (!editable) return line;
  return (
    <form
      data-land="github"
      className="mt-2 flex flex-col gap-1"
      onSubmit={(e) => {
        e.preventDefault();
        if (!names || bad || !token || send.pending) return;
        const value = token;
        const stored = heldAs ?? names;
        void send.run(
          () => {
            setLogin("");
            setToken("");
          },
          async () => {
            await storeSecret(machine.id, `github:${stored}`, value);
            return `Token stored for ${stored}.`;
          },
        );
      }}
    >
      <label className="flex flex-col gap-1 text-xs text-(--set-muted)">
        Login
        <SettingInput
          compact
          value={login}
          onChange={(e) => {
            send.forget();
            setLogin(e.target.value);
          }}
        />
      </label>
      {bad && (
        <p role="alert" className="text-xs text-(--set-err)">
          A GitHub login is {LOGIN_RULE}.
        </p>
      )}
      {heldAs !== undefined && <p className="text-xs text-(--set-warn)">{heldAs} already has a token here; Add token replaces it.</p>}
      <label className="flex flex-col gap-1 text-xs text-(--set-muted)">
        Token
        <SettingInput
          compact
          type="password"
          autoComplete="new-password"
          value={token}
          onChange={(e) => {
            send.forget();
            setToken(e.target.value);
          }}
        />
      </label>
      <div>
        <button type="submit" className={primaryButton} disabled={!names || bad || !token || send.pending}>
          Add token
        </button>
      </div>
      {line}
    </form>
  );
}

function sessionKeysText(keys: MachineHeld["session_keys"]) {
  if (!keys) return "unknown";
  if (keys.mode === "static") return "static key";
  if (keys.refused) return `refused: ${keys.refused}`;
  return `${keys.mode === "issued" ? "issued by the gateway" : "issued or static"}, epoch ${keys.epoch ?? "unknown"}`;
}

function Keys({ machine, held, editable, open }: { machine: MachineView; held?: MachineHeld; editable: boolean; open?: string }) {
  const gateway = held?.gateway ?? null;
  const unused = held?.session_keys?.mode === "issued";
  return (
    <>
      <KeyRow machine={machine} title="Gateway key" name={gatewayKeys.key} flag={gateway?.key} editable={editable} clearable unused={unused} landed={open === gatewayKeys.key} />
      <KeyRow machine={machine} title="Gateway management key" name={gatewayKeys.management} flag={gateway?.management} editable={editable} clearable unused={unused} landed={open === gatewayKeys.management} />
    </>
  );
}

function HostTokens({ machine, held, capabilities, here, open }: { machine: MachineView; held?: MachineHeld; capabilities: Record<string, Capabilities>; here?: string; open?: string }) {
  const section = machineAccess(machine, capabilities, here).kept;
  return integrations.map((integration) => {
    const access = hostTokenAccess(machine, capabilities, here, integration, held);
    const flag = held ? integration.held(held) : undefined;
    return (
      <KeyRow
        key={integration.id}
        machine={machine}
        title={`${integration.label} token`}
        name={integration.token}
        flag={typeof flag === "boolean" ? flag : undefined}
        editable={access.editable}
        proper
        landed={open === integration.token}
        lock={!access.editable && section.editable ? <Older machine={machine} /> : undefined}
      />
    );
  });
}

function NotifyWebhook({ machine, held, editable, capabilities, here }: { machine: MachineView; held?: MachineHeld; editable: boolean; capabilities: Record<string, Capabilities>; here?: string }) {
  const flag = held?.notify_webhook;
  const takes = machine.id === here || typeof flag === "boolean";
  const older = typeof held?.vims === "boolean" || !capabilities[machine.id]?.hosts;
  const why = !held ? (
    <Unknown>{machine.name} has not reported what it keeps yet.</Unknown>
  ) : older ? (
    <Older machine={machine} />
  ) : (
    <Unknown>{machine.name} did not report whether it holds a webhook.</Unknown>
  );
  return <KeyRow machine={machine} title="Notification webhook" name="notify-webhook" flag={flag} editable={editable && takes} lock={editable && !takes ? why : undefined} stored="Stored. Only the acting coordinator posts." />;
}

function Older({ machine }: { machine: MachineView }) {
  return (
    <p className="mt-1 text-xs text-(--set-warn)">{olderText(machine)}</p>
  );
}

function Unknown({ children }: { children: ReactNode }) {
  return <p className="mt-1 text-xs text-(--set-muted)">{children}</p>;
}

const OLDER_REFUSALS = ["only gateway-url can be cleared", "the gateway URL is set by FOUNDRY_GATEWAY_URL in this machine's service environment, so it cannot be cleared here"];

async function clearKey(machine: MachineView, name: string) {
  try {
    await clearSecret(machine.id, name);
  } catch (error) {
    if (error instanceof ApiError && OLDER_REFUSALS.includes(error.message)) throw new ApiError(olderText(machine), error.status);
    throw error;
  }
}

const clearWarning = (lower: string, machine: string, name: string) =>
  `Clear the ${lower} on ${machine}? ${name === gatewayKeys.key ? "Unless the gateway issues keys to that machine, new sessions there will not start until a new key is stored." : "It cannot be restored, only replaced."}`;

function KeyRow({ machine, title, name, flag, editable, lock, proper, clearable, unused, landed = false, stored = "Stored." }: { machine: MachineView; title: string; name: string; flag?: boolean; editable: boolean; lock?: ReactNode; proper?: boolean; clearable?: boolean; unused?: boolean; landed?: boolean; stored?: string }) {
  const [open, setOpen] = useDisclosed(landed);
  const [value, setValue] = useState("");
  const [confirming, setConfirming] = useState(false);
  const send = useSend(machine.name);
  if (!editable && value) setValue("");
  if (confirming && !(editable && clearable && flag)) setConfirming(false);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const clearRef = useRef<HTMLButtonElement>(null);
  const keyField = useRef<HTMLInputElement>(null);
  const wasConfirming = useRef(false);
  const warning = useId();
  useEffect(() => {
    if (confirming) cancelRef.current?.focus();
    else if (wasConfirming.current && lostFocus()) {
      const clear = clearRef.current;
      (clear && !clear.disabled ? clear : keyField.current)?.focus();
    }
    wasConfirming.current = confirming;
  }, [confirming]);
  const state = flag === undefined ? "unknown" : flag ? "set" : "not set";
  const lower = proper ? title : title.toLowerCase();
  const verb = flag ? "Replace" : "Set";
  const shown = editable && open;
  const close = () => {
    setValue("");
    setConfirming(false);
    setOpen(false);
  };
  return (
    <form
      role="group"
      aria-label={title}
      data-land={name}
      className="text-[12px] text-(--set-text)"
      onSubmit={(e) => {
        e.preventDefault();
        if (!value || send.pending) return;
        const sent = value;
        void send.run(
          () => setValue(""),
          async () => {
            const { healthCheckNext } = await storeSecret(machine.id, name, sent);
            setOpen(false);
            if (name === gatewayKeys.key) return SESSIONS;
            return healthCheckNext ? "The next health check uses the new key." : stored;
          },
        );
      }}
    >
      <KeptRow
        title={title}
        testId={`kept-${name}`}
        state={unused ? `${state}, not used` : state}
        unset={flag === false && !unused}
        action={
          editable && (
            <RowAction
              label={open ? "Close" : verb}
              name={open ? `Close ${lower}` : `${verb} ${lower}`}
              onClick={() => {
                send.forget();
                if (open) close();
                else setOpen(true);
              }}
            />
          )
        }
      >
        {(shown || lock || send.result) && (
          <div className={panel}>
            {shown && (
              <div className="flex gap-2">
                <SettingInput
                  compact
                  ref={keyField}
                  autoFocus
                  type="password"
                  autoComplete="new-password"
                  aria-label={`New ${lower}`}
                  value={value}
                  onChange={(e) => {
                    send.forget();
                    setValue(e.target.value);
                  }}
                />
                <button type="submit" className={compactButton} aria-label={`Save ${lower}`} disabled={!value || send.pending}>
                  Save
                </button>
                {clearable && flag && !confirming && (
                  <button
                    ref={clearRef}
                    type="button"
                    className={compactButton}
                    aria-label={`Clear ${lower}`}
                    disabled={send.pending}
                    onClick={() => {
                      send.forget();
                      setConfirming(true);
                    }}
                  >
                    Clear
                  </button>
                )}
              </div>
            )}
            {shown && clearable && flag && confirming && (
              <div className="mt-2 flex flex-wrap items-center gap-2">
                <span id={warning} className="text-(--set-warn)">
                  {clearWarning(lower, machine.name, name)}
                </span>
                <button ref={cancelRef} type="button" className={compactButton} aria-describedby={warning} onClick={() => setConfirming(false)}>
                  Cancel
                </button>
                <button
                  type="button"
                  className={compactDangerButton}
                  aria-label={`Confirm clear ${lower}`}
                  aria-describedby={warning}
                  disabled={send.pending}
                  onClick={() => {
                    setConfirming(false);
                    void send.run(
                      () => setValue(""),
                      async () => {
                        await clearKey(machine, name);
                        return `${title} cleared.`;
                      },
                      "clear",
                    );
                  }}
                >
                  Clear
                </button>
              </div>
            )}
            {lock}
            <Line result={send.result} />
          </div>
        )}
      </KeptRow>
    </form>
  );
}
