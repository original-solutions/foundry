import { QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { accountsSummary, agentsOn, grokAccounts, grokOn, grokRefusal, providerLabel, removeAccount, startSignIn, type AgentFleet } from "./accounts";
import { ApiError, startSession } from "./api";
import { GROK_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld, Provider } from "./generated/wire";
import { makeWorkspace, whereOf } from "./launch";
import { json, mockFetch } from "./test-utils";

const opened = vi.hoisted(() => ({ grok: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  ANTIGRAVITY_OPEN: false,
  get GROK_OPEN() {
    return opened.grok;
  },
}));

afterEach(() => {
  opened.grok = true;
  vi.unstubAllGlobals();
});

const grok: AgentHeld = { provider: "grok", version: "1.0.116" };
const codex: AgentHeld = { provider: "codex", models: [{ model: "gpt-5-codex" }] };
const holds = (agents?: AgentHeld[], unread_agents?: Provider[]) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents, unread_agents });
const fleet = (over: Partial<AgentFleet> = {}): AgentFleet => ({
  synced: true,
  protocol: GROK_SINCE,
  protocols: { m2: GROK_SINCE },
  held: { m1: holds([codex, grok]), m2: holds([codex]) },
  ...over,
});
const account = (id: string, email: string, extra: Partial<AccountRecord> = {}): AccountRecord => ({ id, owner: "m1", provider: "grok", kind: "subscription", identity: `grok/${id}`, email, directory: `/h/${id}`, status: "ready", ...extra });
const OLDER = "studio runs an older Foundry, which cannot run Grok. Update it first.";

describe("grokOn", () => {
  it("answers what the machine reports, or that it has no grok", () => {
    expect(grokOn(fleet(), "m1", "m1")).toBe(grok);
    expect(grokOn(fleet(), "m1", "m2")).toBe("missing");
  });

  it("says a machine below the protocol is older, whether or not it reports what it holds", () => {
    const older = { protocols: { m2: GROK_SINCE - 1 } };
    expect(grokOn(fleet(older), "m1", "m2")).toBe("older");
    expect(grokOn(fleet({ ...older, held: {} }), "m1", "m2")).toBe("older");
    expect(grokOn(fleet({ protocol: GROK_SINCE - 1 }), "m1", "m1")).toBe("older");
  });

  it("knows nothing before the first sync, without a machine, a protocol or a held record", () => {
    expect(grokOn(undefined, "m1", "m1")).toBeUndefined();
    expect(grokOn(fleet({ synced: false }), "m1", "m1")).toBeUndefined();
    expect(grokOn(fleet(), "m1", undefined)).toBeUndefined();
    expect(grokOn(fleet({ protocols: {} }), "m1", "m2")).toBeUndefined();
    expect(grokOn(fleet({ held: {} }), "m1", "m1")).toBeUndefined();
  });

  it("does not call Grok missing where the machine could not read it", () => {
    expect(grokOn(fleet({ held: { m1: holds([], ["grok"]) } }), "m1", "m1")).toBeUndefined();
  });

  it("knows nothing while Grok is closed", () => {
    opened.grok = false;
    for (const id of ["m1", "m2"]) expect(grokOn(fleet(), "m1", id)).toBeUndefined();
    expect(grokOn(fleet({ protocols: { m2: 1 } }), "m1", "m2")).toBeUndefined();
  });
});

describe("agentsOn with Grok", () => {
  it("offers it last, or says why it does not", () => {
    expect(agentsOn(fleet(), "m1", "m1", "studio")).toEqual({ agents: { codex, grok }, offered: ["claude", "codex", "grok"], missing: [] });
    expect(agentsOn(fleet(), "m1", "m2", "studio")).toEqual({ agents: { codex }, offered: ["claude", "codex"], missing: ["Grok is not installed on studio."] });
    expect(agentsOn(fleet({ protocol: GROK_SINCE - 1 }), "m1", "m1", "studio")).toEqual({ agents: { codex }, offered: ["claude", "codex"], missing: [OLDER] });
  });

  it("answers what it did before Grok while it is closed", () => {
    opened.grok = false;
    expect(agentsOn(fleet(), "m1", "m1", "studio")).toEqual({ agents: { codex }, offered: ["claude", "codex"], missing: [] });
  });
});

describe("grokAccounts", () => {
  it("has the machine's own accounts that are not removed, by label", () => {
    const work = account("1", "Work");
    const home = account("2", "home");
    const all = [work, home, account("3", "Gone", { removed: true }), account("4", "Away", { owner: "m2" }), account("5", "Codex", { provider: "codex" })];
    expect(grokAccounts(all, "m1")).toEqual([home, work]);
    expect(grokAccounts(undefined, "m1")).toEqual([]);
  });
});

