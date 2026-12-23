import { afterEach, describe, expect, it, vi } from "vitest";
import { accountsSummary, addKey, fullOrder, groupAccounts, moved, providerLabel, saveOrder, sendAction, startSignIn, withAction, withOrder } from "./accounts";
import type { AccountKind, AccountRecord, AccountSettings, Provider } from "./generated/wire";
import { fakeDaemon, json } from "./test-utils";

const open = vi.hoisted(() => ({ sessions: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  CODEX_OPEN: {
    builds: false,
    seats: false,
    get sessions() {
      return open.sessions;
    },
  },
}));

afterEach(() => {
  open.sessions = true;
  vi.unstubAllGlobals();
});

const record = (provider: Provider, identity: string, kind?: AccountKind, owner = "w4"): AccountRecord => ({ id: `${owner}-${identity}`, owner, provider, identity, email: identity, directory: `/h/${identity}`, status: "ready", ...(kind ? { kind } : {}) });
const names = (records: AccountRecord[], settings: AccountSettings | undefined, provider?: Provider) => groupAccounts(records, settings, undefined, provider).enabled.map((i) => i.identity);

describe("accounts of each provider", () => {
  const both = [record("claude", "org/a"), record("codex", "chatgpt/Work"), record("codex", "key/1", "api_key")];

  it("groups one provider's records with that provider's own order, and Claude's when none is named", () => {
    const settings: AccountSettings = { providers: { claude: { order: ["org/a"] }, codex: { order: ["key/1", "chatgpt/Work"], disabled: [] } } };
    expect(names(both, settings)).toEqual(["org/a"]);
    expect(names(both, settings, "claude")).toEqual(["org/a"]);
    expect(names(both, settings, "codex")).toEqual(["key/1", "chatgpt/Work"]);
  });

  it("reads one provider's Disabled and Removed for its own accounts only", () => {
    const settings: AccountSettings = { providers: { claude: { disabled: ["chatgpt/Work"], removed: ["key/1"] }, codex: { disabled: ["key/1"], removed: ["chatgpt/Work"] } } };
    const codex = groupAccounts(both, settings, undefined, "codex");
    expect(codex.enabled).toEqual([]);
    expect(codex.disabled.map((i) => i.identity)).toEqual(["key/1"]);
    expect(names(both, settings, "claude")).toEqual(["org/a"]);
  });

  it.each(["claude", "codex"] as const)("puts %s accounts outside the order after those in it, a sign-in before a key or an endpoint, then by identity", (provider) => {
    const records = [
      record(provider, "key/b", "api_key"),
      record(provider, "z/sign-in"),
      record(provider, "key/a", "endpoint"),
      record(provider, "B/sign-in", "subscription"),
      record(provider, "a/sign-in"),
      record(provider, "key/first", "api_key"),
    ];
    const order = ["key/first"];
    expect(names(records, { providers: { [provider]: { order } } }, provider)).toEqual(["key/first", "B/sign-in", "a/sign-in", "z/sign-in", "key/a", "key/b"]);
  });

  it("keeps accounts outside the order as they arrive while Codex is not open", () => {
    open.sessions = false;
    expect(names([record("claude", "key/b", "api_key"), record("claude", "z"), record("claude", "a")], undefined)).toEqual(["key/b", "z", "a"]);
  });

  it("carries each account's kind, a record without one being a sign-in", () => {
    const kinds = groupAccounts([...both, record("codex", "key/2", "endpoint")], undefined, undefined, "codex").enabled.map((i) => [i.identity, i.kind]);
    expect(kinds).toEqual([["chatgpt/Work", "subscription"], ["key/1", "api_key"], ["key/2", "endpoint"]]);
  });

  const limited = (provider: Provider, identity: string): AccountRecord => ({ ...record(provider, identity), status: "at_limit" });

  it.each([
    ["nothing at all", [], "None"],
    ["Claude only", [record("claude", "org/a"), record("claude", "org/b")], "Claude · 2 accounts"],
    ["Codex only", [record("codex", "chatgpt/Work")], "Codex · 1 account"],
    ["Codex only, at its limit", [limited("codex", "chatgpt/Work"), record("codex", "key/1", "api_key")], "Codex · 2 accounts · 1 at limit"],
    ["both", both, "Claude and Codex · 3 accounts"],
    ["both, each with one at its limit", [limited("claude", "org/a"), ...both.slice(1), limited("codex", "chatgpt/Zed")], "Claude and Codex · 4 accounts · 2 at limit"],
  ] as const)("sums up %s in the settings list", (_name, records, line) => {
    expect(accountsSummary([...records], undefined)).toBe(line);
  });

  it("sums up only enabled accounts, by each provider's own Disabled", () => {
    expect(accountsSummary(both, { providers: { claude: { disabled: ["org/a"] }, codex: { disabled: ["key/1"] } } })).toBe("Codex · 1 account");
    expect(accountsSummary(both, { providers: { claude: { disabled: ["org/a"] }, codex: { disabled: ["key/1", "chatgpt/Work"] } } })).toBe("None");
  });

  it("sums up Claude alone while Codex is not open", () => {
    open.sessions = false;
    expect(accountsSummary([limited("codex", "chatgpt/Zed"), ...both], undefined)).toBe("Claude · 1 account");
    expect(accountsSummary([record("codex", "chatgpt/Work")], undefined)).toBe("None");
  });

  it("names both providers", () => {
    expect(providerLabel("claude")).toBe("Claude");
    expect(providerLabel("codex")).toBe("Codex");
    expect(providerLabel("other")).toBe("other");
  });

  it("keeps the order it is given and saves the whole list as shown after a move", () => {
    const settings: AccountSettings = { providers: { claude: { order: ["org/a"] }, codex: { order: ["gone", "chatgpt/Work"] } } };
    const full = fullOrder(settings, ["chatgpt/Work", "chatgpt/Zed", "key/1"], "codex");
    expect(full).toEqual(["gone", "chatgpt/Work", "chatgpt/Zed", "key/1"]);
    expect(moved(full, "key/1", "chatgpt/Work")).toEqual(["gone", "key/1", "chatgpt/Work", "chatgpt/Zed"]);
    expect(fullOrder(settings, ["org/b", "org/a"])).toEqual(["org/a", "org/b"]);
  });

  it("changes one provider's settings and leaves the other's", () => {
    const settings: AccountSettings = { providers: { claude: { order: ["org/a"] }, codex: { order: ["chatgpt/Work"], disabled: ["key/1"] } } };
    expect(withOrder(settings, ["key/1"], "codex").providers).toEqual({ claude: { order: ["org/a"] }, codex: { order: ["key/1"], disabled: ["key/1"] } });
    expect(withOrder(settings, ["org/b"]).providers).toEqual({ claude: { order: ["org/b"] }, codex: { order: ["chatgpt/Work"], disabled: ["key/1"] } });
    expect(withAction(settings, "enable", "key/1", "codex").providers).toEqual({ claude: { order: ["org/a"] }, codex: { order: ["chatgpt/Work"], disabled: [] } });
    expect(withAction(settings, "remove", "key/1", "codex").providers?.codex).toEqual({ order: ["chatgpt/Work"], disabled: [], removed: ["key/1"] });
    expect(withAction(settings, "disable", "org/a").providers?.claude).toEqual({ order: ["org/a"], disabled: ["org/a"] });
  });

  it("sends the provider with an order, an action, a sign-in and a key", async () => {
    const ok = () => json(200, {});
    const fake = fakeDaemon({
      "POST /api/accounts/order": ok,
      "POST /api/accounts/disable": ok,
      "POST /api/machines/:id/accounts/sign-in": ok,
      "POST /api/machines/:id/accounts/key": ok,
    });
    await saveOrder(["key/1"], "codex");
    await saveOrder(["org/a"]);
    await sendAction("disable", "key/1", "codex");
    await sendAction("disable", "org/a");
    await startSignIn("w 4");
    await startSignIn("w4", { provider: "codex", label: "Work" });
    await startSignIn("w4", { provider: "codex", label: "Work", device_auth: true });
    await addKey("w 4", { provider: "codex", id: "1", label: "Proxy", key: "sk", url: "https://x.dev/v1" });
    expect(fake.reads.map((c) => [c.url, c.body])).toEqual([
      ["/api/accounts/order", { provider: "codex", order: ["key/1"] }],
      ["/api/accounts/order", { provider: "claude", order: ["org/a"] }],
      ["/api/accounts/disable", { provider: "codex", identity: "key/1" }],
      ["/api/accounts/disable", { provider: "claude", identity: "org/a" }],
      ["/api/machines/w%204/accounts/sign-in", { provider: "claude" }],
      ["/api/machines/w4/accounts/sign-in", { provider: "codex", label: "Work" }],
      ["/api/machines/w4/accounts/sign-in", { provider: "codex", label: "Work", device_auth: true }],
      ["/api/machines/w%204/accounts/key", { provider: "codex", id: "1", label: "Proxy", key: "sk", url: "https://x.dev/v1" }],
    ]);
  });
});
