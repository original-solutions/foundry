import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, HIDDEN_BEFORE_FLAG, type ProjectFactory } from "./api";
import { factoryReads, factoryRefusalField, factorySwitch, hostRefusalField, overflowReads, overflowSwitch, parseLogins, pausedHostBlocks, pausedHostOff, sameLogins, saveFactoryPastHost, saveProjectFactory, saveProjectHost, showLogins } from "./projectApi";
import { json, mockFetch } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

describe("saveProjectFactory", () => {
  it("sends the whole setting with the login trimmed, and gives the setting the daemon answered", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
    expect(await saveProjectFactory("p1", { on: true, logins: [" bot "], paused: true })).toEqual({ on: true, logins: ["bot"], login: "bot", paused: true });
    expect(calls).toEqual([{ url: "/api/projects/p1/factory", method: "POST", body: { on: true, paused: true, logins: ["bot"] } }]);
  });

  it("sends a blank login as none, which takes the coordinator's default", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["fac-default"], login: "fac-default", paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, logins: ["  "], paused: false })).toEqual({ on: true, logins: ["fac-default"], login: "fac-default", paused: false });
    expect(calls[0].body).toEqual({ on: true, paused: false });
  });

  it("sends no login field at all when none is named, so a coordinator on the previous release reads a body it knows, and logins in order when some are", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["a"], login: "a", paused: false } }), json(200, { factory: { on: true, logins: ["a"], login: "a", paused: false } }), json(200, { factory: { on: true, logins: ["a", "b"], login: "a", paused: false } }));
    await saveProjectFactory("p1", { on: true, logins: [], paused: false });
    await saveProjectFactory("p1", { on: true, logins: [" ", ""], paused: false });
    await saveProjectFactory("p1", { on: true, logins: ["a", " b "], paused: false });
    for (const call of calls.slice(0, 2)) expect(Object.keys(call.body as object).sort()).toEqual(["on", "paused"]);
    expect(calls[2].body).toEqual({ on: true, paused: false, logins: ["a", "b"] });
  });

  it("gives the login sent in place of the daemon's placeholder when it says the answer is unreadable", async () => {
    mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, logins: [" bot2 "], paused: false })).toEqual({ on: true, logins: ["bot2"], login: "bot2", paused: false });
  });

  it("gives a blank login in place of the placeholder when none was sent and the daemon named none", async () => {
    mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, logins: [], paused: false })).toEqual({ on: true, logins: [], login: "", paused: false });
  });

  it("gives the default login the daemon named when no login was sent and the answer is unreadable", async () => {
    mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false }, default_login: "bot" }));
    expect(await saveProjectFactory("p1", { on: true, logins: [], paused: false })).toEqual({ on: true, logins: ["bot"], login: "bot", paused: false });
  });

  it("keeps the answer as it is when it says it is readable, even a login that spells the old placeholder", async () => {
    mockFetch(json(200, { unreadable: false, factory: { on: true, logins: [HIDDEN_BEFORE_FLAG], login: HIDDEN_BEFORE_FLAG, paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false })).toEqual({ on: true, logins: [HIDDEN_BEFORE_FLAG], login: HIDDEN_BEFORE_FLAG, paused: false });
  });

  it("reads the text of a daemon that predates the flag as an unreadable answer", async () => {
    mockFetch(json(200, { factory: { on: true, logins: [HIDDEN_BEFORE_FLAG, "rawphp"], login: HIDDEN_BEFORE_FLAG, paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, logins: ["tomkaczocha", "rawphp"], paused: false })).toEqual({ on: true, logins: ["tomkaczocha", "rawphp"], login: "tomkaczocha", paused: false });
  });

  it("gives the priority sent in place of the daemon's placeholder when the answer is unreadable", async () => {
    mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false, priority: "•••" } }));
    expect((await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false }, "high", { priority: "low" })).priority).toBe("high");
  });

  it("gives the priority the caller holds when the answer is unreadable and none was sent", async () => {
    mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false, priority: "•••" } }));
    expect((await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false }, undefined, { priority: "low" })).priority).toBe("low");
  });

  it("sends a priority when the caller gives one", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "high" } }));
    await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false }, "high");
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], priority: "high" });
  });

  it("sends no priority key when the caller gives none, even for a setting that holds one", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "low" } }));
    const held: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "low" };
    await saveProjectFactory("p1", held);
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"] });
    expect("priority" in (calls[0].body as object)).toBe(false);
  });

  it("sends two logins in order, and gives a hidden one back as the one sent at its position", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["•••", "rawphp"], login: "•••", paused: false }, unreadable: true }));
    expect(await saveProjectFactory("p1", { on: true, logins: [" tomkaczocha ", "rawphp", " "], paused: false })).toEqual({ on: true, logins: ["tomkaczocha", "rawphp"], login: "tomkaczocha", paused: false });
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["tomkaczocha", "rawphp"] });
  });

  it("reads an answer with no logins field, as a coordinator on the previous release gives a blank turn-on, as its one login", async () => {
    mockFetch(json(200, { factory: { on: true, login: "fac-default", paused: false } }), json(200, { factory: { on: false, login: "", paused: false } }), json(200, { unreadable: true, factory: { on: true, login: "•••", paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, logins: [], paused: false })).toEqual({ on: true, logins: ["fac-default"], login: "fac-default", paused: false });
    expect(await saveProjectFactory("p1", { on: false, logins: [], paused: false })).toEqual({ on: false, logins: [], login: "", paused: false });
    expect(await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false })).toEqual({ on: true, logins: ["bot"], login: "bot", paused: false });
  });

  it("throws the daemon's refusal", async () => {
    mockFetch(json(422, { error: "only https://github.com repos are in scope" }));
    await expect(saveProjectFactory("p1", { on: true, logins: [], paused: false })).rejects.toThrow("only https://github.com repos are in scope");
  });
});

