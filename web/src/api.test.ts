import { afterEach, describe, expect, it, vi } from "vitest";
import { answerDecision, ApiError, openDecision, resumeRun, type Skill, type SkillId, HIDDEN_BEFORE_FLAG, archiveWorkspace, saveFactorySettings, setIssueLabels, post, closeTerminal, searchIssues, createWorkspace, installUpdate, listMachines, sendFile, sendWorkspaceFile, digest, sessionBriefs, sessionTrail, thisMachine, unsettleSession, forgetSession, workspaceChanges, workspaceCommit, workspaceShipping } from "./api";
import { json, mockFetch } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const answer = (response: Response) => vi.stubGlobal("fetch", vi.fn(async () => response));

const reads = [
  ["briefs", () => sessionBriefs()],
  ["trail", () => sessionTrail("s1")],
  ["changes", () => workspaceChanges("w1")],
  ["shipping", () => workspaceShipping("w1")],
  ["machines", () => listMachines()],
  ["machine", () => thisMachine()],
] as const;

describe("archiveWorkspace", () => {
  it("gives back the factory sessions that held the archive up, beside the work it would lose", async () => {
    answer(json(409, { error: "archive refused: a factory session runs here", uncommitted: ["a.txt"], unpushed: [], submodules: [], detached: false, factory_sessions: ["s9"] }));
    expect(await archiveWorkspace("w1", false)).toEqual({ error: "archive refused: a factory session runs here", uncommitted: ["a.txt"], unpushed: [], submodules: [], detached: false, factory_sessions: ["s9"] });
  });

  it("gives back no factory sessions from an owner that does not name them", async () => {
    answer(json(409, { error: "archive refused", uncommitted: ["a.txt"], unpushed: [], submodules: [], detached: false }));
    expect(await archiveWorkspace("w1", false)).toEqual({ error: "archive refused", uncommitted: ["a.txt"], unpushed: [], submodules: [], detached: false, factory_sessions: [] });
  });
});

describe("resumeRun", () => {
  it.each([
    [undefined, undefined],
    ["  ", undefined],
    [" go on ", JSON.stringify({ message: "go on" })],
  ])("posts %j to the run's resume route as %j", async (message, body) => {
    const fetched = vi.fn<typeof fetch>(async () => json(200, { asked: true }));
    vi.stubGlobal("fetch", fetched);
    await resumeRun("o__r__1__1", message);
    expect(fetched.mock.calls.map(([url, init]) => [url, init?.method, init?.body])).toEqual([["/api/factory/runs/o__r__1__1/resume", "POST", body]]);
  });

  it("throws the route's refusal", async () => {
    answer(json(409, { error: "the run was resumed as o__r__1__2" }));
    await expect(resumeRun("o__r__1__1")).rejects.toMatchObject({ message: "the run was resumed as o__r__1__2", status: 409 });
  });
});

describe("unsettleSession", () => {
  it("posts to the session's unsettle route and gives back the terminal the owner opened", async () => {
    const fetched = vi.fn(async () => json(200, { terminal: "t9" }));
    vi.stubGlobal("fetch", fetched);
    expect(await unsettleSession("s 1")).toBe("t9");
    expect(fetched).toHaveBeenCalledWith("/api/sessions/s%201/unsettle", expect.objectContaining({ method: "POST", body: undefined }));
  });

  it.each([404, 409, 410, 500, 503])("refuses a %i with the owner's reason and its status", async (status) => {
    answer(json(status, { error: "The conversation is gone" }));
    const error = await unsettleSession("s1").catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).message).toBe("The conversation is gone");
    expect((error as ApiError).status).toBe(status);
  });
});

describe("forgetSession", () => {
  it("posts to the session's forget route with no body and resolves on a 204", async () => {
    const fetched = vi.fn(async () => new Response(null, { status: 204 }));
    vi.stubGlobal("fetch", fetched);
    await expect(forgetSession("s 1")).resolves.toBeUndefined();
    expect(fetched).toHaveBeenCalledWith("/api/sessions/s%201/forget", expect.objectContaining({ method: "POST", body: undefined }));
  });

  it("refuses a 503 with the owner's reason and its status", async () => {
    answer(json(503, { error: "machine-2 is not answering" }));
    const error = await forgetSession("s1").catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).message).toBe("machine-2 is not answering");
    expect((error as ApiError).status).toBe(503);
  });
});

