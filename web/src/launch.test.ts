import { QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { json } from "./test-utils";
import { effortTaken, FileNotSent, makeWorkspace, sendThenStart, SessionNotStarted, shellFrom, ShellNotStarted, vimsOffered, whereOf, withPaths } from "./launch";
import { settings } from "./test-fixtures";

afterEach(() => vi.unstubAllGlobals());

const input = { project: "p1", base: "", name: "look at this", where: { on: "here" as const }, model: "opus", prompt: "Look at this" };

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
    expect(whereOf("vims")).toEqual({ on: "vims" });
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

describe("new work from a card's issue and pull request", () => {
  function daemon(...creates: Response[]) {
    const calls: { url: string; body: unknown }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        calls.push({ url, body: init.body === undefined ? undefined : JSON.parse(String(init.body)) });
        if (url === "/api/workspaces") return creates.shift() ?? json(500, { error: "unexpected request" });
        return json(201, { id: "s1" });
      }),
    );
    return calls;
  }

  it("makes a workspace on a pull request under one name only, never the next", async () => {
    const calls = daemon(json(409, { error: "taken" }));
    await expect(makeWorkspace({ ...input, name: "pr-7", then: ["pr-7 2"], pr: 7 }, new QueryClient())).rejects.toMatchObject({ status: 409 });
    expect(calls).toEqual([{ url: "/api/workspaces", body: { project: "p1", name: "pr-7", pr: 7 } }]);
  });

  it("starts a shell in a workspace made on this machine from the pull request", async () => {
    const calls = daemon(json(201, { id: "w1" }));
    expect(await shellFrom({ project: "p1", name: "pr-7", pr: 7 })).toEqual({ shell: "s1", warning: null });
    expect(calls).toEqual([
      { url: "/api/workspaces", body: { project: "p1", name: "pr-7", pr: 7 } },
      { url: "/api/workspaces/w1/shells", body: undefined },
    ]);
  });

  it("tries issue-<n>-2 up to issue-<n>-5 when the issue's name is taken, then starts the shell", async () => {
    const calls = daemon(json(409, { error: "taken" }), json(409, { error: "taken" }), json(201, { id: "w3" }));
    expect(await shellFrom({ project: "p1", name: "issue-9" })).toEqual({ shell: "s1", warning: null });
    expect(calls.map((c) => c.body)).toEqual([
      { project: "p1", base: "", name: "issue-9" },
      { project: "p1", base: "", name: "issue-9-2" },
      { project: "p1", base: "", name: "issue-9-3" },
      undefined,
    ]);
    expect(calls[3].url).toBe("/api/workspaces/w3/shells");
  });

  it("gives up after issue-<n>-5 with the daemon's refusal", async () => {
    const calls = daemon(...Array.from({ length: 6 }, () => json(409, { error: "taken" })));
    await expect(shellFrom({ project: "p1", name: "issue-9" })).rejects.toMatchObject({ status: 409 });
    expect(calls.map((c) => (c.body as { name: string }).name)).toEqual(["issue-9", "issue-9-2", "issue-9-3", "issue-9-4", "issue-9-5"]);
  });

  it("passes on what the daemon said about the workspace it made along with the shell", async () => {
    daemon(json(201, { id: "w1", error: "its setup did not start", warning: "the branch is behind" }));
    expect(await shellFrom({ project: "p1", name: "pr-7", pr: 7 })).toEqual({ shell: "s1", warning: "its setup did not start the branch is behind" });
  });

  it("says the workspace was made, by name, when its shell does not start", async () => {
    const calls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        calls.push(url);
        return url === "/api/workspaces" ? json(201, { id: "w1", error: "its setup did not start" }) : json(503, { error: "the machine is busy" });
      }),
    );
    await expect(shellFrom({ project: "p1", name: "pr-7", pr: 7 })).rejects.toThrow("The workspace pr-7 was made, but its shell did not start: the machine is busy. To archive it or open a shell in it, type pr-7 in Jump to anything. Also: its setup did not start");
    expect(calls).toEqual(["/api/workspaces", "/api/workspaces/w1/shells"]);
  });

  it("names the workspace it made under the next name when the issue's name was taken and its shell does not start", async () => {
    const calls: string[] = [];
    const creates = [json(409, { error: "taken" }), json(201, { id: "w2" })];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        calls.push(url);
        return url === "/api/workspaces" ? (creates.shift() ?? json(500, { error: "unexpected request" })) : json(503, { error: "the machine is busy" });
      }),
    );
    await expect(shellFrom({ project: "p1", name: "issue-9" })).rejects.toThrow("The workspace issue-9-2 was made, but its shell did not start: the machine is busy. To archive it or open a shell in it, type issue-9-2 in Jump to anything.");
    expect(calls).toEqual(["/api/workspaces", "/api/workspaces", "/api/workspaces/w2/shells"]);
  });

  it("starts the shell in the workspace find names, asking it with the project and the name, and makes none", async () => {
    const calls = daemon();
    const find = vi.fn(async () => "w4");
    expect(await shellFrom({ project: "p1", name: "issue-9" }, find)).toEqual({ shell: "s1", warning: null });
    expect(find).toHaveBeenCalledWith("p1", "issue-9");
    expect(calls).toEqual([{ url: "/api/workspaces/w4/shells", body: undefined }]);
  });

  it("makes the workspace when find names none", async () => {
    const calls = daemon(json(201, { id: "w1" }));
    expect(await shellFrom({ project: "p1", name: "pr-7", pr: 7 }, async () => undefined)).toEqual({ shell: "s1", warning: null });
    expect(calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces/w1/shells"]);
  });

  it("passes on the refusal of a shell in the workspace find names as it is, with nothing made", async () => {
    stub(json(503, { error: "the machine is busy" }));
    const failure = shellFrom({ project: "p1", name: "pr-7", pr: 7 }, async () => "w4");
    await expect(failure).rejects.toMatchObject({ status: 503 });
    await expect(failure).rejects.not.toBeInstanceOf(ShellNotStarted);
  });

  it("words a session that does not start with one period after the daemon's reason", async () => {
    stub(json(201, { id: "w1" }), json(503, { error: "the machine is busy." }));
    await expect(makeWorkspace(input, new QueryClient())).rejects.toThrow(/its session did not start: the machine is busy\. To archive it or open a shell in it, type look at this in Jump to anything\.$/);
  });

  it("names the workspace it made under the next name when the first was taken and its session does not start", async () => {
    stub(json(409, { error: "taken" }), json(201, { id: "w2" }), json(503, { error: "the machine is busy" }));
    const error = await makeWorkspace({ ...input, then: ["look at this 2"] }, new QueryClient()).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SessionNotStarted);
    expect((error as Error).message).toBe("The workspace was made, but its session did not start: the machine is busy. To archive it or open a shell in it, type look at this 2 in Jump to anything.");
  });

  it("tries no other name for a pull request, and passes on any other refusal at once", async () => {
    let calls = daemon(json(409, { error: "taken" }));
    await expect(shellFrom({ project: "p1", name: "pr-7", pr: 7 })).rejects.toMatchObject({ status: 409 });
    expect(calls).toHaveLength(1);
    calls = daemon(json(422, { error: "pull request #7 is merged" }));
    await expect(shellFrom({ project: "p1", name: "issue-9" })).rejects.toThrow("pull request #7 is merged");
    expect(calls).toHaveLength(1);
  });
});