describe("saveProjectFactory and the arbiter login", () => {
  const edit = { on: true, logins: ["bot"], paused: false, arbiter: "foundry-arbiter" };
  const held = { priority: "normal" as const, arbiter: "foundry-arbiter", director: "foundry-director" };

  it("sends no arbiter login, even one handed to it", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false } }));
    await saveProjectFactory("p1", edit);
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"] });
  });

  it("gives back no arbiter login when the answer is unreadable, even one handed to it or held", async () => {
    mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } }));
    const answer = await saveProjectFactory("p1", edit, undefined, held);
    expect("arbiter" in answer).toBe(false);
    expect(answer.director).toBe("foundry-director");
  });
});

describe("saveProjectFactory and the merge queue", () => {
  const edit = { on: true, logins: ["bot"], paused: false };
  const unreadable = () => json(200, { unreadable: true, factory: { ...edit, login: "•••", merge_queue: "•••", release_manager: false } });

  it("sends the mode and the Release Manager switch only when each is given, off and false too", async () => {
    const answer = () => json(200, { factory: { ...edit, login: "bot" } });
    const calls = mockFetch(answer(), answer(), answer());
    await saveProjectFactory("p1", edit);
    await saveProjectFactory("p1", { ...edit, merge_queue: "off" });
    await saveProjectFactory("p1", { ...edit, release_manager: false });
    expect(calls.map((c) => c.body)).toEqual([edit, { ...edit, merge_queue: "off" }, { ...edit, release_manager: false }]);
  });

  it("gives the mode sent, then the one held, in place of the daemon's placeholder", async () => {
    mockFetch(unreadable(), unreadable());
    expect((await saveProjectFactory("p1", { ...edit, merge_queue: "press" }, undefined, { merge_queue: "auto" })).merge_queue).toBe("press");
    const kept = await saveProjectFactory("p1", edit, undefined, { merge_queue: "auto" });
    expect(kept.merge_queue).toBe("auto");
    expect(kept.release_manager).toBe(false);
  });

  it("maps a refusal naming either to its field", () => {
    expect(factoryRefusalField("merge_queue")).toBe("merge_queue");
    expect(factoryRefusalField("release_manager")).toBe("release_manager");
  });
});

