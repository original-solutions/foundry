import { QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { json } from "./test-utils";
import { makeWorkspace, whereOf } from "./launch";

afterEach(() => vi.unstubAllGlobals());

describe("whereOf", () => {
  it("reads an absent machine as this machine, \"choose\" as a choice and any other as that machine", () => {
    expect(whereOf(undefined)).toEqual({ on: "here" });
    expect(whereOf("choose")).toEqual({ on: "choose" });
    expect(whereOf("m2")).toEqual({ on: "machine", machine: "m2" });
  });
});

describe("makeWorkspace", () => {
  it("sends the workspace to where the input says, with the model and prompt only when Foundry chooses", async () => {
    const sent: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        if (url === "/api/workspaces") {
          sent.push(JSON.parse(String(init.body)));
          return json(201, { id: "w1" });
        }
        return json(201, { id: "s1" });
      }),
    );
    const client = new QueryClient();
    const base = { project: "p1", base: "main", model: "opus", prompt: "go" };
    await makeWorkspace({ ...base, name: "a", where: { on: "here" } }, client);
    await makeWorkspace({ ...base, name: "b", where: { on: "machine", machine: "m2" } }, client);
    await makeWorkspace({ ...base, name: "c", where: { on: "choose" } }, client);
    expect(sent).toEqual([
      { project: "p1", base: "main", name: "a" },
      { project: "p1", base: "main", name: "b", machine: "m2" },
      { project: "p1", base: "main", name: "c", machine: "choose", model: "opus", prompt: "go" },
    ]);
  });
});
