import { QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { placementsKey } from "./api";
import { json } from "./test-utils";
import { makeWorkspace, SessionNotStarted, whereOf, withPaths } from "./launch";

afterEach(() => vi.unstubAllGlobals());

const input = { project: "p1", base: "", name: "look at this", where: { on: "here" as const }, model: "opus", prompt: "Look at this" };

/** Stubs `fetch` with `answers` in order and records each request's url and method. */
function stub(...answers: Response[]) {
  const calls: { url: string; method: string }[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      calls.push({ url, method: init.method ?? "GET" });
      return answers.shift() ?? json(500, { error: "unexpected request" });
    }),
  );
  return calls;
}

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

describe("makeWorkspace when the answer to its create breaks off", () => {
  const cutOff = (status: number) => new Response(new ReadableStream({ start: (body) => body.error(new TypeError("network error")) }), { status });

  it("says a 201's workspace was made and starts no session, so the box does not offer to make it again", async () => {
    const calls = stub(cutOff(201));
    const error = await makeWorkspace({ ...input, then: ["look at this 2"] }, new QueryClient()).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SessionNotStarted);
    expect((error as Error).message).toBe("The workspace was made, but the answer to its create broke off: network error. Its session did not start.");
    expect(calls.map((c) => c.url)).toEqual(["/api/workspaces"]);
  });

  it("reads the waiting list again for a 202, where the request waits if it was taken", async () => {
    const calls = stub(cutOff(202));
    const client = new QueryClient();
    const read = vi.spyOn(client, "invalidateQueries");
    expect(await makeWorkspace({ ...input, where: { on: "choose" } }, client)).toEqual({ session: null, warning: null });
    expect(read).toHaveBeenCalledWith({ queryKey: placementsKey });
    expect(calls.map((c) => c.url)).toEqual(["/api/workspaces"]);
  });

  it("fails as before when the reply that broke off was a refusal", async () => {
    stub(cutOff(500));
    await expect(makeWorkspace(input, new QueryClient())).rejects.toThrow("network error");
  });
});

describe("withPaths", () => {
  it("is the task alone when there are no paths", () => {
    expect(withPaths("Fix it", [])).toBe("Fix it");
  });

  it("puts the paths after the task, a blank line between, a space between paths", () => {
    expect(withPaths("Fix it", ["/a/x.png", "/a/y.pdf"])).toBe("Fix it\n\n/a/x.png /a/y.pdf");
  });
});

describe("makeWorkspace with files", () => {
  it("sends each file in order before the session starts, then starts it on the task and the paths", async () => {
    const bodies: unknown[] = [];
    const calls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        calls.push(`${init.method} ${url}`);
        if (url === "/api/workspaces") return json(201, { id: "w9" });
        if (url.includes("/files?name=a.png")) return json(201, { path: "/data/w9/a.png" });
        if (url.includes("/files?name=b.pdf")) return json(201, { path: "/data/w9/b.pdf" });
        bodies.push(JSON.parse(String(init.body)));
        return json(201, { id: "s9" });
      }),
    );
    const files = [new File(["a"], "a.png"), new File(["b"], "b.pdf")];
    const result = await makeWorkspace({ ...input, files }, new QueryClient());
    expect(calls).toEqual(["POST /api/workspaces", "POST /api/workspaces/w9/files?name=a.png", "POST /api/workspaces/w9/files?name=b.pdf", "POST /api/workspaces/w9/sessions"]);
    expect(bodies).toEqual([{ model: "opus", prompt: "Look at this\n\n/data/w9/a.png /data/w9/b.pdf" }]);
    expect(result.session).toBe("s9");
  });

  it("makes the workspace under the name given, whatever the paths", async () => {
    const bodies: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        if (url === "/api/workspaces") {
          bodies.push(JSON.parse(String(init.body)));
          return json(201, { id: "w9" });
        }
        if (url.includes("/files")) return json(201, { path: "/very/long/path/shot.png" });
        return json(201, { id: "s9" });
      }),
    );
    await makeWorkspace({ ...input, files: [new File(["a"], "shot.png")] }, new QueryClient());
    expect(bodies).toEqual([{ project: "p1", base: "", name: "look at this" }]);
  });

  it("starts no session when a send fails, and says which file and why", async () => {
    const calls = stub(json(201, { id: "w9" }), json(500, { error: "disk full" }));
    const error = await makeWorkspace({ ...input, files: [new File(["a"], "a.png"), new File(["b"], "b.png")] }, new QueryClient()).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SessionNotStarted);
    expect((error as Error).message).toBe("The workspace was made, but a.png could not be sent: disk full. Its session did not start.");
    expect(calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces/w9/files?name=a.png"]);
  });

  it("names the file whose send failed when an earlier one was sent, and adds the workspace's warning after", async () => {
    const calls = stub(json(201, { id: "w9", warning: "its setup did not start" }), json(201, { path: "/data/w9/a.png" }), json(500, { error: "disk full" }));
    const error = await makeWorkspace({ ...input, files: [new File(["a"], "a.png"), new File(["b"], "b.png")] }, new QueryClient()).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SessionNotStarted);
    expect((error as Error).message).toBe("The workspace was made, but b.png could not be sent: disk full. Its session did not start. Also: its setup did not start");
    expect(calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces/w9/files?name=a.png", "/api/workspaces/w9/files?name=b.png"]);
  });

  it("starts the session on the task alone when no files are given", async () => {
    const bodies: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        if (url === "/api/workspaces") return json(201, { id: "w9" });
        bodies.push(JSON.parse(String(init.body)));
        return json(201, { id: "s9" });
      }),
    );
    await makeWorkspace(input, new QueryClient());
    expect(bodies).toEqual([{ model: "opus", prompt: "Look at this" }]);
  });
});