describe("saveProjectFactory and the allowed machines", () => {
  const edit = { on: true, logins: ["bot"], paused: false };
  const answer = { on: true, logins: ["bot"], login: "bot", paused: false };
  const unreadable = () => json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } });

  it("sends the machines only when they are given, an empty list included", async () => {
    const calls = mockFetch(json(200, { factory: { ...answer, machines: ["m1"] } }), json(200, { factory: answer }), json(200, { factory: answer }));
    expect((await saveProjectFactory("p1", { ...edit, machines: ["m1"] })).machines).toEqual(["m1"]);
    await saveProjectFactory("p1", { ...edit, machines: [] });
    await saveProjectFactory("p1", edit);
    expect(calls.map((c) => c.body)).toEqual([{ ...edit, machines: ["m1"] }, { ...edit, machines: [] }, edit]);
  });

  it("keeps the machines sent, else the ones held, when the answer is unreadable", async () => {
    mockFetch(unreadable(), unreadable(), unreadable());
    expect((await saveProjectFactory("p1", { ...edit, machines: ["m2"] }, undefined, { machines: ["m1"] })).machines).toEqual(["m2"]);
    expect((await saveProjectFactory("p1", { ...edit, machines: [] }, undefined, { machines: ["m1"] })).machines).toEqual([]);
    expect((await saveProjectFactory("p1", edit, undefined, { machines: ["m1"] })).machines).toEqual(["m1"]);
  });

  it("maps a refusal naming the machines to the machines field", () => {
    expect(factoryRefusalField("machines")).toBe("machines");
  });
});

describe("saveProjectFactory and the director login", () => {
  const unreadable = () => json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false, director: "•••" } });

  it("sends the director login trimmed only when one is given", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, director: "foundry-director" } }), json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false } }));
    await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false, director: " foundry-director " });
    await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false });
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], director: "foundry-director" });
    expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["bot"] });
  });

  it("keeps the director login the caller holds when the answer is unreadable and none was sent", async () => {
    mockFetch(unreadable());
    expect((await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false }, undefined, { priority: "normal", director: "foundry-director" })).director).toBe("foundry-director");
  });

  it("gives the director login sent, trimmed, in place of the one held when the answer is unreadable", async () => {
    mockFetch(unreadable());
    expect((await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false, director: " new-director " }, undefined, { priority: "normal", director: "foundry-director" })).director).toBe("new-director");
  });

  it("gives a cleared director login sent over the one held when the answer is unreadable", async () => {
    mockFetch(unreadable());
    expect((await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false, director: "" }, undefined, { priority: "normal", director: "foundry-director" })).director).toBe("");
  });

  it("never shows the daemon's placeholder as the director login when nothing is sent or held", async () => {
    mockFetch(unreadable());
    expect((await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false })).director).toBe("");
  });

  it("keeps the director login past a paused overflow host", async () => {
    mockFetch(unreadable());
    expect((await saveFactoryPastHost("p1", undefined, { on: true, logins: ["bot"] }, { on: true, logins: ["bot"], paused: false }, { priority: "normal", director: "foundry-director" })).director).toBe("foundry-director");
  });

  it("maps a refusal naming the director to the director field", () => {
    expect(factoryRefusalField("director")).toBe("director");
  });
});

describe("parseLogins and showLogins", () => {
  it("splits on commas and spaces, drops blanks and keeps the order", () => {
    expect(parseLogins(" tomkaczocha,rawphp  bot ,, ")).toEqual(["tomkaczocha", "rawphp", "bot"]);
    expect(parseLogins("  ")).toEqual([]);
  });

  it("shows the logins in order, separated by a comma and a space", () => {
    expect(showLogins(["tomkaczocha", "rawphp"])).toBe("tomkaczocha, rawphp");
    expect(showLogins([])).toBe("");
  });
});

