import { type ChildProcess, execFile, execFileSync, spawn } from "node:child_process";
import { chmodSync, closeSync, mkdirSync, mkdtempSync, openSync, readFileSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { promisify } from "node:util";
import { advancing, FactoryClock, PER_PASS, stateOf, turns, twoFurtherPasses } from "./factory-clock";
import { FakeGithub, serve } from "./fake-github";
import { bin, Fatal, freePort, hasExited, stop, until, web, withoutSessionVars } from "./global-setup";
import type { AnyRecord } from "../src/generated/wire";

export const BUILDER = "e2e-builder";
export const DIRECTOR = "e2e-director";
export const OWNER = "e2e-owner";

export const TOKENS = { [BUILDER]: "made-up-builder-token", [DIRECTOR]: "made-up-director-token" };

const CONFIG = `factory:
  instructors: [${OWNER}, ${BUILDER}]
  base: main
  provision: ["true"]
  gate: ["true"]
  review_gate: true
  limits: { minutes: 60, gate_retries: 2 }
  autonomy: pr
`;

const DIRECTOR_SETTINGS = { needs_info: "off", stuck_retry: "off", answers_per_issue: 2, paused: false, disputed_finding: "rule", compact_at: 150000, days_kept: 7 };

export interface Turn {
  session: string;
  cwd: string;
  branch: string;
  tools: string | null;
  settings: Record<string, unknown>;
  turn: number;
  prompt: string;
  args: string[];
  github: boolean;
}

export interface Reviewed {
  out?: string;
  code?: number;
  files?: Record<string, string>;
}

export type GitHere = (...args: string[]) => Promise<string>;

export interface ReviewStep {
  args: string[];
  cwd: string;
  state: string;
}

export interface Played {
  agent: (turn: Turn, git: GitHere) => Promise<string | null>;
  review: (step: ReviewStep, git: GitHere) => Promise<Reviewed>;
  transcripts?: boolean;
}

export interface FactoryDaemon {
  github: FakeGithub;
  ui: string;
  log: () => string;
  api: (route: string, body?: unknown, signal?: AbortSignal) => Promise<unknown>;
  clock: FactoryClock;
  advancing: <T>(wait: () => Promise<T>) => Promise<T>;
  twoPasses: (repo: string, between?: () => void | Promise<void>) => Promise<void>;
  git: (cwd: string, ...args: string[]) => Promise<string>;
  restart: () => Promise<void>;
  stop: () => Promise<void>;
}

export interface Started {
  port: number;
  pid?: number;
}

interface Watched {
  temp?: string;
  started?: (what: Started) => void;
}

const PROOF = 9000;
export const TWO_PASSES_WITHIN = 150_000;

const run = promisify(execFile);
const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

const quoted = (text: string) => `'${text.replaceAll("'", `'\\''`)}'`;

function gitProgram(real: string, origins: string): string {
  return `#!/bin/sh
skip=0
sub=
for a do
  if [ $skip = 1 ]; then skip=0; continue; fi
  case $a in
    -C|-c|--git-dir|--work-tree|--namespace|--config-env) skip=1 ;;
    -*) ;;
    *) sub=$a; break ;;
  esac
done
if [ "$sub" = config ]; then exec ${quoted(real)} "$@"; fi
if [ -n "\${GIT_ALLOW_PROTOCOL+set}" ]; then
  GIT_ALLOW_PROTOCOL="$GIT_ALLOW_PROTOCOL:file"
  export GIT_ALLOW_PROTOCOL
