import type { MachineHeld } from "./api";
import { LOGIN_PATTERN, LOGIN_RULE, SERVICE_ACCOUNT_PATTERN, SERVICE_ACCOUNT_RULE, SERVICE_HOST_PATTERN, SERVICE_HOST_RULE } from "./generated/limits";
import { afterReport, begin, forget, settle, type Account, type Answer, type Held, type Login, type Target, type Transfers } from "./githubAccounts";
import type { failure } from "./machineSecrets";
import { loginKey } from "./projectApi";

export interface Service {
  id: string;
  label: string;
  list: string;
  prefix: string;
  projects: boolean;
  intro: string;
  account: string;
  token: string;
  rule: string;
  action: string;
  adding: string;
  fresh: string;
  accepts: (name: string) => boolean;
  send: (typed: string) => string;
}

const matches = (pattern: string) => {
  const exact = new RegExp(pattern);
  return (name: string) => exact.test(name);
};
const SELECT = "Select an account to see which machines have its token.";

export const GITHUB: Service = {
  id: "github",
  label: "GitHub",
  list: "GitHub accounts",
  prefix: "github:",
  projects: true,
  intro: "Choose a service and account, then select the machines that can use its token.",
  account: "GitHub login",
  token: "Personal access token",
  rule: `A GitHub login is ${LOGIN_RULE}.`,
  action: "Add account",
  adding: "Add GitHub account",
  fresh: "New account",
  accepts: matches(LOGIN_PATTERN),
  send: (typed) => typed.trim(),
};

const elsewhere = { projects: false, send: loginKey };

const GITLAB: Service = {
  ...elsewhere,
  id: "gitlab",
  label: "GitLab",
  list: "GitLab accounts",
  prefix: "gitlab:",
  intro: SELECT,
  account: "GitLab login",
  token: "Personal access token",
  rule: `A GitLab login is ${SERVICE_ACCOUNT_RULE}.`,
  action: "Add account",
  adding: "Add GitLab account",
  fresh: "New account",
  accepts: matches(SERVICE_ACCOUNT_PATTERN),
};

const BITBUCKET: Service = {
  ...elsewhere,
  id: "bitbucket",
  label: "Bitbucket",
  list: "Bitbucket accounts",
  prefix: "bitbucket:",
  intro: SELECT,
  account: "Bitbucket account",
  token: "API token",
  rule: `A Bitbucket account is ${SERVICE_ACCOUNT_RULE}.`,
  action: "Add account",
  adding: "Add Bitbucket account",
  fresh: "New account",
  accepts: matches(SERVICE_ACCOUNT_PATTERN),
};

const OTHER_SERVICES: Service = {
  ...elsewhere,
  id: "other",
  label: "Other services",
  list: "Other services",
  prefix: "service:",
  intro: "Store a token for a service by hostname.",
  account: "Service hostname",
  token: "Access token",
  rule: `A service hostname is ${SERVICE_HOST_RULE}.`,
  action: "Add service",
  adding: "Add service",
  fresh: "New service",
  accepts: matches(SERVICE_HOST_PATTERN),
};

export const SERVICES = [GITHUB, GITLAB, BITBUCKET, OTHER_SERVICES] as const;

export type Removal = { kind: "removing" } | { kind: "removed" } | { kind: "refused" | "unconfirmed"; text: string };
type Removals = ReadonlyMap<string, Removal>;

export interface Book {
  held: Held;
  transfers: Transfers;
  added: ReadonlyMap<string, string>;
  removals: Removals;
  selected?: string;
  kept?: string;
}

export const newBook = (held: Held): Book => ({ held, transfers: new Map(), added: new Map(), removals: new Map() });

const at = (id: string, key: string) => `${id} ${key}`;
export const removalOf = (book: Book, id: string, key: string) => book.removals.get(at(id, key));
export const removingAny = (book: Book, key: string, targets: Target[]) => targets.some((target) => removalOf(book, target.id, key)?.kind === "removing");

const keysOf = (service: Service, held: MachineHeld | undefined) => (held?.service_tokens ?? []).filter((name) => name.startsWith(service.prefix)).map((name) => name.slice(service.prefix.length));

function without(removals: Removals, key: string): Removals {
  const rest = new Map(removals);
  rest.delete(key);
  return rest;
}

export function viewOf(service: Service, { held, removals }: Pick<Book, "held" | "removals">): Held {
  if (service.projects) return held;
  return Object.fromEntries(Object.entries(held).map(([id, machine]) => [id, { ...machine, default: null, logins: keysOf(service, machine).filter((key) => removals.get(at(id, key))?.kind !== "removed") }]));
}

export function lockedFor(service: Service, targets: Target[], held: Held): Target[] {
  if (service.projects) return targets;
  return targets.map((target) => (target.lock || held[target.id]?.service_tokens ? target : { ...target, lock: "Update needed" }));
}

export function addedTo(service: Service, { added, transfers }: Book): ReadonlyMap<string, string> {
  if (service.projects) return added;
  const unreported = [...transfers].filter(([, transfer]) => Object.values(transfer.outcomes).some((outcome) => outcome.kind === "saved" || outcome.kind === "storing"));
  return new Map([...added, ...unreported.map(([key, transfer]) => [key, transfer.login] as const)]);
}

export function onReport(service: Service, book: Book, held: Held): Book {
  if (service.projects) return { ...book, held, transfers: afterReport(book.transfers, book.held, held) };
  const reported = new Map(Object.entries(held).map(([id, machine]) => [id, keysOf(service, machine)]));
  const listed = new Set([...reported.values()].flat());
  const names = new Set([...reported].flatMap(([id, keys]) => keys.map((key) => at(id, key))));
  const next = {
    ...book,
    held,
    added: new Map([...book.added].filter(([key]) => !listed.has(key))),
    removals: new Map([...book.removals].filter(([name, removal]) => removal.kind === "removing" || names.has(name))),
  };
  return { ...next, transfers: afterReport(book.transfers, viewOf(service, book), viewOf(service, next)) };
}

export function onStart(book: Book, account: Login, fresh: boolean, run: string[], skipped: boolean): Book {
  const key = loginKey(account.login);
  return {
    ...book,
    selected: key,
    added: fresh ? new Map(book.added).set(key, account.login) : book.added,
    removals: new Map([...book.removals].filter(([name, removal]) => !("text" in removal) || !run.some((id) => at(id, key) === name))),
    transfers: begin(book.transfers, account, run, skipped),
  };
}

export function onAnswer(book: Book, key: string, id: string, answer: Answer): Book {
  const maybeHeld = answer.unsaved.length === 0 || answer.unsaved.some((one) => one.kind === "unconfirmed");
  return { ...book, transfers: settle(book.transfers, key, id, answer), removals: maybeHeld ? without(book.removals, at(id, key)) : book.removals };
}

export const onRemoving = (book: Book, key: string, id: string): Book => ({ ...book, kept: key, removals: new Map(book.removals).set(at(id, key), { kind: "removing" }) });

export const keptIn = ({ kept }: Book): Account | undefined => (kept === undefined ? undefined : { key: kept, login: kept, isDefault: false });

export function onRemoved(service: Service, book: Book, key: string, id: string, failed?: ReturnType<typeof failure>): Book {
  const reported = keysOf(service, book.held[id]).includes(key);
  const removals = reported ? new Map(book.removals).set(at(id, key), failed === undefined ? { kind: "removed" } : { kind: failed.tone, text: failed.text }) : without(book.removals, at(id, key));
  return { ...book, removals, transfers: failed === undefined ? forget(book.transfers, key, id) : book.transfers };
}