describe("saveProjectHost", () => {
  it("sends the whole host with the templates trimmed and no login, and gives the host answered", async () => {
    const calls = mockFetch(json(200, { host: { kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "t", gate_template: "g" } }));
    const answer = await saveProjectHost("p1", { on: true, paused: false, template: " t ", gate_template: " g " });
    expect(calls).toEqual([{ url: "/api/projects/p1/host", method: "POST", body: { kind: "vims", on: true, paused: false, template: "t", gate_template: "g" } }]);
    expect(answer).toMatchObject({ on: true, login: "tomkaczocha", template: "t" });
  });

  it("raises the coordinator's refusal with its text", async () => {
    mockFetch(json(409, { error: "the edit breaks a project rule: cannot have vims on with a blank template" }));
    await expect(saveProjectHost("p1", { on: true, paused: false, template: "", gate_template: "" })).rejects.toThrow("cannot have vims on with a blank template");
  });
});

describe("hostRefusalField", () => {
  it("maps the key the daemon sends to the field of the block", () => {
    expect(hostRefusalField("gate_template")).toBe("gate");
    expect(hostRefusalField("template")).toBe("template");
    expect(hostRefusalField("factory")).toBe("fleet");
    expect(hostRefusalField("login")).toBe("login");
    expect(hostRefusalField("on")).toBe("vims");
    expect(hostRefusalField("paused")).toBe("paused");
  });

  it("maps no key, or one the block has no row for, to none, which the page shows at the top of the block", () => {
    expect(hostRefusalField(undefined)).toBeUndefined();
    expect(hostRefusalField("")).toBeUndefined();
    expect(hostRefusalField("owners")).toBeUndefined();
    expect(hostRefusalField("kind")).toBeUndefined();
    expect(hostRefusalField("cannot have vims on with a blank template")).toBeUndefined();
  });
});

describe("factoryRefusalField", () => {
  it("maps the key the daemon sends to the field of the project's factory setting", () => {
    expect(factoryRefusalField("logins")).toBe("logins");
    expect(factoryRefusalField("login")).toBe("logins");
    expect(factoryRefusalField("on")).toBe("on");
    expect(factoryRefusalField("paused")).toBe("paused");
    expect(factoryRefusalField("priority")).toBe("priority");
  });

  it("maps no key, or one the setting has no field for, to none, and never reads words", () => {
    expect(factoryRefusalField(undefined)).toBeUndefined();
    expect(factoryRefusalField("")).toBeUndefined();
    expect(factoryRefusalField("template")).toBeUndefined();
    expect(factoryRefusalField("a login is letters, digits, - and _")).toBeUndefined();
  });
});

describe("a refusal's field", () => {
  it("lands on the ApiError the daemon's answer raises, and is absent when the daemon names none", async () => {
    mockFetch(json(409, { error: "the edit breaks a project rule: no", field: "template" }), json(409, { error: "the edit breaks a project rule: no" }), json(422, { error: "no", field: 7 }));
    const edit = { on: true, paused: false, template: "", gate_template: "" };
    const named = await saveProjectHost("p1", edit).catch((e: unknown) => e);
    expect(named).toBeInstanceOf(ApiError);
    expect((named as ApiError).field).toBe("template");
    expect((named as ApiError).status).toBe(409);
    const unnamed = await saveProjectHost("p1", edit).catch((e: unknown) => e);
    expect((unnamed as ApiError).field).toBeUndefined();
    const odd = await saveProjectHost("p1", edit).catch((e: unknown) => e);
    expect((odd as ApiError).field).toBeUndefined();
  });
});

