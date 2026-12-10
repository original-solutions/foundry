import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "..");

function parseArgs() {
  const args = process.argv.slice(2);
  let skipBuild = false;
  let only = null;
  let scale = 1;
  let out = null;
  let baseline = null;
  let prev = null;
  for (let i = 0; i < args.length; i += 1) {
    const a = args[i];
    if (a === "--skip-build") skipBuild = true;
    else if (a === "--only" && args[i + 1]) {
      only = args[i + 1];
      i += 1;
    } else if (a === "--scale" && args[i + 1]) {
      scale = Math.max(1, Number.parseInt(args[i + 1], 10) || 1);
      i += 1;
    } else if (a === "--out" && args[i + 1]) {
      out = args[i + 1];
      i += 1;
    } else if (a === "--baseline" && args[i + 1]) {
      baseline = args[i + 1];
      i += 1;
    } else if (a === "--prev" && args[i + 1]) {
      prev = args[i + 1];
      i += 1;
    }
  }
  return { skipBuild, only, scale, out, baseline, prev };
}

function run(cmd, args, opts = {}) {
  return execFileSync(cmd, args, {
    cwd: root,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
    ...opts,
  });
}

function gitSha() {
  return run("git", ["rev-parse", "--short", "HEAD"]).trim();
}

function gitBranch() {
  return run("git", ["rev-parse", "--abbrev-ref", "HEAD"]).trim();
}

function gitBase() {
  try {
    return run("git", ["merge-base", "HEAD", "origin/main"]).trim().slice(0, 8);
  } catch {
    return null;
  }
}

function loadById(filePath) {
  if (!filePath) return null;
  const resolved = path.resolve(root, filePath);
  if (!fs.existsSync(resolved)) throw new Error(`comparison file not found: ${resolved}`);
  const parsed = JSON.parse(fs.readFileSync(resolved, "utf8"));
  const list = Array.isArray(parsed) ? parsed : parsed.results ?? [];
  return new Map(list.map((r) => [r.id, r]));
}

function fmtSpeedup(baseMs, nowMs) {
  if (!baseMs || !nowMs || nowMs <= 0) return "-";
  return `${(baseMs / nowMs).toFixed(2)}x`;
}

function main() {
  const opts = parseArgs();
  if (!opts.skipBuild) {
    execFileSync("npm", ["--prefix", "web", "run", "build"], {
      cwd: root,
      stdio: "inherit",
    });
    execFileSync(
      "cargo",
      [
        "build",
        "--release",
        "--locked",
        "-p",
        "foundryd",
        "-p",
        "foundry-holder",
        "-p",
        "foundry-fake-agent",
        "--bins",
        "--example",
        "perf_bench",
      ],
      { cwd: root, stdio: "inherit" },
    );
  }

  const common = ["--json", "--scale", String(opts.scale)];
  if (opts.only) common.push("--only", opts.only);

  const webOut = run("node", [path.join(here, "web_bench.mjs"), ...common]);
  const rustOut = run(
    path.join(root, "target", "release", "examples", "perf_bench"),
    common,
  );

  const results = [...JSON.parse(webOut), ...JSON.parse(rustOut)];
  const report = {
    generated_at: new Date().toISOString(),
    branch: gitBranch(),
    commit: gitSha(),
    base_commit: gitBase(),
    scale: opts.scale,
    results,
  };

  if (opts.out) {
    fs.mkdirSync(path.dirname(path.resolve(root, opts.out)), { recursive: true });
    fs.writeFileSync(path.resolve(root, opts.out), `${JSON.stringify(report, null, 2)}\n`);
  }

  const baseMap = loadById(opts.baseline);
  const prevMap = loadById(opts.prev);

  console.log("");
  console.log("| Benchmark | Surface | p50 (ms) | p95 (ms) | vs Prev (p50) | vs Main (p50) |");
  console.log("|---|---|---:|---:|---:|---:|");
  for (const r of results) {
    const prevR = prevMap?.get(r.id);
    const baseR = baseMap?.get(r.id);
    console.log(
      `| ${r.id} | ${r.surface} | ${r.p50_ms.toFixed(2)} | ${r.p95_ms.toFixed(2)} | ${fmtSpeedup(prevR?.p50_ms, r.p50_ms)} | ${fmtSpeedup(baseR?.p50_ms, r.p50_ms)} |`,
    );
  }
}

main();