describe("the reads", () => {
  it("each refuse with the daemon's text and its status", async () => {
    for (const [, read] of reads) {
      answer(json(404, { error: "not on this machine" }));
      const error = await read().catch((e: unknown) => e);
      expect(error).toBeInstanceOf(ApiError);
      expect((error as ApiError).message).toBe("not on this machine");
      expect((error as ApiError).status).toBe(404);
    }
  });

  it("each say the status in a sentence when the daemon's answer is not JSON", async () => {
    for (const [, read] of reads) {
      answer(new Response("Bad Gateway", { status: 502 }));
      const error = await read().catch((e: unknown) => e);
      expect((error as ApiError).message).toBe("The daemon answered 502 and gave no reason. Try again.");
      expect((error as ApiError).status).toBe(502);
    }
  });

  it("each say the status in a sentence when the daemon refuses with a null body", async () => {
    for (const [, read] of reads) {
      answer(new Response("null", { status: 503 }));
      const error = await read().catch((e: unknown) => e);
      expect(error).toBeInstanceOf(ApiError);
      expect(error).toMatchObject({ status: 503, message: "The daemon answered 503 and gave no reason. Try again." });
    }
  });

  it("give back what the daemon sent", async () => {
    answer(json(200, { s1: { title: "fix it", now: null } }));
    expect(await sessionBriefs()).toEqual({ s1: { title: "fix it", now: null } });
    answer(json(200, { steps: [{ kind: "done", text: "", at: 1 }] }));
    expect(await sessionTrail("s1")).toEqual([{ kind: "done", text: "", at: 1 }]);
    answer(json(200, { base: "main", commits: [], files: [] }));
    expect(await workspaceChanges("w1")).toEqual({ base: "main", commits: [], files: [] });
    answer(json(200, { id: "m1" }));
    expect(await thisMachine()).toBe("m1");
  });
});

describe("workspaceChanges, workspaceCommit and sessionTrail", () => {
  const reads = [
    ["workspaceChanges", () => workspaceChanges("w1"), "/api/workspaces/w1/changes", { base: "main", commits: [], files: [] }],
    ["workspaceCommit", () => workspaceCommit("w1", "a/b c"), "/api/workspaces/w1/commits/a%2Fb%20c", { base: "main", commits: [], files: [] }],
    ["sessionTrail", () => sessionTrail("s1"), "/api/sessions/s1/trail", { steps: [{ kind: "done", text: "", at: 1 }] }],
  ] as const;

  it("each post with no body, so another machine's workspace or session is carried to its owner", async () => {
    for (const [, read, path, answerWith] of reads) {
      const sent: { url: string; method?: string; body?: unknown }[] = [];
      vi.stubGlobal(
        "fetch",
        vi.fn(async (url: string, init: RequestInit = {}) => {
          sent.push({ url, method: init.method, body: init.body });
          return json(200, answerWith);
        }),
      );
      await read();
      expect(sent).toEqual([{ url: path, method: "POST", body: undefined }]);
    }
  });

  it("each refuse any status but 200 with the daemon's text and its status", async () => {
    for (const [, read] of reads) {
      for (const status of [201, 400, 404, 503, 504]) {
        answer(json(status, { error: "no such route" }));
        const error = await read().catch((e: unknown) => e);
        expect(error).toBeInstanceOf(ApiError);
        expect((error as ApiError).message).toBe("no such route");
        expect((error as ApiError).status).toBe(status);
      }
    }
  });
});

describe("workspaceShipping", () => {
  it("posts with no body, so another machine's workspace is carried to its owner, and gives back where the branch stands", async () => {
    const shipping = { branch: "fix-login", pushed: true, unpushed: 0, pr: null, unreachable: false };
    const sent: { url: string; method?: string; body?: unknown }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        sent.push({ url, method: init.method, body: init.body });
        return json(200, shipping);
      }),
    );

    expect(await workspaceShipping("w1")).toEqual(shipping);
    expect(sent).toEqual([{ url: "/api/workspaces/w1/pr", method: "POST", body: undefined }]);
  });

  it("refuses any status but 200, as an owner on an older build answers 400", async () => {
    for (const status of [201, 400, 503, 504]) {
      answer(json(status, { error: "no such route" }));
      const error = await workspaceShipping("w1").catch((e: unknown) => e);
      expect(error).toBeInstanceOf(ApiError);
      expect((error as ApiError).status).toBe(status);
    }
  });
});

