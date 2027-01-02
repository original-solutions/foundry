import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { chmodSync, closeSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "../..");
export const web = path.join(root, "web");
export const bin = (name: string) => path.join(root, "target/debug", name);

export function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address() as net.AddressInfo;
      server.close(() => resolve(port));
    });
  });
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

export class Fatal extends Error {}

export async function until<T>(what: string, check: () => Promise<T | undefined | false>, ms = 60_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    try {
      const found = await check();
      if (found) return found;
    } catch (error) {
      if (error instanceof Fatal) throw error;
    }
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(100);
  }
}

const sessionVars = ["FOUNDRY_GIT_TOKEN", "GH_TOKEN", "GITHUB_TOKEN", "GIT_ASKPASS", "GIT_ALLOW_PROTOCOL", "GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0"];

export function withoutSessionVars(): NodeJS.ProcessEnv {
  const env = { ...process.env };
  for (const name of sessionVars) delete env[name];
  return env;
}

function git(cwd: string, ...args: string[]) {
  execFileSync(
    "git",
    ["-c", "user.name=Foundry E2E", "-c", "user.email=e2e@foundry.invalid", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", ...args],
    { cwd, stdio: "pipe", env: withoutSessionVars() },
  );
}

const fresh = process.env.FOUNDRY_E2E_FRESH === "1";

const sessionSteps = ["- hook: {event: SessionStart}", '- print: "fake agent ready"', "- wait_prompt", ...(fresh ? ["- sleep_ms: 5000"] : []), "- hook: {event: Stop}", ...Array(50).fill("- wait_input")];

const firstRunLogin = { loggedIn: true, authMethod: "claude.ai", email: "first-run@example.com", orgId: "4c1f0e1a-0000-4000-8000-0000000000e2", subscriptionType: "pro" };

const agentScript = () =>
  (fresh ? [`login: ${JSON.stringify(firstRunLogin)}`, "steps:", ...sessionSteps.map((step) => `  ${step}`)] : sessionSteps).join("\n") + "\n";

const agyScript = ["- sign_in", '- print: "fake agy ready"', ...Array(50).fill('- wait_prompt\n- stop: {last_assistant_message: "fake agy done"}')].join("\n") + "\n";
const grokScript = ['- print: "fake grok ready"', ...Array(50).fill('- wait_prompt\n- stop: {last_assistant_message: "fake grok done"}')].join("\n") + "\n";

export const hasExited = (child: ChildProcess) => child.exitCode !== null || child.signalCode !== null;

function exited(child: ChildProcess): Promise<void> {
  return new Promise((resolve) => {
    if (hasExited(child)) return resolve();
    child.once("exit", () => resolve());
  });
}

export async function stop(child: ChildProcess | undefined) {
  if (!child) return;
  child.kill("SIGTERM");
  await Promise.race([exited(child), sleep(10_000)]);
}

export default async function globalSetup() {
  if (process.env.FOUNDRY_E2E_BUILT !== "1") {
    execFileSync(path.join(web, "node_modules/.bin/vite"), ["build"], { cwd: web, stdio: "inherit" });
    execFileSync("cargo", ["build", "--locked", "-p", "foundryd", "-p", "foundry-holder", "-p", "foundry-fake-agent"], { cwd: root, stdio: "inherit" });
  }

  const data = mkdtempSync("/tmp/fde2e");
  chmodSync(data, 0o700);
  const home = mkdtempSync(path.join(tmpdir(), "fde2e-home-"));
  const log = path.join(home, "daemon.log");
  const children: ChildProcess[] = [];
  let apiPort = 0;

  const teardown = async () => {
    if (apiPort) {
      try {
        const state = (await (await fetch(`http://127.0.0.1:${apiPort}/api/state`)).json()) as { records: { kind: string; deleted: boolean; body: { id: string } }[] };
        for (const r of state.records) {
          if (r.kind === "terminal" && !r.deleted) await fetch(`http://127.0.0.1:${apiPort}/api/terminals/${r.body.id}/close`, { method: "POST" });
        }
      } catch {
      }
    }
    for (const child of children.reverse()) await stop(child);
    rmSync(data, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
  };

  try {
    apiPort = await freePort();
    const binDir = path.join(home, "bin");
    mkdirSync(binDir);
    const script = path.join(home, "agent.yaml");
    writeFileSync(script, agentScript());
    writeFileSync(path.join(binDir, "claude"), `#!/bin/sh\nexec ${bin("foundry-fake-agent")} --script ${script} "$@"\n`);
    chmodSync(path.join(binDir, "claude"), 0o755);
    writeFileSync(path.join(binDir, "codex"), `#!/bin/sh\ncase "$*" in\n--version) echo "codex-cli 0.179.0" ;;\nlogin|"login --device-auth") echo '{}' > "$CODEX_HOME/auth.json" ;;\n"login status") [ -f "$CODEX_HOME/auth.json" ] ;;\n*) exit 1 ;;\nesac\n`);
    chmodSync(path.join(binDir, "codex"), 0o755);
    const agySteps = path.join(home, "agy.yaml");
    writeFileSync(agySteps, agyScript);
    writeFileSync(path.join(binDir, "agy"), `#!/bin/sh\nexec ${bin("foundry-fake-agent")} agy --script ${agySteps} "$@"\n`);
    chmodSync(path.join(binDir, "agy"), 0o755);
    const grokSteps = path.join(home, "grok.yaml");
    writeFileSync(grokSteps, grokScript);
    writeFileSync(path.join(binDir, "grok"), `#!/bin/sh\nexec ${bin("foundry-fake-agent")} grok --script ${grokSteps} "$@"\n`);
    chmodSync(path.join(binDir, "grok"), 0o755);
    const tailscale = path.join(home, "tailscale");
    writeFileSync(
      tailscale,
      `#!/bin/sh\ncase "$*" in\nip) echo 127.0.0.1 ;;\n"status --self --json") echo '{"Self": {"DNSName": "e2e-machine.e2e.invalid.", "TailscaleIPs": ["127.0.0.1"]}}' ;;\n*) exit 1 ;;\nesac\n`,
    );
    chmodSync(tailscale, 0o755);

    const env: NodeJS.ProcessEnv = {
      ...withoutSessionVars(),
      FOUNDRY_HOME: data,
      FOUNDRY_PORT: String(apiPort),
      FOUNDRY_SECRETS: "file",
      FOUNDRY_TAILSCALE: tailscale,
      HOME: home,
      SHELL: "/bin/sh",
      FOUNDRY_GATEWAY_URL: "http://gateway.invalid:8317",
      PATH: `${binDir}${path.delimiter}${process.env.PATH ?? ""}`,
    };
    delete env.CLAUDE_CONFIG_DIR;
    if (fresh) {
      delete env.FOUNDRY_GATEWAY_URL;
      const githubPort = await freePort();
      env.FOUNDRY_GITHUB_API = `http://127.0.0.1:${githubPort}`;
      const github = spawn(process.execPath, [path.join(web, "e2e/github-stand-in.mjs"), home, String(githubPort)], { env: withoutSessionVars(), stdio: ["ignore", "ignore", "inherit"] });
      children.push(github);
      await until("the GitHub stand-in to answer", async () => {
        if (hasExited(github)) throw new Fatal(`the GitHub stand-in exited: ${github.exitCode ?? github.signalCode}`);
        return (await fetch(`${env.FOUNDRY_GITHUB_API}/user`)).status === 401;
      });
    }

    if (!fresh) execFileSync(bin("foundryd"), ["secret", "set", "gateway"], { env, input: "sk-e2e-not-a-real-key\n", stdio: ["pipe", "pipe", "pipe"] });

    const remote = path.join(home, "remote");
    mkdirSync(remote);
    git(remote, "init", "-q", "--bare", "remote.git");
    git(remote, "clone", "-q", "remote.git", "src");
    writeFileSync(path.join(remote, "src/README"), "demo\n");
    git(path.join(remote, "src"), "add", ".");
    git(path.join(remote, "src"), "commit", "-q", "-m", "first");
    git(path.join(remote, "src"), "push", "-q", "origin", "main");

    const fd = openSync(log, "a");
    const daemon = spawn(bin("foundryd"), ["run"], { env, stdio: ["ignore", "ignore", fd] });
    closeSync(fd);
    children.push(daemon);
    const assertRunning = () => {
      if (hasExited(daemon)) throw new Fatal(`the daemon exited: ${daemon.exitCode ?? daemon.signalCode}`);
    };
    await until("the daemon to answer", async () => {
      assertRunning();
      return (await fetch(`http://127.0.0.1:${apiPort}/api/state`)).status === 200;
    });
    await until("this machine in the machine list", async () => {
      assertRunning();
      const { me, machines } = (await (await fetch(`http://127.0.0.1:${apiPort}/api/machines`)).json()) as { me: string; machines: { id: string }[] };
      return machines.some((m) => m.id === me);
    });

    if (!fresh) {
      const added = await fetch(`http://127.0.0.1:${apiPort}/api/projects`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ name: "demo", repo: path.join(remote, "remote.git") }),
      });
      if (added.status !== 201) throw new Error(`adding the project answered ${added.status}: ${await added.text()}`);
    }

    const uiPort = await freePort();
    const preview = spawn(path.join(web, "node_modules/.bin/vite"), ["preview", "--port", String(uiPort), "--strictPort"], {
      cwd: web,
      env: { ...withoutSessionVars(), FOUNDRY_API: `http://127.0.0.1:${apiPort}` },
      stdio: "ignore",
    });
    children.push(preview);
    await until("the UI to answer", async () => (await fetch(`http://localhost:${uiPort}/`)).ok);

    process.env.FOUNDRY_E2E_URL = `http://localhost:${uiPort}`;
    process.env.FOUNDRY_E2E_API_PORT = String(apiPort);
    process.env.FOUNDRY_E2E_REPO = path.join(remote, "remote.git");
  } catch (error) {
    let tail = "";
    try {
      tail = readFileSync(log, "utf8").split("\n").slice(-40).join("\n");
    } catch {
    }
    await teardown();
    throw new Error(`${error instanceof Error ? error.message : error}\n--- daemon log tail ---\n${tail}`, { cause: error });
  }

  return teardown;
}
