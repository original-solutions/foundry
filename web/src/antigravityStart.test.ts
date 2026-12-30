import { QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { agentsOn, antigravityOn, antigravityPick, antigravityRefusal, cancelSignIn, providerLabel, startSignIn, type AgentFleet } from "./accounts";
import { startSession } from "./api";
import { AGENT_PROVIDERS_SINCE, ANTIGRAVITY_SINCE } from "./generated/limits";
import type { AgentHeld, Provider } from "./generated/wire";
import { makeWorkspace, whereOf } from "./launch";
import { json, mockFetch } from "./test-utils";

const opened = vi.hoisted(() => ({ antigravity: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  GROK_OPEN: false,
  get ANTIGRAVITY_OPEN() {
    return opened.antigravity;
  },
}));

afterEach(() => {
  opened.antigravity = true;
  vi.unstubAllGlobals();
});

const agy: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-low" }], signed_in: true };
const codex: AgentHeld = { provider: "codex", models: [{ model: "gpt-5-codex" }] };
const holds = (agents?: AgentHeld[], unread_agents?: Provider[]) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents, unread_agents });
const fleet = (over: Partial<AgentFleet> = {}): AgentFleet => ({
  synced: true,
  protocol: ANTIGRAVITY_SINCE,
  protocols: { m2: ANTIGRAVITY_SINCE },
  held: { m1: holds([codex, agy]), m2: holds([codex]) },
  ...over,
});
const OLDER = "studio runs an older Foundry, which cannot run Antigravity. Update it first.";

describe("antigravityOn", () => {
  it("answers what the machine reports, or that it has no agy", () => {
    expect(antigravityOn(fleet(), "m1", "m1")).toBe(agy);
    expect(antigravityOn(fleet(), "m1", "m2")).toBe("missing");
  });

  it("says a machine below the protocol is older, whether or not it reports what it holds", () => {
    const older = { protocols: { m2: ANTIGRAVITY_SINCE - 1 } };
    expect(antigravityOn(fleet(older), "m1", "m2")).toBe("older");
    expect(antigravityOn(fleet({ ...older, held: {} }), "m1", "m2")).toBe("older");
    expect(antigravityOn(fleet({ protocol: ANTIGRAVITY_SINCE - 1 }), "m1", "m1")).toBe("older");
  });

  it("knows nothing before the first sync, without a machine, a protocol or a held record", () => {
    expect(antigravityOn(undefined, "m1", "m1")).toBeUndefined();
    expect(antigravityOn(fleet({ synced: false }), "m1", "m1")).toBeUndefined();
    expect(antigravityOn(fleet(), "m1", undefined)).toBeUndefined();
    expect(antigravityOn(fleet({ protocols: {} }), "m1", "m2")).toBeUndefined();
    expect(antigravityOn(fleet({ held: {} }), "m1", "m1")).toBeUndefined();
  });

  it("is there with nothing known, not missing, on a machine that has agy but has not read it", () => {
    const m1 = (unread: Provider[], agents: AgentHeld[] = []) => fleet({ held: { m1: holds(agents, unread) } });
    expect(antigravityOn(m1(["antigravity"]), "m1", "m1")).toEqual({ provider: "antigravity" });
    expect(antigravityOn(m1(["codex"]), "m1", "m1")).toBe("missing");
    expect(antigravityOn(m1([]), "m1", "m1")).toBe("missing");
    expect(antigravityOn(m1(["antigravity"], [agy]), "m1", "m1")).toBe(agy);
    expect(antigravityOn({ ...m1(["antigravity"]), protocol: ANTIGRAVITY_SINCE - 1 }, "m1", "m1")).toBe("older");
  });

  it("knows nothing while Antigravity is closed", () => {
    opened.antigravity = false;
    for (const id of ["m1", "m2"]) expect(antigravityOn(fleet(), "m1", id)).toBeUndefined();
    expect(antigravityOn(fleet({ protocols: { m2: 1 } }), "m1", "m2")).toBeUndefined();
  });
});

describe("agentsOn", () => {
  it("offers Claude first, then each agent the machine reports", () => {
    expect(agentsOn(fleet(), "m1", "m1", "studio")).toEqual({ agents: { codex, antigravity: agy }, offered: ["claude", "codex", "antigravity"], missing: [] });
  });

  it("offers an agy that has not been read yet, and calls it nothing else", () => {
    expect(agentsOn(fleet({ held: { m1: holds([codex], ["antigravity"]) } }), "m1", "m1", "studio")).toEqual({
      agents: { codex, antigravity: { provider: "antigravity" } },
      offered: ["claude", "codex", "antigravity"],
      missing: [],
    });
  });

  it("offers nothing to pick between, and says why, where no agent is installed", () => {
    expect(agentsOn(fleet({ held: { m1: holds([]) } }), "m1", "m1", "studio")).toEqual({
      agents: {},
      offered: [],
      missing: ["Codex is not installed on studio.", "Antigravity is not installed on studio."],
    });
  });

  it("offers Codex on a machine too old for Antigravity, and says it is older", () => {
    expect(agentsOn(fleet({ protocol: AGENT_PROVIDERS_SINCE }), "m1", "m1", "studio")).toEqual({ agents: { codex }, offered: ["claude", "codex"], missing: [OLDER] });
  });

  it("answers what it did before Antigravity while it is closed", () => {
    opened.antigravity = false;
    expect(agentsOn(fleet(), "m1", "m1", "studio")).toEqual({ agents: { codex }, offered: ["claude", "codex"], missing: [] });
    expect(agentsOn(fleet({ held: { m1: holds([]) } }), "m1", "m1", "studio")).toEqual({ agents: {}, offered: [], missing: ["Codex is not installed on studio."] });
  });
});

