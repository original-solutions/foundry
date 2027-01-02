import { describe, expect, it } from "vitest";
import type { SessionProvider } from "./accounts";
import { emptyState, type FleetState, type MachineView } from "./fleet";
import { CLAUDE_OLDEST_VERSION, CODEX_PLANS_SINCE } from "./generated/limits";
import { runsOn } from "./runsOn";
import { settings } from "./test-fixtures";

const machine = (name: string, listed = true) => ({ id: `id-${name}`, name, listed, status: "online", workspaces: [] }) as unknown as MachineView;
const signin = (provider: SessionProvider, name: string) => ({ id: `${name}-${provider}`, owner: `id-${name}`, provider, identity: "work", email: "Work", directory: "/d", status: "ready", kind: "api_key" });
const seat = (provider: SessionProvider, can: object = { can: true }) => ({ sandbox: true, agents: [{ provider, seat: can }] });
const fleet = (held: Record<string, object>, signins: object[] = []) =>
  ({ ...emptyState, settings: settings({}), held: Object.fromEntries(Object.entries(held).map(([name, facts]) => [`id-${name}`, facts])), accounts: signins }) as unknown as FleetState;
const listing = (state: FleetState, provider: SessionProvider, accounts: object): FleetState => ({ ...state, settings: { ...state.settings, accounts: { providers: { [provider]: accounts } } } });
const ant = [machine("ant")];

