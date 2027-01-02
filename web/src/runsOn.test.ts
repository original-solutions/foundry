import { describe, expect, it } from "vitest";
import type { SessionProvider } from "./accounts";
import { emptyState, type FleetState, type MachineView } from "./fleet";
import { CLAUDE_OLDEST_VERSION } from "./generated/limits";
import { runsOn } from "./runsOn";
import { settings } from "./test-fixtures";

const machine = (name: string, listed = true) => ({ id: `id-${name}`, name, listed, status: "online", workspaces: [] }) as unknown as MachineView;
const signin = (provider: SessionProvider, name: string) => ({ id: `${name}-${provider}`, owner: `id-${name}`, provider, identity: "work", email: "Work", directory: "/d", status: provider === "grok" ? "ready" : "ok", kind: "api_key" });
const seat = (provider: SessionProvider, can: object = { can: true }) => ({ sandbox: true, agents: [{ provider, seat: can }] });
const fleet = (held: Record<string, object>, signins: object[] = []) =>
  ({ ...emptyState, settings: settings({}), held: Object.fromEntries(Object.entries(held).map(([name, facts]) => [`id-${name}`, facts])), accounts: signins }) as unknown as FleetState;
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

  it("leaves out a machine whose Claude Code is older than the daemon takes", () => {
    const on = (version: string) => runsOn("claude", fleet({ ant: { sandbox: true, claude: { version }, claude_unnamed: true } }), ant);
    expect(on(CLAUDE_OLDEST_VERSION)).toBe("Runs on ant.");
    expect(on("0.9.9")).toBe("No machine can run Claude now.");
  });
});