describe.each([
  {
    name: "sendFile",
    send: (file: File) => sendFile("t1", file),
    url: "/api/terminals/t1/files?name=my%20shot.png",
    path: "/data/terminals/t1.files/my-shot.png",
    tooBig: "a file sent to a terminal is at most 25 MB",
  },
  {
    name: "sendWorkspaceFile",
    send: (file: File) => sendWorkspaceFile("w1", file),
    url: "/api/workspaces/w1/files?name=my%20shot.png",
    path: "/data/w1.files/my-shot.png",
    tooBig: "too big",
  },
])("$name", ({ send, url, path, tooBig }) => {
  it("posts the file itself as the body, its name in the query, and gives back the path it was kept at", async () => {
    const fetch = vi.fn<(url: string, init: RequestInit) => Promise<Response>>(async () => json(201, { path }));
    vi.stubGlobal("fetch", fetch);
    const file = new File(["png"], "my shot.png", { type: "image/png" });

    expect(await send(file)).toBe(path);
    expect(fetch).toHaveBeenCalledWith(url, { method: "POST", body: file });
    expect(fetch.mock.calls[0][1].body).toBe(file);
  });

  it("gives back a path with spaces as it came", async () => {
    answer(json(201, { path: " /data/my files/a shot.png " }));
    expect(await send(new File(["x"], "a shot.png"))).toBe(" /data/my files/a shot.png ");
  });

  it("refuses with the daemon's text, its status, its reason and its field", async () => {
    answer(json(413, { error: tooBig, reason: "too_big", field: "file" }));
    const error = await send(new File(["x"], "big.bin")).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect(error).toMatchObject({ message: tooBig, status: 413, reason: "too_big", field: "file" });
  });

  it("says the daemon could not be reached when the file never gets there", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    await expect(send(new File(["x"], "a.png"))).rejects.toThrow(`Can't reach the daemon at ${location.host}. Check your connection, then try again.`);
  });

  it.each([
    ["truncated JSON", '{"path":"/data/kept.png'],
    ["an empty body", ""],
    ["a null body", "null"],
    ["no path", '{"kept":"/data/kept.png"}'],
    ["a null path", '{"path":null}'],
    ["a path that is a number", '{"path":7}'],
    ["a path that is a list", '{"path":["/data/kept.png"]}'],
    ["an empty path", '{"path":""}'],
    ["a path of only whitespace", '{"path":" \\t\\n"}'],
  ])("fails on a 201 with %s, and does not repeat the body", async (_, body) => {
    answer(new Response(body, { status: 201 }));
    const error = await send(new File(["x"], "a.png")).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect(error).toMatchObject({ message: "The daemon's answer did not say where it kept the file. Try again.", status: 201 });
  });
});

describe("sendWorkspaceFile when cancelled", () => {
  it("passes the caller's signal to fetch, and fails with the abort while the answer is still arriving", async () => {
    const fetch = vi.fn(
      async (_url: string, init: RequestInit) =>
        new Response(new ReadableStream({ start: (body) => init.signal?.addEventListener("abort", () => body.error(new DOMException("aborted", "AbortError"))) }), { status: 201 }),
    );
    vi.stubGlobal("fetch", fetch);
    const stop = new AbortController();
    const sent = sendWorkspaceFile("w1", new File(["x"], "a.png"), stop.signal);
    await new Promise((settle) => setTimeout(settle, 0));
    stop.abort();
    await expect(sent).rejects.toMatchObject({ name: "AbortError" });
    expect(fetch.mock.calls[0][1].signal).toBe(stop.signal);
  });
});

describe("the machines", () => {
  it("are read with which one is this machine and whether each is online", async () => {
    const machines = { me: "m1", machines: [{ id: "m1", name: "studio", online: true }, { id: "m2", name: "laptop", online: false }] };
    answer(json(200, machines));
    expect(await listMachines()).toEqual(machines);
  });
});