describe("withPaths", () => {
  it("is the task alone when there are no paths", () => {
    expect(withPaths("Fix it", [])).toBe("Fix it");
  });

  it("puts the paths after the task, a blank line between, a space between paths", () => {
    expect(withPaths("Fix it", ["/a/x.png", "/a/y.pdf"])).toBe("Fix it\n\n/a/x.png /a/y.pdf");
  });

  it("is the paths alone, a space between, when there is no task", () => {
    expect(withPaths("", ["/a/x.png", "/a/y.pdf"])).toBe("/a/x.png /a/y.pdf");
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

  it("starts no session when the owner's files are at their budget, and says the owner's sentence", async () => {
    const calls = stub(json(201, { id: "w9" }), json(507, { error: "the files sent to this machine's terminals, workspaces and shares are at most 1 GB in all: end or clear a terminal, archive a workspace or wait for a share to expire after a day to free room" }));
    const error = await makeWorkspace({ ...input, files: [new File(["a"], "a.png")] }, new QueryClient()).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SessionNotStarted);
    expect((error as Error).message).toBe("The workspace was made, but a.png could not be sent: the files sent to this machine's terminals, workspaces and shares are at most 1 GB in all: end or clear a terminal, archive a workspace or wait for a share to expire after a day to free room. Its session did not start. To archive it or open a shell in it, type look at this in Jump to anything.");
    expect(calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces/w9/files?name=a.png"]);
  });

  it("starts no session when a send fails, and says which file and why", async () => {
    const calls = stub(json(201, { id: "w9" }), json(500, { error: "disk full" }));
    const error = await makeWorkspace({ ...input, files: [new File(["a"], "a.png"), new File(["b"], "b.png")] }, new QueryClient()).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SessionNotStarted);
    expect((error as Error).message).toBe("The workspace was made, but a.png could not be sent: disk full. Its session did not start. To archive it or open a shell in it, type look at this in Jump to anything.");
    expect(calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces/w9/files?name=a.png"]);
  });

  it("names the file whose send failed when an earlier one was sent, and adds the workspace's warning after", async () => {
    const calls = stub(json(201, { id: "w9", warning: "its setup did not start" }), json(201, { path: "/data/w9/a.png" }), json(500, { error: "disk full" }));
    const error = await makeWorkspace({ ...input, files: [new File(["a"], "a.png"), new File(["b"], "b.png")] }, new QueryClient()).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SessionNotStarted);
    expect((error as Error).message).toBe("The workspace was made, but b.png could not be sent: disk full. Its session did not start. To archive it or open a shell in it, type look at this in Jump to anything. Also: its setup did not start");
    expect(calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces/w9/files?name=a.png", "/api/workspaces/w9/files?name=b.png"]);
  });

  it("ends the sentence with one full stop when the reason a session did not start already ends with one", async () => {
    stub(json(201, { id: "w9" }), json(503, { error: "Can't reach the daemon. Check your connection, then try again." }));
    const error = await makeWorkspace(input, new QueryClient()).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SessionNotStarted);
    expect((error as Error).message).toBe("The workspace was made, but its session did not start: Can't reach the daemon. Check your connection, then try again. To archive it or open a shell in it, type look at this in Jump to anything.");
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

describe("sendThenStart", () => {
  it("says which file could not be sent and why, without the reason's closing full stop", async () => {
    stub(json(201, { path: "/data/w9/a.png" }), json(413, { error: "file is over the 4 MB carry limit." }));
    const error = await sendThenStart("w9", { model: "opus" }, "Look", [new File(["a"], "a.png"), new File(["b"], "b.png")]).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(FileNotSent);
    expect((error as Error).message).toBe("b.png could not be sent: file is over the 4 MB carry limit");
  });

  it("stops the send in progress when cancelled, and rethrows the cancel rather than a failed send", async () => {
    const calls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(
        (url: string, init: RequestInit = {}) =>
          new Promise<Response>((_, reject) => {
            calls.push(url);
            init.signal?.addEventListener("abort", () => reject(init.signal?.reason));
          }),
      ),
    );
    const cancel = new AbortController();
    const sending = sendThenStart("w9", { model: "opus" }, "Look", [new File(["a"], "a.png"), new File(["b"], "b.png")], cancel.signal).catch((e: unknown) => e);
    cancel.abort();
    const error = await sending;
    expect(error).not.toBeInstanceOf(FileNotSent);
    expect((error as Error).name).toBe("AbortError");
    expect(calls).toEqual(["/api/workspaces/w9/files?name=a.png"]);
  });
});

describe("sendThenStart picks", () => {
  const bodies = () => {
    const sent: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init: RequestInit = {}) => {
        sent.push(JSON.parse(String(init.body)));
        return json(201, { id: "s1" });
      }),
    );
    return sent;
  };

  it("sends only the model when nothing else is picked", async () => {
    const sent = bodies();
    await sendThenStart("w9", { model: "opus" }, undefined, []);
    expect(sent).toEqual([{ model: "opus" }]);
    expect(Object.keys(sent[0] as object)).toEqual(["model"]);
  });

  it("sends effort and account only when they are set", async () => {
    const sent = bodies();
    await sendThenStart("w9", { model: "sonnet", effort: "max", account: "acme/a@x.dev" }, "go", []);
    await sendThenStart("w9", { model: "sonnet", effort: "low" }, "go", []);
    await sendThenStart("w9", { model: "sonnet", account: "acme/a@x.dev" }, "go", []);
    expect(sent).toEqual([
      { model: "sonnet", effort: "max", account: "acme/a@x.dev", prompt: "go" },
      { model: "sonnet", effort: "low", prompt: "go" },
      { model: "sonnet", account: "acme/a@x.dev", prompt: "go" },
    ]);
  });
});

describe("makeWorkspace on Vims", () => {
  it("sends machine vims with the model and prompt, and starts no session itself", async () => {
    const calls: { url: string; body: unknown }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        calls.push({ url, body: init.body ? JSON.parse(String(init.body)) : undefined });
        return json(201, { id: "w1", warning: "slow template" });
      }),
    );
    const done = await makeWorkspace({ project: "p1", base: "main", name: "a", model: "opus", prompt: "go", where: { on: "vims" } }, new QueryClient());
    expect(calls).toEqual([{ url: "/api/workspaces", body: { project: "p1", base: "main", name: "a", machine: "vims", model: "opus", prompt: "go" } }]);
    expect(done).toEqual({ session: null, warning: "slow template" });
  });
});

