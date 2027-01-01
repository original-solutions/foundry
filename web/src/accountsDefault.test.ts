import { describe, expect, it } from "vitest";
import { agentsOn, defaultAccount, defaultProvider, defaultGrokAccount, noClaudeAccount, type AgentFleet, type SessionProvider } from "./accounts";
import { ANTIGRAVITY_SINCE, GROK_SINCE } from "./generated/limits";
import type { AccountRecord, AccountSettings, AccountStatus, AgentHeld, GatewayUrlSource } from "./generated/wire";

const codex: AgentHeld = { provider: "codex", models: [{ model: "gpt-5-codex", efforts: ["low"] }] };
const antigravity: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-high" }], signed_in: true };
const grok: AgentHeld = { provider: "grok", version: "1.0.116" };
const account = (provider: "codex" | "grok", status: AccountStatus = "ready", over: Partial<AccountRecord> = {}): AccountRecord => ({ id: `${provider}-1`, owner: "m1", provider, identity: `${provider}/work`, email: "work", directory: "/h/work", status, ...over });
const loggedOut = { kind: "claude_logged_out", machine: "m1", no_account: true };

interface Given {
  agents?: AgentHeld[];
  accounts?: AccountRecord[];
  settings?: AccountSettings;
  gateway?: GatewayUrlSource;
  attention?: { kind: string; machine: string | null; no_account?: boolean }[] | null;
  machine?: string | null;
}

function startsOn({ agents = [], accounts = [], settings, gateway, attention = [loggedOut], machine = "m1" }: Given): SessionProvider {
  const on = agentsOn({ synced: true, held: { m1: { agents } }, protocol: Math.max(GROK_SINCE, ANTIGRAVITY_SINCE) } as unknown as AgentFleet, "m1", machine ?? undefined, "studio");
  return defaultProvider({ on, machine: machine ?? undefined, name: "studio", accounts, settings, gateway, attention: attention ?? undefined });
}

describe("the agent a new task or session starts on", () => {
  const everyAccount = [account("codex"), account("grok")];

  it.each<[string, Given, SessionProvider]>([
    ["Codex before the others", { agents: [grok, antigravity, codex], accounts: everyAccount }, "codex"],
    ["Antigravity before Grok", { agents: [grok, antigravity, codex], accounts: [account("grok")] }, "antigravity"],
    ["Grok when it alone can start", { agents: [codex, { ...antigravity, signed_in: false }, grok], accounts: [account("grok")] }, "grok"],
  ])("is %s, with no Claude account on the machine", (_, given, wanted) => {
    expect(startsOn(given)).toBe(wanted);
  });

  it.each<[string, Given]>([
    ["nobody is signed out of Claude", { attention: [] }],
    ["the items are not read yet", { attention: null }],
    ["the machine has another Claude account", { attention: [{ ...loggedOut, no_account: undefined }] }],
    ["another machine has no Claude account", { attention: [{ ...loggedOut, machine: "m2" }] }],
    ["the machine uses a stored gateway", { gateway: "stored" }],
    ["the machine uses its install's gateway", { gateway: "install" }],
    ["no machine is chosen", { machine: null }],
  ])("is Claude when %s, though every other agent can start", (_, given) => {
    const all = { agents: [codex, antigravity, grok], accounts: everyAccount };
    expect(startsOn({ ...all, ...given })).toBe("claude");
  });

  it("looks past a gateway record that has no address", () => {
    expect(startsOn({ agents: [codex], accounts: [account("codex")], gateway: "none" })).toBe("codex");
  });

  it.each<[string, Given]>([
    ["nothing is installed", { accounts: everyAccount }],
    ["the installed agents have no account", { agents: [codex, grok] }],
    ["Antigravity is signed out", { agents: [{ ...antigravity, signed_in: false }] }],
    ["Antigravity is too old", { agents: [{ ...antigravity, version: "0.0.1" }] }],
    ["Grok is too old", { agents: [{ ...grok, version: "0.0.1" }], accounts: [account("grok")] }],
    ["Codex reports no model to start", { agents: [{ provider: "codex" }], accounts: [account("codex")] }],
    ["Antigravity reports no model to start", { agents: [{ ...antigravity, models: [] }] }],
  ])("stays Claude when %s", (_, given) => {
    expect(startsOn(given)).toBe("claude");
  });

  it.each(["codex", "grok"] as const)("needs a %s account on that machine that is not Disabled, Signed out or Failed", (provider) => {
    const agents = [provider === "codex" ? codex : grok];
    const identity = `${provider}/work`;
    const on = (accounts: AccountRecord[], settings?: AccountSettings) => startsOn({ agents, accounts, settings });
    expect(on([account(provider)])).toBe(provider);
    expect(on([account(provider, "at_limit")])).toBe(provider);
    expect(on([account(provider, "unknown")])).toBe(provider);
    expect(on([account(provider, "signed_out")])).toBe("claude");
    expect(on([account(provider, "failed")])).toBe("claude");
    expect(on([account(provider, "ready", { owner: "m2" })])).toBe("claude");
    expect(on([account(provider, "ready", { removed: true })])).toBe("claude");
    expect(on([account(provider)], { providers: { [provider]: { disabled: [identity] } } })).toBe("claude");
    expect(on([account(provider, "failed"), account(provider, "ready", { id: "2", identity: `${provider}/z`, email: "z" })])).toBe(provider);
  });
});

