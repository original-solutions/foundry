import { afterEach, describe, expect, it, vi } from "vitest";
import { HIDDEN, type ProjectFactory } from "./api";
import { hostRefusalField, type HostSave, parseLogins, projectHost, saveProjectFactory, saveProjectHost, showLogins } from "./projectApi";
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

  it("gives the login sent in place of the daemon's placeholder for one it could not read", async () => {
    mockFetch(json(200, { factory: { on: true, logins: [HIDDEN], login: HIDDEN, paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, logins: [" bot2 "], paused: false })).toEqual({ on: true, logins: ["bot2"], login: "bot2", paused: false });
  });

  it("gives a blank login in place of the placeholder when none was sent", async () => {
    mockFetch(json(200, { factory: { on: true, logins: [HIDDEN], login: HIDDEN, paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, logins: [], paused: false })).toEqual({ on: true, logins: [], login: "", paused: false });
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
    const calls = mockFetch(json(200, { factory: { on: true, logins: [HIDDEN, "rawphp"], login: HIDDEN, paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, logins: [" tomkaczocha ", "rawphp", " "], paused: false })).toEqual({ on: true, logins: ["tomkaczocha", "rawphp"], login: "tomkaczocha", paused: false });
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["tomkaczocha", "rawphp"] });
  });

  it("reads an answer with no logins field, as a coordinator on the previous release gives a blank turn-on, as its one login", async () => {
    mockFetch(json(200, { factory: { on: true, login: "fac-default", paused: false } }), json(200, { factory: { on: false, login: "", paused: false } }), json(200, { factory: { on: true, login: HIDDEN, paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, logins: [], paused: false })).toEqual({ on: true, logins: ["fac-default"], login: "fac-default", paused: false });
    expect(await saveProjectFactory("p1", { on: false, logins: [], paused: false })).toEqual({ on: false, logins: [], login: "", paused: false });
    expect(await saveProjectFactory("p1", { on: true, logins: ["bot"], paused: false })).toEqual({ on: true, logins: ["bot"], login: "bot", paused: false });
  });

  it("throws the daemon's refusal", async () => {
    mockFetch(json(422, { error: "only https://github.com repos are in scope" }));
    await expect(saveProjectFactory("p1", { on: true, logins: [], paused: false })).rejects.toThrow("only https://github.com repos are in scope");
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

describe("projectHost", () => {
  it("reads the host from the fleet switch and the Vims switch", () => {
    expect(projectHost(true, false)).toBe("fleet");
    expect(projectHost(false, true)).toBe("Vims");
    expect(projectHost(false, false)).toBe("none");
    expect(projectHost(true, true)).toBe("both");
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
  const reason = (text: string) => `the edit breaks a project rule: ${text}`;
  /** A save as the page sends it: which fields were edited, and the templates sent. */
  const save = (changed: Partial<HostSave["changed"]> = {}, template = "tpl", gate_template = "gate-tpl"): HostSave => ({ changed: { vims: false, template: false, gate: false, ...changed }, template, gate_template });
  const field = (text: string, s: HostSave = save({ vims: true })) => hostRefusalField(reason(text), s);

  it("maps a gate template reason to the gate template, before a template one", () => {
    expect(field("cannot turn vims on: the gate template does not exist on Vims")).toBe("gate");
    expect(field("cannot turn vims on: the gate template is retired")).toBe("gate");
    expect(field("cannot change the vims templates: the gate template does not have the project's repo as a source")).toBe("gate");
  });

  it("maps a template reason to the template", () => {
    expect(field("cannot have vims on with a blank template")).toBe("template");
    expect(field("cannot turn vims on: the template does not exist on Vims")).toBe("template");
    expect(field("cannot change the vims templates: Vims could not be asked, so what it has is not known; try again")).toBe("template");
  });

  it("puts a reason about turning off or changing the templates beside the switch when the switch was flipped", () => {
    expect(field("cannot turn Vims off or change its templates while the project has a run that has not ended", save({ vims: true }))).toBe("vims");
    expect(field("cannot turn Vims off or change its templates while a workspace of the project is still to be removed from Vims", save({ vims: true }))).toBe("vims");
    expect(field("cannot turn Vims off or change its templates while the project has a run that has not ended", save({ vims: true, template: true }))).toBe("vims");
  });

  it("puts that reason beside the template that changed when only a template did", () => {
    const text = "cannot turn Vims off or change its templates while a workspace of the project is still to be removed from Vims";
    expect(field(text, save({ template: true }))).toBe("template");
    expect(field(text, save({ gate: true }))).toBe("gate");
    expect(field(text, save({ template: true, gate: true }))).toBe("gate");
    expect(field(text, save())).toBe("vims");
  });

  it("puts the dash reason beside the sent template that starts with a dash, the gate first", () => {
    const text = "cannot change the vims templates: a template name starts with `-`";
    expect(field(text, save({ template: true }, "-t", "g"))).toBe("template");
    expect(field(text, save({ gate: true }, "t", "-g"))).toBe("gate");
    expect(field(text, save({}, "-t", "-g"))).toBe("gate");
    expect(field("cannot turn vims on: a template name starts with `-`", save({ vims: true }, "t", "-g"))).toBe("gate");
    expect(field(text, save({}, "t", "g"))).toBe("template");
  });

  it("maps a fleet switch reason to the fleet switch", () => {
    expect(field("cannot turn vims on while the fleet switch (factory:<project>) is on")).toBe("fleet");
    expect(field("cannot turn the fleet switch (factory:<project>) on while the Vims switch (host:<project>) is on")).toBe("fleet");
  });

  it("maps a login reason to the login", () => {
    expect(field("cannot turn vims on: this machine holds no github:<login> token for host:vims.login")).toBe("login");
    expect(field("cannot turn vims on while host:vims.login is blank")).toBe("login");
    expect(field("cannot edit a Vims project's login directly: turning Vims on writes it from host:vims.login")).toBe("login");
  });

  it("maps anything else to the Vims switch", () => {
    expect(field("cannot set a host setting for a repo whose owner is not in host:vims.owners")).toBe("vims");
    expect(field("cannot turn vims on while machine m1 speaks protocol 7, below 8")).toBe("vims");
    expect(field("cannot turn vims on while the protocol of machine m1 is not known")).toBe("vims");
    expect(field("cannot turn vims on while the project has a fleet run that has not ended")).toBe("vims");
    expect(field("cannot take an owner out of host:vims.owners while a project of that owner has vims on")).toBe("vims");
    expect(hostRefusalField("something unforeseen", save({ template: true }))).toBe("vims");
  });
});