describe("createWorkspace", () => {
  it("sends the machine's key only for a machine, and the model and prompt only for a choice", async () => {
    const sent: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init: RequestInit = {}) => {
        sent.push(JSON.parse(String(init.body)));
        return json(201, { id: "w1" });
      }),
    );
    await createWorkspace({ project: "p1", base: "main", name: "here", where: { on: "here" } });
    await createWorkspace({ project: "p1", base: "main", name: "there", where: { on: "machine", machine: "m2" } });
    await createWorkspace({ project: "p1", base: "main", name: "any", where: { on: "choose", model: "opus", prompt: "do it" } });
    await createWorkspace({ project: "p1", base: "main", name: "any2", where: { on: "choose", model: "opus" } });
    expect(sent).toEqual([
      { project: "p1", base: "main", name: "here" },
      { project: "p1", base: "main", name: "there", machine: "m2" },
      { project: "p1", base: "main", name: "any", machine: "choose", model: "opus", prompt: "do it" },
      { project: "p1", base: "main", name: "any2", machine: "choose", model: "opus" },
    ]);
    expect(Object.keys(sent[0] as object)).toEqual(["project", "base", "name"]);
    expect(Object.keys(sent[3] as object)).not.toContain("prompt");
  });
});

describe("createWorkspace on a pull request", () => {
  it("sends the pull request in place of the base, and the base when there is none", async () => {
    const sent: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init: RequestInit = {}) => {
        sent.push(JSON.parse(String(init.body)));
        return json(201, { id: "w1" });
      }),
    );
    await createWorkspace({ project: "p1", base: "", name: "pr-7", where: { on: "here" }, pr: 7 });
    await createWorkspace({ project: "p1", base: "", name: "pr-8", where: { on: "machine", machine: "m2" }, pr: 8 });
    await createWorkspace({ project: "p1", base: "", name: "issue-9", where: { on: "here" } });
    expect(sent).toEqual([
      { project: "p1", name: "pr-7", pr: 7 },
      { project: "p1", name: "pr-8", pr: 8, machine: "m2" },
      { project: "p1", base: "", name: "issue-9" },
    ]);
  });
});

describe("createWorkspace answers", () => {
  it("gives the machine a choice was made on, and none for a create that named where", async () => {
    answer(json(201, { id: "w1", machine: "m2" }));
    expect(await createWorkspace({ project: "p1", base: "main", name: "any", where: { on: "choose", model: "opus" } })).toEqual({ id: "w1", machine: "m2" });
    answer(json(201, { id: "w2", machine: "m2" }));
    expect(await createWorkspace({ project: "p1", base: "main", name: "there", where: { on: "machine", machine: "m2" } })).toEqual({ id: "w2" });
  });
});

describe("post", () => {
  it("passes the caller's signal to fetch", async () => {
    const fetch = vi.fn(async () => json(200, {}));
    vi.stubGlobal("fetch", fetch);
    const stop = new AbortController();
    await post("/api/x", { a: 1 }, { signal: stop.signal });
    const [, init] = fetch.mock.calls[0] as unknown as [string, RequestInit];
    expect(init.signal).toBe(stop.signal);
  });

  it("fails with the abort when its signal aborts while the body is still arriving", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async (_path: string, init: RequestInit) =>
          new Response(new ReadableStream({ start: (body) => init.signal?.addEventListener("abort", () => body.error(new DOMException("aborted", "AbortError"))) }), { status: 200 }),
      ),
    );
    const stop = new AbortController();
    const sent = post("/api/x", undefined, { signal: stop.signal });
    await new Promise((settle) => setTimeout(settle, 0));
    stop.abort();
    await expect(sent).rejects.toMatchObject({ name: "AbortError" });
  });

  it("reads a body that breaks off as {}, with its status, when nothing aborted it", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(new ReadableStream({ start: (body) => body.error(new TypeError("network error")) }), { status: 201 })),
    );
    expect(await post("/api/x")).toEqual({ status: 201, json: {} });
  });

  it("sends no signal when the caller gives none", async () => {
    const fetch = vi.fn(async () => json(200, {}));
    vi.stubGlobal("fetch", fetch);
    await post("/api/x");
    const [, init] = fetch.mock.calls[0] as unknown as [string, RequestInit];
    expect(init.signal).toBeUndefined();
  });
});