describe("the Grok account a start is on until one is picked", () => {
  const second = account("grok", "ready", { id: "2", identity: "grok/z", email: "z" });

  it("is the first by label that can start", () => {
    expect(defaultGrokAccount(grok, "m1", "studio", [second, account("grok")], undefined)?.email).toBe("work");
    expect(defaultGrokAccount(grok, "m1", "studio", [second, account("grok", "failed")], undefined)?.email).toBe("z");
    expect(defaultGrokAccount(grok, "m1", "studio", [second, account("grok")], { providers: { grok: { disabled: ["grok/work"] } } })?.email).toBe("z");
  });

  it("is the first by label when none can start, and none without an account", () => {
    expect(defaultGrokAccount(grok, "m1", "studio", [{ ...second, status: "failed" }, account("grok", "failed")], undefined)?.email).toBe("work");
    expect(defaultGrokAccount(grok, "m1", "studio", [], undefined)).toBeUndefined();
  });
});

describe("the account a start names until one is picked", () => {
  const on = agentsOn({ synced: true, held: { m1: { agents: [codex, grok] } }, protocol: Math.max(GROK_SINCE, ANTIGRAVITY_SINCE) } as unknown as AgentFleet, "m1", "m1", "studio");
  const first = (provider: "codex" | "grok") => account(provider, "failed", { id: "0", identity: `${provider}/a`, email: "a" });
  const accounts = [first("codex"), account("codex"), first("grok"), account("grok")];
  const named = (provider: SessionProvider, unpicked: SessionProvider, settings?: AccountSettings) => defaultAccount(provider, unpicked, { on, machine: "m1", name: "studio", accounts, settings, gateway: undefined, attention: undefined })?.identity;

  it("is the first that can start where the rule does not start on Claude", () => {
    expect(named("codex", "codex")).toBe("codex/work");
    expect(named("grok", "codex")).toBe("grok/work");
    expect(named("codex", "antigravity", { providers: { codex: { disabled: ["codex/work"] } } })).toBeUndefined();
  });

  it("is no Codex account and the first Grok one where the rule starts on Claude", () => {
    expect(named("codex", "claude")).toBeUndefined();
    expect(named("grok", "claude")).toBe("grok/a");
  });

  it("is none for Claude and Antigravity", () => {
    expect(named("claude", "codex")).toBeUndefined();
    expect(named("antigravity", "codex")).toBeUndefined();
  });
});

describe("whether a machine has no Claude account", () => {
  it("is read from that machine's logged-out item", () => {
    expect(noClaudeAccount([loggedOut], "m1")).toBe(true);
    expect(noClaudeAccount([loggedOut], "m2")).toBe(false);
    expect(noClaudeAccount([{ ...loggedOut, kind: "other" }], "m1")).toBe(false);
    expect(noClaudeAccount(undefined, "m1")).toBe(false);
  });
});
