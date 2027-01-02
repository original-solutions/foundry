import { existsSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const GOAL_SECONDS = 300;
const ROOT = fileURLToPath(new URL("../", import.meta.url));
const WORKFLOW_PATH = ".github/workflows/check.yml";
const NO_OP_STEP = "nothing this job checks changed";
const SETUP_STEP = /^(Set up |Complete job$|Post |Pre |Run actions\/|Run \.\/\.github\/actions\/|Run taiki-e\/install-action@)/;
const LANES = ["pull request", "queue", "main", "other"];
const CLASSES = ["full", "path-selected", "no-op", "unconfirmed"];
const STEP_OUTCOME_CHECKS = ["lint", "web", "e2e", "release-cfg", "macos-check"];
const GATE_COMMAND = /^(cargo (fmt|clippy|check|build|test)|npm .*\brun) /;
const FLAG_NEEDS = [
  ["rust", "e2e"],
  ["web", "e2e"],
  ["release_cfg", "rust"],
  ["macos", "rust"],
];
const SHARE_OPTIONS = [
  [/ --(partition|shard)[ =](["']?)[\w:/]+\2/g, ""],
  [/ --(?= >|["']|$)/g, ""],
];
const SPEED_OPTIONS = [
  [/ (--test-threads|-j|--jobs|--build-jobs|--archive-file|--workspace-remap|--extract-to)[ =]\S+/g, ""],
  [/ --workers[ =][\w%]+/g, ""],
  [/ (--no-fail-fast|--extract-overwrite|--locked|--offline|--frozen)(?= |$)/g, ""],
  ...SHARE_OPTIONS,
];

export class EvidenceError extends Error {}

const unquote = (text) => text.trim().replace(/^(["'])(.*)\1$/, "$2");
const withoutComment = (text) => text.replace(/\s+#.*$/, "");
const PLAYWRIGHT_START = /^Running \d+ tests? using \d+ workers?/;
const baseName = (check) => check.split(" (")[0];
const partitionOf = (check) => Number(check.match(/ \((\d+)\)$/)?.[1] ?? 0);
const without = (options, text) => options.reduce((rest, [from, to]) => rest.replace(from, to), text);
const withoutShare = (text) => without(SHARE_OPTIONS, text);
const plural = (count, noun) => `${count} ${noun}${count === 1 ? "" : "s"}`;
const unique = (items) => [...new Set(items)];
const seconds = (from, to) => (Date.parse(to) - Date.parse(from)) / 1000;

function yamlList(inline, following) {
  const value = withoutComment(` ${inline}`).trim();
  if (value.startsWith("[")) return value.replace(/^\[|\]$/g, "").split(",").map(unquote).filter(Boolean);
  if (value) return [unquote(value)];
  const items = [];
  for (const line of following) {
    const item = line.match(/^\s+- (.+)$/);
    if (!item) break;
    items.push(unquote(withoutComment(item[1])));
  }
  return items;
}

export function requiredChecks(config) {
  const lines = config.split("\n");
  const found = lines.flatMap((line, index) => (/^\s+required_checks:/.test(line) ? [index] : []));
  if (found.length !== 1) throw new EvidenceError("the config has no single factory.required_checks list");
  const index = found[0];
  const names = yamlList(lines[index].replace(/^\s+required_checks:/, ""), lines.slice(index + 1));
  if (names.length === 0) throw new EvidenceError("factory.required_checks is empty");
  const repeated = names.find((name, i) => names.indexOf(name) !== i);
  if (repeated) throw new EvidenceError(`factory.required_checks names ${repeated} twice`);
  return names;
}

export function workflowGraph(text) {
  const lines = text.split("\n");
  const graph = {};
  let job = null;
  for (let i = lines.findIndex((line) => /^jobs:/.test(line)) + 1; i > 0 && i < lines.length; i += 1) {
    const line = lines[i];
    if (/^\S/.test(line) && !line.startsWith("#")) break;
    const header = line.match(/^ {2}([\w-]+):\s*(#.*)?$/);
    if (header) {
      job = graph[header[1]] = { needs: [], flag: null };
      continue;
    }
    if (!job) continue;
    const needs = line.match(/^ {4}needs:(.*)$/);
    if (needs) job.needs = yamlList(needs[1], lines.slice(i + 1));
    job.flag ??= line.match(/needs\.changes\.outputs\.(\w+)/)?.[1] ?? null;
  }
  return graph;
}

export function stats(walls) {
  const n = walls.length;
  if (n === 0) return { n, median: null, p90: null, under: null };
  const sorted = [...walls].sort((a, b) => a - b);
  return {
    n,
    median: (sorted[Math.floor((n - 1) / 2)] + sorted[Math.floor(n / 2)]) / 2,
    p90: sorted[Math.ceil((n * 90) / 100) - 1],
    under: sorted.filter((wall) => wall < GOAL_SECONDS).length / n,
  };
}

function cleanLines(log) {
  return log
    .replace(/^\ufeff/, "")
    .split("\n")
    .map((line) =>
      line
        .replace(/\r$/, "")
        .replace(/^\d{4}-\d\d-\d\dT[\d:.]+Z ?/, "")
        .replace(/\u001b\[[0-9;]*[A-Za-z]/g, ""),
    );
}

function commandSections(log) {
  const sections = [];
  let section = null;
  let part = "output";
  let actions = 0;
  for (const line of cleanLines(log)) {
    if (line.startsWith("##[start-action ")) actions += 1;
    if (line.startsWith("##[end-action ")) actions -= 1;
    if (line.startsWith("##[group]Run ")) {
      section = { command: [], env: {}, output: [], setup: actions > 0 };
      sections.push(section);
      part = "command";
    } else if (!section) {
      continue;
    } else if (part === "output") {
      section.output.push(line);
    } else if (line === "##[endgroup]") {
      part = "output";
    } else if (/^(shell|env|with):/.test(line)) {
      part = line.startsWith("env:") ? "env" : "other";
    } else if (part === "env") {
      const pair = line.match(/^ {2}(\w+): (.*)$/);
      if (pair) section.env[pair[1]] = pair[2];
    } else if (part === "command") {
      section.command.push(line);
    }
  }
  return sections.map((entry) => ({
    ...entry,
    command: entry.command.join("\n").replace(/\\\n/g, " ").replace(/\s+/g, " ").trim(),
  }));
}

function readLogs(item, jobs) {
  const logs = new Map();
  for (const job of jobs) {
    const text = item.logs[job.id];
    if (typeof text === "string" && text.length > 0) logs.set(job.name, { text, sections: commandSections(text) });
  }
  return logs;
}

const logShowsFailure = (text) =>
  cleanLines(text).some(
    (line) =>
      /^##\[error\]Process completed with exit code [1-9]/.test(line) ||
      /^##\[end-action [^\]]*outcome=(failure|cancelled)/.test(line),
  );

function laneOf(run) {
  if (run.event === "pull_request") return "pull request";
  if (run.event === "merge_group") return "queue";
  if (run.event !== "push") return "other";
  if (run.head_branch === "main") return "main";
  return /^(foundry-queue|gh-readonly-queue)\//.test(run.head_branch ?? "") ? "queue" : "other";
}

function judgeAttempt(item, number, required) {
  const saved = item.attempts[number];
  if (!saved) return { attempt: number, inspected: false, outcome: "unavailable", reasons: [`attempt ${number} was not saved`] };
  const { run, jobs: listing } = saved;
  const unavailable = (reason) => ({ attempt: number, inspected: false, outcome: "unavailable", reasons: [reason] });
  if (run?.id !== item.run.id || run.run_attempt !== number) {
    return unavailable(`attempt-${number}.json is not attempt ${number} of run ${item.run.id}`);
  }
  if (!Array.isArray(listing?.jobs)) return unavailable(`attempt-${number}-jobs.json lists no jobs`);
  const { jobs } = listing;
  const pending = [];
  const cancelled = [];
  const failed = [];
  const missing = [];
  const expected = { run_id: item.run.id, run_attempt: number, head_sha: item.run.head_sha };
  if (run.head_sha !== item.run.head_sha) missing.push(`attempt-${number}.json is of another revision`);
  if (listing.total_count !== jobs.length) missing.push(`${jobs.length} of ${listing.total_count} jobs are saved`);
  if (run.status !== "completed") pending.push(`the run is ${run.status}`);
  else if (run.conclusion === "cancelled") cancelled.push("the run is cancelled");
  else if (run.conclusion !== "success") failed.push(`the run is ${run.conclusion}`);
  for (const name of required) {
    const matches = jobs.filter((job) => job.name === name);
    if (matches.length !== 1) {
      missing.push(matches.length === 0 ? `${name}: missing` : `${name}: ${matches.length} jobs have this name`);
      continue;
    }
    const [job] = matches;
    for (const [field, value] of Object.entries(expected)) {
      if (job[field] !== value) missing.push(`${name}: ${field} is ${job[field]}, not ${value}`);
    }
    if (job.status !== "completed") pending.push(`${name}: ${job.status}`);
    else if (job.conclusion === "cancelled") cancelled.push(`${name}: cancelled`);
    else if (job.conclusion !== "success") failed.push(`${name}: ${job.conclusion}`);
    else {
      for (const step of job.steps ?? []) {
        if (!["success", "skipped"].includes(step.conclusion)) {
          failed.push(`${name}: step ${step.name} is ${step.conclusion}`);
        }
      }
      if (logShowsFailure(item.logs[job.id] ?? "")) failed.push(`${name}: its log shows a failed step`);
    }
  }
  const reasons = [...pending, ...cancelled, ...failed, ...missing];
  let outcome = "green";
  if (pending.length > 0) outcome = "pending";
  else if (run.conclusion === "cancelled") outcome = "cancelled";
  else if (failed.length > 0) outcome = "failed";
  else if (cancelled.length > 0) outcome = "cancelled";
  else if (missing.length > 0) outcome = "missing data";
  return { attempt: number, inspected: true, outcome, reasons };
}

function timeRun(item, jobs, graph) {
  const problems = [];
  const created = item.run.created_at;
  const readyAt = (job) => {
    const needs = graph[baseName(job.name)]?.needs;
    if (!needs) {
      problems.push(`${job.name}: check.yml has no job of this name`);
      return created;
    }
    let ready = created;
    for (const need of needs) {
      const before = jobs.filter((other) => baseName(other.name) === need);
      if (before.length === 0) problems.push(`${job.name}: its prerequisite ${need} is not a required check`);
      for (const other of before) if (seconds(ready, other.completed_at) > 0) ready = other.completed_at;
    }
    return ready;
  };
  const timed = jobs.map((job) => {
    const offsets = [job.created_at, job.started_at, job.completed_at].map((time) => seconds(created, time));
    const ordered = offsets.every((value, i) => Number.isFinite(value) && value >= (i === 0 ? 0 : offsets[i - 1]));
    if (!ordered) problems.push(`${job.name}: its times are missing or out of order`);
    return {
      name: job.name,
      wait: seconds(readyAt(job), job.started_at),
      duration: seconds(job.started_at, job.completed_at),
      end: seconds(created, job.completed_at),
    };
  });
  for (const job of timed) if (job.wait < 0) problems.push(`${job.name}: it started before its prerequisites finished`);
  if (problems.length > 0) return { problems: unique(problems), timing: null };
  const last = timed.reduce((a, b) => (b.end > a.end ? b : a));
  const lastPart = (name) =>
    timed.filter((job) => baseName(job.name) === name).reduce((a, b) => (a && a.end >= b.end ? a : b), null);
  const lastPartition = lastPart("test");
  const chain = [lastPart("changes"), lastPart("test-build"), lastPartition].filter(Boolean);
  return {
    problems,
    timing: {
      wall: last.end,
      initialWait: Math.min(...jobs.map((job) => seconds(created, job.started_at))),
      runnerSeconds: timed.reduce((sum, job) => sum + job.duration, 0),
      jobs: timed,
      path: lastPartition && {
        segments: chain.map(({ name, wait, duration }) => ({ name, wait, duration })),
        end: lastPartition.end,
        lastRequired: last.name,
        after: last.end - lastPartition.end,
      },
    },
  };
}

function workKind(job) {
  const steps = job.steps ?? [];
  if (steps.length === 0) return { kind: "unproven", reason: `${job.name}: no step records` };
  const ran = workSteps(job);
  const noOp = steps.some((step) => step.name === NO_OP_STEP && step.conclusion === "success");
  if (noOp && ran.length === 0) return { kind: "no-op" };
  if (noOp) return { kind: "unproven", reason: `${job.name}: it ran both its work and its no-op step` };
  if (ran.length === 0) return { kind: "unproven", reason: `${job.name}: no work step ran` };
  return { kind: "full" };
}

const workSteps = (job) =>
  (job.steps ?? [])
    .filter((step) => step.conclusion === "success" && step.name !== NO_OP_STEP && !SETUP_STEP.test(step.name))
    .map((step) => withoutShare(step.name.replace(/^(Run [\w.-]+\/[\w./-]+)@\S+$/, "$1")));

function classifyWork(jobs, logs, graph, lane) {
  const reasons = [];
  const kinds = {};
  for (const job of jobs) {
    const { kind, reason } = workKind(job);
    kinds[job.name] = kind;
    if (reason) reasons.push(reason);
  }
  const flags = {};
  for (const line of cleanLines(logs.get("changes")?.text ?? "")) {
    const flag = line.match(/^(\w+)=(true|false)$/);
    if (flag) flags[flag[1]] = flag[2] === "true";
  }
  if (Object.keys(flags).length === 0) reasons.push("changes: no flags in its log, so the selection is unconfirmed");
  else {
    for (const job of jobs) {
      const flag = graph[baseName(job.name)]?.flag;
      if (!flag || kinds[job.name] === "unproven") continue;
      if (!(flag in flags)) reasons.push(`${job.name}: the changes job set no ${flag}`);
      else if (flags[flag] !== (kinds[job.name] === "full")) {
        reasons.push(`${job.name}: ${kinds[job.name]}, but the changes job set ${flag}=${flags[flag]}`);
      }
    }
    for (const [flag, needed] of FLAG_NEEDS) {
      if (flags[flag] && !flags[needed]) reasons.push(`changes: ${flag}=true needs ${needed}=true`);
    }
  }
  const suites = jobs.filter((job) => job.name !== "changes").map((job) => kinds[job.name]);
  if (lane === "main" && suites.includes("no-op")) reasons.push("main runs every suite, and this run skipped one");
  let work = "path-selected";
  if (reasons.length > 0) work = "unconfirmed";
  else if (suites.every((kind) => kind === "full")) work = "full";
  else if (suites.every((kind) => kind === "no-op")) work = "no-op";
  return { kinds, reasons, work };
}

const newSuite = (key) => ({
  key,
  platforms: [],
  problems: [],
  executed: new Map(),
  ignored: null,
  ignoredNames: null,
  selections: [],
  supplied: null,
});

function addExecuted(suite, name, mark) {
  if (suite.executed.has(name)) suite.problems.push(`${name} ran twice`);
  suite.executed.set(name, mark);
}

function mergeSuite(suites, part) {
  const suite = suites.get(part.key);
  if (!suite) {
    suites.set(part.key, part);
    return;
  }
  if (suite.count !== undefined || part.count !== undefined) {
    suite.count = (suite.count ?? suite.executed.size) + (part.count ?? part.executed.size);
  }
  suite.platforms = unique([...suite.platforms, ...part.platforms]);
  suite.problems.push(...part.problems);
  for (const [name, mark] of part.executed) addExecuted(suite, name, mark);
  suite.selections = unique([...suite.selections, ...part.selections]);
  suite.ignored += part.ignored;
  if (part.ignoredNames) suite.ignoredNames = new Set([...(suite.ignoredNames ?? []), ...part.ignoredNames]);
}

function normalSelection({ command, env }) {
  const plain = without(SPEED_OPTIONS, ` ${command}`).trim();
  const named = unique([...command.matchAll(/\$\{?(\w+)/g)].map((match) => match[1]));
  const used = ["RUSTFLAGS", ...named].filter((name) => name in env);
  return [plain, ...used.map((name) => `${name}=${env[name]}`)].join("; ");
}

function cargoProfile(command) {
  if (/ (--release|-r)( |$)/.test(command)) return "release";
  return command.match(/ --cargo-profile[ =](\S+)/)?.[1] ?? "dev";
}

function parseNextest(section, where) {
  const problems = [];
  const tests = [];
  const { output } = section;
  const start = output.findIndex((line) => /^\s+Starting \d+ tests? across /.test(line));
  if (start < 0) return null;
  const [, count, skipped] = output[start].match(/Starting (\d+) tests? across \d+ binar(?:y|ies)(?: \((\d+) tests? skipped\))?/) ?? [];
  const expected = Number(count);
  const notRun = Number(skipped ?? 0);
  const profile = output.slice(0, start).join("\n").match(/with nextest profile: (\S+)/)?.[1];
  if (!profile) problems.push(`${where}: its log does not name the nextest profile`);
  const end = output.findIndex((line, i) => i > start && /^\s+Summary \[/.test(line));
  for (const line of output.slice(start + 1, end < 0 ? undefined : end)) {
    const result = line.match(/^\s+([A-Z][A-Z0-9 /+-]*?) \[\s*[\d.]+s\] \(\s*\d+\/\d+\) (\S+ .+)$/);
    if (!result) continue;
    tests.push(result[2]);
    if (!["PASS", "LEAK"].includes(result[1])) problems.push(`${where}: ${result[2]} is ${result[1]}`);
  }
  if (tests.length !== expected) problems.push(`${where}: ${tests.length} of ${expected} tests are in the log`);
  if (end < 0) problems.push(`${where}: no nextest summary`);
  else {
    const [, ran, passed] = output[end].match(/\] (\d+) tests? run: (\d+) passed/) ?? [];
    if (Number(ran) !== expected || Number(passed) !== expected || / (failed|timed out|exec failed)/.test(output[end])) {
      problems.push(`${where}: its nextest summary is not ${plural(expected, "passed test")}`);
    }
    const skippedAtEnd = Number(output[end].match(/(\d+) skipped/)?.[1] ?? 0);
    if (skippedAtEnd !== notRun) problems.push(`${where}: its summary and its start disagree on skipped tests`);
  }
  return { problems, tests, total: expected + notRun, profile: profile ?? "unknown" };
}

function findArchive(jobs, logs) {
  const parts = jobs.filter((job) => baseName(job.name) === "test-build").map((job) => job.name);
  const gaps = (parts.length > 0 ? parts : ["test-build"])
    .filter((name) => !logs.get(name))
    .map((name) => `${name}: no log, so the archive's profile is unknown`);
  const builds = parts.flatMap((name) => logs.get(name)?.sections ?? []).filter(({ command }) => / nextest archive /.test(command));
  if (gaps.length === 0 && builds.length !== 1) {
    const effect = builds.length === 0 ? "the archive's profile is unknown" : "they cannot be matched to the partitions";
    gaps.push(`test-build: ${plural(builds.length, "archive command")} in its logs, so ${effect}`);
  }
  return { archive: gaps.length === 0 ? builds[0] : null, gaps };
}

const runsNextest = (job, log) =>
  workSteps(job).some((name) => /\bnextest run\b/.test(name)) ||
  (log?.sections ?? []).some((section) => /\bcargo nextest run\b/.test(section.command));

function testingParts(kind, jobs, logs) {
  const testing = jobs.filter((job) => baseName(job.name) === kind && runsNextest(job, logs.get(job.name)));
  return testing.map((job) => job.name).sort((a, b) => partitionOf(a) - partitionOf(b));
}

function platformOf(job) {
  const named = (job.labels ?? []).join(" ").match(/macos|ubuntu|linux/i)?.[0].toLowerCase();
  return named?.replace("ubuntu", "linux") ?? "unknown";
}

function nextestSuites(jobs, logs, suites, gaps) {
  const shares = new Map();
  const built = findArchive(jobs, logs);
  for (const job of jobs) {
    const kind = baseName(job.name);
    if (!["test", "release-cfg", "macos-check"].includes(kind)) continue;
    const testing = testingParts(kind, jobs, logs);
    const partitions = testing.length;
    const log = logs.get(job.name);
    if (!log) {
      gaps.push(`${job.name}: no log`);
      continue;
    }
    let found = false;
    for (const section of log.sections) {
      if (!/\bcargo nextest run\b/.test(section.command)) continue;
      const run = parseNextest(section, job.name);
      if (!run) continue;
      found = true;
      let cargo = cargoProfile(section.command);
      let archive = null;
      if (/ --archive-file[ =]/.test(section.command)) {
        ({ archive } = built);
        gaps.push(...built.gaps);
        cargo = archive ? cargoProfile(archive.command) : "unknown";
      }
      const key = `nextest ${platformOf(job)} ${cargo}/${run.profile}`;
      if (!suites.has(key)) suites.set(key, newSuite(key));
      const suite = suites.get(key);
      suite.problems.push(...run.problems);
      for (const name of run.tests) addExecuted(suite, name, "PASS");
      const selection = [archive, section].filter(Boolean).map(normalSelection).join(" | ");
      if (!suite.selections.includes(selection)) suite.selections.push(selection);
      const share = section.command.match(/ --partition[ =]["']?(\w+):(\d+)\/(\d+)/);
      if (kind !== "test" && partitions === 1 && !share) continue;
      const [, method, index, of] = share ?? [];
      if ((share || partitions > 1) && (Number(index) !== testing.indexOf(job.name) + 1 || Number(of) !== partitions)) {
        suite.problems.push(`${job.name} ran partition ${index ?? "none"} of ${of ?? "none"}`);
      }
      if (!shares.has(key)) shares.set(key, { kind, partitions, runs: [] });
      shares.get(key).runs.push({ total: run.total, ran: run.tests.length, method });
    }
    if (found) continue;
    if (partitions === 0) gaps.push(`${kind}: no nextest run in its log`);
    else if (testing.includes(job.name)) gaps.push(`${job.name}: no nextest run in its log`);
  }
  for (const [key, { kind, partitions, runs }] of shares) {
    const suite = suites.get(key);
    if (runs.length !== partitions) {
      suite.problems.push(`${runs.length} of ${partitions} partitions are in the logs`);
    } else if (unique(runs.map((run) => run.total)).length > 1 || unique(runs.map((run) => run.method)).length > 1) {
      suite.problems.push("the partitions disagree on how many tests there are or how they are split");
    } else if (kind === "test") suite.ignored = runs[0].total - runs.reduce((sum, run) => sum + run.ran, 0);
  }
}

const ownSections = (log) => log.sections.filter((section) => !section.setup);

const npmScripts = (section) =>
  section.output.filter((line) => /^> /.test(line) && !/^> \S+@\S+ \S+$/.test(line)).map((line) => line.slice(2).trim());

function playwrightSelection(section) {
  const { command, env } = section;
  const text = [command, ...npmScripts(section)].join(" > ");
  if (!/\bplaywright test\b/.test(text)) return null;
  const settings = Object.keys(env).filter((name) => /^(FOUNDRY|PLAYWRIGHT)_/.test(name));
  return [normalSelection({ command: text, env }), ...settings.map((name) => `${name}=${env[name]}`)].join("; ");
}

function playwrightSuites(section, suites) {
  const lines = section.output;
  const selection = playwrightSelection(section);
  const starts = lines.flatMap((line, i) => (PLAYWRIGHT_START.test(line) ? [i] : []));
  starts.forEach((start, n) => {
    const expected = Number(lines[start].match(/\d+/)[0]);
    const output = lines.slice(start + 1, starts[n + 1]);
    const tests = [];
    for (const line of output) {
      const result = line.match(/^\s+([✓✘x-]|ok)\s+\d+ \[([^\]]+)\] › (.+?):\d+:\d+ › (.+)$/);
      if (!result) continue;
      const title = result[4].replace(/ \(\d+(\.\d+)?(ms|s|m|h)\)$/, "");
      tests.push({ mark: result[1], project: result[2], name: `[${result[2]}] › ${result[3]} › ${title}` });
    }
    const fresh = tests.length > 0 && tests.every((entry) => entry.project === "first-run");
    const key = `playwright ${fresh ? "fresh" : "main"}`;
    const repeated = suites.has(key);
    if (!repeated) suites.set(key, newSuite(key));
    const suite = suites.get(key);
    if (repeated) suite.problems.push("it ran twice");
    if (selection === null) suite.problems.push("its log does not show the playwright command");
    else suite.selections.push(selection);
    const skipped = tests.filter((entry) => entry.mark === "-");
    const ran = tests.filter((entry) => entry.mark !== "-");
    for (const entry of ran) addExecuted(suite, entry.name, entry.mark === "✘" || entry.mark === "x" ? "✘" : "✓");
    suite.ignoredNames = new Set(skipped.map((entry) => entry.name));
    suite.ignored = skipped.length;
    const total = (word) => Number(output.join("\n").match(new RegExp(`^ {2}(\\d+) ${word}\\b`, "m"))?.[1] ?? 0);
    for (const word of ["failed", "flaky", "interrupted", "did not run"]) {
      if (total(word) > 0) suite.problems.push(`${total(word)} ${word}`);
    }
    if (tests.length !== expected) suite.problems.push(`${tests.length} of ${expected} tests are in the log`);
    if (total("passed") !== ran.length || total("skipped") !== skipped.length) {
      suite.problems.push("its summary does not match the tests in the log");
    }
  });
}

function nameDoctests(lines, suite) {
  const tests = lines
    .map((line) => line.match(/^test (\S+ - .*?)\(line (\d+)\)(.*?) \.\.\. (ok|ignored|FAILED)\b/))
    .filter(Boolean)
    .map(([, item, line, kind, mark]) => ({ name: `${item.trim()}${kind}`, line: Number(line), mark }))
    .sort((one, other) => one.line - other.line);
  if (tests.length === 0) return 0;
  suite.ignoredNames = new Set();
  const linesOf = new Map();
  for (const { name, line, mark } of tests) {
    const places = linesOf.get(name) ?? [];
    if (!places.includes(line)) places.push(line);
    linesOf.set(name, places);
    const nth = places.indexOf(line) + 1;
    const identity = nth === 1 ? name : `${name} #${nth}`;
    if (mark === "ignored") suite.ignoredNames.add(identity);
    else addExecuted(suite, identity, "✓");
  }
  return tests.length;
}

function countedSuites(log, job, suites) {
  const lines = log.sections.flatMap((section) => section.output);
  if (job === "web") {
    const found = lines.map((line) => line.match(/^\s+Tests\s+(.+) \((\d+)\)$/)).filter(Boolean);
    if (found.length === 0) return;
    const suite = newSuite("vitest");
    suite.count = found.reduce((sum, match) => sum + Number(match[1].match(/(\d+) passed/)?.[1] ?? 0), 0);
    suite.ignored = found.reduce((sum, match) => sum + Number(match[1].match(/(\d+) skipped/)?.[1] ?? 0), 0);
    if (found.some((match) => / failed/.test(match[1]))) suite.problems.push("its summary has failed tests");
    suites.set("vitest", suite);
    return;
  }
  const sections = lines.filter((line) => /^\s+Doc-tests /.test(line)).length;
  const started = lines.map((line) => line.match(/^running (\d+) tests?$/)).filter(Boolean);
  const results = lines.map((line) => line.match(/^test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored/)).filter(Boolean);
  if (sections === 0 || results.length === 0) return;
  const suite = newSuite("doctest");
  const passed = results.reduce((sum, match) => sum + Number(match[2]), 0);
  suite.ignored = results.reduce((sum, match) => sum + Number(match[4]), 0);
  const announced = started.reduce((sum, match) => sum + Number(match[1]), 0);
  const named = nameDoctests(lines, suite);
  if (named === 0) suite.count = passed;
  else if (named !== announced || suite.executed.size !== passed) suite.problems.push("its log is not complete");
  if (results.some((match) => match[1] !== "ok" || match[3] !== "0")) suite.problems.push("its summary has failed tests");
  if (announced !== passed + suite.ignored || results.length < sections) suite.problems.push("its log is not complete");
  suites.set("doctest", suite);
}

const sameNames = (one, other) => one.size === other.size && [...one.keys()].every((name) => other.has(name));

function suppliedSuites(item, suites, gaps) {
  const { results, run } = item;
  if (!results) return;
  for (const [field, value] of Object.entries({ run_id: run.id, run_attempt: 1, head_sha: run.head_sha })) {
    if (results[field] !== value) {
      gaps.push(`results.json: ${field} is ${results[field]}, not ${value}`);
      return;
    }
  }
  for (const [key, given] of Object.entries(results.suites ?? {})) {
    const lists = [given?.executed, given?.ignored ?? []];
    const suite = newSuite(key);
    if (!lists.every((list) => Array.isArray(list) && list.every((name) => typeof name === "string"))) {
      gaps.push(`results.json: ${key} has no list of test names`);
      continue;
    }
    if (given.complete !== true) suite.problems.push("the supplied results are not complete");
    for (const name of given.executed) addExecuted(suite, name, null);
    suite.ignoredNames = new Set(lists[1]);
    suite.ignored = suite.ignoredNames.size;
    if (typeof given.selection === "string" && given.selection.trim()) suite.supplied = given.selection.trim();
    else suite.problems.push("the supplied results give no selection");
    const logged = suites.get(key);
    const agrees =
      !logged ||
      ((logged.count === undefined ? sameNames(logged.executed, suite.executed) : logged.count === suite.executed.size) &&
        (logged.ignoredNames === null || sameNames(logged.ignoredNames, suite.ignoredNames)) &&
        (logged.ignored === null || logged.ignored === suite.ignored));
    if (!agrees) suite.problems.push("the supplied results and the log differ");
    if (logged && logged.count === undefined) {
      logged.problems.push(...suite.problems);
      logged.ignoredNames ??= suite.ignoredNames;
      logged.supplied = suite.supplied;
      continue;
    }
    if (logged) {
      suite.platforms = logged.platforms;
      suite.problems.push(...logged.problems);
    }
    suites.set(key, suite);
  }
}

function collectSuites(item, jobs, kinds, logs) {
  const suites = new Map();
  const gaps = [];
  const full = jobs.filter((job) => job.name !== "changes" && kinds[job.name] === "full");
  for (const job of full) {
    if (platformOf(job) === "unknown") gaps.push(`${job.name}: its runner labels name no platform`);
  }
  nextestSuites(full, logs, suites, gaps);
  for (const job of full) {
    const log = logs.get(job.name);
    const name = baseName(job.name);
    if (!log) {
      if (["lint", "e2e", "web"].includes(name)) gaps.push(`${job.name}: no log`);
      continue;
    }
    const parts = new Map();
    if (name === "e2e") for (const section of log.sections) playwrightSuites(section, parts);
    if (name === "e2e" || name === "web") countedSuites(log, name, parts);
    for (const part of parts.values()) mergeSuite(suites, Object.assign(part, { platforms: [platformOf(job)] }));
  }
  for (const { platforms, problems } of suites.values()) {
    if (platforms.length > 1) problems.push(`its tests ran on both ${platforms.join(" and ")}`);
  }
  suppliedSuites(item, suites, gaps);
  for (const { key, platforms, problems } of suites.values()) {
    if (platforms.length === 0 && !key.startsWith("nextest ")) problems.push("no log shows which platform its tests ran on");
  }
  const names = new Set(full.map((job) => baseName(job.name)));
  if (names.has("e2e")) for (const key of ["playwright main", "playwright fresh", "doctest"]) need(key);
  if (names.has("web")) need("vitest");
  function need(key) {
    if (!suites.has(key)) gaps.push(`${key}: no evidence that it ran`);
  }
  return { suites, gaps: unique(gaps) };
}

function gateCommands(log) {
  return ownSections(log).flatMap((section) => {
    if (!GATE_COMMAND.test(`${section.command} `) || section.output.some((line) => PLAYWRIGHT_START.test(line))) return [];
    const flags = section.env.RUSTFLAGS ? ` with RUSTFLAGS=${section.env.RUSTFLAGS}` : "";
    return [`${withoutShare(section.command)}${flags}`, ...npmScripts(section).map(withoutShare)];
  });
}

function commandKind(text) {
  const script = text.match(/^npm .*\brun (\S+)/)?.[1];
  return script ? `npm run ${script}` : text.match(/^cargo (fmt|clippy|check|build|test|nextest run)\b/)?.[0];
}

function hiddenCommands(steps, log) {
  const own = ownSections(log);
  const kinds = own.map((section) => commandKind(section.command)).filter(Boolean);
  const wanted = steps.map(commandKind).filter(Boolean);
  const count = (list, kind) => list.filter((entry) => entry === kind).length;
  const hidden = unique(wanted)
    .filter((kind) => count(kinds, kind) < count(wanted, kind))
    .map((kind) => `its ${kind} command`);
  for (const section of own) {
    if (commandKind(section.command)?.startsWith("npm run ") && npmScripts(section).length === 0) {
      hidden.push(`its script behind ${section.command}`);
    }
  }
  return kinds.length === 0 && hidden.length === 0 ? ["any command it ran"] : hidden;
}

function assess(item, side, { required: checks, workflow, config }) {
  const { run } = item;
  const notes = [];
  if (!item.workflow) notes.push("its check.yml was not saved, so the checkout's gives the prerequisites");
  if (!item.config) notes.push(`its config.yml was not saved, so ${config ?? "the checkout's"} names the required checks`);
  const graph = workflowGraph(item.workflow || workflow);
  const required = item.config ? requiredChecks(item.config) : checks;
  const numbers = Array.from({ length: run.run_attempt }, (_, i) => i + 1);
  const attempts = numbers.map((number) => judgeAttempt(item, number, required));
  const lane = laneOf(run);
  const result = {
    side,
    id: item.dir,
    sha: run.head_sha,
    branch: run.head_branch,
    lane,
    required,
    status: null,
    reasons: [],
    notes,
    attempts,
    work: null,
    timing: null,
    suites: [],
    verdict: "excluded",
  };
  const internal = { result, suites: new Map(), gaps: [], jobs: [], kinds: {}, logs: new Map() };
  if (run.run_attempt > 1) {
    const unavailable = attempts.filter((entry) => !entry.inspected).map((entry) => entry.attempt);
    result.status = "rerun";
    result.reasons.push(`${run.run_attempt} attempts, so it is not first-attempt green`);
    if (unavailable.length > 0) result.reasons.push(`attempts ${unavailable.join(", ")} unavailable`);
    return internal;
  }
  const [first] = attempts;
  if (run.status !== "completed") {
    result.status = "pending";
    result.reasons = unique([`the run is ${run.status}`, ...first.reasons]);
    return internal;
  }
  if (!first.inspected || first.outcome !== "green" || run.conclusion !== "success") {
    const settled = { cancelled: "cancelled", success: "missing data" }[run.conclusion] ?? "failed";
    result.status = first.inspected && first.outcome !== "green" ? first.outcome : settled;
    if (run.conclusion === "cancelled") result.status = "cancelled";
    result.reasons = first.reasons;
    if (result.reasons.length === 0) result.reasons = [`run.json says ${run.conclusion}`];
    return internal;
  }
  const jobs = required.map((name) => item.attempts[1].jobs.jobs.find((job) => job.name === name));
  const { problems, timing } = timeRun(item, jobs, graph);
  if (problems.length > 0) {
    result.status = "missing data";
    result.reasons = problems;
    return internal;
  }
  const logs = readLogs(item, jobs);
  const { kinds, reasons, work } = classifyWork(jobs, logs, graph, lane);
  const { suites, gaps } = collectSuites(item, jobs, kinds, logs);
  Object.assign(result, { status: "first-attempt green", timing, work, reasons });
  for (const job of timing.jobs) job.kind = kinds[job.name];
  return Object.assign(internal, { suites, gaps, jobs, kinds, logs });
}

const someOf = (names) => `${names.slice(0, 5).join(", ")}${names.length > 5 ? ", …" : ""}`;
const comparable = (suite) => suite.problems.length === 0;

function summary(suite, state, reasons, added = 0) {
  return {
    key: suite.key,
    state,
    reasons,
    executed: suite.count ?? suite.executed.size,
    ignored: suite.ignored,
    added,
    selections: [...suite.selections, suite.supplied].filter((selection) => selection !== null),
  };
}

function compareSuite(suite, baseSuites) {
  const reasons = [...suite.problems];
  const bases = baseSuites.filter(comparable);
  if (bases.length === 0) {
    reasons.push(baseSuites.length === 0 ? "no base run to compare" : "no base run has complete evidence");
    return summary(suite, "unverified", reasons);
  }
  const before = unique(bases.flatMap((base) => base.platforms));
  const moved = suite.platforms.filter((platform) => !before.includes(platform));
  if (moved.length > 0) reasons.push(`its tests ran on ${moved.join(" and ")}, not ${before.join(" or ")}`);
  const ignored = Math.max(...bases.map((base) => base.ignored ?? 0));
  if (suite.ignored !== null && suite.ignored < ignored) {
    reasons.push(`its ignored tests went from ${ignored} to ${suite.ignored}`);
  }
  if (suite.count !== undefined || bases.some((base) => base.count !== undefined)) {
    const count = suite.count ?? suite.executed.size;
    const most = Math.max(...bases.map((base) => base.count ?? base.executed.size));
    if (count < most) reasons.push(`${plural(count, "test")} ran, ${most} in the base`);
    const state = reasons.length > 0 ? "unverified" : "counts only";
    return summary(suite, state, [...reasons, "no test identities, so parity is unproven"]);
  }
  const marks = new Map(bases.flatMap((base) => [...base.executed]));
  const lost = [...marks.keys()].filter((name) => !suite.executed.has(name));
  if (lost.length > 0) reasons.push(`${plural(lost.length, "base test")} did not run: ${someOf(lost)}`);
  const contracts = unique(bases.flatMap((base) => [...(base.ignoredNames ?? [])]));
  const gone = contracts.filter((name) => !marks.has(name) && !suite.executed.has(name) && !suite.ignoredNames?.has(name));
  if (suite.ignoredNames && gone.length > 0) {
    reasons.push(`${plural(gone.length, "base ignored test")} ${gone.length === 1 ? "is" : "are"} gone: ${someOf(gone)}`);
  }
  for (const [name, mark] of suite.executed) {
    if (mark === "✘" && marks.get(name) === "✓") reasons.push(`${name} now fails as expected`);
    if (!marks.has(name) && contracts.includes(name)) reasons.push(`ignored test ${name} ran`);
  }
  const selections = new Set(bases.flatMap((base) => base.selections));
  const supplied = bases.map((base) => base.supplied).filter((selection) => selection !== null);
  if ((suite.supplied === null) !== (supplied.length === 0)) reasons.push("only one side's results.json gives its selection");
  else if (suite.supplied !== null && !supplied.includes(suite.supplied)) reasons.push("the selection changed in results.json");
  if (suite.selections.some((selection) => !selections.has(selection))) reasons.push("the selection changed");
  const added = [...suite.executed.keys()].filter((name) => !marks.has(name)).length;
  return summary(suite, reasons.length > 0 ? "unverified" : "verified", reasons, added);
}

const partsOf = ({ result, jobs, kinds, logs }, name) =>
  jobs
    .filter((job) => baseName(job.name) === name && kinds[job.name] === "full")
    .map((job) => ({ id: result.id, name: job.name, platform: platformOf(job), steps: workSteps(job), log: logs.get(job.name) }));

function missingWork(parts, baseRuns, listOf, kind, absent) {
  const names = (run) => run.map((part) => part.name).join();
  const alike = baseRuns.every((run) => names(run) === names(parts));
  const label = parts.length === 1 ? parts[0].name : baseName(parts[0].name);
  const placed = (part) => new Set(listOf(part).map((item) => `${part.platform} ${item}`));
  const done = parts.map((part) => ({ name: part.name, platform: part.platform, items: placed(part) }));
  const before = baseRuns.map((run) => run.map(placed));
  const describe = (name, entry, candidates) => {
    const [, platform, item] = entry.match(/^(\S+) ([^]*)$/);
    const moved = candidates.find((part) => part.items.has(`${part.platform} ${item}`));
    return `${name}: ${kind} ${item} ${moved ? `ran on ${moved.platform}, not ${platform}` : absent}`;
  };
  return unique(before.flat().flatMap((items) => [...items])).flatMap((entry) => {
    const everywhere = alike && before.some((run) => run.every((items) => items.has(entry)));
    if (everywhere) return done.filter(({ items }) => !items.has(entry)).map((part) => describe(part.name, entry, [part]));
    return done.some(({ items }) => items.has(entry)) ? [] : [describe(label, entry, done)];
  });
}

function compareWork(parts, baseRuns) {
  if (baseRuns.length === 0) return parts.map((part) => `${part.name}: no base run did this work`);
  const reasons = missingWork(parts, baseRuns, (part) => part.steps, "step", "did not run");
  if (!STEP_OUTCOME_CHECKS.includes(baseName(parts[0].name)) || parts.some((part) => !part.log)) return reasons;
  for (const { name, steps, log } of parts) {
    for (const hidden of hiddenCommands(steps, log)) reasons.push(`${name}: its log does not show ${hidden}`);
  }
  for (const { id, name, steps, log } of baseRuns.flat()) {
    if (!log) reasons.push(`${name}: base run ${id} has no log to compare its commands with`);
    else for (const hidden of hiddenCommands(steps, log)) reasons.push(`${name}: base run ${id}'s log does not show ${hidden}`);
  }
  const commandsOf = ({ log }) => (log ? gateCommands(log) : []);
  return [...reasons, ...missingWork(parts, baseRuns, commandsOf, "command", "is not in the log")];
}

function compareRun(run, base) {
  const { result, suites, gaps, jobs, kinds } = run;
  const reasons = [...result.reasons, ...gaps];
  const keys = unique([...suites.keys(), ...base.flatMap((entry) => [...entry.suites.keys()])]);
  for (const key of keys) {
    const baseSuites = base.flatMap((entry) => entry.suites.get(key) ?? []);
    if (!suites.has(key)) {
      if (result.work === "path-selected" || result.work === "no-op") continue;
      const reason = `${key}: no evidence that it ran`;
      if (!reasons.includes(reason)) reasons.push(reason);
      result.suites.push(summary(newSuite(key), "unverified", ["no evidence that it ran"]));
      continue;
    }
    const compared = compareSuite(suites.get(key), baseSuites);
    result.suites.push(compared);
    reasons.push(...compared.reasons.map((reason) => `${key}: ${reason}`));
  }
  const names = new Set(result.required.map(baseName));
  for (const name of unique(base.flatMap((entry) => entry.result.required.map(baseName)))) {
    if (!names.has(name)) reasons.push(`${name}: required in the base and not here`);
  }
  for (const entry of base) reasons.push(...entry.result.reasons.map((reason) => `base run ${entry.result.id}: ${reason}`));
  const full = jobs.filter((job) => kinds[job.name] === "full");
  for (const name of unique(full.map((job) => baseName(job.name)))) {
    reasons.push(...compareWork(partsOf(run, name), base.map((entry) => partsOf(entry, name)).filter((parts) => parts.length > 0)));
  }
  result.reasons = unique(reasons);
  if (result.work === "path-selected" || result.work === "no-op") result.verdict = "not a full run";
  else if (result.timing.wall >= GOAL_SECONDS) result.verdict = "missed";
  else result.verdict = result.reasons.length === 0 ? "met" : "unverified";
}

function summarise(runs) {
  const groups = [];
  for (const lane of LANES) {
    for (const work of CLASSES) {
      const members = runs.filter((run) => run.timing && run.lane === lane && run.work === work);
      if (members.length === 0) continue;
      const met = members.filter((run) => run.verdict === "met").length;
      groups.push({ lane, work, ...stats(members.map((run) => run.timing.wall)), met });
    }
  }
  const excluded = {};
  for (const run of runs.filter((entry) => !entry.timing)) (excluded[run.status] ??= []).push(run.id);
  return { runs, groups, excluded };
}

function judgeGoal(runs) {
  const excluded = runs.filter((run) => run.verdict === "excluded").length;
  const judged = runs.filter((run) => ["met", "missed", "unverified"].includes(run.verdict));
  const count = (verdict) => judged.filter((run) => run.verdict === verdict).length;
  const tally = `${count("met")} met, ${count("missed")} missed, ${count("unverified")} unverified, ${excluded} excluded`;
  if (judged.length === 0) return { met: false, result: "unverified", why: `no full first-attempt-green run; ${tally}` };
  let result = "met";
  if (count("unverified") > 0) result = "unverified";
  if (count("missed") > 0) result = "missed";
  return { met: result === "met", result, why: tally };
}

export function compare({ base, candidate, ...checkout }) {
  for (const [side, items] of Object.entries({ base, candidate })) {
    if (items.length === 0) throw new EvidenceError(`the ${side} side has no runs`);
    for (const { dir, run } of items) {
      if (String(run?.id) !== dir) throw new EvidenceError(`${side} folder ${dir} holds run ${run?.id}`);
      if (String(run.path).split("@")[0] !== WORKFLOW_PATH) {
        throw new EvidenceError(`run ${dir} is of ${run.path}, and this only reads check.yml`);
      }
      if (!Number.isInteger(run.run_attempt) || run.run_attempt < 1) throw new EvidenceError(`run ${dir} has no attempt number`);
    }
  }
  const shared = base.find((item) => candidate.some((other) => other.dir === item.dir));
  if (shared) throw new EvidenceError(`run ${shared.dir} is on both sides`);
  const before = base.map((item) => assess(item, "base", checkout));
  const after = candidate.map((item) => assess(item, "candidate", checkout));
  const green = (runs) => runs.filter(({ result }) => result.status === "first-attempt green");
  for (const { result, suites, gaps } of green(before)) {
    result.suites = [...suites.values()].map((suite) => {
      const state = suite.count === undefined ? "identities" : "counts only";
      return summary(suite, comparable(suite) ? state : "unverified", suite.problems);
    });
    const holes = result.suites.flatMap((suite) => suite.reasons.map((reason) => `${suite.key}: ${reason}`));
    result.reasons = [...result.reasons, ...gaps, ...holes];
    result.verdict = "base";
  }
  for (const run of green(after)) compareRun(run, green(before));
  const sides = { base: summarise(before.map((run) => run.result)), candidate: summarise(after.map((run) => run.result)) };
  const unused = checkout.config && [...base, ...candidate].every((item) => item.config);
  const notes = unused ? [`${checkout.config} was not used: every run has its own config.yml`] : [];
  return { goalSeconds: GOAL_SECONDS, notes, ...sides, goal: judgeGoal(sides.candidate.runs) };
}

const printable = (text) =>
  String(text).replace(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f\u200e\u200f\u2028-\u202e\u2066-\u2069]/g, "");
const share = (fraction, n) => `${Math.round(fraction * n)}/${n} (${Math.round(fraction * 100)}%)`;

export function render(report) {
  const out = [];
  for (const side of ["base", "candidate"]) {
    const { runs, groups, excluded } = report[side];
    out.push(`${side}: ${plural(runs.length, "run")}`);
    for (const group of groups) {
      const met = side === "candidate" && group.work === "full" ? `, and verified ${share(group.met / group.n, group.n)}` : "";
      out.push(
        `  ${group.lane}, ${group.work}: n=${group.n} median ${group.median} s, p90 ${group.p90} s, under ${report.goalSeconds} s ${share(group.under, group.n)}${met}`,
      );
    }
    for (const [status, ids] of Object.entries(excluded)) out.push(`  not first-attempt green, ${status}: ${ids.join(", ")}`);
    for (const run of runs) out.push(...renderRun(run));
    out.push("");
  }
  if (report.notes.length > 0) out.push(...report.notes, "");
  out.push("no test identities in any log:");
  out.push("  vitest: counts only, no parity claim, unless results.json names its tests");
  out.push("  lint: step outcome only; an exit status cannot prove a wrapper passed on an inner one");
  out.push("  tsc, eslint, clippy and cargo build in the other jobs: step outcome only");
  out.push("");
  out.push(`goal: ${report.goal.result} (every required check green in under ${report.goalSeconds} s: ${report.goal.why})`);
  return out.map((line) => line.split("\n").map(printable).join(" ")).join("\n");
}

function renderRun(run) {
  const out = ["", `  run ${run.id}: ${run.lane}, ${run.status}${run.work ? `, ${run.work}` : ""}, ${run.verdict}`];
  out.push(`    revision ${run.sha} on ${run.branch}`);
  for (const entry of run.attempts) {
    out.push(`    attempt ${entry.attempt}: ${entry.inspected ? `inspected, ${entry.outcome}` : "unavailable"}`);
    if (run.attempts.length > 1) out.push(...entry.reasons.map((reason) => `      ${reason}`));
  }
  if (run.timing) {
    const { wall, initialWait, runnerSeconds, jobs, path: chain } = run.timing;
    out.push(`    wall ${wall} s, initial wait ${initialWait} s, runner time ${runnerSeconds} s`);
    if (chain) {
      const parts = chain.segments.map((part) => `${part.name} ${part.wait}+${part.duration}`);
      out.push(`    test-build path ends at ${chain.end} s: ${parts.join(" → ")} (wait+work)`);
      out.push(`    last required: ${chain.lastRequired}, ${chain.after} s after that path`);
    }
    for (const job of jobs) out.push(`      ${job.name}: waited ${job.wait} s, ran ${job.duration} s, ${job.kind}`);
  }
  for (const suite of run.suites) {
    const added = suite.added > 0 ? `, ${suite.added} new` : "";
    const ignored = suite.ignored === null ? "" : `, ${suite.ignored} ignored`;
    out.push(`    ${suite.key}: ${suite.state}, ${suite.executed} ran${added}${ignored}`);
  }
  out.push(...[...run.reasons, ...run.notes].map((reason) => `    - ${reason}`));
  return out;
}

function readJson(file) {
  try {
    return JSON.parse(readFileSync(file, "utf8"));
  } catch (error) {
    throw new EvidenceError(`cannot read ${file}: ${error.code ?? "it is not JSON"}`);
  }
}

export function loadSide(dir) {
  if (!existsSync(dir)) throw new EvidenceError(`${dir} does not exist`);
  const runs = readdirSync(dir, { withFileTypes: true }).filter((entry) => entry.isDirectory());
  return runs.map(({ name }) => {
    const at = (file) => path.join(dir, name, file);
    const optional = (file) => (existsSync(at(file)) ? readJson(at(file)) : null);
    const run = readJson(at("run.json"));
    const attempts = {};
    for (let n = 1; n <= run.run_attempt; n += 1) {
      const attempt = optional(`attempt-${n}.json`);
      const jobs = optional(`attempt-${n}-jobs.json`);
      if (attempt && jobs) attempts[n] = { run: attempt, jobs };
    }
    const logs = {};
    for (const file of existsSync(at("logs")) ? readdirSync(at("logs")) : []) {
      if (/^\d+\.log$/.test(file)) logs[path.parse(file).name] = readFileSync(at(`logs/${file}`), "utf8");
    }
    const text = (file) => (existsSync(at(file)) ? readFileSync(at(file), "utf8") : null);
    const [workflow, config] = [text("check.yml"), text("config.yml")];
    return { dir: name, run, workflow, config, attempts, logs, results: optional("results.json") };
  });
}

const USAGE = "usage: node perf/ci-timing.mjs --base DIR --candidate DIR [--config FILE] [--json]";

function parseArgs(argv) {
  const args = { json: false };
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (flag === "--json") args.json = true;
    else if (["--base", "--candidate", "--config"].includes(flag) && argv[i + 1]) args[flag.slice(2)] = argv[(i += 1)];
    else throw new EvidenceError(USAGE);
  }
  if (!args.base || !args.candidate) throw new EvidenceError(USAGE);
  return args;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const report = compare({
    base: loadSide(args.base),
    candidate: loadSide(args.candidate),
    config: args.config,
    required: requiredChecks(readFileSync(args.config ?? path.join(ROOT, ".dw/config.yml"), "utf8")),
    workflow: readFileSync(path.join(ROOT, WORKFLOW_PATH), "utf8"),
  });
  process.stdout.write(`${args.json ? JSON.stringify(report, null, 2) : render(report)}\n`);
  process.exitCode = report.goal.met ? 0 : 1;
}

const started = process.argv[1];
if (started && existsSync(started) && import.meta.url === pathToFileURL(realpathSync(started)).href) {
  try {
    main();
  } catch (error) {
    process.stderr.write(`${printable(error instanceof EvidenceError ? error.message : error.stack)}\n`);
    process.exitCode = 2;
  }
}