describe("the Factory and Overflow to Vims switches", () => {
  it("reads the Factory switch on only while on and not paused", () => {
    expect(factoryReads({ on: true, paused: false })).toBe(true);
    expect(factoryReads({ on: true, paused: true })).toBe(false);
    expect(factoryReads({ on: false, paused: false })).toBe(false);
    expect(factoryReads({ on: false, paused: true })).toBe(false);
  });

  it("turns the Factory switch on as on and not paused, and off as paused with on kept", () => {
    expect(factorySwitch({ on: false, paused: false }, true)).toEqual({ on: true, paused: false });
    expect(factorySwitch({ on: true, paused: true }, true)).toEqual({ on: true, paused: false });
    expect(factorySwitch({ on: true, paused: false }, false)).toEqual({ on: true, paused: true });
    expect(factorySwitch({ on: false, paused: false }, false)).toEqual({ on: false, paused: true });
  });

  it("reads Overflow to Vims on only while on and not paused", () => {
    expect(overflowReads({ on: true, paused: false })).toBe(true);
    expect(overflowReads({ on: true, paused: true })).toBe(false);
    expect(overflowReads({ on: false, paused: false })).toBe(false);
  });

  it("turns Overflow to Vims on as on and not paused, and off as neither", () => {
    expect(overflowSwitch(true)).toEqual({ on: true, paused: false });
    expect(overflowSwitch(false)).toEqual({ on: false, paused: false });
  });
});

describe("a Vims host stored on and paused", () => {
  const paused = { on: true, paused: true };
  const stored = { on: true, logins: ["ops"] };

  it("blocks a factory edit that is on and changes the logins, or turns the factory on, as the daemon's login rule does", () => {
    expect(pausedHostBlocks(paused, stored, { on: true, logins: ["ops", "bot"] })).toBe(true);
    expect(pausedHostBlocks(paused, { on: false, logins: ["ops"] }, { on: true, logins: ["ops"] })).toBe(true);
  });

  it("does not block an edit that keeps the logins, compared trimmed and in any case, or one that leaves the factory off", () => {
    expect(pausedHostBlocks(paused, stored, { on: true, logins: [" OPS "] })).toBe(false);
    expect(pausedHostBlocks(paused, stored, { on: false, logins: ["ops", "bot"] })).toBe(false);
  });

  it("blocks nothing while the host is off, or on and not paused, or not stored", () => {
    const next = { on: true, logins: ["ops", "bot"] };
    expect(pausedHostBlocks({ on: false, paused: true }, stored, next)).toBe(false);
    expect(pausedHostBlocks({ on: false, paused: false }, stored, next)).toBe(false);
    expect(pausedHostBlocks({ on: true, paused: false }, stored, next)).toBe(false);
    expect(pausedHostBlocks(undefined, stored, next)).toBe(false);
  });

  it("is turned off as Overflow to Vims off, with its templates kept", () => {
    expect(pausedHostOff({ template: "tpl", gate_template: "gate-tpl" })).toEqual({ on: false, paused: false, template: "tpl", gate_template: "gate-tpl" });
  });

  it("is turned off before a factory edit it would block, and the factory edit is not sent when that is refused", async () => {
    const host = { kind: "vims" as const, on: true, paused: true, login: "ops", template: "tpl", gate_template: "gate-tpl" };
    const calls = mockFetch(json(200, { host: { ...host, on: false, paused: false } }), json(200, { factory: { on: true, logins: ["ops", "bot"], login: "ops", paused: false, priority: "normal" } }));
    await saveFactoryPastHost("p2", host, stored, { on: true, paused: false, logins: ["ops", "bot"] });
    expect(calls.map((c) => [c.url, c.body])).toEqual([
      ["/api/projects/p2/host", { kind: "vims", on: false, paused: false, template: "tpl", gate_template: "gate-tpl" }],
      ["/api/projects/p2/factory", { on: true, paused: false, logins: ["ops", "bot"] }],
    ]);
    const refused = mockFetch(json(409, { error: "the edit breaks a project rule: a reason", field: "on" }));
    await expect(saveFactoryPastHost("p2", host, stored, { on: true, paused: false, logins: ["ops", "bot"] })).rejects.toThrow(/a reason/);
    expect(refused.map((c) => c.url)).toEqual(["/api/projects/p2/host"]);
  });

  it("is left alone by a factory edit it does not block", async () => {
    const host = { kind: "vims" as const, on: true, paused: true, login: "ops", template: "tpl", gate_template: "gate-tpl" };
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: true, priority: "normal" } }));
    await saveFactoryPastHost("p2", host, stored, { on: true, paused: true, logins: ["ops"] });
    expect(calls.map((c) => c.url)).toEqual(["/api/projects/p2/factory"]);
  });
});

