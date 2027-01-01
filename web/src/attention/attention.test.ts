import { afterEach, describe, expect, it, vi } from "vitest";
import { browserZone, slotText } from "../scheduleApi";
import { fakeDaemon, json } from "../test-utils";
import { allAttention, type AttentionKind } from "./attention";

const INSTANT = "2026-12-17T03:00:00.000Z";
const LOCAL = slotText(Date.parse(INSTANT), browserZone());

afterEach(() => vi.unstubAllGlobals());

describe("allAttention: a spent GitHub limit in local time", () => {
  it("shows each instant in an item's what and todo in the browser's time zone", async () => {
    const item = {
      id: "factory_idle:p1",
      kind: "factory_idle",
      project: "p1",
      machine: "m1",
      machine_name: "w1",
      what: `GitHub's REST limit for softfac-bot is spent until ${INSTANT}`,
      todo: `Wait until ${INSTANT}`,
      terminal: null,
      issue_url: null,
      pr_url: null,
      retryable: false,
    };
    fakeDaemon({ "/api/attention": () => json(200, { items: [item] }) });
    const [got] = (await allAttention()).items;
    expect(got!.what).toBe(`GitHub's REST limit for softfac-bot is spent until ${LOCAL}`);
    expect(got!.todo).toBe(`Wait until ${LOCAL}`);
    expect(got!.id).toBe(item.id);
  });
});

describe("allAttention: an item's title and detail in local time", () => {
  const base = {
    id: "run_stuck:p1:7",
    kind: "run_stuck",
    project: "p1",
    machine: "m1",
    machine_name: "w1",
    todo: "Open the run",
    terminal: null,
    issue_url: null,
    pr_url: null,
    retryable: false,
  };

  it("shows each instant in an item's title and detail in the browser's time zone", async () => {
    const item = {
      ...base,
      what: `The factory's run of foundry#7 is stuck: GitHub's REST limit is spent until ${INSTANT}`,
      title: `The factory's run of foundry#7 is stuck since ${INSTANT}`,
      detail: `GitHub's REST limit is spent until ${INSTANT}`,
    };
    fakeDaemon({ "/api/attention": () => json(200, { items: [item] }) });
    const [got] = (await allAttention()).items;
    expect(got!.title).toBe(`The factory's run of foundry#7 is stuck since ${LOCAL}`);
    expect(got!.detail).toBe(`GitHub's REST limit is spent until ${LOCAL}`);
  });

  it("leaves an item's title and detail absent when the daemon sends neither", async () => {
    const item = { ...base, what: `The factory's run of foundry#7 is stuck: spent until ${INSTANT}` };
    fakeDaemon({ "/api/attention": () => json(200, { items: [item] }) });
    const [got] = (await allAttention()).items;
    expect(got).not.toHaveProperty("title");
    expect(got).not.toHaveProperty("detail");
  });

  it("leaves an item's detail absent when the daemon sends a title alone", async () => {
    const item = { ...base, what: `Stuck since ${INSTANT}`, title: `Stuck since ${INSTANT}` };
    fakeDaemon({ "/api/attention": () => json(200, { items: [item] }) });
    const [got] = (await allAttention()).items;
    expect(got!.title).toBe(`Stuck since ${LOCAL}`);
    expect(got).not.toHaveProperty("detail");
  });
});

describe("allAttention: the session key items", () => {
  const RISK = "a key in a session's environment can be copied and spends the whole pool until it is replaced everywhere";

  it.each([
    ["gateway_refuses_keys", "Gateway refuses session keys", "this machine is not enrolled with the gateway"],
    ["static_key_in_use", "Sessions use the static gateway key", RISK],
  ] as const satisfies readonly (readonly [AttentionKind, string, string])[])("keeps a %s item's kind, title and detail as the daemon sent them", async (kind, title, detail) => {
    const item = {
      id: `${kind}:m1`,
      kind,
      project: null,
      machine: "m1",
      machine_name: "w1",
      what: `${title}: ${detail}`,
      title,
      detail,
      todo: "Check the gateway",
      terminal: null,
      issue_url: null,
      pr_url: null,
      retryable: false,
    };
    fakeDaemon({ "/api/attention": () => json(200, { items: [item] }) });
    expect((await allAttention()).items).toEqual([item]);
  });
});

describe("allAttention: a removed machine not revoked at the gateway", () => {
  it("passes the item through with its kind, title and detail", async () => {
    const item = {
      id: "removed_machine_not_revoked:m9",
      kind: "removed_machine_not_revoked",
      project: null,
      machine: "m1",
      machine_name: "w1",
      what: "Removed machine not revoked at the gateway: m9 is still enrolled at the gateway",
      title: "Removed machine not revoked at the gateway",
      detail: "m9 is still enrolled at the gateway",
      todo: "Revoke m9 on the gateway",
      terminal: null,
      issue_url: null,
      pr_url: null,
      retryable: false,
    };
    fakeDaemon({ "/api/attention": () => json(200, { items: [item] }) });
    expect((await allAttention()).items).toEqual([item]);
  });
});

describe("allAttention: dismissed items", () => {
  const one = (id: string) => ({ id, kind: "factory_idle", project: "p1", machine: null, machine_name: null, what: "demo factory is idle: no login", todo: "Set a login", terminal: null, issue_url: null, pr_url: null, retryable: false });

  it("come after the others, marked", async () => {
    fakeDaemon({ "/api/attention": () => json(200, { items: [one("a")], dismissed: [one("b")] }) });
    expect((await allAttention()).items.map((i) => [i.id, i.dismissed])).toEqual([["a", undefined], ["b", true]]);
  });

  it("are none from a Foundry that does not send them", async () => {
    fakeDaemon({ "/api/attention": () => json(200, { items: [one("a")] }) });
    expect((await allAttention()).items.map((i) => i.id)).toEqual(["a"]);
  });
});
