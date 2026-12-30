import { describe, expect, it } from "vitest";
import { emptyState, fleet, type FleetState } from "./fleet";
import type { AccountRecord } from "./generated/wire";
import { machineProviders, newestSample, ordinal, standing } from "./machineFacts";
import { ME, OTHER, sample, settings } from "./test-fixtures";

const account = (extra: Partial<AccountRecord>): AccountRecord => ({ id: "a1", owner: ME, provider: "claude", identity: "org/ann@acme.dev", email: "ann@acme.dev", directory: "/h/a1", status: "ready", ...extra });
const state = (accounts: AccountRecord[]): FleetState => ({ ...emptyState, synced: true, settings: settings(), accounts });
const row = (accounts: AccountRecord[], provider: string) => machineProviders(state(accounts), ME, ME).find((p) => p.provider === provider)!;

describe("newestSample", () => {
  it("reads the machine's own record with the highest version", () => {
    const records = [sample(ME, 3, { sessions: 3 }), sample(ME, 2, { sessions: 9 }), sample(OTHER, 8, { sessions: 8 })];
    expect(newestSample(records, ME)?.sessions).toBe(3);
    expect(newestSample(records, "machine-9")).toBeUndefined();
  });
});

describe("standing", () => {
  const machine = fleet([], settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] }), {}, [ME])[0];

  it("says offline before paused, and paused beside the coordinator mark", () => {
    expect(standing({ ...machine, acting: false }).word).toBe("Online");
    expect(standing({ ...machine, acting: true }).word).toBe("Coordinator");
    expect(standing({ ...machine, acting: false, paused: true }).word).toBe("Paused");
    expect(standing({ ...machine, acting: true, paused: true }).word).toBe("Coordinator, paused");
    expect(standing({ ...machine, status: "offline", paused: true }).word).toBe("Offline");
  });
});

describe("ordinal", () => {
  it.each([[1, "1st"], [2, "2nd"], [3, "3rd"], [4, "4th"], [11, "11th"], [12, "12th"], [13, "13th"], [21, "21st"]])("reads %i as %s", (n, said) => {
    expect(ordinal(n)).toBe(said);
  });
});

describe("machineProviders", () => {
  it("counts a provider as signed in while one of its accounts works, at its limit or not", () => {
    expect(row([account({}), account({ id: "a2", identity: "org/bo@acme.dev", email: "bo@acme.dev", status: "signed_out" })], "claude")).toMatchObject({ signedIn: true, word: "Signed in", again: [{ identity: "org/bo@acme.dev", email: "bo@acme.dev" }] });
    expect(row([account({ status: "at_limit" })], "claude")).toMatchObject({ signedIn: true, word: "At limit", again: [] });
    expect(row([account({ status: "signed_out" })], "claude")).toMatchObject({ signedIn: false, word: "Signed out" });
  });

  it("reads another machine's accounts as none here", () => {
    expect(row([account({ owner: OTHER })], "claude")).toMatchObject({ signedIn: false, word: "No account", account: "" });
  });
});