fi
exec ${quoted(real)} -c ${quoted(`url.${origins}/.insteadOf=https://github.com/`)} "$@"
`;
}

const ask = (url: string) => `
const { request } = require("node:http");
const ask = (route, sent) => new Promise((resolve, reject) => {
  const call = request(${JSON.stringify(url)} + route, { method: "POST" }, (response) => {
    const chunks = [];
    response.on("data", (chunk) => chunks.push(chunk));
    response.on("end", () => {
      const text = Buffer.concat(chunks).toString("utf8");
      if (response.statusCode === 200) resolve(JSON.parse(text));
      else reject(new Error(text));
    });
  });
  call.on("error", reject);
  call.end(JSON.stringify(sent));
});
`;

const ghProgram = (url: string) => `#!${process.execPath}
${ask(url)}
ask("/gh", { args: process.argv.slice(2), token: process.env.GH_TOKEN ?? "" }).then(({ out, error }) => {
  process.stdout.write(out);
  if (error === undefined) return;
  process.stderr.write(error + "\\n");
  process.exitCode = 1;
});
`;

const claudeProgram = (url: string, agent: string, steps: string, transcripts: boolean) => `#!${process.execPath}
${ask(url)}
const { spawn, spawnSync } = require("node:child_process");
const { mkdirSync, mkdtempSync, readFileSync, writeFileSync } = require("node:fs");
const { basename, join } = require("node:path");
const args = process.argv.slice(2);
const agent = ${JSON.stringify(agent)};
if (args[0] === "--version") {
  console.log("2.1.322 (Claude Code)");
  process.exit(0);
}
if (args[0] === "auth") process.exit(spawnSync(agent, args, { stdio: "inherit" }).status ?? 1);
const folder = mkdtempSync(${JSON.stringify(`${steps}/s`)});
const script = join(folder, "steps.json");
const after = (flag) => (args.includes(flag) ? args[args.indexOf(flag) + 1] : null);
const resumed = after("--resume");
const kept = join(process.env.HOME ?? "", ".claude/projects/e2e");
const id = resumed ?? basename(after("--settings") ?? "", ".json");
const conversation = ${transcripts} ? { conversation: join(kept, id + ".jsonl") } : {};
if (${transcripts} && resumed === null) {
  mkdirSync(kept, { recursive: true });
  writeFileSync(conversation.conversation, JSON.stringify({ sessionId: id }) + "\\n");
}
const play = (list) => new Promise((resolve) => {
  writeFileSync(script, JSON.stringify({ ...conversation, steps: list }));
  const child = spawn(agent, ["--script", script, ...args], { stdio: ["inherit", "pipe", "inherit"] });
  const chunks = [];
  child.stdout.on("data", (chunk) => {
    chunks.push(chunk);
    process.stdout.write(chunk);
  });
  child.on("close", (code) => {
    const line = Buffer.concat(chunks).toString("utf8").split("\\n").find((at) => at.includes("PROMPT="));
    resolve({ code, prompt: line === undefined ? null : JSON.parse(line.slice(line.indexOf("PROMPT=") + 7)) });
  });
});
(async () => {
  const branch = (spawnSync("git", ["rev-parse", "--abbrev-ref", "HEAD"], { encoding: "utf8" }).stdout ?? "").trim();
  const tools = after("--tools");
  const github = ["GH_TOKEN", "GITHUB_TOKEN"].some((name) => process.env[name]);
  const settings = args.includes("--settings") ? JSON.parse(readFileSync(after("--settings"), "utf8")) : {};
  let steps = [{ hook: { event: "SessionStart" } }, "wait_prompt"];
  for (let turn = 1; ; turn += 1) {
    const { code, prompt } = await play(steps);
    if (prompt === null) process.exit(code ?? 1);
    const message = await ask("/agent", { session: folder, cwd: process.cwd(), branch, tools, settings, turn, prompt, args, github });
    steps = message === null ? ["wait_input"] : [{ print: message }, { stop: { last_assistant_message: message } }, "wait_prompt"];
  }
})();
`;

const reviewGate = (url: string) => `import json
import pathlib
import sys
import urllib.request

args = sys.argv[1:]
if "--help" in args:
    print("--repo --pr --poster")
    raise SystemExit(0)


def after(flag):
    return args[args.index(flag) + 1] if flag in args else ""


state = after("--state-file")
out = after("--out")
sent = {"args": args, "cwd": str(pathlib.Path.cwd()), "state": pathlib.Path(state).read_text() if state and pathlib.Path(state).exists() else ""}
if args[0] == "post":
    sent["state"] = pathlib.Path(out, "verdict.json").read_text()
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
with opener.open(${JSON.stringify(`${url}/review-gate`)}, json.dumps(sent).encode()) as response:
    told = json.load(response)
for name, text in told.get("files", {}).items():
    pathlib.Path(out).mkdir(parents=True, exist_ok=True)
    pathlib.Path(out, name).write_text(text)
