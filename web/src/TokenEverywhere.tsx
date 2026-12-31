import { useEffect, useRef, useState } from "react";
import type { Capabilities, MachineHeld } from "./api";
import { rankedMachines, type MachineView } from "./fleet";
import { LOGIN_PATTERN, LOGIN_RULE } from "./generated/limits";
import { machineAccess } from "./machineAccess";
import { heldSpelling } from "./MachineKept";
import { failure, storeSecret } from "./machineSecrets";
import { field, primaryButton } from "./Modal";

const LOGIN = new RegExp(LOGIN_PATTERN);

type Outcome = { text: string; tone: "pending" | "ok" | "refused" | "unconfirmed" };

const STORING: Outcome = { text: "Storing…", tone: "pending" };
const STORED: Outcome = { text: "Token stored.", tone: "ok" };

const LOCKED = { offline: "offline", older: "needs a newer Foundry" } as const;

function Line({ outcome }: { outcome?: Outcome }) {
  if (!outcome) return null;
  const tone = outcome.tone === "ok" ? "text-emerald-300" : outcome.tone === "unconfirmed" ? "text-amber-300" : outcome.tone === "refused" ? "text-red-300" : "text-neutral-400";
  return (
    <p role={outcome.tone === "ok" || outcome.tone === "pending" ? "status" : "alert"} className={`mt-1 text-xs ${tone}`}>
      {outcome.text}
    </p>
  );
}

export function TokenEverywhere({ machines, held, capabilities, here, onSending }: { machines: MachineView[]; held: Record<string, MachineHeld>; capabilities: Record<string, Capabilities>; here: string | undefined; onSending?: (sending: boolean) => void }) {
  const [login, setLogin] = useState("");
  const [token, setToken] = useState("");
  const [chosen, setChosen] = useState<Record<string, boolean>>({});
  const [outcomes, setOutcomes] = useState<Record<string, Outcome>>({});
  const [sending, setSending] = useState(false);
  const value = useRef<string | null>(null);
  useEffect(
    () => () => {
      value.current = null;
    },
    [],
  );

  const name = login.trim();
  const bad = name !== "" && !LOGIN.test(name);
  const rows = rankedMachines(machines).map((machine) => {
    const kept = machineAccess(machine, capabilities, here).kept;
    const own = held[machine.id];
    const heldAs = name === "" || bad ? undefined : heldSpelling(own?.logins ?? [], own?.default ?? null, name);
    const note = !kept.editable ? LOCKED[kept.reason ?? "offline"] : heldAs !== undefined ? "already holds a token" : undefined;
    const ticked = kept.editable && (chosen[machine.id] ?? heldAs === undefined);
    return { machine, editable: kept.editable, heldAs, note, ticked };
  });
  const picked = rows.filter((row) => row.ticked);
  const ready = name !== "" && !bad && token !== "" && picked.length > 0 && !sending;

  const forget = () => {
    if (!sending) setOutcomes({});
  };

  async function send() {
    value.current = token;
    const targets = picked.map((row) => ({ id: row.machine.id, machine: row.machine.name, stored: row.heldAs ?? name }));
    setSending(true);
    onSending?.(true);
    setOutcomes({});
    for (const target of targets) {
      const secret = value.current;
      if (secret === null) return;
      setOutcomes((now) => ({ ...now, [target.id]: STORING }));
      let outcome: Outcome;
      try {
        await storeSecret(target.id, `github:${target.stored}`, secret);
        outcome = STORED;
      } catch (error) {
        outcome = failure(error, target.machine, "save");
      }
      setOutcomes((now) => ({ ...now, [target.id]: outcome }));
    }
    value.current = null;
    setToken("");
    setSending(false);
    onSending?.(false);
  }

  return (
    <form
      className="mt-3 flex flex-col gap-1"
      onSubmit={(e) => {
        e.preventDefault();
        if (ready) void send();
      }}
    >
      <label className="text-xs text-neutral-300">
        Login
        <input
          className={field}
          autoComplete="off"
          spellCheck={false}
          readOnly={sending}
          value={login}
          onChange={(e) => {
            forget();
            setLogin(e.target.value);
          }}
        />
      </label>
      {bad && (
        <p role="alert" className="text-xs text-red-300">
          A GitHub login is {LOGIN_RULE}.
        </p>
      )}
      <label className="text-xs text-neutral-300">
        Token
        <input
          className={field}
          type="password"
          autoComplete="new-password"
          readOnly={sending}
          value={token}
          onChange={(e) => {
            forget();
            setToken(e.target.value);
          }}
        />
      </label>
      <ul aria-label="Machines" className="mt-2 flex flex-col gap-1">
        {rows.map(({ machine, editable, note, ticked }) => (
          <li key={machine.id} aria-label={machine.name} className="rounded-md px-3 py-1.5 text-sm hover:bg-neutral-800/60">
            <label className="flex items-center gap-3">
              <input
                type="checkbox"
                aria-label={note ? `${machine.name} ${note}` : machine.name}
                disabled={!editable}
                checked={ticked}
                onChange={(e) => {
                  const next = e.target.checked;
                  setChosen((now) => ({ ...now, [machine.id]: next }));
                }}
              />
              <span className="min-w-0 truncate font-medium text-neutral-100">{machine.name}</span>
              {note && <span className={`text-xs ${editable ? "text-amber-300" : "text-neutral-500"}`}>{note}</span>}
            </label>
            <Line outcome={outcomes[machine.id]} />
          </li>
        ))}
      </ul>
      <div className="mt-2">
        <button type="submit" className={primaryButton} disabled={!ready}>
          Add token on {picked.length} {picked.length === 1 ? "machine" : "machines"}
        </button>
      </div>
    </form>
  );
}
