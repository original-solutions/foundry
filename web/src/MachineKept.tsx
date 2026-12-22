import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { ApiError, type Capabilities, type MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { hostTokenAccess, machineAccess } from "./machineAccess";
import { integrations } from "./integrations";
import { gatewayKeys } from "./landing";
import { clearSecret, failure, setDefaultLogin, storeSecret } from "./machineSecrets";
import { LOGIN_PATTERN, LOGIN_RULE } from "./generated/limits";
import { button, dangerButton, field, fieldLook, lostFocus, primaryButton } from "./Modal";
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
  const tone = result.tone === "ok" ? "text-emerald-300" : result.tone === "unconfirmed" ? "text-amber-300" : "text-red-300";
  return (
    <p role={result.tone === "ok" ? "status" : "alert"} className={`mt-1 text-xs ${tone}`}>
      {result.text}
    </p>
  );
}

export function MachineKept(props: { machine: MachineView; held?: MachineHeld; capabilities: Record<string, Capabilities>; here?: string; login?: string }) {
  const { machine, held, capabilities, here, login } = props;
  const access = machineAccess(machine, capabilities, here).kept;
  return (
    <Section title="Kept on this machine">
      {!access.editable && <Banner machine={machine} reason={access.reason} />}
      <Logins machine={machine} held={held} editable={access.editable} here={here} prefill={login} />
      <Keys machine={machine} held={held} editable={access.editable} />
      <HostTokens machine={machine} held={held} capabilities={capabilities} here={here} />
      <NotifyWebhook machine={machine} held={held} editable={access.editable} capabilities={capabilities} here={here} />
    </Section>
  );
}

const olderText = (machine: MachineView) => `Changing this from here needs a newer Foundry on ${machine.name}.${machine.sample?.update_ready ? " Install the update above." : ""}`;

function Banner({ machine, reason }: { machine: MachineView; reason?: "offline" | "older" }) {
  const lead = reason === "older" ? olderText(machine) : `${machine.name} is offline. Its tokens and keys can be changed when it is back.`;
  return (
    <p role="status" data-land="locked" className="mt-2 rounded border border-amber-400/40 bg-amber-400/10 px-2 py-1 text-xs text-amber-200">
      {lead} What it keeps shows as last reported.
    </p>
  );
}

function Sub({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="mt-3">
      <h4 className="text-xs font-semibold text-neutral-300">{title}</h4>
      {children}
    </div>
  );
}

function Logins({ machine, held, editable, here, prefill }: { machine: MachineView; held?: MachineHeld; editable: boolean; here?: string; prefill?: string }) {
  const logins = held?.logins ?? [];
  const def = held?.default ?? null;
  return (
    <Sub title="GitHub logins">
      {!held ? (
        <p className="mt-1 text-xs text-neutral-400">unknown</p>
      ) : logins.length === 0 && !def ? (
        <p className="mt-1 text-xs text-neutral-400">None</p>
      ) : (
        <ul className="mt-1 flex flex-col gap-1">
          {logins.map((login) => (
            <LoginRow key={login} machine={machine} login={login} isDefault={def === login} editable={editable} />
          ))}
          {def && !logins.includes(def) && (
            <li className="text-xs text-neutral-200">
              <span className="font-mono">{def}</span> <span className="text-neutral-400">default, no token held</span>
            </li>
          )}
        </ul>
      )}
      <SignInWithGithub machine={machine} editable={editable} here={here} />
      <AddToken machine={machine} editable={editable} logins={logins} defaultLogin={def} prefill={prefill} />
    </Sub>
  );
}

