import { useId, useState, type ReactNode } from "react";
import { ApiError, type Capabilities, type MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { hostTokenAccess, machineAccess } from "./machineAccess";
import { integrations } from "./integrations";
import { setDefaultLogin, storeSecret, Unconfirmed } from "./machineSecrets";
import { button, field, fieldLook, primaryButton } from "./Modal";

const SESSIONS = "Sessions started from now on use the new key. Running sessions keep the old one until they end. Revoke the old key at the gateway.";

type Result = { text: string; tone: "ok" | "refused" | "unconfirmed" } | null;

/** What became of a send, in words that never hold the value sent. */
function failure(error: unknown, name: string): Result {
  if (error instanceof Unconfirmed) return { text: `Save could not be confirmed. Check ${name}'s page once it reports again.`, tone: "unconfirmed" };
  if (error instanceof ApiError) return { text: error.message, tone: "refused" };
  return { text: "The change was not saved.", tone: "refused" };
}

/** A send's pending flag and result line. `run` clears the form's fields before it sends. */
function useSend(name: string) {
  const [pending, setPending] = useState(false);
  const [result, setResult] = useState<Result>(null);
  async function run(clear: () => void, call: () => Promise<string>) {
    setPending(true);
    setResult(null);
    clear();
    try {
      setResult({ text: await call(), tone: "ok" });
    } catch (error) {
      setResult(failure(error, name));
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

/**
 * "Kept on this machine" on a machine's page: the GitHub logins it holds, with the default marked,
 * whether each gateway key is set, and whether each integration's token (the Vims token) is set. While the machine can take a change, a token can be added,
 * a login made the default and either key set or replaced; otherwise the values show as last
 * reported under one banner that says why. A typed value is cleared when it is sent, whatever the
 * answer, and is kept in no query cache, log or storage.
 */
export function MachineKept(props: { machine: MachineView; held?: MachineHeld; capabilities: Record<string, Capabilities>; here?: string }) {
  const { machine, held, capabilities, here } = props;
  const id = useId();
  const access = machineAccess(machine, capabilities, here).kept;
  return (
    <section aria-labelledby={id}>
      <h3 id={id} className="text-sm font-semibold text-neutral-100">
        Kept on this machine
      </h3>
      {!access.editable && <Banner machine={machine} reason={access.reason} />}
      <Logins machine={machine} held={held} editable={access.editable} />
      <Keys machine={machine} held={held} editable={access.editable} />
      <HostTokens machine={machine} held={held} capabilities={capabilities} here={here} />
    </section>
  );
}

/** Why a section or row is locked on a machine whose link speaks an older protocol, with the update hint when one is ready. */
const olderText = (machine: MachineView) => `Changing this from here needs a newer Foundry on ${machine.name}.${machine.sample?.update_ready ? " Install the update above." : ""}`;

function Banner({ machine, reason }: { machine: MachineView; reason?: "offline" | "older" }) {
  const lead = reason === "older" ? olderText(machine) : `${machine.name} is offline. Its tokens and keys can be changed when it is back.`;
  return (
    <p role="status" className="mt-2 rounded border border-amber-400/40 bg-amber-400/10 px-2 py-1 text-xs text-amber-200">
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

function Logins({ machine, held, editable }: { machine: MachineView; held?: MachineHeld; editable: boolean }) {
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
      <AddToken machine={machine} editable={editable} />
    </Sub>
  );
}

function LoginRow({ machine, login, isDefault, editable }: { machine: MachineView; login: string; isDefault: boolean; editable: boolean }) {
  const send = useSend(machine.name);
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

/**
 * Always mounted, so its result line outlives the section locking while a send is out. Typed values
 * do not outlive a lock: they are cleared when the section locks.
 */
function AddToken({ machine, editable }: { machine: MachineView; editable: boolean }) {
  const [login, setLogin] = useState("");
  const [token, setToken] = useState("");
  const send = useSend(machine.name);
  if (!editable && (login || token)) {
    setLogin("");
    setToken("");
  }
  const names = login.trim();
  const line = <Line result={send.result} />;
  if (!editable) return line;
  return (
    <form
      className="mt-2 flex flex-col gap-1"
      onSubmit={(e) => {
        e.preventDefault();
        if (!names || !token || send.pending) return;
        const value = token;
        void send.run(
          () => {
            setLogin("");
            setToken("");
          },
          async () => {
            await storeSecret(machine.id, `github:${names}`, value);
            return `Token stored for ${names}.`;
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
        <button type="submit" className={primaryButton} disabled={!names || !token || send.pending}>
          Add token
        </button>
      </div>
      {line}
    </form>
  );
}

function Keys({ machine, held, editable }: { machine: MachineView; held?: MachineHeld; editable: boolean }) {
  const gateway = held?.gateway ?? null;
  return (
    <Sub title="Keys">
      <div className="mt-1 flex flex-col gap-2">
        <KeyRow machine={machine} title="Gateway key" name="gateway" flag={gateway?.key} editable={editable} />
        <KeyRow machine={machine} title="Gateway management key" name="gateway-management" flag={gateway?.management} editable={editable} />
      </div>
    </Sub>
  );
}

/**
 * One token row for each integration, as `integrations` lists them. A row is locked wherever the
 * section is, and also on a machine whose link lacks the integration's capability, or
 * whose held record does not report the integration's token flag (a peer with the
 * capability but not the integration's name, which refuses the token), with the same reason; the
 * rest of the section does not follow it.
 */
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
              // The section's banner already says why when it is the section that is locked.
              lock={!access.editable && section.editable ? <Older machine={machine} /> : undefined}
            />
          );
        })}
      </div>
    </Sub>
  );
}

function Older({ machine }: { machine: MachineView }) {
  return (
    <p className="mt-1 text-xs text-amber-200">{olderText(machine)}</p>
  );
}

function KeyRow({ machine, title, name, flag, editable, lock, proper }: { machine: MachineView; title: string; name: string; flag?: boolean; editable: boolean; lock?: ReactNode; proper?: boolean }) {
  const [value, setValue] = useState("");
  const send = useSend(machine.name);
  if (!editable && value) setValue("");
  const state = flag === undefined ? "unknown" : flag ? "Set" : "Not set";
  // A name with a proper noun in it keeps its capital.
  const lower = proper ? title : title.toLowerCase();
  const verb = flag ? "Replace" : "Set";
  return (
    <form
      role="group"
      aria-label={title}
      className="text-xs text-neutral-200"
      onSubmit={(e) => {
        e.preventDefault();
        if (!value || send.pending) return;
        const sent = value;
        void send.run(
          () => setValue(""),
          async () => {
            const { healthCheckNext } = await storeSecret(machine.id, name, sent);
            if (name === "gateway") return SESSIONS;
            return healthCheckNext ? "The next health check uses the new key." : "Stored.";
          },
        );
      }}
    >
      <span>{title}</span> <span className="text-neutral-400">{state}</span>
      {editable && (
        <div className="mt-1 flex gap-2">
          <input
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
        </div>
      )}
      {lock}
      <Line result={send.result} />
    </form>
  );
}