describe("the machines an agent runs on", () => {
  it("names a machine with the agent and a sign-in, and not one without a sandbox", () => {
    const signins = [signin("codex", "ant")];
    expect(runsOn("codex", fleet({ ant: seat("codex") }, signins), ant)).toBe("Runs on ant.");
    expect(runsOn("codex", fleet({ ant: { ...seat("codex"), sandbox: false } }, signins), ant)).toBe("No machine can run Codex now.");
  });

  it("names only the machine the account is signed in on", () => {
    const state = fleet({ ant: seat("grok"), bee: seat("grok") }, [signin("grok", "bee")]);
    expect(runsOn("grok", state, [machine("ant"), machine("bee")])).toBe("Runs on bee.");
  });

  it("leaves out a machine that is not listed", () => {
    const state = fleet({ ant: seat("grok"), bee: seat("grok") }, [signin("grok", "ant"), signin("grok", "bee")]);
    expect(runsOn("grok", state, [machine("ant", false), machine("bee")])).toBe("Runs on bee.");
  });

  it("names a machine whose seat runs only on an account, and not one that can run no seat", () => {
    const signins = [signin("codex", "ant")];
    expect(runsOn("codex", fleet({ ant: seat("codex", { account_only: true }) }, signins), ant)).toBe("Runs on ant.");
    expect(runsOn("codex", fleet({ ant: seat("codex", {}) }, signins), ant)).toBe("No machine can run Codex now.");
  });

  it("names a machine that runs Claude on a sign-in, its own unnamed one or a gateway", () => {
    const gateway = { url: "https://gateway.example", key: true };
    expect(runsOn("claude", fleet({ ant: { sandbox: true } }), ant)).toBe("No machine can run Claude now.");
    expect(runsOn("claude", fleet({ ant: { sandbox: true } }, [signin("claude", "ant")]), ant)).toBe("Runs on ant.");
    expect(runsOn("claude", fleet({ ant: { sandbox: true, claude_unnamed: true } }), ant)).toBe("Runs on ant.");
    expect(runsOn("claude", fleet({ ant: { sandbox: true, gateway } }), ant)).toBe("Runs on ant.");
    expect(runsOn("claude", fleet({ ant: { sandbox: true, gateway: { ...gateway, url: "none" } } }), ant)).toBe("No machine can run Claude now.");
  });

  it.each(["claude", "codex", "grok"] as const)("does not count a %s account that is signed out, failed or disabled", (provider) => {
    const held = { ant: seat(provider) };
    const account = signin(provider, "ant");
    const none = `No machine can run ${{ claude: "Claude", codex: "Codex", grok: "Grok" }[provider]} now.`;
    expect(runsOn(provider, fleet(held, [account]), ant)).toBe("Runs on ant.");
    expect(runsOn(provider, fleet(held, [{ ...account, status: "signed_out" }]), ant)).toBe(none);
    expect(runsOn(provider, fleet(held, [{ ...account, status: "failed" }]), ant)).toBe(none);
    expect(runsOn(provider, listing(fleet(held, [account]), provider, { disabled: ["work"] }), ant)).toBe(none);
  });

  it.each(["claude", "codex"] as const)("judges only the first %s account in the order, as the machine does", (provider) => {
    const first = { ...signin(provider, "ant"), id: "first", identity: "first", status: "signed_out" };
    const second = { ...signin(provider, "ant"), id: "second", identity: "second" };
    const state = fleet({ ant: seat(provider) }, [first, second]);
    const on = (accounts: object) => runsOn(provider, listing(state, provider, accounts), ant);
    expect(on({ order: ["first", "second"] })).toMatch(/^No machine can run/);
    expect(on({ order: ["second", "first"] })).toBe("Runs on ant.");
    expect(on({ order: ["first", "second"], disabled: ["first"] })).toBe("Runs on ant.");
    const elsewhere = fleet({ ant: seat(provider) }, [{ ...first, owner: "id-bee" }, second]);
    expect(runsOn(provider, listing(elsewhere, provider, { order: ["first", "second"] }), ant)).toBe("Runs on ant.");
  });

  it("names a machine where any Grok account is signed in", () => {
    const first = { ...signin("grok", "ant"), id: "first", identity: "first", status: "signed_out" };
    const state = fleet({ ant: seat("grok") }, [first, signin("grok", "ant")]);
    expect(runsOn("grok", listing(state, "grok", { order: ["first", "work"] }), ant)).toBe("Runs on ant.");
  });

  it("counts a machine's own Claude sign-in only when no account comes before it", () => {
    const held = { ant: { sandbox: true, claude_unnamed: true } };
    const out = { ...signin("claude", "ant"), status: "signed_out" };
    const plan = { ...out, kind: "subscription" };
    const ordered = (account: object) => listing(fleet(held, [account]), "claude", { order: ["work"] });
    expect(runsOn("claude", fleet(held, [out]), ant)).toBe("Runs on ant.");
    expect(runsOn("claude", ordered(out), ant)).toBe("No machine can run Claude now.");
    expect(runsOn("claude", fleet(held, [plan]), ant)).toBe("No machine can run Claude now.");
  });

  it("does not count an account of a kind this page does not know", () => {
    const state = fleet({ ant: seat("codex") }, [{ ...signin("codex", "ant"), kind: "unknown" }]);
    expect(runsOn("codex", state, ant)).toBe("No machine can run Codex now.");
  });

  it("counts a gateway without a key only when the machine can make keys or is given them", () => {
    const on = (facts: object) => runsOn("claude", fleet({ ant: { sandbox: true, ...facts } }), ant);
    const gateway = { url: "https://gateway.example", key: false };
    expect(on({ gateway })).toBe("No machine can run Claude now.");
    expect(on({ gateway: { ...gateway, management: true } })).toBe("Runs on ant.");
    expect(on({ gateway, session_keys: { mode: "issued" } })).toBe("Runs on ant.");
    expect(on({ gateway, session_keys: { mode: "issued_or_static" } })).toBe("Runs on ant.");
    expect(on({ gateway, session_keys: { mode: "static" } })).toBe("No machine can run Claude now.");
  });

  it("leaves out a machine whose Claude Code is older than the daemon takes", () => {
    const on = (version: string) => runsOn("claude", fleet({ ant: { sandbox: true, claude: { version }, claude_unnamed: true } }), ant);
    expect(on(CLAUDE_OLDEST_VERSION)).toBe("Runs on ant.");
    expect(on("0.9.9")).toBe("No machine can run Claude now.");
  });

  it("names a machine whose first Codex account is a plan only when its protocol takes a plan's seat", () => {
    const on = (kind: string | undefined, protocols?: Record<string, number>) =>
      runsOn("codex", { ...fleet({ ant: seat("codex") }, [{ ...signin("codex", "ant"), kind }]), protocols }, ant);
    expect(on("subscription")).toBe("No machine can run Codex now.");
    expect(on("subscription", { "id-bee": CODEX_PLANS_SINCE })).toBe("No machine can run Codex now.");
    expect(on("subscription", { "id-ant": CODEX_PLANS_SINCE - 1 })).toBe("No machine can run Codex now.");
    expect(on(undefined, { "id-ant": CODEX_PLANS_SINCE - 1 })).toBe("No machine can run Codex now.");
    expect(on("subscription", { "id-ant": CODEX_PLANS_SINCE })).toBe("Runs on ant.");
    expect(on("api_key", { "id-ant": CODEX_PLANS_SINCE - 1 })).toBe("Runs on ant.");
  });

  it.each([
    ["claude", "Claude"],
    ["codex", "Codex"],
    ["grok", "Grok"],
  ] as const)("counts a %s account that is ready or at its limit, and none whose sign-in is unknown", (provider, label) => {
    const on = (status: string) => runsOn(provider, fleet({ ant: seat(provider) }, [{ ...signin(provider, "ant"), status }]), ant);
    expect(on("ready")).toBe("Runs on ant.");
    expect(on("at_limit")).toBe("Runs on ant.");
    for (const status of ["unknown", "signed_out", "failed"]) expect(on(status)).toBe(`No machine can run ${label} now.`);
  });
});