describe("installUpdate", () => {
  it("posts the tag to the machine's update route and gives back the status and body as they came", async () => {
    const fetch = vi.fn(async () => json(409, { error: "v0.9.1 is not ready", ready: "v0.9.2" }));
    vi.stubGlobal("fetch", fetch);
    expect(await installUpdate("machine-2", "v0.9.1")).toEqual({ status: 409, json: { error: "v0.9.1 is not ready", ready: "v0.9.2" } });
    expect(fetch).toHaveBeenCalledWith("/api/machines/machine-2/update", expect.objectContaining({ method: "POST", body: JSON.stringify({ tag: "v0.9.1" }) }));
  });

  it("says the daemon could not be reached when the install never gets there, in place of the browser's own words", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    await expect(installUpdate("machine-2", "v0.9.1")).rejects.toThrow(`Can't reach the daemon at ${location.host}. Check your connection, then try again.`);
  });

  it("stops waiting after a minute with no answer, so the call reads as sent with no answer", async () => {
    vi.useFakeTimers();
    try {
      const fetch = vi.fn(
        (_path: string, init: RequestInit) =>
          new Promise<Response>((_answer, fail) => init.signal?.addEventListener("abort", () => fail(new DOMException("timed out", "AbortError")))),
      );
      vi.stubGlobal("fetch", fetch);
      let failed: unknown;
      void installUpdate("machine-2", "v0.9.1").catch((error: unknown) => (failed = error));
      await vi.advanceTimersByTimeAsync(59_999);
      expect(failed).toBeUndefined();
      await vi.advanceTimersByTimeAsync(1);
      expect(failed).toBeInstanceOf(DOMException);
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([200, 202])("fails the call when a %i answer's body never ends before the wait is up", async (status) => {
    vi.useFakeTimers();
    try {
      const fetch = vi.fn(async (_path: string, init: RequestInit) => {
        const body = new ReadableStream<Uint8Array>({
          start(controller) {
            init.signal?.addEventListener("abort", () => controller.error(new DOMException("timed out", "AbortError")));
          },
        });
        return new Response(body, { status, headers: { "content-type": "application/json" } });
      });
      vi.stubGlobal("fetch", fetch);
      let failed: unknown;
      void installUpdate("machine-2", "v0.9.1").catch((error: unknown) => (failed = error));
      await vi.advanceTimersByTimeAsync(59_999);
      expect(failed).toBeUndefined();
      await vi.advanceTimersByTimeAsync(1);
      expect(failed).toBeDefined();
    } finally {
      vi.useRealTimers();
    }
  });

  it("gives back a 202's empty body as {}", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(null, { status: 202 })));
    expect(await installUpdate("machine-2", "v0.9.1")).toEqual({ status: 202, json: {} });
  });

  it("gives back a 202 whose body breaks off, as a restart that follows it does, with {}", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(new ReadableStream({ start: (body) => body.error(new TypeError("network error")) }), { status: 202 })));
    expect(await installUpdate("machine-2", "v0.9.1")).toEqual({ status: 202, json: {} });
  });
});

describe("closeTerminal", () => {
  it("counts a terminal its owner no longer has (404) as cleared", async () => {
    answer(json(404, { error: "terminal t1 is not a live terminal of this machine" }));
    await expect(closeTerminal("t1")).resolves.toBeUndefined();
    answer(new Response(null, { status: 204 }));
    await expect(closeTerminal("t1")).resolves.toBeUndefined();
  });

  it("refuses with the daemon's text and status for any other answer", async () => {
    for (const status of [400, 500, 503, 504]) {
      answer(json(status, { error: "the holder is gone" }));
      const error = await closeTerminal("t1").catch((e: unknown) => e);
      expect(error).toBeInstanceOf(ApiError);
      expect((error as ApiError).message).toBe("the holder is gone");
      expect((error as ApiError).status).toBe(status);
    }
  });

  it("refuses a close whose owner is not in the machine list (503) with the daemon's text, and does not count it cleared", async () => {
    answer(json(503, { error: "machine m2 is not in the machine list" }));
    const error = await closeTerminal("t1").catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).message).toBe("machine m2 is not in the machine list");
    expect((error as ApiError).status).toBe(503);
  });

  it("says the daemon could not be reached when the close never gets there, in place of the browser's own words", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    const error = await closeTerminal("t1").catch((e: unknown) => e);
    expect(error).toBeInstanceOf(TypeError);
    expect(error).not.toBeInstanceOf(ApiError);
    expect((error as Error).message).toBe(`Can't reach the daemon at ${location.host}. Check your connection, then try again.`);
  });

  it("says the same when a read never gets there", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Load failed"))));
    await expect(listMachines()).rejects.toThrow(`Can't reach the daemon at ${location.host}. Check your connection, then try again.`);
  });
});

