import { afterEach, describe, expect, it, vi } from "vitest";
import { HIDDEN } from "./api";
import { saveProjectFactory } from "./projectApi";
import { json, mockFetch } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

describe("saveProjectFactory", () => {
  it("sends the whole setting with the login trimmed, and gives the setting the daemon answered", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, login: "bot", paused: true } }));
    expect(await saveProjectFactory("p1", { on: true, login: " bot ", paused: true })).toEqual({ on: true, login: "bot", paused: true });
    expect(calls).toEqual([{ url: "/api/projects/p1/factory", method: "POST", body: { on: true, paused: true, login: "bot" } }]);
  });

  it("sends a blank login as none, which takes the coordinator's default", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, login: "fac-default", paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, login: "  ", paused: false })).toEqual({ on: true, login: "fac-default", paused: false });
    expect(calls[0].body).toEqual({ on: true, paused: false, login: null });
  });

  it("gives the login sent in place of the daemon's placeholder for one it could not read", async () => {
    mockFetch(json(200, { factory: { on: true, login: HIDDEN, paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, login: " bot2 ", paused: false })).toEqual({ on: true, login: "bot2", paused: false });
  });

  it("gives a blank login in place of the placeholder when none was sent", async () => {
    mockFetch(json(200, { factory: { on: true, login: HIDDEN, paused: false } }));
    expect(await saveProjectFactory("p1", { on: true, login: "", paused: false })).toEqual({ on: true, login: "", paused: false });
  });

  it("throws the daemon's refusal", async () => {
    mockFetch(json(422, { error: "only https://github.com repos are in scope" }));
    await expect(saveProjectFactory("p1", { on: true, login: "", paused: false })).rejects.toThrow("only https://github.com repos are in scope");
  });
});