describe("vimsOffered", () => {
  const project = { id: "p1", name: "demo", repo: "https://github.com/o/demo" };
  const host = { kind: "vims" as const, login: "", vcpu_limit: 8 };
  const withHost = (template: string) =>
    settings({ host: { vims: host }, project_host: { p1: { kind: "vims", on: false, paused: false, login: "", template, gate_template: "" } } });
  const held = (vims: boolean | null) => ({ logins: [], skill: false, default: null, gateway: null, vims });

  it("is true only when the machine holds the vims token, the project has a template and its repo is on GitHub", () => {
    expect(vimsOffered(project, withHost("tpl"), held(true))).toBe(true);
    expect(vimsOffered(project, withHost("tpl"), held(false))).toBe(false);
    expect(vimsOffered(project, withHost("tpl"), held(null))).toBe(false);
    expect(vimsOffered(project, withHost("tpl"), undefined)).toBe(false);
    expect(vimsOffered(project, withHost(""), held(true))).toBe(false);
    expect(vimsOffered({ ...project, repo: "https://github.com/never-listed/demo" }, withHost("tpl"), held(true))).toBe(true);
    expect(vimsOffered(project, settings(), held(true))).toBe(false);
    expect(vimsOffered(project, undefined, held(true))).toBe(false);
    expect(vimsOffered({ ...project, repo: "/tmp/demo.git" }, withHost("tpl"), held(true))).toBe(false);
  });

  it("treats a whitespace-only template as unset, as the server does", () => {
    expect(vimsOffered(project, withHost("   "), held(true))).toBe(false);
  });
});