describe("saveFactorySettings", () => {
  const sent = { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "sonnet", effort: "low" };

  it("gives back the answer as it is when the daemon says it is readable", async () => {
    const reply = { ...sent, model: "sonnet-2", effort: "high", max_runs: 4 };
    answer(json(200, { unreadable: false, settings: reply }));
    expect(await saveFactorySettings(sent)).toEqual(reply);
  });

  it("keeps the model and effort sent, and the rest as answered, when the daemon says it is unreadable", async () => {
    answer(json(200, { unreadable: true, settings: { ...sent, model: "•••", effort: "•••", max_runs: 4 } }));
    expect(await saveFactorySettings(sent)).toEqual({ ...sent, max_runs: 4 });
  });

  it("reads the text of a daemon that predates the flag as unreadable", async () => {
    answer(json(200, { settings: { ...sent, model: HIDDEN_BEFORE_FLAG, effort: HIDDEN_BEFORE_FLAG, max_runs: 4 } }));
    expect(await saveFactorySettings(sent)).toEqual({ ...sent, max_runs: 4 });
  });

  it("gives back an answer with no flag and no hidden text as it is", async () => {
    const reply = { ...sent, model: "sonnet-2" };
    answer(json(200, { settings: reply }));
    expect(await saveFactorySettings(sent)).toEqual(reply);
  });

  describe("the project defaults", () => {
    const defaults = { login: "bot", on: true, priority: "low" as const };
    const answered = { ...sent, model: "•••", effort: "•••", project_defaults: { login: "•••", on: true, priority: "•••" } };

    it("keeps the ones sent, else the ones last read, else none, when the answer hides them", async () => {
      answer(json(200, { unreadable: true, settings: answered }));
      expect(await saveFactorySettings({ ...sent, project_defaults: defaults })).toEqual({ ...sent, project_defaults: defaults });
      answer(json(200, { unreadable: true, settings: answered }));
      expect(await saveFactorySettings(sent, undefined, defaults)).toEqual({ ...sent, project_defaults: defaults });
      answer(json(200, { unreadable: true, settings: answered }));
      expect(await saveFactorySettings(sent)).toEqual(sent);
    });
  });

  describe("builds on Codex", () => {
    const codex = { model: "gpt-5.6-sol", effort: "high" };
    const hidden = { model: "•••", effort: "•••" };

    it("keeps the Codex choice sent when the answer hides it", async () => {
      answer(json(200, { unreadable: true, settings: { ...sent, ...hidden, codex: hidden } }));
      expect(await saveFactorySettings({ ...sent, codex })).toEqual({ ...sent, codex });
    });

    it("keeps the Codex choice last read when none was sent and the answer hides it", async () => {
      answer(json(200, { unreadable: true, settings: { ...sent, ...hidden, codex: hidden } }));
      expect(await saveFactorySettings(sent, codex)).toEqual({ ...sent, codex });
    });

    it("holds no Codex choice when a hidden answer has none", async () => {
      answer(json(200, { unreadable: true, settings: { ...sent, ...hidden } }));
      expect(await saveFactorySettings({ ...sent, codex: null }, codex)).toEqual(sent);
    });
  });
});

describe("the skill types", () => {
  it("re-exports Skill and SkillId from the generated wire types", () => {
    const id: SkillId = "k1";
    const skill: Skill = { id, name: "review", description: "d", digest: "0".repeat(64), size: 1, files: 1 };
    expect(skill.id).toBe("k1");
  });
});

describe("searchIssues", () => {
  it("posts the query, and a project and a state only when given, and gives back the items and the skipped projects", async () => {
    const answer = { items: [{ project: "p1", number: 1485, title: "merged one", url: "https://github.com/o/r/pull/1485", kind: "pull_request", state: "merged" }], skipped: [{ project: "p2", reason: "no GitHub login" }] };
    const fetched = vi.fn(async () => json(200, answer));
    vi.stubGlobal("fetch", fetched);

    expect(await searchIssues({ q: "1485" })).toEqual(answer);
    await searchIssues({ q: "palette", project: "p1", state: "closed" });

    const sent = (fetched.mock.calls as unknown as [string, RequestInit][]).map(([path, init]) => [path, init.method, JSON.parse(String(init.body))]);
    expect(sent).toEqual([
      ["/api/issues/search", "POST", { q: "1485" }],
      ["/api/issues/search", "POST", { q: "palette", project: "p1", state: "closed" }],
    ]);
  });

  it("refuses with the coordinator's reason", async () => {
    answer(json(503, { error: "this machine no longer acts as coordinator" }));
    await expect(searchIssues({ q: "x1" })).rejects.toMatchObject({ message: "this machine no longer acts as coordinator", status: 503 });
  });
});