describe("antigravityRefusal", () => {
  const version = (v: string | undefined, signed_in?: boolean) => antigravityRefusal({ provider: "antigravity", version: v, signed_in }, "studio");
  const tooOld = (v: string) => ({ words: `Antigravity CLI on studio is ${v}. Foundry needs 1.6.4 or later. Run \`agy update\` there.` });

  it("refuses a version below 1.6.4, part by part", () => {
    for (const v of ["1.6.3", "1.5.10", "0.9.9", "1.6"]) expect(version(v, true)).toEqual(tooOld(v));
  });

  it("takes 1.6.4 and later", () => {
    for (const v of ["1.6.4", "1.6.10", "1.10.0", "2.0.0", "2"]) expect(version(v, true)).toBeUndefined();
  });

  it("refuses an early build of 1.6.4", () => {
    for (const v of ["1.6.4-rc.1", "1.6.4-rc.1+build.7"]) expect(version(v, true)).toEqual(tooOld(v));
  });

  it("takes a rebuild of 1.6.4 and an early build of a later version", () => {
    for (const v of ["1.6.4+build.7", "1.6.4+build-7", "1.6.5-rc.1", "1.10.0"]) expect(version(v, true)).toBeUndefined();
  });

  it("names the version before the sign-in", () => {
    expect(version("1.6.3", false)).toEqual(tooOld("1.6.3"));
    expect(version("1.6.10", false)).toEqual({ words: "Antigravity is not signed in on studio.", signIn: true });
  });

  it("refuses nothing that is not known", () => {
    expect(version("1.6.4")).toBeUndefined();
    expect(version(undefined)).toBeUndefined();
    expect(version("nightly", true)).toBeUndefined();
  });
});

describe("antigravityPick", () => {
  it("has the reported models and never an effort", () => {
    expect(antigravityPick([{ model: "a" }, { model: "b", efforts: ["low"] }], "b")).toEqual({ models: ["a", "b"], efforts: [], model: "b" });
    expect(antigravityPick([{ model: "a" }], "gone").model).toBe("a");
  });

  it("takes any name when the machine reports no model", () => {
    for (const none of [undefined, []]) expect(antigravityPick(none, "gemini-next")).toEqual({ models: [], efforts: [], model: "gemini-next" });
  });
});

describe("what is sent for Antigravity", () => {
  it("is named Antigravity", () => {
    expect(providerLabel("antigravity")).toBe("Antigravity");
  });

  it("starts a session with the provider", async () => {
    const calls = mockFetch(json(201, { id: "s1" }));
    await startSession("w1", { model: "gemini-4-neon-low", provider: "antigravity" });
    expect(calls[0]!.body).toEqual({ model: "gemini-4-neon-low", provider: "antigravity" });
  });

  it("makes a workspace and names the provider on the start only, with no effort", async () => {
    for (const machine of [undefined, "m2"]) {
      const calls = mockFetch(json(201, { id: "w1" }), json(201, { id: "s1" }));
      await makeWorkspace({ project: "p1", base: "", name: "look", where: whereOf(machine), model: "gemini-4-neon-low", prompt: "go", provider: "antigravity", effort: "high" }, new QueryClient());
      expect(calls.map((c) => c.body)).toEqual([
        { project: "p1", base: "", name: "look", ...(machine ? { machine } : {}) },
        { model: "gemini-4-neon-low", provider: "antigravity", prompt: "go" },
      ]);
    }
  });

  it("asks for a sign-in with the provider alone", async () => {
    const calls = mockFetch(json(200, { sign_in: "s1", terminal: "t1" }));
    expect(await startSignIn("m2", { provider: "antigravity" })).toEqual({ sign_in: "s1", terminal: "t1" });
    expect(calls[0]).toMatchObject({ url: "/api/machines/m2/accounts/sign-in", method: "POST", body: { provider: "antigravity" } });
  });
});

describe("cancelSignIn", () => {
  it("names the machine and the sign-in, with no body", async () => {
    const calls = mockFetch(json(200, {}));
    await cancelSignIn("m 1", "s/1");
    expect(calls).toEqual([{ url: "/api/machines/m%201/accounts/sign-in/s%2F1/cancel", method: "POST", body: undefined }]);
  });

  it("takes an answer with no body", async () => {
    mockFetch(new Response(null, { status: 200 }));
    await expect(cancelSignIn("m1", "s1")).resolves.toBeUndefined();
  });

  it("has nothing left to end when the machine does not know the sign-in", async () => {
    mockFetch(json(404, { error: "no such sign-in" }));
    await expect(cancelSignIn("m1", "s1")).resolves.toBeUndefined();
  });

  it("has nothing left to end when the sign-in finished", async () => {
    mockFetch(json(409, { error: "it is too late to cancel this sign-in" }));
    await expect(cancelSignIn("m1", "s1")).resolves.toBeUndefined();
  });

  it("fails when the machine was not asked", async () => {
    mockFetch(json(503, { error: "m1 is not reachable." }));
    await expect(cancelSignIn("m1", "s1")).rejects.toThrow("m1 is not reachable.");
  });
});