function LoginRow({ machine, login, isDefault, editable }: { machine: MachineView; login: string; isDefault: boolean; editable: boolean }) {
  const send = useSend(machine.name);
  if (isDefault && send.result?.tone === "ok") send.forget();
  return (
    <li className="text-xs text-neutral-200">
      <span className="font-mono">{login}</span>
      {isDefault && <span className="ml-2 text-neutral-400">default</span>}
      {editable && !isDefault && (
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
      <label className="text-xs text-neutral-300">
        Login
        <input
          className={field}
          autoComplete="off"
          spellCheck={false}
          value={login}
          onChange={(e) => {
            send.forget();
            setLogin(e.target.value);
          }}
        />
      </label>
      {bad && (
        <p role="alert" className="text-xs text-red-300">
          A GitHub login is {LOGIN_RULE}.
        </p>
      )}
      {heldAs !== undefined && <p className="text-xs text-amber-300">{heldAs} already has a token here; Add token replaces it.</p>}
      <label className="text-xs text-neutral-300">
        Token
        <input
          className={field}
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
  if (keys.refused) return `refused: ${keys.refused}`;
  if (keys.mode === "static") return "static key";
  return `${keys.mode === "issued" ? "issued by the gateway" : "issued or static"}, epoch ${keys.epoch ?? "unknown"}`;
}

function Keys({ machine, held, editable }: { machine: MachineView; held?: MachineHeld; editable: boolean }) {
  const gateway = held?.gateway ?? null;
  const unused = held?.session_keys?.mode === "issued";
  return (
    <Sub title="Keys">
      <p className="mt-1 text-xs text-neutral-200">Session keys: {sessionKeysText(held?.session_keys)}</p>
      <div className="mt-1 flex flex-col gap-2">
        <KeyRow machine={machine} title="Gateway key" name={gatewayKeys.key} flag={gateway?.key} editable={editable} clearable unused={unused} />
        <KeyRow machine={machine} title="Gateway management key" name={gatewayKeys.management} flag={gateway?.management} editable={editable} clearable unused={unused} />
      </div>
    </Sub>
  );
}

function HostTokens({ machine, held, capabilities, here }: { machine: MachineView; held?: MachineHeld; capabilities: Record<string, Capabilities>; here?: string }) {
  const section = machineAccess(machine, capabilities, here).kept;
  return (
    <Sub title="Integration tokens">
      <div className="mt-1 flex flex-col gap-2">
        {integrations.map((integration) => {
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
              lock={!access.editable && section.editable ? <Older machine={machine} /> : undefined}
            />
          );
        })}
      </div>
    </Sub>
  );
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
  return (
    <Sub title="Notification webhook">
      <div className="mt-1">
        <KeyRow
          machine={machine}
          title="Notification webhook"
          name="notify-webhook"
          flag={flag}
          editable={editable && takes}
          lock={editable && !takes ? why : undefined}
          stored="Stored. Only the acting coordinator posts."
        />
        <p className="mt-1 text-xs text-neutral-400">Foundry posts nothing to it yet.</p>
      </div>
    </Sub>
  );
}

function Older({ machine }: { machine: MachineView }) {
  return (
    <p className="mt-1 text-xs text-amber-200">{olderText(machine)}</p>
  );
}

function Unknown({ children }: { children: ReactNode }) {
  return <p className="mt-1 text-xs text-neutral-400">{children}</p>;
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

function KeyRow({ machine, title, name, flag, editable, lock, proper, clearable, unused, stored = "Stored." }: { machine: MachineView; title: string; name: string; flag?: boolean; editable: boolean; lock?: ReactNode; proper?: boolean; clearable?: boolean; unused?: boolean; stored?: string }) {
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
  const state = flag === undefined ? "unknown" : flag ? "Set" : "Not set";
  const lower = proper ? title : title.toLowerCase();
  const verb = flag ? "Replace" : "Set";
  return (
    <form
      role="group"
      aria-label={title}
      data-land={name}
      className="text-xs text-neutral-200"
      onSubmit={(e) => {
        e.preventDefault();
        if (!value || send.pending) return;
        const sent = value;
        void send.run(
          () => setValue(""),
          async () => {
            const { healthCheckNext } = await storeSecret(machine.id, name, sent);
            if (name === gatewayKeys.key) return SESSIONS;
            return healthCheckNext ? "The next health check uses the new key." : stored;
          },
        );
      }}
    >
      <span>{title}</span> <span className="text-neutral-400">{unused ? `${state}, not used` : state}</span>
      {editable && (
        <div className="mt-1 flex gap-2">
          <input
            ref={keyField}
            className={`w-full rounded ${fieldLook} px-2 py-1 text-sm`}
            type="password"
            autoComplete="new-password"
            aria-label={`New ${lower}`}
            value={value}
            onChange={(e) => {
              send.forget();
              setValue(e.target.value);
            }}
          />
          <button type="submit" className={button} aria-label={`${verb} ${lower}`} disabled={!value || send.pending}>
            {verb}
          </button>
          {clearable && flag && !confirming && (
            <button
              ref={clearRef}
              type="button"
              className={button}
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
      {editable && clearable && flag && confirming && (
        <div className="mt-1 flex flex-wrap items-center gap-2">
          <span id={warning} className="text-amber-200">
            {clearWarning(lower, machine.name, name)}
          </span>
          <button ref={cancelRef} type="button" className={button} aria-describedby={warning} onClick={() => setConfirming(false)}>
            Cancel
          </button>
          <button
            type="button"
            className={dangerButton}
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
    </form>
  );
}