describe("a Vims host stored on and paused, and the factory's logins the Vims login alone", () => {
  const paused = { on: true, paused: true };
  const off = { on: false, logins: ["ops"] };

  it("does not block a factory edit whose one login is the fleet's Vims login, compared trimmed and in any case, as the daemon's exemption does", () => {
    expect(pausedHostBlocks(paused, off, { on: true, logins: [" OPS "] }, "ops")).toBe(false);
    expect(pausedHostBlocks(paused, { on: true, logins: ["bot"] }, { on: true, logins: ["ops"] }, " Ops ")).toBe(false);
  });

  it("still blocks when the logins are more than the Vims login, another login, or the fleet has no Vims login", () => {
    expect(pausedHostBlocks(paused, off, { on: true, logins: ["ops", "bot"] }, "ops")).toBe(true);
    expect(pausedHostBlocks(paused, off, { on: true, logins: ["bot"] }, "ops")).toBe(true);
    expect(pausedHostBlocks(paused, off, { on: true, logins: ["ops"] }, "")).toBe(true);
    expect(pausedHostBlocks(paused, off, { on: true, logins: ["ops"] }, undefined)).toBe(true);
  });

  it("sends only the factory edit when it turns the factory on with the Vims login alone", async () => {
    const host = { kind: "vims" as const, on: true, paused: true, login: "ops", template: "tpl", gate_template: "gate-tpl" };
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" } }));
    await saveFactoryPastHost("p2", host, off, { on: true, paused: false, logins: ["ops"] }, {}, "ops");
    expect(calls.map((c) => c.url)).toEqual(["/api/projects/p2/factory"]);
  });
});

describe("one login comparison, trimmed and in any case, as the daemon's", () => {
  it("reads logins that differ only in spaces or case as the same, and a changed order or count as changed", () => {
    expect(sameLogins([" OPS ", "Bot"], ["ops", "bot"])).toBe(true);
    expect(sameLogins(["ops", "bot"], ["bot", "ops"])).toBe(false);
    expect(sameLogins(["ops"], ["ops", "bot"])).toBe(false);
  });

  it("agrees with pausedHostBlocks: logins that differ only in case need no host turned off", () => {
    const paused = { on: true, paused: true };
    const stored = { on: true, logins: ["ops"] };
    const next = { on: true, logins: ["OPS"] };
    expect(sameLogins(stored.logins, next.logins)).toBe(true);
    expect(pausedHostBlocks(paused, stored, next)).toBe(false);
  });
});

describe("saveProjectFactory and the project's build workflow", () => {
  const answer = (extra: object = {}) => json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, ...extra } });

  it("sends the builder only when given, empty meaning factory-build", async () => {
    const calls = mockFetch(answer({ builder: "quick-build" }), answer(), answer({ builder: "quick-build" }));
    await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false, builder: "quick-build" });
    await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false, builder: "" });
    await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false });
    expect(calls.map((c) => (c.body as { builder?: string }).builder)).toEqual(["quick-build", "", undefined]);
  });

  it("keeps the builder sent, or the one held, when the answer is unreadable", async () => {
    const unreadable = () => json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } });
    mockFetch(unreadable(), unreadable());
    const sent = await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false, builder: "quick-build" });
    expect(sent.builder ?? "").toBe("quick-build");
    const held = await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false }, undefined, { builder: "quick-build" });
    expect(held.builder ?? "").toBe("quick-build");
  });

  it("maps a refusal naming the builder to that field", () => {
    expect(factoryRefusalField("builder")).toBe("builder");
  });
});

