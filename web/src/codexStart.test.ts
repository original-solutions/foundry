import { QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { codexOn, codexPick, type AgentFleet } from "./accounts";
import { startSession } from "./api";
import { AGENT_PROVIDERS_SINCE, EFFORTS } from "./generated/limits";
import type { AgentHeld, Provider } from "./generated/wire";
import { makeWorkspace, whereOf } from "./launch";
import { json, mockFetch } from "./test-utils";

const codexOpen = vi.hoisted(() => ({ sessions: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  CODEX_OPEN: {
    builds: false,
    seats: false,
    get sessions() {
      return codexOpen.sessions;
    },
  },
}));

afterEach(() => {
  codexOpen.sessions = true;
  vi.unstubAllGlobals();
});

const codex: AgentHeld = { provider: "codex", models: [{ model: "gpt-5-codex", efforts: ["low"] }] };
const held = (agents?: AgentHeld[]) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents });
const fleet = (over: Partial<AgentFleet> = {}): AgentFleet => ({ synced: true, held: { m1: held([codex]), m2: held([codex]), m3: held() }, protocol: AGENT_PROVIDERS_SINCE, protocols: { m2: AGENT_PROVIDERS_SINCE, m3: AGENT_PROVIDERS_SINCE }, ...over });

describe("codexOn", () => {
  it("is the entry a machine that speaks it reports, this machine by its own protocol", () => {
    expect(codexOn(fleet(), "m1", "m1")).toEqual(codex);
    expect(codexOn(fleet(), "m1", "m2")).toEqual(codex);
    expect(codexOn(fleet({ protocol: AGENT_PROVIDERS_SINCE - 1 }), "m1", "m1")).toBeUndefined();
    expect(codexOn(fleet({ protocols: { m2: AGENT_PROVIDERS_SINCE - 1 } }), "m1", "m2")).toBeUndefined();
    expect(codexOn(fleet({ protocols: {} }), "m1", "m2")).toBeUndefined();
  });

  it("is missing on a machine that reports no Codex, and unknown before the fleet is read or a machine named", () => {
    expect(codexOn(fleet(), "m1", "m3")).toBe("missing");
    expect(codexOn(fleet({ held: { m1: held([{ provider: "claude" }]) } }), "m1", "m1")).toBe("missing");
    expect(codexOn(fleet({ synced: false }), "m1", "m3")).toBeUndefined();
    expect(codexOn(fleet(), "m1", undefined)).toBeUndefined();
    expect(codexOn(undefined, "m1", "m1")).toBeUndefined();
  });

  it("is unknown, not missing, on a machine too old to report an agent, and before a machine has reported at all", () => {
    expect(codexOn(fleet({ protocols: { m3: AGENT_PROVIDERS_SINCE - 1 } }), "m1", "m3")).toBeUndefined();
    expect(codexOn(fleet({ protocols: {} }), "m1", "m3")).toBeUndefined();
    expect(codexOn(fleet({ held: { m1: held() }, protocol: AGENT_PROVIDERS_SINCE - 1 }), "m1", "m1")).toBeUndefined();
    expect(codexOn(fleet({ held: {} }), "m1", "m1")).toBeUndefined();
  });

  it("is unknown, not missing, on a machine that has Codex but could not read it", () => {
    const m3 = (unread_agents: Provider[], agents: AgentHeld[] = []) => fleet({ held: { m3: { ...held(agents), unread_agents } } });
    expect(codexOn(m3(["codex"]), "m1", "m3")).toEqual({ provider: "codex" });
    expect(codexOn(m3(["antigravity"]), "m1", "m3")).toBe("missing");
    expect(codexOn(m3([]), "m1", "m3")).toBe("missing");
    expect(codexOn(m3(["codex"], [codex]), "m1", "m3")).toEqual(codex);
  });

  it("is never known while Codex is closed", () => {
    codexOpen.sessions = false;
    expect(codexOn(fleet(), "m1", "m1")).toBeUndefined();
    expect(codexOn(fleet(), "m1", "m3")).toBeUndefined();
  });
});

describe("codexPick", () => {
  const reported = [{ model: "a", efforts: ["low", "high"] }, { model: "b" }];

  it("keeps a reported model and an effort that model takes", () => {
    expect(codexPick(reported, "a", "high")).toEqual({ models: ["a", "b"], efforts: ["low", "high"], model: "a", effort: "high" });
    expect(codexPick(reported, "a", "max")).toEqual({ models: ["a", "b"], efforts: ["low", "high"], model: "a", effort: undefined });
    expect(codexPick(reported, "b", "high")).toEqual({ models: ["a", "b"], efforts: [], model: "b", effort: undefined });
  });

  it("offers none of a model's efforts that Foundry cannot start", () => {
    const newer = [{ model: "a", efforts: ["minimal", "low", "ultra", "high"] }];
    expect(codexPick(newer, "a", "low")).toMatchObject({ efforts: ["low", "high"], effort: "low" });
    expect(codexPick(newer, "a", "ultra")).toMatchObject({ efforts: ["low", "high"], effort: undefined });
  });

  it("takes the first reported model when none was picked or the machine does not report the one picked", () => {
    expect(codexPick(reported, undefined, undefined).model).toBe("a");
    expect(codexPick(reported, "gone", "low")).toEqual({ models: ["a", "b"], efforts: ["low", "high"], model: "a", effort: "low" });
  });

  it("takes any name and every effort when the machine reports no model", () => {
    for (const none of [undefined, []]) {
      expect(codexPick(none, "gpt-next", "max")).toEqual({ models: [], efforts: EFFORTS, model: "gpt-next", effort: "max" });
      expect(codexPick(none, undefined, undefined).model).toBe("");
    }
  });
});

describe("a session started with a provider", () => {
  it("sends Codex as the provider and nothing for Claude", async () => {
    const calls = mockFetch(json(201, { id: "s1" }), json(201, { id: "s2" }), json(201, { id: "s3" }));
    await startSession("w1", { model: "gpt-5-codex", provider: "codex" });
    await startSession("w1", { model: "opus", provider: "claude" });
    await startSession("w1", { model: "opus" });
    expect(calls.map((c) => c.body)).toEqual([{ model: "gpt-5-codex", provider: "codex" }, { model: "opus" }, { model: "opus" }]);
  });
});

describe("a workspace made for a Codex session", () => {
  const make = (machine: string | undefined, over: { provider?: "codex"; effort?: string } = { provider: "codex", effort: "high" }) =>
    makeWorkspace({ project: "p1", base: "", name: "look", where: whereOf(machine), model: "gpt-5-codex", prompt: "go", ...over }, new QueryClient());

  it("names the provider on the start, not on the workspace, here and on a named machine", async () => {
    for (const machine of [undefined, "m2"]) {
      const calls = mockFetch(json(201, { id: "w1" }), json(201, { id: "s1" }));
      await make(machine);
      expect(calls.map((c) => c.body)).toEqual([
        { project: "p1", base: "", name: "look", ...(machine ? { machine } : {}) },
        { model: "gpt-5-codex", effort: "high", provider: "codex", prompt: "go" },
      ]);
    }
  });

  it("names none when Foundry chooses the machine", async () => {
    const calls = mockFetch(json(201, { id: "w1", machine: "m2" }), json(201, { id: "s1" }));
    await make("choose");
    expect(JSON.stringify(calls)).not.toContain("provider");
  });

  it("names none for Claude", async () => {
    const calls = mockFetch(json(201, { id: "w1" }), json(201, { id: "s1" }));
    await make(undefined, {});
    expect(JSON.stringify(calls)).not.toContain("provider");
  });
});
