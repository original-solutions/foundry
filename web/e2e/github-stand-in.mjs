import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import http from "node:http";
import path from "node:path";

const [home, port] = process.argv.slice(2);
if (!home || !port) throw new Error("usage: github-stand-in.mjs <home> <port>");

const login = "first-run";
const token = "first-run-not-a-real-token";
const repos = [
  { owner: "first-run", name: "shop", private: true, pushed_at: "2026-12-30T10:00:00Z", files: { README: "shop\n" } },
  { owner: "first-run", name: "blank", private: false, pushed_at: "2026-12-20T10:00:00Z" },
  { owner: "first-run-labs", name: "site", private: false, pushed_at: "2026-12-10T10:00:00Z", files: { README: "site\n", ".dw/config.yml": "factory:\n  gate: [\"true\"]\n" } },
  { owner: "firstrunorganisationwithalongloginname", name: "arepowhosenamehasnobreakinitanywhereandislongerthanaphoneiswide", private: true, pushed_at: "2026-12-05T10:00:00Z", files: { README: "long\n" } },
];
const perPage = 2;

const bin = path.join(home, "bin");
const origins = path.join(home, "github");
const quoted = (text) => `'${text.replaceAll("'", `'\\''`)}'`;
const realGit = execFileSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).trim();

function program(name, body) {
  writeFileSync(path.join(bin, name), `#!/bin/sh\n${body}`);
  chmodSync(path.join(bin, name), 0o755);
}

function git(cwd, ...args) {
  execFileSync(realGit, ["-c", "user.name=Foundry E2E", "-c", "user.email=e2e@foundry.invalid", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", ...args], { cwd, stdio: "pipe" });
}

mkdirSync(bin, { recursive: true });
for (const { owner, name, files } of repos) {
  const origin = path.join(origins, owner, `${name}.git`);
  mkdirSync(origin, { recursive: true });
  git(origin, "init", "-q", "--bare");
  if (!files) continue;
  const work = path.join(origins, "work", owner, name);
  mkdirSync(work, { recursive: true });
  git(work, "init", "-q");
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(path.dirname(path.join(work, file)), { recursive: true });
    writeFileSync(path.join(work, file), text);
  }
  git(work, "add", ".");
  git(work, "commit", "-q", "-m", "first");
  git(work, "push", "-q", origin, "main");
}

program(
  "gh",
  `case "$*" in
"auth login --help") echo "--insecure-storage --skip-ssh-key --scopes" ;;
"auth login "*)
  mkdir -p "$GH_CONFIG_DIR"
  cat > "$GH_CONFIG_DIR/hosts.yml" <<'YAML'
github.com:
    git_protocol: https
    users:
        ${login}:
            oauth_token: ${token}
    oauth_token: ${token}
    user: ${login}
YAML
  echo "Logged in as ${login}" ;;
*) exit 1 ;;
esac
`,
);

program(
  "git",
  `skip=0
sub=
for a do
  if [ $skip = 1 ]; then skip=0; continue; fi
  case $a in
    -C|-c|--git-dir|--work-tree|--namespace|--config-env) skip=1 ;;
    -*) ;;
    *) sub=$a; break ;;
  esac
done
if [ "$sub" = config ]; then exec ${quoted(realGit)} "$@"; fi
if [ -n "\${GIT_ALLOW_PROTOCOL+set}" ]; then
  GIT_ALLOW_PROTOCOL="$GIT_ALLOW_PROTOCOL:file"
  export GIT_ALLOW_PROTOCOL
fi
exec ${quoted(realGit)} -c ${quoted(`url.${origins}/.insteadOf=https://github.com/`)} "$@"
`,
);

const listed = ({ owner, name, private: hidden, pushed_at }) => ({
  name,
  full_name: `${owner}/${name}`,
  owner: { login: owner },
  private: hidden,
  pushed_at,
  default_branch: "main",
  archived: false,
  disabled: false,
  permissions: { admin: true, maintain: true, push: true, triage: true, pull: true },
});

function answer(url) {
  if (url.pathname === "/user") return { status: 200, body: { login } };
  if (url.pathname === "/user/repos") {
    const page = Number(url.searchParams.get("page") ?? "1");
    const next = page * perPage < repos.length ? { link: `<http://127.0.0.1:${port}/user/repos?page=${page + 1}>; rel="next"` } : {};
    return { status: 200, headers: next, body: repos.slice((page - 1) * perPage, page * perPage).map(listed) };
  }
  const [, owner, name, rest = ""] = /^\/repos\/([^/]+)\/([^/]+)(\/.*)?$/.exec(url.pathname) ?? [];
  const repo = repos.find((r) => r.owner === owner && r.name === name);
  if (repo && rest === "") return { status: 200, body: listed(repo) };
  if (repo && rest === "/commits") return repo.files ? { status: 200, body: [{ sha: "0".repeat(40) }] } : { status: 409, body: { message: "Git Repository is empty." } };
  const text = repo?.files?.[decodeURIComponent(rest.replace("/contents/", ""))];
  if (text !== undefined) return { status: 200, body: { type: "file", encoding: "base64", content: Buffer.from(text).toString("base64"), sha: "0".repeat(40) } };
  return { status: 404, body: { message: "Not Found" } };
}

http
  .createServer((request, response) => {
    const allowed = request.headers.authorization === `Bearer ${token}`;
    const { status, headers = {}, body } = allowed ? answer(new URL(request.url ?? "/", "http://127.0.0.1")) : { status: 401, body: { message: "Bad credentials" } };
    response.writeHead(status, { "content-type": "application/json", ...headers });
    response.end(JSON.stringify(body));
  })
  .listen(Number(port), "127.0.0.1");