sys.stdout.write(told.get("out", ""))
raise SystemExit(told.get("code", 0))
`;

export async function startFactory(repos: string[], files: Record<string, string>, playing: (github: FakeGithub) => Played, { temp = process.platform === "darwin" ? "/tmp" : tmpdir(), started: tell }: Watched = {}): Promise<FactoryDaemon> {
  const data = mkdtempSync(path.join(temp, "fdf"));
  chmodSync(data, 0o700);
  const home = mkdtempSync(path.join(temp, "fdf-home-"));
  const log = path.join(home, "daemon.log");
  const binDir = path.join(home, "bin");
  const origins = path.join(home, "origins");
  const steps = path.join(home, "steps");
  const clockFile = path.join(home, "clock-ahead");
  const clock = new FactoryClock((text) => {
    writeFileSync(`${clockFile}.next`, text);
    renameSync(`${clockFile}.next`, clockFile);
  });
  const children: ChildProcess[] = [];
  let server: Awaited<ReturnType<typeof serve>>["server"] | undefined;
  let port = 0;

  const program = (name: string, text: string) => {
    writeFileSync(path.join(binDir, name), text);
    chmodSync(path.join(binDir, name), 0o755);
  };
  const api = async (route: string, body?: unknown, signal?: AbortSignal): Promise<unknown> => {
    const sent = body === undefined ? {} : { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) };
    const response = await fetch(`http://127.0.0.1:${port}${route}`, { ...sent, signal });
    const text = await response.text();
    if (!response.ok) throw new Error(`${route} answered ${response.status}: ${text}`);
    return text === "" ? null : (JSON.parse(text) as unknown);
  };

  const author = ["-c", "user.name=Foundry E2E", "-c", "user.email=e2e@foundry.invalid", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"];
  const git = async (cwd: string, ...args: string[]) =>
    (await run(path.join(binDir, "git"), [...author, ...args], { cwd, env: { ...withoutSessionVars(), HOME: home } })).stdout;

  const github = new FakeGithub(
    Object.fromEntries(Object.entries(TOKENS).map(([login, token]) => [token, login])),
    (repo) => path.join(origins, `${repo}.git`),
    (args) => git(home, ...args),
  );
  const stopAll = async () => {
    if (port) {
      try {
        const { records } = (await api("/api/state")) as { records: { kind: string; deleted: boolean; body: { id: string } }[] };
        for (const { kind, deleted, body } of records) if (kind === "terminal" && !deleted) await api(`/api/terminals/${body.id}/close`, {});
      } catch {
      }
    }
    for (const child of children.reverse()) await stop(child);
    server?.closeAllConnections();
    server?.close();
    rmSync(data, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
  };

  try {
    for (const folder of [binDir, origins, steps]) mkdirSync(folder);
    const real = execFileSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).trim();
    program("git", gitProgram(real, origins));
    const { agent, review, transcripts = false } = playing(github);
    const served = await serve({
      "/gh": ({ args, token }) => github.answer(args as string[], token as string),
      "/agent": (sent) => agent(sent as unknown as Turn, (...args) => git(sent.cwd as string, ...args)),
      "/review-gate": (sent) => review(sent as unknown as ReviewStep, (...args) => git(sent.cwd as string, ...args)),
    });
    server = served.server;
    const { url } = served;
    tell?.({ port: Number(new URL(url).port) });

    program("gh", ghProgram(url));
    program("claude", claudeProgram(url, bin("foundry-fake-agent"), steps, transcripts));
    for (const name of ["bwrap", "socat"]) program(name, "#!/bin/sh\nexit 0\n");
    program(
      "tailscale",
      `#!/bin/sh\ncase "$*" in\nip) echo 127.0.0.1 ;;\n"status --self --json") echo '{"Self": {"DNSName": "e2e-factory.e2e.invalid.", "TailscaleIPs": ["127.0.0.1"]}}' ;;\n*) exit 1 ;;\nesac\n`,
    );
    const skills = path.join(home, ".claude/skills");
    const checkout = path.join(home, "review-gate");
    for (const folder of [path.join(skills, "factory-build"), path.join(checkout, "review_gate"), path.join(checkout, "skills/review-gate")]) mkdirSync(folder, { recursive: true });
    writeFileSync(path.join(skills, "factory-build/SKILL.md"), "---\nname: factory-build\ndescription: Builds one issue.\n---\n");
    writeFileSync(path.join(checkout, "review_gate/__init__.py"), "");
    writeFileSync(path.join(checkout, "review_gate/__main__.py"), reviewGate(url));
    writeFileSync(path.join(checkout, "skills/review-gate/SKILL.md"), "---\nname: review-gate\ndescription: Reviews one change.\n---\n");
    symlinkSync(path.join(checkout, "skills/review-gate"), path.join(skills, "review-gate"));

    for (const repo of repos) {
      const origin = path.join(origins, `${repo}.git`);
      const source = path.join(home, "source", repo);
      mkdirSync(origin, { recursive: true });
      mkdirSync(source, { recursive: true });
      await git(origin, "init", "-q", "--bare");
      await git(source, "init", "-q");
      for (const [name, text] of Object.entries({ ...files, ".dw/config.yml": CONFIG })) {
        mkdirSync(path.dirname(path.join(source, name)), { recursive: true });
        writeFileSync(path.join(source, name), text);
        await git(source, "add", "--", name);
      }
      await git(source, "commit", "-q", "-m", "first");
      await git(source, "push", "-q", origin, "HEAD:refs/heads/main");
    }

    port = await freePort();
    const env: NodeJS.ProcessEnv = {
      ...withoutSessionVars(),
      FOUNDRY_HOME: data,
      FOUNDRY_PORT: String(port),
      FOUNDRY_SECRETS: "file",
      FOUNDRY_TAILSCALE: path.join(binDir, "tailscale"),
      FOUNDRY_CLOCK_AHEAD: clockFile,
      FOUNDRY_GATEWAY_URL: "http://gateway.invalid:8317",
      HOME: home,
      SHELL: "/bin/sh",
      HTTPS_PROXY: "http://127.0.0.1:9",
      PATH: `${binDir}${path.delimiter}${process.env.PATH ?? ""}`,
    };
    delete env.CLAUDE_CONFIG_DIR;
    const secrets = { gateway: "sk-e2e-not-a-real-key", ...Object.fromEntries(Object.entries(TOKENS).map(([login, token]) => [`github:${login}`, token])) };
    for (const [name, value] of Object.entries(secrets)) execFileSync(bin("foundryd"), ["secret", "set", name], { env, input: `${value}\n`, stdio: "pipe" });

    let daemon: ChildProcess | undefined;
    const start = async () => {
      const fd = openSync(log, "a");
      const started = spawn(bin("foundryd"), ["run"], { env, stdio: ["ignore", "ignore", fd] });
      closeSync(fd);
      daemon = started;
      children.push(started);
      tell?.({ port, pid: started.pid });
      return until("this machine in the machine list", async () => {
        if (hasExited(started)) throw new Fatal(`the daemon exited: ${started.exitCode ?? started.signalCode}`);
        const { me: id, machines } = (await api("/api/machines")) as { me: string; machines: { id: string }[] };
        return machines.some((machine) => machine.id === id) && id;
      });
    };
    const restart = async () => {
      await stop(daemon);
      await start();
    };
    const me = await start();

    await api(`/api/machines/${me}/limits`, { max_sessions: 100 });
    await api("/api/director/settings", { ...DIRECTOR_SETTINGS, loaded: { ...DIRECTOR_SETTINGS, disputed_finding: "off" } });
    await api("/api/factory/settings", { paused: false, poll_seconds: PER_PASS, feedback_seconds: 30, max_runs: 16, max_gates: 16, model: "opus", effort: "high" });
    for (const repo of repos) await api("/api/projects", { name: repo.split("/")[1], repo: `https://github.com/${repo}` });
    const { projects } = (await api("/api/factory")) as { projects: { id: string; name: string }[] };
    for (const { id } of projects) {
      await api(`/api/projects/${id}/factory`, { on: true, logins: [BUILDER], paused: false, priority: "normal", arbiter: "", director: DIRECTOR, machines: [] });
    }

    const uiPort = await freePort();
    const preview = spawn(path.join(web, "node_modules/.bin/vite"), ["preview", "--port", String(uiPort), "--strictPort"], {
      cwd: web,
      env: { ...withoutSessionVars(), FOUNDRY_API: `http://127.0.0.1:${port}` },
      stdio: "ignore",
    });
    children.push(preview);
    const ui = `http://localhost:${uiPort}`;
    await until("the UI to answer", async () => (await fetch(`${ui}/`)).ok);

    const driven = <T>(wait: () => Promise<T>) => {
      const turn = turns();
      return advancing(wait, { clock, passes: async () => turn(await api("/api/factory", undefined, AbortSignal.timeout(5_000))), sleep });
    };
    const twoPasses = async (repo: string, between?: () => void | Promise<void>) => {
      const project = projects.find(({ name }) => name === repo.split("/")[1])!.id;
      const change = (title: string) => {
        if (github.issueBody(repo, PROOF) !== undefined) return github.retitle(repo, PROOF, title);
        github.addIssue(repo, PROOF, title, "", OWNER);
        github.comment(repo, PROOF, BUILDER, "Claimed by machine elsewhere.\n\n<!-- softfac:claim elsewhere -->");
        github.label(repo, PROOF, "factory:building", BUILDER);
      };
      const read = async (signal: AbortSignal) => {
        const answer = await api("/api/factory", undefined, signal);
        const { records } = (await api("/api/state", undefined, signal)) as { records: AnyRecord[] };
        return stateOf(answer, project, records);
      };
      await driven(() => twoFurtherPasses({ project, within: TWO_PASSES_WITHIN, read, change, between, now: () => performance.now(), sleep }));
    };
    return { github, ui, restart, api, clock, advancing: driven, twoPasses, git, log: () => readFileSync(log, "utf8"), stop: stopAll };
  } catch (error) {
    let tail = "";
    try {
      tail = readFileSync(log, "utf8").split("\n").slice(-40).join("\n");
    } catch {
    }
    await stopAll();
    throw new Error(`${error instanceof Error ? error.message : error}\n--- daemon log tail ---\n${tail}\n--- unknown to the fake GitHub ---\n${github.unknown.join("\n")}`, { cause: error });
  }
}
