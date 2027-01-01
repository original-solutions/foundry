import { useMutation } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { antigravityMachines } from "./accountCells";
import { focusRing } from "./AccountDialog";
import { another, type Accounts, type Ordered } from "./accountParts";
import { grokAccounts, grokOn, isKey, olderForAntigravity, olderForGrok, payLabel, providerLabel, removeAccount, words, type Identity } from "./accounts";
import type { AddProvider } from "./AddAccount";
import type { AccountRecord } from "./generated/wire";
import { lostFocus } from "./Modal";

export const machinesOf = (n: number) => `${n} machine${n === 1 ? "" : "s"}`;

export interface GrokLine {
  account: AccountRecord;
  machine: string;
  status: string;
  older?: string;
  refused?: string;
  signInWords: "Sign in" | "Sign in again";
  signIn: () => void;
  askRemove: (from: HTMLElement) => void;
}

export function useGrokLines({ state, machines, here, setAdding, ask, focusAdd }: Accounts): GrokLine[] {
  const leaving = useRef(new Set<string>());
  const [refused, setRefused] = useState<Record<string, string>>({});
  const remove = useMutation({
    mutationFn: (account: AccountRecord) => removeAccount(account.owner, account.id),
    onMutate: ({ id }) => {
      leaving.current.add(id);
      setRefused((known) => Object.fromEntries(Object.entries(known).filter(([held]) => held !== id)));
    },
    onError: (error, { id }) => {
      leaving.current.delete(id);
      setRefused((known) => ({ ...known, [id]: error.message }));
    },
  });
  const rows = machines
    .flatMap(({ id, name }) => grokAccounts(state.accounts, id).map((account) => ({ account, name })))
    .sort((a, b) => a.account.email.localeCompare(b.account.email) || a.name.localeCompare(b.name));
  useEffect(() => {
    const gone = [...leaving.current].filter((id) => !rows.some(({ account }) => account.id === id));
    for (const id of gone) leaving.current.delete(id);
    if (gone.length > 0 && lostFocus()) focusAdd();
  });
  return rows.map(({ account, name }) => ({
    account,
    machine: name,
    status: account.status === "ready" ? "Signed in" : words[account.status],
    older: grokOn(state, here, account.owner) === "older" ? olderForGrok(name) : undefined,
    refused: refused[account.id],
    signInWords: account.status === "signed_out" ? "Sign in" : "Sign in again",
    signIn: () => setAdding({ provider: "grok", selected: account.owner, email: account.email }),
    askRemove: (from) =>
      ask({
        email: account.email,
        consequence: `Its folder on ${name} stays, with its sign-in and conversations. Running sessions are not touched.`,
        confirm: () => !leaving.current.has(account.id) && remove.mutate(account),
        from,
        unlocked: true,
      }),
  }));
}

export interface AntigravityLine {
  id: string;
  name: string;
  status: string;
  older?: string;
  signIn?: () => void;
  settings: boolean;
}

export function antigravityLines({ state, machines, here, signInToAntigravity }: Accounts): AntigravityLine[] {
  return antigravityMachines({ state, machines, here }).flatMap(({ machine: { id, name, status }, agent, installs, older }) => {
    if (agent === undefined) return [];
    const missing = agent === "missing";
    const signedIn = missing ? undefined : agent.signed_in;
    const offered = missing ? installs && status === "online" : signedIn === false;
    return [
      {
        id,
        name,
        status: missing ? "Not installed" : signedIn === undefined ? "Not known yet" : signedIn ? "Signed in" : "Signed out",
        older: older ? olderForAntigravity(name) : undefined,
        signIn: offered && !older ? () => signInToAntigravity({ id, name }) : undefined,
        settings: missing && !offered && !older,
      },
    ];
  });
}

export interface AccessLine {
  identity: Identity;
  provider: AddProvider;
  position: number;
  on: boolean;
  ordered: Ordered;
  detail: string[];
  elsewhere?: () => void;
}

export function accessLines(accounts: Accounts): AccessLine[] {
  return (["claude", "codex"] as const).flatMap((provider) => {
    const ordered = accounts.provider(provider);
    return [...ordered.enabled, ...ordered.disabled].map((identity, at) => {
      const on = at < ordered.enabled.length;
      const more = on ? another(identity, provider, accounts.fleet) : undefined;
      const kind = identity.kind === "subscription" ? "Sign-in" : (payLabel(identity.kind) ?? "Sign-in");
      const plan = isKey(identity.kind) ? undefined : identity.plan;
      return { identity, provider, position: at + 1, on, ordered, detail: [kind, ...(plan ? [plan] : []), machinesOf(identity.signins.length)], elsewhere: more && (() => accounts.setAdding(more.open)) };
    });
  });
}

export function AccessSwitch({ accounts, line: { identity, provider, on, ordered } }: { accounts: Accounts; line: AccessLine }) {
  const id = useId();
  const pending = accounts.held && accounts.reason === undefined;
  const hold = (e: MouseEvent | KeyboardEvent) => {
    if (pending) e.preventDefault();
  };
  return (
    <label htmlFor={id} title={accounts.reason} className={`flex h-[26px] w-20 shrink-0 items-center justify-between ${accounts.reason ? "opacity-50" : ""}`}>
      <span aria-hidden="true" className={`text-[14px] font-semibold ${on ? "text-(--set-ok-text)" : "text-(--set-muted)"}`}>
        {on ? "On" : "Off"}
      </span>
      <span className="relative flex h-[26px] w-[46px]">
        <input
          id={id}
          type="checkbox"
          role="switch"
          aria-label={`Use ${providerLabel(provider)} ${identity.email}`}
          data-landing={identity.identity}
          checked={on}
          disabled={accounts.reason !== undefined}
          aria-disabled={pending || undefined}
          onClick={hold}
          onChange={() => accounts.reason === undefined && ordered.act(identity, on ? "disable" : "enable")}
          className={`size-full cursor-pointer appearance-none rounded-[13px] outline-1 outline-offset-[-1px] outline-solid disabled:cursor-default ${focusRing} ${on ? "bg-(--set-ok)/20 outline-(--set-ok)/60" : "bg-(--set-raised) outline-(--set-border)"}`}
        />
        <span aria-hidden="true" className={`pointer-events-none absolute top-[3px] size-5 rounded-[10px] ${on ? "left-[23px] bg-(--set-ok)" : "left-[3px] bg-(--set-dim)"}`} />
      </span>
    </label>
  );
}