describe("saveProjectFactory and the project's council review", () => {
  const answer = (extra: object = {}) => json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, ...extra } });
  const edit = { on: true, logins: ["bot"], paused: false };

  it("sends the value only when given, empty meaning the default", async () => {
    const calls = mockFetch(answer({ council_gate: "advises" }), answer(), answer({ council_gate: "advises" }));
    await saveProjectFactory("p1", { ...edit, council_gate: "advises" });
    await saveProjectFactory("p1", { ...edit, council_gate: "" });
    await saveProjectFactory("p1", edit);
    expect(calls.map((c) => (c.body as { council_gate?: string }).council_gate)).toEqual(["advises", "", undefined]);
  });

  it("keeps the value sent, or the one held, when the answer is unreadable", async () => {
    const unreadable = () => json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } });
    mockFetch(unreadable(), unreadable());
    const sent = await saveProjectFactory("p1", { ...edit, council_gate: "off" });
    expect(sent.council_gate ?? "").toBe("off");
    const held = await saveProjectFactory("p1", edit, undefined, { council_gate: "advises" });
    expect(held.council_gate ?? "").toBe("advises");
  });

  it("maps a refusal naming the value to that field", () => {
    expect(factoryRefusalField("council_gate")).toBe("council_gate");
  });
});

describe("saveProjectFactory and asking the council first", () => {
  const answer = (extra: object = {}) => json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, ...extra } });
  const edit = { on: true, logins: ["bot"], paused: false };

  it("sends the switch only when given, off included", async () => {
    const calls = mockFetch(answer({ council_first: true }), answer(), answer({ council_first: true }));
    await saveProjectFactory("p1", { ...edit, council_first: true });
    await saveProjectFactory("p1", { ...edit, council_first: false });
    await saveProjectFactory("p1", edit);
    expect(calls.map((c) => (c.body as { council_first?: boolean }).council_first)).toEqual([true, false, undefined]);
  });

  it("keeps the switch sent, or the one held, when the answer is unreadable", async () => {
    const unreadable = (extra: object = {}) => json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false, ...extra } });
    mockFetch(unreadable({ council_first: true }), unreadable(), unreadable({ council_first: true }));
    expect((await saveProjectFactory("p1", { ...edit, council_first: false }, undefined, { council_first: true })).council_first).toBe(false);
    expect((await saveProjectFactory("p1", edit, undefined, { council_first: true })).council_first).toBe(true);
    expect((await saveProjectFactory("p1", edit)).council_first).toBe(true);
  });

  it("maps a refusal naming the switch to that field", () => {
    expect(factoryRefusalField("council_first")).toBe("council_first");
  });
});

describe("saveProjectFactory and the project's model and effort", () => {
  const answer = (extra: object = {}) => json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, ...extra } });
  const unreadable = () => json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } });

  it("sends the model and effort trimmed only when given, empty meaning the fleet's", async () => {
    const calls = mockFetch(answer({ model: "sonnet", effort: "low" }), answer());
    await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false, model: " sonnet ", effort: "low" });
    await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false, model: "", effort: "" });
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], model: "sonnet", effort: "low" });
    expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["bot"], model: "", effort: "" });
  });

  it("leaves both out when neither is given", async () => {
    const calls = mockFetch(answer());
    await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false });
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"] });
  });

  it("keeps what was sent, else what the caller holds, when the answer is unreadable", async () => {
    mockFetch(unreadable(), unreadable());
    const sent = await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false, model: "sonnet" }, undefined, { model: "opus", effort: "max" });
    expect([sent.model, sent.effort]).toEqual(["sonnet", "max"]);
    const held = await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false });
    expect([held.model ?? "", held.effort ?? ""]).toEqual(["", ""]);
  });

  it("maps a refusal naming the model or the effort to that field", () => {
    expect(factoryRefusalField("model")).toBe("model");
    expect(factoryRefusalField("effort")).toBe("effort");
  });
});
