import { describe, expect, it } from "vitest";
import { cellState, firstChoice, startAccount } from "./accountMatrix";
import shared from "./first_choice_cases.json";
import type { AccountKind, AccountRecord, AccountSettings, AccountStatus, Provider } from "./generated/wire";

interface Case {
  name: string;
  provider: string;
  order: string[];
  disabled?: string[];
  removed?: string[];
  accounts: { identity: string; machine: string; status: string; kind?: string; provider?: string }[];
  chosen: string | null;
  starts: boolean;
}

const cases = shared.cases as Case[];

const recordsOf = (one: Case): AccountRecord[] =>
  one.accounts.map((account, at) => ({
    id: `record-${at}`,
    owner: account.machine,
    provider: (account.provider ?? one.provider) as Provider,
    kind: (account.kind ?? "subscription") as AccountKind,
    identity: account.identity,
    email: account.identity,
    plan: {},
    directory: "/accounts/one",
    default_login: false,
    status: account.status as AccountStatus,
  }));

const settingsOf = ({ provider, order, disabled, removed }: Case): AccountSettings => ({ providers: { [provider]: { order, disabled, removed } } });

describe("the first choice on a machine", () => {
  it.each(cases)("is the account a start there takes: $name", (one) => {
    const [records, settings, provider] = [recordsOf(one), settingsOf(one), one.provider as Provider];
    expect(startAccount(records, settings, "here", provider)?.identity ?? null).toBe(one.chosen);
    expect(firstChoice(records, settings, "here", provider)?.identity ?? null).toBe(one.starts ? one.chosen : null);
  });
});

describe("a cell", () => {
  const record = (status: AccountStatus): AccountRecord => recordsOf({ ...cases[0]!, accounts: [{ identity: "work", machine: "here", status }] })[0]!;

  it("reads a ready account by whether a start takes it", () => {
    const ready = record("ready");
    expect(cellState(ready, ready, false)).toBe("first");
    expect(cellState(ready, record("signed_out"), false)).toBe("not_in_use");
  });

  it.each(["signed_out", "at_limit", "failed", "unknown"] as const)("reads %s wherever the account stands", (status) => {
    const one = record(status);
    expect(cellState(one, one, false)).toBe(status);
    expect(cellState(one, record("ready"), false)).toBe(status);
  });

  it("offers a sign-in where the account was never added, unless the CLI cannot be there", () => {
    expect(cellState(undefined, undefined, false)).toBe("sign_in");
    expect(cellState(undefined, undefined, true)).toBe("not_installed");
    expect(cellState(record("ready"), undefined, true)).toBe("not_in_use");
  });
});
