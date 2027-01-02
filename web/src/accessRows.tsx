import { useMutation } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { antigravityMachines } from "./accountCells";
import { another, type Accounts, type Ordered } from "./accountParts";
import { antigravityAccounts, grokAccounts, grokOn, isKey, MACHINE_LOGIN, olderForAntigravity, olderForGrok, payLabel, providerLabel, removeAccount, words, type Identity } from "./accounts";
import type { AddProvider } from "./AddAccount";
import { ANTIGRAVITY_ACCOUNTS_OPEN } from "./generated/limits";
import type { AccountRecord } from "./generated/wire";
import { lostFocus } from "./Modal";
import { PowerSwitch } from "./Switch";

export const machinesOf = (n: number) => `${n} machine${n === 1 ? "" : "s"}`;

export interface SignInLine {
  account: AccountRecord;
  machine: string;
  status: string;
  older?: string;
  refused?: string;
  signInWords: "Sign in" | "Sign in again";
  signIn: () => void;
  askRemove: (from: HTMLElement) => void;
}

interface Held {
  account: AccountRecord;
  name: string;
  older?: string;
}

function useSignInLines(provider: "grok" | "antigravity", held: Held[], { setAdding, ask, focusAdd }: Accounts): SignInLine[] {
  const leaving = useRef(new Set<string>());
  const [refused, setRefused] = useState<Record<string, string>>({});
  const remove = useMutation({
    mutationFn: (account: AccountRecord) => removeAccount(account.owner, account.id),
    onMutate: ({ id }) => {
      leaving.current.add(id);
      setRefused((known) => Object.fromEntries(Object.entries(known).filter(([key]) => key !== id)));
    },
    onError: (error, { id }) => {
      leaving.current.delete(id);
      setRefused((known) => ({ ...known, [id]: error.message }));
    },
  });
  useEffect(() => {
    const gone = [...leaving.current].filter((id) => !held.some(({ account }) => account.id === id));
    for (const id of gone) leaving.current.delete(id);
    if (gone.length > 0 && lostFocus()) focusAdd();
  });
  return held.map(({ account, name, older }) => ({
    account,
    machine: name,
    status: account.status === "ready" ? "Signed in" : words[account.status],
    older,
    refused: refused[account.id],
    signInWords: account.status === "signed_out" ? "Sign in" : "Sign in again",
    signIn: () => setAdding({ provider, selected: account.owner, email: account.email }),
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

export function useGrokLines(accounts: Accounts): SignInLine[] {
  const { state, machines, here } = accounts;
  const held = machines.flatMap(({ id, name }) => {
    const older = grokOn(state, here, id) === "older" ? olderForGrok(name) : undefined;
    return grokAccounts(state.accounts, id)
      .map((account) => ({ account, name, older }))
      .sort((a, b) => a.account.email.localeCompare(b.account.email));
  });
  return useSignInLines("grok", held, accounts);
}

export function useAntigravityAccountLines(accounts: Accounts): SignInLine[] {
  const { state, machines, here } = accounts;
  const held = antigravityMachines({ state, machines, here }).flatMap(({ machine, agent }) =>
    antigravityAccounts(state.accounts, agent === "missing" ? undefined : agent, machine.id).map((account) => ({ account, name: machine.name })),
  );
  return useSignInLines("antigravity", held, accounts);
}

export interface AntigravityLine {
  id: string;
  name: string;
  login?: string;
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
    const offered = !older && (missing ? installs && status === "online" : signedIn === false);
    return [
      {
        id,
        name,
        login: ANTIGRAVITY_ACCOUNTS_OPEN ? MACHINE_LOGIN : undefined,
        status: missing ? "Not installed" : signedIn === undefined ? "Not known yet" : signedIn ? "Signed in" : "Signed out",
        older: older ? olderForAntigravity(name) : undefined,
        signIn: offered ? () => signInToAntigravity({ id, name }) : undefined,
        settings: !offered && signedIn !== true,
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

export function AccessSwitch({ accounts: { held, reason }, line: { identity, provider, on, ordered } }: { accounts: Accounts; line: AccessLine }) {
  return (
    <span title={reason} className="flex shrink-0">
      <PowerSwitch
        size="large"
        label={`Use ${providerLabel(provider)} ${identity.email}`}
        landing={identity.identity}
        checked={on}
        disabled={reason !== undefined}
        pending={held && reason === undefined}
        onChange={(next) => ordered.act(identity, next ? "enable" : "disable")}
      />
    </span>
  );
}