describe("setIssueLabels", () => {
  it("posts the change to the issue's labels route and resolves on a 200", async () => {
    const fetched = vi.fn(async () => json(200, { priority: "high", postponed: true }));
    vi.stubGlobal("fetch", fetched);
    const change = { priority: "high", postponed: true } as const;

    await expect(setIssueLabels("p 1", 12, change)).resolves.toBeUndefined();

    expect(fetched).toHaveBeenCalledWith("/api/projects/p%201/issues/12/labels", expect.objectContaining({ method: "POST", body: JSON.stringify(change) }));
  });

  it("refuses with the daemon's reason and its status", async () => {
    answer(json(502, { error: "gh got no answer" }));
    const error = await setIssueLabels("p1", 12, { postponed: false }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).message).toBe("gh got no answer");
    expect((error as ApiError).status).toBe(502);
  });

  it.each([
    [400, "send priority as \"high\" or \"normal\", postponed as true or false, or both"],
    [404, "no project p1 here"],
    [409, "no machine is known to hold the lease of acme/app, so the labels were not set"],
  ])("refuses a %i with the daemon's reason", async (status, reason) => {
    answer(json(status, { error: reason }));
    const error = await setIssueLabels("p1", 12, { postponed: true }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).message).toBe(reason);
    expect((error as ApiError).status).toBe(status);
  });
});

describe("unattended work", () => {
  const empty = { from: 5, needs_you: [], wedged_runs: [], wedged_slots: [], ready: [], merged: [], merged_by_factory: [], held: [], ended: [], scheduled: [] };

  it("reads the digest since a moment from GET /api/digest", async () => {
    const ready = [{ project: "p1", project_name: "acme/webapp", run: "r1", issue: 7, issue_url: "https://github.com/acme/webapp/issues/7" }];
    const calls = mockFetch(json(200, { ...empty, ready }));
    expect(await digest(5)).toEqual({ ...empty, ready });
    expect(calls).toEqual([{ url: "/api/digest?since=5", method: "GET", body: undefined }]);
  });

  it("reads a list the daemon left out as empty", async () => {
    answer(json(200, {}));
    expect(await digest(5)).toEqual(empty);
  });

  it("gives back the daemon's reason when the digest cannot be read", async () => {
    answer(json(503, { error: "the store is busy" }));
    await expect(digest(5)).rejects.toThrow("the store is busy");
  });
});

describe("the Director's open question", () => {
  const told = { issue: 7, issue_url: "https://github.com/acme/app/issues/7", pr: 9, pr_url: "https://github.com/acme/app/pull/9", questions: [], decided: [] };
  const answers = [{ id: "f3", kind: "settle" as const, text: "Accepted." }];

  it("is read from the run's decision route", async () => {
    const calls = mockFetch(json(200, told));
    expect(await openDecision("p/1")).toEqual(told);
    expect(calls).toEqual([{ url: "/api/factory/runs/p%2F1/decision", method: "POST", body: {} }]);
  });

  it.each([
    ["the answers", answers, { answers }],
    ["nothing on a Retry", undefined, {}],
  ])("is answered with %s", async (_, sent, body) => {
    const calls = mockFetch(json(200, told));
    expect(await answerDecision("r1", sent)).toEqual(told);
    expect(calls).toEqual([{ url: "/api/factory/runs/r1/answer", method: "POST", body }]);
  });

  it("is read again when the answer came back hidden, and is not sent again", async () => {
    const urls: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string) => json(200, (urls.push(url), url.endsWith("/answer")) ? { ...told, unreadable: true } : told)));
    expect(await answerDecision("r1", answers)).toEqual(told);
    expect(urls).toEqual(["/api/factory/runs/r1/answer", "/api/factory/runs/r1/decision"]);
  });

  it("gives back the daemon's reason when another person answered first", async () => {
    answer(json(409, { error: "the question of run r1 is already answered, so nothing more was posted" }));
    const error = await answerDecision("r1", answers).catch((e: unknown) => e);
    expect((error as ApiError).status).toBe(409);
    expect((error as ApiError).message).toBe("the question of run r1 is already answered, so nothing more was posted");
  });
});