describe("makeWorkspace effort", () => {
  function daemon(create: () => Response) {
    const calls: { url: string; body: unknown }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        calls.push({ url, body: init.body ? JSON.parse(String(init.body)) : undefined });
        return url === "/api/workspaces" ? create() : json(201, { id: "s1" });
      }),
    );
    return calls;
  }
  const room = { capabilities: { m2: { machine_settings: true, hosts: true, start_choices: true }, m3: { machine_settings: true, hosts: true } }, here: "m1" };
  const base = { project: "p1", base: "main", model: "sonnet", prompt: "go", effort: "max", ...room };

  it("starts a session on this machine with the effort", async () => {
    const calls = daemon(() => json(201, { id: "w1" }));
    await makeWorkspace({ ...base, name: "a", where: { on: "here" } }, new QueryClient());
    expect(calls).toEqual([
      { url: "/api/workspaces", body: { project: "p1", base: "main", name: "a" } },
      { url: "/api/workspaces/w1/sessions", body: { model: "sonnet", effort: "max", prompt: "go" } },
    ]);
  });

  it("starts a session on a named machine with the effort only when that machine takes start choices", async () => {
    const calls = daemon(() => json(201, { id: "w1" }));
    await makeWorkspace({ ...base, name: "a", where: { on: "machine", machine: "m2" } }, new QueryClient());
    await makeWorkspace({ ...base, name: "b", where: { on: "machine", machine: "m3" } }, new QueryClient());
    expect(calls.filter((c) => c.url.endsWith("/sessions")).map((c) => c.body)).toEqual([
      { model: "sonnet", effort: "max", prompt: "go" },
      { model: "sonnet", prompt: "go" },
    ]);
  });

  it("sends the effort with a choice, and starts the session with it only when the chosen machine takes start choices", async () => {
    const calls = daemon(() => json(201, { id: "w1", machine: "m2" }));
    await makeWorkspace({ ...base, name: "a", where: { on: "choose" } }, new QueryClient());
    expect(calls).toEqual([
      { url: "/api/workspaces", body: { project: "p1", base: "main", name: "a", machine: "choose", model: "sonnet", prompt: "go", effort: "max" } },
      { url: "/api/workspaces/w1/sessions", body: { model: "sonnet", effort: "max", prompt: "go" } },
    ]);
    const older = daemon(() => json(201, { id: "w2", machine: "m3" }));
    await makeWorkspace({ ...base, name: "b", where: { on: "choose" } }, new QueryClient());
    expect(older[1]).toEqual({ url: "/api/workspaces/w2/sessions", body: { model: "sonnet", prompt: "go" } });
  });

  it("sends the effort with a choice that waits for a machine", async () => {
    const calls = daemon(() => json(202, { request: "r1", reasons: [] }));
    const done = await makeWorkspace({ ...base, name: "a", where: { on: "choose" } }, new QueryClient());
    expect(calls).toEqual([{ url: "/api/workspaces", body: { project: "p1", base: "main", name: "a", machine: "choose", model: "sonnet", prompt: "go", effort: "max" } }]);
    expect(done).toEqual({ session: null, warning: null });
  });

  it("sends no effort to Vims, which runs with none", async () => {
    const calls = daemon(() => json(201, { id: "w1" }));
    await makeWorkspace({ ...base, name: "a", where: { on: "vims" } }, new QueryClient());
    expect(calls).toEqual([{ url: "/api/workspaces", body: { project: "p1", base: "main", name: "a", machine: "vims", model: "sonnet", prompt: "go" } }]);
  });

  it("sends no effort when none is given", async () => {
    const calls = daemon(() => json(201, { id: "w1", machine: "m2" }));
    await makeWorkspace({ project: "p1", base: "main", model: "sonnet", prompt: "go", name: "a", where: { on: "choose" }, ...room }, new QueryClient());
    expect(calls).toEqual([
      { url: "/api/workspaces", body: { project: "p1", base: "main", name: "a", machine: "choose", model: "sonnet", prompt: "go" } },
      { url: "/api/workspaces/w1/sessions", body: { model: "sonnet", prompt: "go" } },
    ]);
  });

  it("leaves out an effort it does not know, on a choice and on a session start", async () => {
    const chose = daemon(() => json(201, { id: "w1", machine: "m2" }));
    await makeWorkspace({ ...base, effort: "hihg", name: "a", where: { on: "choose" } }, new QueryClient());
    expect(chose).toEqual([
      { url: "/api/workspaces", body: { project: "p1", base: "main", name: "a", machine: "choose", model: "sonnet", prompt: "go" } },
      { url: "/api/workspaces/w1/sessions", body: { model: "sonnet", prompt: "go" } },
    ]);
    const here = daemon(() => json(201, { id: "w2" }));
    await makeWorkspace({ ...base, effort: "hihg", name: "b", where: { on: "here" } }, new QueryClient());
    expect(here[1]).toEqual({ url: "/api/workspaces/w2/sessions", body: { model: "sonnet", prompt: "go" } });
  });
});

describe("effortTaken", () => {
  const capabilities = { m2: { machine_settings: true, hosts: true, start_choices: true }, m3: { machine_settings: true, hosts: true } };

  it("takes an effort on this machine, on a choice and on a machine that takes start choices, and never on Vims", () => {
    expect(effortTaken(undefined, { capabilities, here: "m1" })).toBe(true);
    expect(effortTaken("m1", { capabilities, here: "m1" })).toBe(true);
    expect(effortTaken("choose", { capabilities, here: "m1" })).toBe(true);
    expect(effortTaken("m2", { capabilities, here: "m1" })).toBe(true);
    expect(effortTaken("m3", { capabilities, here: "m1" })).toBe(false);
    expect(effortTaken("m4", { capabilities, here: "m1" })).toBe(false);
    expect(effortTaken("vims", { capabilities: { vims: { machine_settings: true, hosts: true, start_choices: true } }, here: "m1" })).toBe(false);
    expect(effortTaken("m2", {})).toBe(false);
  });
});