describe("grokRefusal", () => {
  const work = account("1", "Work");
  const refusal = (version: string | undefined, record: AccountRecord | undefined = work) => grokRefusal({ provider: "grok", version }, "studio", record);

  it("refuses a version below 1.0.116, part by part, before anything about the account", () => {
    for (const v of ["1.0.115", "1.0.9", "0.9.200", "1.0"]) {
      const tooOld = { words: `Grok on studio is ${v}. Foundry needs 1.0.116 or later. Run \`grok update\` there.` };
      expect(refusal(v)).toEqual(tooOld);
      expect(grokRefusal({ provider: "grok", version: v }, "studio", undefined)).toEqual(tooOld);
      expect(refusal(v, account("1", "Work", { status: "signed_out" }))).toEqual(tooOld);
    }
  });

  it("takes 1.0.116 and later, and a version it cannot read", () => {
    for (const v of ["1.0.116", "1.0.1000", "1.1.0", "2", undefined, "nightly"]) expect(refusal(v)).toBeUndefined();
  });

  it("refuses an early build of 1.0.116", () => {
    for (const v of ["1.0.116-beta.2", "1.0.116-beta.2+build.7"]) {
      expect(refusal(v)).toEqual({ words: `Grok on studio is ${v}. Foundry needs 1.0.116 or later. Run \`grok update\` there.` });
    }
  });

  it("takes a rebuild of 1.0.116 and an early build of a later version", () => {
    for (const v of ["1.0.116+build.7", "1.0.116+build-7", "1.0.117-rc.1", "1.0.1000"]) expect(refusal(v)).toBeUndefined();
  });

  it("names what stops the account, and the button for it", () => {
    expect(grokRefusal(grok, "studio", undefined)).toEqual({ words: "No Grok account on studio.", button: "add" });
    expect(refusal("1.0.116", account("1", "Work", { status: "signed_out" }))).toEqual({ words: "Work is signed out on studio.", button: "sign_in" });
    expect(refusal("1.0.116", account("1", "Work", { status: "failed" }))).toEqual({
      words: "Work has completed no turn on studio since it was added or since the vendor refused it. Try again, or check the account with its vendor.",
      button: "try_again",
    });
  });
});

describe("accountsSummary with Grok", () => {
  const records = [account("1", "Work"), account("1", "Work", { owner: "m2" }), account("3", "Gone", { removed: true })];

  it("counts each machine's account", () => {
    expect(accountsSummary(records, undefined)).toBe("Grok · 2 accounts");
    expect(accountsSummary([...records, account("5", "a", { provider: "claude" })], undefined)).toBe("Claude and Grok · 3 accounts");
    expect(accountsSummary([...records, account("5", "a", { provider: "claude" }), account("6", "b", { provider: "codex" })], undefined)).toBe("Claude, Codex and Grok · 4 accounts");
  });

  it("counts none while Grok is closed", () => {
    opened.grok = false;
    expect(accountsSummary(records, undefined)).toBe("None");
  });
});

describe("what is sent for Grok", () => {
  it("is named Grok", () => {
    expect(providerLabel("grok")).toBe("Grok");
  });

  it("starts a session with the provider and the account, and an empty model", async () => {
    const calls = mockFetch(json(201, { id: "s1" }), json(201, { id: "s2" }));
    await startSession("w1", { model: "", provider: "grok", account: "grok/1" });
    await startSession("w1", { model: "grok-5", provider: "grok", account: "grok/1", effort: "max", try_again: true });
    expect(calls.map((c) => c.body)).toEqual([
      { model: "", provider: "grok", account: "grok/1" },
      { model: "grok-5", provider: "grok", account: "grok/1", effort: "max", try_again: true },
    ]);
  });

  it("makes a workspace and names the provider, the account and the effort on the start only", async () => {
    for (const machine of [undefined, "m2"]) {
      const calls = mockFetch(json(201, { id: "w1" }), json(201, { id: "s1" }));
      await makeWorkspace({ project: "p1", base: "", name: "look", where: whereOf(machine), model: "", prompt: "go", provider: "grok", account: "grok/1", effort: "high", tryAgain: true }, new QueryClient());
      expect(calls.map((c) => c.body)).toEqual([
        { project: "p1", base: "", name: "look", ...(machine ? { machine } : {}) },
        { model: "", provider: "grok", account: "grok/1", effort: "high", try_again: true, prompt: "go" },
      ]);
    }
  });

  it("asks for a sign-in with the label, and for a device code when that is wanted", async () => {
    const calls = mockFetch(json(200, { sign_in: "s1", terminal: "t1" }), json(200, { sign_in: "s2", terminal: "t2" }));
    await startSignIn("m2", { provider: "grok", label: "Work" });
    await startSignIn("m2", { provider: "grok", label: "Work", device_auth: true });
    expect(calls.map((c) => [c.url, c.body])).toEqual([
      ["/api/machines/m2/accounts/sign-in", { provider: "grok", label: "Work" }],
      ["/api/machines/m2/accounts/sign-in", { provider: "grok", label: "Work", device_auth: true }],
    ]);
  });
});

describe("removeAccount", () => {
  it("asks the machine that holds it, with no body", async () => {
    const calls = mockFetch(json(200, {}));
    await removeAccount("m 1", "a/1");
    expect(calls).toEqual([{ url: "/api/machines/m%201/accounts/a%2F1/remove", method: "POST", body: undefined }]);
  });

  it("says what the machine refused", async () => {
    mockFetch(json(404, { error: "no such account" }));
    await expect(removeAccount("m1", "a1")).rejects.toEqual(new ApiError("no such account", 404));
  });
});
