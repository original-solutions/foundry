import { describe, expect, it, vi } from "vitest";
import { antigravityInUse, antigravityLogin, antigravityLogins, antigravityRefusal, defaultProvider, MACHINE_LOGIN, machineLoginTaken, type AgentFleet } from "./accounts";
import { ANTIGRAVITY_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";

vi.mock("./generated/limits", async (original) => ({ ...(await original<object>()), ANTIGRAVITY_ACCOUNTS_OPEN: true }));

const agy: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-low" }], signed_in: false, accounts: true };
const added = (label: string, status: AccountRecord["status"] = "ready"): AccountRecord => ({
  id: label,
  owner: "m2",
  provider: "antigravity",
  kind: "subscription",
  identity: `antigravity/${label}`,
  email: label,
  directory: `/h/${label}`,
  status,
});

describe("Antigravity accounts", () => {
  it("make a machine whose own login is signed out start on Antigravity where no Claude is", () => {
    const starts = { on: { offered: [], missing: [], agents: { antigravity: agy } }, here: "m1", machine: "m2", name: "laptop", settings: undefined, gateway: undefined, attention: [] };
    expect(defaultProvider({ ...starts, accounts: [added("Work")] })).toBe("antigravity");
    expect(defaultProvider({ ...starts, accounts: [added("Work", "signed_out")] })).toBe("claude");
  });

  it("are in use once one is ready, also where the machine's own login is signed out", () => {
    const fleet = (agent: AgentHeld, ...accounts: AccountRecord[]) => ({ synced: true, protocol: ANTIGRAVITY_SINCE, held: { m2: { agents: [agent] } }, accounts }) as unknown as AgentFleet & { accounts: AccountRecord[] };
    const inUse = (read: ReturnType<typeof fleet>) => antigravityInUse(read, "m2", [{ id: "m2" }]);
    expect(inUse(fleet(agy, added("Work")))).toBe(true);
    expect(inUse(fleet(agy, added("Work", "signed_out")))).toBe(false);
    expect(inUse(fleet({ ...agy, accounts: undefined }, added("Work")))).toBe(false);
  });

  it("are refused for an older CLI before anything else", () => {
    const logins = antigravityLogins([added("Work", "signed_out")], agy, "m2");
    expect(antigravityRefusal({ ...agy, version: "1.6.3" }, "laptop", antigravityLogin(logins, "antigravity/Work"))?.words).toMatch(/^Antigravity CLI on laptop is 1\.6\.3\./);
  });

  it("leave the machine login picked while Foundry has not read whether it is signed in", () => {
    const logins = antigravityLogins([added("Work")], { ...agy, signed_in: undefined }, "m2");
    expect(antigravityLogin(logins, undefined)?.identity).toBe(MACHINE_LOGIN);
  });

  it("cannot have the machine login's name, however it is written", () => {
    expect(["Machine login", " machine LOGIN ", "Machine login 2"].map(machineLoginTaken).map(Boolean)).toEqual([true, true, false]);
  });
});
