import { describe, expect, it } from "vitest";
import { emptyState, fleet, type FleetState } from "./fleet";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { machineProviders, ordinal, standing } from "./machineFacts";
import { AGENT_PROVIDERS_SINCE, INSTALL_CLI_SINCE, INSTALL_GROK_SINCE } from "./generated/limits";
import { ME, OTHER, settings } from "./test-fixtures";

const account = (extra: Partial<AccountRecord>): AccountRecord => ({ id: "a1", owner: ME, provider: "claude", identity: "org/ann@acme.dev", email: "ann@acme.dev", directory: "/h/a1", status: "ready", ...extra });
const state = (accounts: AccountRecord[]): FleetState => ({ ...emptyState, synced: true, settings: settings(), accounts });
const row = (accounts: AccountRecord[], provider: string) => machineProviders(state(accounts), ME, ME).find((p) => p.provider === provider)!;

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

  it.each(["claude", "codex"] as const)("offers no sign-in again for a failed or signed-out %s key account", (provider) => {
    const keys = (["api_key", "endpoint"] as const).flatMap((kind) => (["failed", "signed_out"] as const).map((status) => account({ id: `${kind}-${status}`, provider, kind, identity: `key/${kind}-${status}`, email: "Factory key", status })));
    expect(row(keys, provider)).toMatchObject({ signedIn: false, word: "Failed", again: [] });
    const login = account({ id: "a9", provider, identity: "org/bo@acme.dev", email: "bo@acme.dev", status: "failed" });
    expect(row([...keys, login], provider).again).toEqual([{ identity: "org/bo@acme.dev", email: "bo@acme.dev" }]);
  });

  describe("on a machine that reports its agents", () => {
    const speaking = (protocol: number, agents: AgentHeld[], accounts: AccountRecord[] = []): FleetState => ({
      ...state(accounts),
      protocol,
      held: { [ME]: { logins: [], skill: true, default: null, gateway: null, vims: null, agents } },
    });
    const on = (given: FleetState, provider: string) => machineProviders(given, ME, ME).find((p) => p.provider === provider)!;

    it.each([
      ["codex", INSTALL_CLI_SINCE],
      ["antigravity", INSTALL_CLI_SINCE],
      ["grok", INSTALL_GROK_SINCE],
    ])("reads a missing %s as not installed, and as older until its Foundry can install it", (provider, since) => {
      expect(on(speaking(since, []), provider)).toMatchObject({ word: "Not installed", missing: true, older: false, signedIn: false });
      expect(on(speaking(since - 1, []), provider)).toMatchObject({ word: "Not installed", missing: true, older: true });
    });

    it("reads Grok as older, not missing, on a Foundry that does not know it", () => {
      expect(on(speaking(AGENT_PROVIDERS_SINCE, []), "grok")).toMatchObject({ missing: false, older: true });
    });

    it("reads each signed-in agent as signed in", () => {
      const agents: AgentHeld[] = [{ provider: "codex" }, { provider: "antigravity", signed_in: true }, { provider: "grok" }];
      const accounts = [account({ id: "c", provider: "codex" }), account({ id: "g", provider: "grok", identity: "grok/ann" })];
      const given = speaking(INSTALL_GROK_SINCE, agents, accounts);
      for (const provider of ["codex", "antigravity", "grok"]) expect(on(given, provider)).toMatchObject({ word: "Signed in", signedIn: true, missing: false, older: false });
      expect(on(speaking(INSTALL_GROK_SINCE, [{ provider: "antigravity", signed_in: false }]), "antigravity")).toMatchObject({ word: "Signed out", signedIn: false });
    });
  });

  it("reads another machine's accounts as none here", () => {
    expect(row([account({ owner: OTHER })], "claude")).toMatchObject({ signedIn: false, word: "No account", account: "" });
  });
});
