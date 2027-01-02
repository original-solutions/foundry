import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import { compare, loadSide, render, requiredChecks, stats, workflowGraph } from "./ci-timing.mjs";

const ROOT = fileURLToPath(new URL("../", import.meta.url));
const SCRIPT = path.join(ROOT, "perf/ci-timing.mjs");
const CONFIG = readFileSync(path.join(ROOT, ".dw/config.yml"), "utf8");
const WORKFLOW = readFileSync(path.join(ROOT, ".github/workflows/check.yml"), "utf8");
const REQUIRED = requiredChecks(CONFIG);
const INSTALL = "Run taiki-e/install-action@63d99c0ffc4fbbca75a8f2c8e6b5ca3e2f6d2a1b";
const NO_OP = "nothing this job checks changed";
const CREATED = Date.parse("2027-01-02T00:00:00Z");
const ALL = { rust: true, web: true, e2e: true, release_cfg: true, macos: true };

const at = (seconds) => new Date(CREATED + seconds * 1000).toISOString().replace(".000Z", "Z");

const SUITES = {
  linux: [
    ["foundryd factory::one", "foundryd factory::two"],
    ["foundryd factory::three"],
    ["foundryd::fleet joins", "foundryd::bin/foundryd parses"],
    ["foundry-holder protocol::ends"],
  ],
  ignored: 3,
  release: ["foundryd daemon::binds", "foundryd secrets::hides"],
  macos: ["foundryd sessions::start", "foundry-holder protocol::ends"],
  main: ["[desktop] › e2e/home.spec.ts:10:1 › opens", "[desktop] › e2e/home.spec.ts:20:3 › home › closes (twice)"],
  fresh: ["[first-run] › e2e/first-run.spec.ts:5:1 › pairs"],
  vitest: 40,
  doctest: 2,
};

const FLAG = {
  lint: "rust",
  "test-build": "rust",
  test: "rust",
  "release-cfg": "release_cfg",
  e2e: "e2e",
  web: "web",
  "macos-check": "macos",
};

const STEPS = {
  changes: ["set a flag for each suite the changed paths can break"],
  lint: ["cargo fmt --all --check", "cargo clippy --workspace --all-targets --locked -- -D warnings"],
  "test-build": ["cargo nextest archive --workspace --locked --archive-file nextest.tar.zst"],
  test: ["cargo nextest run --archive-file nextest.tar.zst"],
  "release-cfg": ["cargo nextest run --cargo-profile release-cfg on debug_assertions modules"],
  e2e: ["npm --prefix web run e2e", "cargo test --workspace --doc --locked"],
  web: ["npm --prefix web ci", "npm --prefix web run check"],
  "macos-check": ["cargo clippy on the macOS targets", "cargo nextest run on the macOS-sensitive tests"],
};

function group(command, env = {}) {
  return [
    `##[group]Run ${command}`,
    `\u001b[36;1m${command}\u001b[0m`,
    "shell: /usr/bin/bash -e {0}",
    "env:",
    ...Object.entries({ CARGO_INCREMENTAL: "0", ...env }).map(([name, value]) => `  ${name}: ${value}`),
    "##[endgroup]",
  ];
}

const SETUP = [
  "##[group]Run ./.github/actions/setup",
  "with:",
  "  save-cache: false",
  "##[endgroup]",
  "##[start-action display=npm --prefix web run build;id=__self.__run_3]",
  ...group("npm --prefix web run build"),
  "> foundry-web@0.1.0 build",
  "> vite build",
  "##[end-action id=__self.__run_3;outcome=success;conclusion=success;duration_ms=1077]",
];

function nextest(command, tests, skipped, env) {
  const of = tests.length;
  return [
    ...group(command, env),
    " Nextest run ID 02e73c12 with nextest profile: default",
    `\u001b[32;1m    Starting\u001b[0m ${of} test${of === 1 ? "" : "s"} across 4 binaries (${skipped} tests skipped)`,
    "        SLOW [> 60.000s] (─────────) foundryd factory::slow",
    ...tests.map((name, i) => `\u001b[32;1m        PASS\u001b[0m [   0.020s] (${String(i + 1).padStart(4)}/${of}) ${name}`),
    "────────────",
    `     Summary [   3.021s] ${of} test${of === 1 ? "" : "s"} run: ${of} passed (1 slow), ${skipped} skipped`,
  ];
}

function playwright(tests) {
  return [
    `Running ${tests.length} tests using 1 worker`,
    ...tests.map((name, i) => `  ✓  ${String(i + 1).padStart(3)} ${name} (1.2s)`),
    `  ${tests.length} passed (22.2m)`,
  ];
}

function logLines(name, suites, flags) {
  const base = name.split(" (")[0];
  const number = Number(name.match(/\((\d+)\)/)?.[1] ?? 0);
  if (base === "changes") {
    return [...group("set flags"), ...Object.entries(flags).map(([flag, on]) => `${flag}=${on}`)];
  }
  if (flags[FLAG[base]] === false) return [...group('echo "nothing to do"'), "nothing to do"];
  const total = suites.linux.flat().length + suites.ignored;
  switch (base) {
    case "lint":
      return [...SETUP, ...STEPS.lint.flatMap((command) => group(command))];
    case "test-build":
      return group(STEPS["test-build"][0]);
    case "test": {
      const tests = suites.linux[number - 1];
      const command = `cargo nextest run --archive-file nextest.tar.zst --workspace-remap . --extract-to . --extract-overwrite --partition hash:${number}/${suites.linux.length}`;
      return nextest(command, tests, total - tests.length);
    }
    case "release-cfg":
      return nextest(
        "cargo nextest run --cargo-profile release-cfg -p foundryd --lib --locked -E 'test(/^(daemon|secrets)::/)'",
        suites.release,
        20,
      );
    case "macos-check":
      return [
        ...group("cargo clippy -p foundryd --lib --locked -- -D warnings", { RUSTFLAGS: "--cfg macos_check" }),
        ...nextest('cargo nextest run -p foundryd --locked --lib -E "test(/^($MACOS_MODULES)::/)"', suites.macos, 9, {
          RUSTFLAGS: "--cfg macos_check",
          MACOS_MODULES: "sessions|daemon",
        }),
      ];
    case "e2e":
      return [
        ...group("npm --prefix web run e2e"),
        "> foundry-web@0.1.0 e2e",
        "> sh -c 'playwright test && playwright test -c playwright.fresh.config.ts'",
        ...playwright(suites.main),
        ...playwright(suites.fresh),
        ...group("cargo test --workspace --doc --locked"),
        "   Doc-tests foundryd",
        `running ${suites.doctest} tests`,
        `test result: ok. ${suites.doctest} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s`,
      ];
    default:
      return [
        ...group("npm --prefix web ci"),
        ...group("npm --prefix web run check"),
        "> foundry-web@0.1.0 check",
        "> tsc --noEmit && eslint . && vitest run",
        ` Test Files  4 passed (4)`,
        `      Tests  ${suites.vitest} passed (${suites.vitest})`,
      ];
  }
}

const stamp = (lines) => `\ufeff${lines.map((line) => `2027-01-02T00:57:51.0339780Z ${line}`).join("\n")}\n`;

function schedule(name, wait, total) {
  const base = name.split(" (")[0];
  const number = Number(name.match(/\((\d+)\)/)?.[1] ?? 0);
  if (base === "changes") return [0, wait, wait + 4];
  if (base === "test-build") return [wait + 4, wait + 10, wait + 60];
  if (base === "test") return [wait + 60, wait + 60 + number, wait + 150 + number];
  return [wait + 4, wait + 6, base === "macos-check" ? total : wait + 40];
}

const numbered = (kind, count) => Array.from({ length: count }, (_, i) => `${kind} ${i + 1}`);

function supplied(suites, flags) {
  const named = (kind, selection) => ({ complete: true, selection, executed: numbered(kind, suites[kind]), ignored: [] });
  return {
    ...(flags.web && { vitest: named("vitest", "vitest run") }),
    ...(flags.e2e && { doctest: named("doctest", "--workspace --doc") }),
  };
}

function evidence(id, options = {}) {
  const { total = 299, wait = 10, event = "pull_request", branch = "fac/1-1", flags = ALL, suites = SUITES } = options;
  const { required = REQUIRED, config = CONFIG } = options;
  const sha = id.padStart(40, "a");
  const run = {
    id: Number(id),
    run_attempt: 1,
    head_sha: sha,
    event,
    head_branch: branch,
    status: "completed",
    conclusion: "success",
    created_at: at(0),
    path: ".github/workflows/check.yml",
  };
  const logs = {};
  const jobs = required.map((name, index) => {
    const base = name.split(" (")[0];
    const full = base === "changes" || flags[FLAG[base]];
    const [created, started, completed] = schedule(name, wait, total);
    const names = [
      ["Set up job", "success"],
      ...(base === "changes" ? [] : [[NO_OP, full ? "skipped" : "success"]]),
      ["Run actions/checkout@fbc6f3992d24b796d5a048ff273f7fcc4a7b6c09", full ? "success" : "skipped"],
      ...(FLAG[base] === "rust" ? [[INSTALL, full ? "success" : "skipped"]] : []),
      ...STEPS[base].map((step) => [base === "test" ? `${step} --partition hash:${name.match(/\d+/)[0]}/${suites.linux.length}` : step, full ? "success" : "skipped"]),
      ["Complete job", "success"],
    ];
    const jobId = Number(id) * 100 + index;
    logs[jobId] = stamp(logLines(name, suites, flags));
    return {
      id: jobId,
      run_id: Number(id),
      run_attempt: 1,
      head_sha: sha,
      name,
      status: "completed",
      conclusion: "success",
      created_at: at(created),
      started_at: at(started),
      completed_at: at(completed),
      labels: [base === "macos-check" && full ? "macos-15" : "ubuntu-latest"],
      steps: names.map(([step, conclusion], i) => ({ name: step, status: "completed", conclusion, number: i + 1 })),
    };
  });
  return {
    dir: id,
    run,
    workflow: WORKFLOW,
    config,
    attempts: { 1: { run: structuredClone(run), jobs: { total_count: jobs.length, jobs } } },
    logs,
    results: { run_id: run.id, run_attempt: 1, head_sha: sha, suites: supplied(suites, flags) },
  };
}

const bare = (item) => ({ ...item, results: null });

const jobsOf = (item, attempt = 1) => item.attempts[attempt].jobs.jobs;
const job = (item, name) => jobsOf(item).find((entry) => entry.name === name);
const step = (item, name, title) => job(item, name).steps.find((entry) => entry.name === title);
const editLog = (item, name, from, to) => {
  const id = job(item, name).id;
  assert.ok(item.logs[id].includes(from), `${name} log has ${from}`);
  item.logs[id] = item.logs[id].replace(from, to);
};
const removeJob = (item, name) => {
  const jobs = item.attempts[1].jobs;
  jobs.jobs = jobs.jobs.filter((entry) => entry.name !== name);
  jobs.total_count = jobs.jobs.length;
};
const judge = (candidate, base = [evidence("100")]) =>
  compare({ base, candidate: [candidate].flat(), required: REQUIRED, workflow: WORKFLOW });
const only = (report) => report.candidate.runs[0];
const suiteOf = (run, key) => run.suites.find((suite) => suite.key === key);

function unverified(candidate, reason, base) {
  const report = judge(candidate, base);
  assert.equal(only(report).status, "first-attempt green");
  assert.equal(only(report).verdict, "unverified");
  assert.match(only(report).reasons.join("\n"), reason);
  assert.equal(report.goal.met, false);
}

describe("what the repository requires", () => {
  test("the required names come from .dw/config.yml", () => {
    assert.equal(REQUIRED.length, 11);
    assert.deepEqual(REQUIRED.slice(0, 4), ["changes", "lint", "test-build", "test (1)"]);
    assert.ok(REQUIRED.includes("release-cfg (1)"));
  });

  test("a block list reads the same as a flow list", () => {
    assert.deepEqual(requiredChecks('factory:\n  required_checks:\n    - lint # one\n    - "test (1)"\n  gate: []\n'), [
      "lint",
      "test (1)",
    ]);
  });

  test("an absent, empty or repeated list is refused", () => {
    assert.throws(() => requiredChecks("factory:\n  gate: []\n"), /required_checks/);
    assert.throws(() => requiredChecks("factory:\n  required_checks: []\n"), /empty/);
    assert.throws(() => requiredChecks("factory:\n  required_checks: [lint, lint]\n"), /lint.*twice/);
  });

  test("the live workflow gives every required job its needs and its flag", () => {
    const graph = workflowGraph(WORKFLOW);
    for (const name of REQUIRED) assert.ok(graph[name.split(" (")[0]], name);
    assert.deepEqual(graph.changes, { needs: [], flag: null });
    assert.deepEqual(graph.test, { needs: ["changes", "test-build"], flag: "rust" });
    for (const [name, flag] of Object.entries(FLAG)) assert.equal(graph[name].flag, flag, name);
  });

  test("needs written as a block list are read", () => {
    const graph = workflowGraph("jobs:\n  a:\n    steps: []\n  b:\n    needs:\n      - a\n    steps: []\n");
    assert.deepEqual(graph.b.needs, ["a"]);
  });
});

describe("the five minute goal", () => {
  test("a genuine matching run at 299 seconds passes", () => {
    const report = judge(evidence("200", { total: 299 }));
    const run = only(report);
    assert.deepEqual(run.reasons, []);
    assert.equal(run.timing.wall, 299);
    assert.equal(run.work, "full");
    assert.equal(run.verdict, "met");
    assert.equal(report.goal.met, true);
  });

  test("220 seconds of work after 80 seconds of waiting misses", () => {
    const report = judge(evidence("200", { wait: 80, total: 300 }));
    const run = only(report);
    assert.equal(run.timing.initialWait, 80);
    assert.equal(run.timing.wall - run.timing.initialWait, 220);
    assert.equal(run.timing.wall, 300);
    assert.equal(run.verdict, "missed");
    assert.equal(report.goal.met, false);
  });

  test("one miss among passing runs keeps the goal from being met", () => {
    const report = judge([evidence("200"), evidence("201", { total: 400 })]);
    assert.deepEqual(report.candidate.runs.map((run) => run.verdict), ["met", "missed"]);
    assert.equal(report.goal.met, false);
  });

  test("waits, durations, runner-seconds and the test-build path are separate", () => {
    const timing = only(judge(evidence("200"))).timing;
    const tests = timing.jobs.find((entry) => entry.name === "test (2)");
    assert.equal(tests.wait, 2);
    assert.equal(tests.duration, 90);
    assert.equal(timing.jobs.find((entry) => entry.name === "lint").wait, 2);
    assert.equal(timing.runnerSeconds, 4 + 34 + 50 + 90 * 4 + 34 * 3 + 283);
    assert.deepEqual(timing.path, {
      segments: [
        { name: "changes", wait: 10, duration: 4 },
        { name: "test-build", wait: 6, duration: 50 },
        { name: "test (4)", wait: 4, duration: 90 },
      ],
      end: 164,
      lastRequired: "macos-check",
      after: 135,
    });
  });

  test("the median, the nearest-rank p90 and the strict fraction", () => {
    assert.deepEqual(stats([300, 100, 299, 200]), { n: 4, median: 249.5, p90: 300, under: 0.75 });
    assert.deepEqual(stats([10, 9, 8, 7, 6, 5, 4, 3, 2, 1]), { n: 10, median: 5.5, p90: 9, under: 1 });
    assert.deepEqual(stats([]), { n: 0, median: null, p90: null, under: null });
  });

  test("pull request, queue and main runs are never pooled", () => {
    const report = judge([
      evidence("200"),
      evidence("201", { event: "push", branch: "main", total: 290 }),
      evidence("202", { event: "push", branch: "foundry-queue/main", total: 280 }),
      evidence("203", { event: "schedule", branch: "main", total: 270 }),
    ]);
    assert.deepEqual(
      report.candidate.groups.map((entry) => [entry.lane, entry.work, entry.n, entry.median]),
      [
        ["pull request", "full", 1, 299],
        ["queue", "full", 1, 280],
        ["main", "full", 1, 290],
        ["other", "full", 1, 270],
      ],
    );
  });

  test("a job that finished before it started is missing data", () => {
    const item = evidence("200");
    job(item, "lint").completed_at = at(1);
    assert.equal(only(judge(item)).status, "missing data");
  });
});

describe("what is not first-attempt green", () => {
  const excluded = (item, status, reason) => {
    const report = judge(item);
    const run = only(report);
    assert.equal(run.status, status);
    assert.match(run.reasons.join("\n"), reason);
    assert.equal(run.timing, null);
    assert.equal(run.verdict, "excluded");
    assert.deepEqual(report.candidate.groups, []);
    assert.equal(report.goal.met, false);
  };

  test("a missing check", () => {
    const item = evidence("200");
    removeJob(item, "web");
    excluded(item, "missing data", /web: missing/);
  });

  test("a missing partition", () => {
    const item = evidence("200");
    removeJob(item, "test (3)");
    excluded(item, "missing data", /test \(3\): missing/);
  });

  test("a duplicate check", () => {
    const item = evidence("200");
    jobsOf(item).push({ ...job(item, "web"), id: 99 });
    item.attempts[1].jobs.total_count += 1;
    excluded(item, "missing data", /web: 2 jobs/);
  });

  test("a job listing that was cut short", () => {
    const item = evidence("200");
    item.attempts[1].jobs.total_count = 40;
    excluded(item, "missing data", /11 of 40 jobs/);
  });

  for (const [field, value] of [["run_id", 7], ["run_attempt", 2], ["head_sha", "b"]]) {
    test(`a check with another run's ${field}`, () => {
      const item = evidence("200");
      job(item, "web")[field] = value;
      excluded(item, "missing data", new RegExp(`web: ${field}`));
    });
  }

  test("a failed check", () => {
    const item = evidence("200");
    job(item, "web").conclusion = "failure";
    item.run.conclusion = "failure";
    excluded(item, "failed", /web: failure/);
  });

  test("a skipped check", () => {
    const item = evidence("200");
    job(item, "web").conclusion = "skipped";
    excluded(item, "failed", /web: skipped/);
  });

  test("a failed step inside a green job", () => {
    const item = evidence("200");
    step(item, "lint", "cargo fmt --all --check").conclusion = "failure";
    excluded(item, "failed", /lint: step cargo fmt --all --check is failure/);
  });

  test("a failure only the log of a green job shows", () => {
    for (const line of [
      "##[error]Process completed with exit code 101.",
      "##[end-action id=__run;outcome=failure;conclusion=success;duration_ms=5]",
    ]) {
      const item = evidence("200");
      editLog(item, "lint", "##[endgroup]", `##[endgroup]\n2027-01-02T00:57:51.0339780Z ${line}`);
      excluded(item, "failed", /lint: its log shows a failed step/);
    }
  });

  test("a short cancelled run", () => {
    const item = evidence("200", { total: 60 });
    item.run.conclusion = "cancelled";
    job(item, "macos-check").conclusion = "cancelled";
    removeJob(item, "test (4)");
    excluded(item, "cancelled", /macos-check: cancelled/);
  });

  test("a pending run", () => {
    const item = evidence("200");
    item.run.status = "in_progress";
    item.run.conclusion = null;
    Object.assign(job(item, "macos-check"), { status: "in_progress", conclusion: null, completed_at: null });
    excluded(item, "pending", /macos-check: in_progress/);
  });

  test("a rerun that goes green after failure", () => {
    const item = evidence("200");
    item.attempts[2] = structuredClone(item.attempts[1]);
    item.attempts[2].run.run_attempt = 2;
    for (const entry of jobsOf(item, 2)) entry.run_attempt = 2;
    item.run.run_attempt = 2;
    job(item, "test (1)").conclusion = "failure";
    item.attempts[1].run.conclusion = "failure";
    excluded(item, "rerun", /2 attempts/);
    assert.deepEqual(
      only(judge(item)).attempts.map((entry) => [entry.attempt, entry.inspected, entry.outcome]),
      [
        [1, true, "failed"],
        [2, true, "green"],
      ],
    );
  });

  test("a rerun whose first attempt was not saved says so", () => {
    const item = evidence("200");
    item.run.run_attempt = 3;
    delete item.attempts[1];
    excluded(item, "rerun", /attempts 1, 2, 3 unavailable/);
    assert.match(render(judge(item)), /attempt 1: unavailable/);
  });

  test("an error body saved in place of an attempt is unavailable, not failed", () => {
    const body = () => ({ message: "Not Found", status: "404" });
    for (const [part, reason] of [
      ["run", /attempt-1\.json is not attempt 1 of run 200/],
      ["jobs", /attempt-1-jobs\.json lists no jobs/],
    ]) {
      const item = evidence("200");
      item.attempts[1][part] = body();
      excluded(item, "missing data", reason);
      const rerun = evidence("200");
      rerun.attempts[2] = structuredClone(rerun.attempts[1]);
      rerun.attempts[2].run.run_attempt = 2;
      for (const entry of jobsOf(rerun, 2)) entry.run_attempt = 2;
      rerun.run.run_attempt = 2;
      rerun.attempts[1][part] = body();
      excluded(rerun, "rerun", /2 attempts/);
      const [first] = only(judge(rerun)).attempts;
      assert.deepEqual([first.inspected, first.outcome], [false, "unavailable"]);
      assert.match(first.reasons.join("\n"), reason);
    }
  });

  test("an excluded run is listed and not counted", () => {
    const item = evidence("201", { total: 30 });
    item.run.conclusion = "cancelled";
    const report = judge([evidence("200"), item]);
    assert.equal(report.candidate.groups[0].n, 1);
    assert.deepEqual(report.candidate.excluded, { cancelled: ["201"] });
    assert.match(render(report), /1 excluded/);
  });
});

describe("work that did not happen", () => {
  const noOp = (item, name) => {
    for (const entry of job(item, name).steps) {
      if (entry.name === NO_OP) entry.conclusion = "success";
      else if (!/^(Set up|Complete)/.test(entry.name)) entry.conclusion = "skipped";
    }
  };

  test("a green no-op in place of real work", () => {
    const item = evidence("200");
    noOp(item, "web");
    unverified(item, /web: no-op, but the changes job set web=true/);
    assert.equal(judge(item).candidate.groups[0].work, "unconfirmed");
  });

  test("a legitimate path-selected no-op is its own class and not a full run", () => {
    const flags = { rust: false, web: true, e2e: true, release_cfg: false, macos: false };
    const report = judge(evidence("200", { flags, total: 60 }));
    assert.equal(only(report).work, "path-selected");
    assert.equal(only(report).verdict, "not a full run");
    assert.equal(report.candidate.groups[0].work, "path-selected");
    assert.equal(report.goal.met, false);
    assert.match(report.goal.why, /no full/);
  });

  test("a run where no suite was selected is a no-op run", () => {
    const flags = { rust: false, web: false, e2e: false, release_cfg: false, macos: false };
    const report = judge(evidence("200", { flags, total: 30 }));
    assert.equal(only(report).work, "no-op");
    assert.equal(only(report).verdict, "not a full run");
  });

  test("main never selects by path", () => {
    const flags = { ...ALL, macos: false };
    unverified(evidence("200", { flags, event: "push", branch: "main" }), /main runs every suite/);
  });

  test("flags that contradict each other are unconfirmed", () => {
    unverified(evidence("200", { flags: { ...ALL, e2e: false } }), /rust=true needs e2e=true/);
  });

  test("a selection with no changes log is unconfirmed", () => {
    const item = evidence("200", { flags: { ...ALL, macos: false } });
    delete item.logs[job(item, "changes").id];
    unverified(item, /changes: no flags/);
  });

  test("an empty job", () => {
    const item = evidence("200");
    job(item, "web").steps = [];
    unverified(item, /web: no step records/);
  });

  test("a job whose work steps were all skipped", () => {
    const item = evidence("200");
    for (const title of STEPS.web) step(item, "web", title).conclusion = "skipped";
    unverified(item, /web: no work step ran/);
  });

  test("a base work step the candidate did not run", () => {
    const item = evidence("200");
    job(item, "lint").steps = job(item, "lint").steps.filter((entry) => entry.name !== STEPS.lint[0]);
    unverified(item, /lint: step cargo fmt --all --check did not run/);
  });

  test("a changed command with only an exit status behind it", () => {
    const item = evidence("200");
    const id = job(item, "lint").id;
    item.logs[id] = item.logs[id].replaceAll("cargo fmt --all --check", "cargo fmt --all --check || true");
    unverified(item, /lint: command cargo fmt --all --check is not in the log/);
  });

  test("a changed npm script behind the same command", () => {
    const item = evidence("200");
    editLog(item, "web", "tsc --noEmit && eslint . && vitest run", "vitest run");
    unverified(item, /web: command tsc --noEmit && eslint \. && vitest run is not in the log/);
  });
});

describe("the tests that ran", () => {
  const changed = (edit) => {
    const suites = structuredClone(SUITES);
    edit(suites);
    return evidence("200", { suites });
  };

  test("every suite is named by platform and profile", () => {
    const run = only(judge(evidence("200")));
    assert.deepEqual(run.suites.map((suite) => [suite.key, suite.state]), [
      ["nextest linux dev/default", "verified"],
      ["nextest linux release-cfg/default", "verified"],
      ["nextest macos dev/default", "verified"],
      ["playwright main", "verified"],
      ["playwright fresh", "verified"],
      ["doctest", "verified"],
      ["vitest", "verified"],
    ]);
    assert.equal(suiteOf(run, "nextest linux dev/default").executed, 6);
    assert.equal(suiteOf(run, "nextest linux dev/default").ignored, 3);
  });

  const swaps = {
    "nextest linux dev/default": (suites) => (suites.linux[1] = ["foundryd factory::other"]),
    "nextest linux release-cfg/default": (suites) => (suites.release[0] = "foundryd daemon::other"),
    "nextest macos dev/default": (suites) => (suites.macos[0] = "foundryd sessions::other"),
    "playwright main": (suites) => (suites.main[0] = "[desktop] › e2e/home.spec.ts:10:1 › other"),
    "playwright fresh": (suites) => (suites.fresh[0] = "[first-run] › e2e/first-run.spec.ts:5:1 › other"),
  };
  for (const [key, edit] of Object.entries(swaps)) {
    test(`a swapped test with identical counts in ${key}`, () => {
      const item = changed(edit);
      unverified(item, new RegExp(`${key}: 1 base test did not run`));
      assert.equal(suiteOf(only(judge(item)), key).state, "unverified");
    });
  }

  test("the same test name in another binary is another test", () => {
    unverified(changed((suites) => (suites.linux[1] = ["foundryd::fleet factory::three"])), /did not run/);
  });

  test("a new test is accepted", () => {
    const item = changed((suites) => {
      suites.linux[2].push("foundryd factory::new");
      suites.main.push("[desktop] › e2e/new.spec.ts:1:1 › new");
      suites.vitest += 1;
    });
    const run = only(judge(item));
    assert.equal(run.verdict, "met");
    assert.equal(suiteOf(run, "nextest linux dev/default").added, 1);
  });

  test("a test that moved partition or line is the same test", () => {
    const item = changed((suites) => {
      suites.linux[2].push(suites.linux[0].pop());
      suites.main[0] = suites.main[0].replace(":10:1", ":14:1");
    });
    assert.equal(only(judge(item)).verdict, "met");
  });

  test("a test that ran in two partitions is a duplicate", () => {
    const item = changed((suites) => {
      suites.linux[1].push(suites.linux[0][0]);
      suites.ignored -= 1;
    });
    unverified(item, /foundryd factory::one ran twice/);
  });

  test("a partition that ran another partition's share", () => {
    const item = evidence("200");
    editLog(item, "test (3)", "##[group]Run", "##[group]Ran");
    const id = job(item, "test (3)").id;
    item.logs[id] = item.logs[id].replaceAll("hash:3/4", "hash:2/4").replace("##[group]Ran", "##[group]Run");
    unverified(item, /test \(3\) ran partition 2 of 4/);
  });

  test("a partition count that is not the number of required partitions", () => {
    const item = evidence("200");
    for (const name of REQUIRED.filter((entry) => entry.startsWith("test ("))) {
      const id = job(item, name).id;
      item.logs[id] = item.logs[id].replaceAll("/4\n", "/5\n").replaceAll("/4\u001b", "/5\u001b");
    }
    unverified(item, /test \(1\) ran partition 1 of 5/);
  });

  test("partitions that disagree on how many tests there are", () => {
    const item = evidence("200");
    const id = job(item, "test (2)").id;
    item.logs[id] = item.logs[id].replaceAll("8 tests skipped", "7 tests skipped").replaceAll("8 skipped", "7 skipped");
    unverified(item, /partitions disagree/);
  });

  test("a partition log that was not saved", () => {
    const item = evidence("200");
    delete item.logs[job(item, "test (2)").id];
    unverified(item, /test \(2\): no log/);
  });

  test("a log that lost a line", () => {
    const item = evidence("200");
    editLog(item, "test (1)", "PASS", "~");
    unverified(item, /test \(1\): 1 of 2 tests are in the log/);
  });

  test("a hole in the base's own evidence is shown and is not compared with", () => {
    const base = evidence("100");
    editLog(base, "test (1)", "PASS", "~");
    const report = judge(evidence("200"), [base]);
    assert.match(report.base.runs[0].reasons.join("\n"), /nextest linux dev\/default: test \(1\): 1 of 2 tests/);
    assert.match(only(report).reasons.join("\n"), /nextest linux dev\/default: no base run has complete evidence/);
  });

  test("a base without one partition's log is not a smaller base to match", () => {
    const base = evidence("100");
    delete base.logs[job(base, "test (2)").id];
    const report = judge(evidence("200"), [base]);
    assert.match(report.base.runs[0].reasons.join("\n"), /nextest linux dev\/default: 3 of 4 partitions are in the logs/);
    assert.match(only(report).reasons.join("\n"), /nextest linux dev\/default: no base run has complete evidence/);
  });

  test("an incomplete base run is not covered by a complete one", () => {
    const late = (id) => {
      const suites = structuredClone(SUITES);
      suites.linux[1].push("foundryd factory::late");
      return evidence(id, { suites });
    };
    const cut = late("101");
    editLog(cut, "test (2)", "PASS", "~");
    const silent = late("101");
    delete silent.logs[job(silent, "test (2)").id];
    const mute = late("101");
    for (const number of [1, 2, 3, 4]) delete mute.logs[job(mute, `test (${number})`).id];
    const stepless = late("101");
    job(stepless, "test (2)").steps = [];
    const disputed = evidence("101");
    disputed.results.suites.vitest.executed.push("vitest late");
    for (const [hole, reason] of [
      [cut, "nextest linux dev/default: test (2): 1 of 2 tests are in the log"],
      [silent, "nextest linux dev/default: 3 of 4 partitions are in the logs"],
      [mute, "test (2): no log"],
      [stepless, "test (2): no step records"],
      [disputed, "vitest: the supplied results and the log differ"],
    ]) {
      for (const base of [
        [evidence("100"), hole],
        [hole, evidence("100")],
      ]) {
        const run = only(judge(evidence("200"), base));
        assert.equal(run.verdict, "unverified");
        assert.ok(run.reasons.includes(`base run 101: ${reason}`), run.reasons.join("\n"));
      }
    }
  });

  test("a doctest or vitest test that is newly ignored", () => {
    const base = bare(evidence("100"));
    const item = bare(evidence("200"));
    editLog(base, "e2e", "0 failed; 0 ignored", "0 failed; 1 ignored");
    editLog(base, "e2e", "running 2 tests", "running 3 tests");
    unverified(item, /doctest: its ignored tests went from 1 to 0/, [base]);
    const skipped = bare(evidence("200"));
    editLog(skipped, "web", "40 passed (40)", "39 passed | 1 skipped (40)");
    assert.equal(suiteOf(only(judge(skipped)), "vitest").ignored, 1);
    unverified(skipped, /vitest: 39 tests ran, 40 in the base/, [bare(evidence("100"))]);
  });

  test("a log cut before its summary", () => {
    const item = evidence("200");
    const id = job(item, "test (1)").id;
    item.logs[id] = item.logs[id].slice(0, item.logs[id].indexOf("     Summary"));
    unverified(item, /test \(1\): no nextest summary/);
  });

  test("a failed test inside a green job", () => {
    const item = evidence("200");
    editLog(item, "test (1)", "PASS", "FAIL");
    unverified(item, /test \(1\): foundryd factory::one is FAIL/);
  });

  test("a changed selection with the same tests", () => {
    for (const [from, to] of [
      ["RUSTFLAGS: --cfg macos_check\n2027-01-02T00:57:51.0339780Z   MACOS", "RUSTFLAGS: -C debuginfo=0\n2027-01-02T00:57:51.0339780Z   MACOS"],
      ["MACOS_MODULES: sessions|daemon", "MACOS_MODULES: sessions"],
    ]) {
      const item = evidence("200");
      editLog(item, "macos-check", from, to);
      unverified(item, /nextest macos dev\/default: the selection changed/);
    }
  });

  test("an option that only changes speed is the same selection", () => {
    const item = evidence("200");
    const id = job(item, "macos-check").id;
    item.logs[id] = item.logs[id].replaceAll("cargo nextest run -p", "cargo nextest run --test-threads 8 -p");
    assert.equal(only(judge(item)).verdict, "met");
  });

  const SCRIPT_LINE = "playwright test && playwright test -c playwright.fresh.config.ts";

  test("a changed Playwright selection with the same tests", () => {
    for (const [from, to] of [
      [SCRIPT_LINE, "playwright test --grep opens && playwright test -c playwright.fresh.config.ts"],
      [SCRIPT_LINE, "playwright test && playwright test -c playwright.fresh.config.ts --project first-run"],
      ["\u001b[36;1mnpm --prefix web run e2e", "\u001b[36;1mnpm --prefix web run e2e -- --grep-invert slow"],
      ["  CARGO_INCREMENTAL: 0", "  FOUNDRY_E2E_FRESH: 1"],
    ]) {
      const item = evidence("200");
      editLog(item, "e2e", from, to);
      unverified(item, /playwright main: the selection changed/);
      unverified(item, /playwright fresh: the selection changed/);
    }
  });

  test("more Playwright workers is the same selection", () => {
    const item = evidence("200");
    editLog(item, "e2e", SCRIPT_LINE, "playwright test --workers=4 && playwright test -c playwright.fresh.config.ts --workers 2");
    assert.equal(only(judge(item)).verdict, "met");
  });

  test("a log that hides the Playwright command", () => {
    const hide = (item) => {
      editLog(item, "e2e", `> sh -c '${SCRIPT_LINE}'`, "");
      return item;
    };
    unverified(hide(evidence("200")), /playwright main: its log does not show the playwright command/);
    unverified(hide(evidence("200")), /playwright fresh: its log does not show the playwright command/, [hide(evidence("100"))]);
  });

  test("a changed doctest command with the same count", () => {
    const item = evidence("200");
    editLog(item, "e2e", "\u001b[36;1mcargo test --workspace --doc --locked", "\u001b[36;1mcargo test -p foundryd --doc --locked");
    unverified(item, /e2e: command cargo test --workspace --doc --locked is not in the log/);
  });

  test("fewer ignored contracts is flagged and more is not", () => {
    unverified(changed((suites) => (suites.ignored = 2)), /ignored tests went from 3 to 2/);
    assert.equal(only(judge(changed((suites) => (suites.ignored = 4)))).verdict, "met");
  });

  test("a build that hid its cargo profile", () => {
    const item = evidence("200");
    delete item.logs[job(item, "test-build").id];
    unverified(item, /test-build: no log/);
  });

  test("the archive built with another cargo profile is another suite", () => {
    const item = evidence("200");
    const id = job(item, "test-build").id;
    item.logs[id] = item.logs[id].replaceAll("--workspace --locked", "--workspace --cargo-profile ci --locked");
    unverified(item, /nextest linux dev\/default: no evidence/);
  });

  test("an e2e job without the fresh config", () => {
    const item = evidence("200");
    const id = job(item, "e2e").id;
    const at = item.logs[id].lastIndexOf("2027-01-02T00:57:51.0339780Z Running 1 tests");
    item.logs[id] = item.logs[id].slice(0, at);
    unverified(item, /playwright fresh: no evidence/);
  });

  test("a browser test that failed, flaked or did not run", () => {
    for (const line of ["1 flaky", "1 failed", "1 did not run", "1 interrupted"]) {
      const item = evidence("200");
      editLog(item, "e2e", "  2 passed", `  ${line}\n2027-01-02T00:57:51.0339780Z   1 passed`);
      unverified(item, new RegExp(`playwright main: ${line}`));
    }
  });

  test("a browser test that is now skipped did not run", () => {
    const item = evidence("200");
    editLog(item, "e2e", "  ✓    1 [desktop]", "  -    1 [desktop]");
    editLog(item, "e2e", "  2 passed", "  1 skipped\n2027-01-02T00:57:51.0339780Z   1 passed");
    unverified(item, /playwright main: 1 base test did not run/);
  });

  test("a browser test that is now expected to fail", () => {
    const item = evidence("200");
    editLog(item, "e2e", "  ✓    1 [desktop]", "  ✘    1 [desktop]");
    unverified(item, /playwright main: .*opens now fails as expected/);
  });

  test("equal counts without names never claim parity", () => {
    const base = [bare(evidence("100"))];
    const report = judge(bare(evidence("200")), base);
    for (const key of ["vitest", "doctest"]) {
      assert.equal(suiteOf(only(report), key).state, "counts only");
      const reason = new RegExp(`${key}: no test identities, so parity is unproven`);
      unverified(bare(evidence("200")), reason, base);
      unverified(bare(evidence("200")), reason);
      unverified(evidence("200"), reason, base);
      const one = evidence("200");
      delete one.results.suites[key];
      const { reasons } = only(judge(one));
      assert.deepEqual(reasons, [`${key}: no test identities, so parity is unproven`]);
    }
    assert.match(render(report), /vitest: counts only, no parity claim/);
    assert.match(render(report), /lint: step outcome only/);
    unverified(bare(changed((suites) => (suites.vitest = 39))), /vitest: 39 tests ran, 40 in the base/, base);
    unverified(bare(changed((suites) => (suites.doctest = 1))), /doctest: 1 test ran, 2 in the base/, base);
  });

  test("a base run with names does not cover one with counts only", () => {
    const counted = bare(evidence("101"));
    for (const base of [
      [evidence("100"), counted],
      [counted, evidence("100")],
    ]) {
      const run = only(judge(evidence("200"), base));
      assert.equal(run.verdict, "unverified");
      assert.deepEqual(run.reasons.sort(), [
        "doctest: no test identities, so parity is unproven",
        "vitest: no test identities, so parity is unproven",
      ]);
    }
  });

  const withDoctests = (id, results) => {
    const item = evidence(id);
    delete item.results.suites.doctest;
    const ignored = results.filter((line) => / \.\.\. ignored/.test(line)).length;
    editLog(item, "e2e", "running 2 tests", [`running ${results.length} tests`, ...results.map((line) => `test ${line}`)].join("\n"));
    editLog(item, "e2e", "2 passed; 0 failed; 0 ignored", `${results.length - ignored} passed; 0 failed; ${ignored} ignored`);
    return item;
  };
  const RUN_ID = "crates/foundry-proto/src/factory.rs - factory::RunId (line 29) - compile fail ... ok";
  const COMMENTING = [
    "crates/foundryd/src/factory/github/mod.rs - factory::github::Commenting (line 1806) ... ok",
    "crates/foundryd/src/factory/github/mod.rs - factory::github::Commenting (line 1798) - compile fail ... ok",
  ];

  test("doctests are compared by the names in the log", () => {
    const base = [withDoctests("100", [RUN_ID, ...COMMENTING])];
    const moved = [...COMMENTING].reverse().map((line) => line.replace("line 1", "line 2"));
    const same = only(judge(withDoctests("200", [...moved, RUN_ID]), base));
    assert.deepEqual(same.reasons, []);
    assert.equal(suiteOf(same, "doctest").state, "verified");
    assert.equal(suiteOf(same, "doctest").executed, 3);
    const swapped = withDoctests("200", [RUN_ID.replace("RunId", "JobId"), ...COMMENTING]);
    const gone = "crates/foundry-proto/src/factory.rs - factory::RunId - compile fail";
    unverified(swapped, new RegExp(`doctest: 1 base test did not run: ${gone}`), base);
    unverified(withDoctests("200", [RUN_ID, COMMENTING[0], COMMENTING[1].replace(" - compile fail", "")]), /Commenting - compile fail/, base);
  });

  test("an ignored doctest keeps its name", () => {
    const skipped = COMMENTING[0].replace("ok", "ignored");
    const base = [withDoctests("100", [RUN_ID, skipped])];
    assert.equal(only(judge(withDoctests("200", [RUN_ID, skipped]), base)).verdict, "met");
    unverified(withDoctests("200", [RUN_ID, COMMENTING[0]]), /doctest: ignored test .*Commenting ran/, base);
    unverified(withDoctests("200", [RUN_ID, skipped.replace("Commenting", "Other")]), /doctest: 1 base ignored test is gone/, base);
  });

  test("two doctests on one item are two tests, and one that ran twice is not", () => {
    const second = COMMENTING[0].replace("1806", "99");
    const base = [withDoctests("100", [COMMENTING[0], second])];
    assert.equal(only(judge(withDoctests("200", [second, COMMENTING[0]]), base)).verdict, "met");
    unverified(withDoctests("200", [COMMENTING[0], RUN_ID]), /doctest: 1 base test did not run: .*Commenting #2/, base);
    const late = COMMENTING[0].replace("ok", "ignored");
    const mixed = [withDoctests("100", [late, second])];
    assert.equal(only(judge(withDoctests("200", [second, late]), mixed)).verdict, "met");
    unverified(withDoctests("200", [COMMENTING[0], COMMENTING[0]]), /doctest: .*Commenting ran twice/, base);
  });

  test("a log that names only some doctests is not complete", () => {
    const item = withDoctests("200", [RUN_ID, ...COMMENTING]);
    editLog(item, "e2e", `test ${RUN_ID}`, "garbled");
    unverified(item, /doctest: its log is not complete/, [withDoctests("100", [RUN_ID, ...COMMENTING])]);
    const skipped = COMMENTING[0].replace("ok", "ignored");
    const cut = withDoctests("200", [RUN_ID, skipped]);
    editLog(cut, "e2e", `test ${skipped}`, "garbled");
    unverified(cut, /doctest: its log is not complete/, [withDoctests("100", [RUN_ID])]);
  });

  test("a wrapper that hid the vitest summary", () => {
    const item = bare(evidence("200"));
    editLog(item, "web", "      Tests  40 passed (40)", "");
    unverified(item, /vitest: no evidence/);
  });

  const without = (id, name, ...lines) => {
    const item = evidence(id);
    const log = job(item, name).id;
    for (const line of lines) {
      assert.ok(item.logs[log].includes(line), `${name} log has ${line}`);
      item.logs[log] = item.logs[log].replaceAll(line, "hidden");
    }
    return item;
  };

  test("a command hidden in the base, the candidate or both is not taken as unchanged", () => {
    const [fmt, clippy] = STEPS.lint;
    for (const [name, lines, missing] of [
      ["lint", [fmt, clippy], "cargo fmt command"],
      ["lint", [clippy], "cargo clippy command"],
      ["e2e", ["cargo test --workspace --doc --locked"], "cargo test command"],
      ["macos-check", ["cargo clippy -p foundryd --lib --locked -- -D warnings"], "cargo clippy command"],
      ["web", ["npm --prefix web run check"], "npm run check command"],
      ["web", ["> tsc --noEmit && eslint . && vitest run"], "script behind npm --prefix web run check"],
    ]) {
      const inBase = [without("100", name, ...lines)];
      const baseReason = new RegExp(`^${name}: base run 100's log does not show its ${missing}$`, "m");
      const ownReason = new RegExp(`^${name}: its log does not show its ${missing}$`, "m");
      unverified(evidence("200"), baseReason, inBase);
      unverified(without("200", name, ...lines), ownReason);
      unverified(without("200", name, ...lines), baseReason, inBase);
      unverified(without("200", name, ...lines), ownReason, inBase);
      unverified(evidence("200"), baseReason, [evidence("101"), ...inBase]);
      unverified(evidence("200"), baseReason, [...inBase, evidence("101")]);
    }
  });

  test("one shown command does not stand for two steps", () => {
    const build = (item, commands) => {
      const steps = job(item, "release-cfg (1)").steps;
      for (const number of [8, 9]) {
        steps.push({ name: `cargo build ${number}`, status: "completed", conclusion: "success", number });
      }
      item.logs[job(item, "release-cfg (1)").id] += stamp(commands.flatMap((command) => group(command))).slice(1);
      return item;
    };
    const both = ["cargo build -p one", "cargo build -p two"];
    assert.equal(only(judge(build(evidence("200"), both), [build(evidence("100"), both)])).verdict, "met");
    const one = both.slice(0, 1);
    unverified(build(evidence("200"), one), /its log does not show its cargo build command/, [build(evidence("100"), one)]);
  });

  test("a job whose renamed steps hid every command", () => {
    const hide = (id) => {
      const item = without(id, "lint", ...STEPS.lint);
      for (const title of STEPS.lint) step(item, "lint", title).name = `check ${STEPS.lint.indexOf(title)}`;
      return item;
    };
    unverified(hide("200"), /lint: base run 100's log does not show any command it ran/, [hide("100")]);
  });

  test("a base run without its log is not covered by another base run", () => {
    const silent = evidence("100");
    delete silent.logs[job(silent, "lint").id];
    for (const base of [[silent, evidence("101")], [evidence("101"), silent]]) {
      unverified(evidence("200"), /lint: base run 100 has no log to compare its commands with/, base);
    }
  });

  test("a test, step or command only one of two base runs had is still missed", () => {
    const extras = {
      "nextest linux dev/default: 1 base test did not run: foundryd factory::extra": changed((suites) => {
        suites.linux[2].push("foundryd factory::extra");
      }),
      "lint: step cargo deny check did not run": evidence("200"),
      "lint: command cargo check -p extra is not in the log": evidence("200"),
    };
    const [, withStep, withCommand] = Object.values(extras);
    job(withStep, "lint").steps.push({ name: "cargo deny check", status: "completed", conclusion: "success", number: 9 });
    withCommand.logs[job(withCommand, "lint").id] += stamp(group("cargo check -p extra")).slice(1);
    for (const [reason, extra] of Object.entries(extras)) {
      for (const base of [
        [evidence("100"), extra],
        [extra, evidence("100")],
      ]) {
        const run = only(judge(evidence("300"), base));
        assert.equal(run.verdict, "unverified");
        assert.deepEqual(run.reasons, [reason]);
      }
    }
  });

  test("a base no-op run beside a full one does not hide the full one's suites", () => {
    const noop = evidence("101", { flags: { rust: false, web: true, e2e: true, release_cfg: false, macos: false } });
    const item = changed((suites) => (suites.linux[1] = ["foundryd factory::other"]));
    for (const base of [[evidence("100"), noop], [noop, evidence("100")]]) {
      assert.equal(only(judge(evidence("200"), base)).verdict, "met");
      unverified(item, /nextest linux dev\/default: 1 base test did not run/, base);
    }
  });

  const configOf = (required) => `factory:\n  required_checks: ${JSON.stringify(required)}\n`;
  const halves = (suites) => {
    suites.linux = [suites.linux.slice(0, 2).flat(), suites.linux.slice(2).flat()];
  };
  const split = (id, name, parts) => {
    const required = REQUIRED.flatMap((entry) => (entry === name ? parts.map((_, i) => `${name} (${i + 1})`) : [entry]));
    const item = evidence(id, { required, config: configOf(required) });
    parts.forEach(({ steps, lines }, i) => {
      const part = job(item, `${name} (${i + 1})`);
      const kept = part.steps.filter((entry) => !STEPS[name].includes(entry.name));
      part.steps = [...kept, ...steps.map((title) => ({ name: title, status: "completed", conclusion: "success", number: 9 }))];
      item.logs[part.id] = stamp(lines);
    });
    return item;
  };
  const browser = (args, main, fresh) => [
    ...group(`npm --prefix web run e2e${args && ` -- ${args}`}`),
    "> foundry-web@0.1.0 e2e",
    `> sh -c 'playwright test && playwright test -c playwright.fresh.config.ts'${args && ` ${args}`}`,
    ...(main.length > 0 ? playwright(main) : []),
    ...(fresh.length > 0 ? playwright(fresh) : []),
  ];
  const DOCTESTS = [
    ...group(STEPS.e2e[1]),
    "   Doc-tests foundryd",
    "running 2 tests",
    "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s",
  ];
  const shards = (id, second = SUITES.main.slice(1)) =>
    split(id, "e2e", [
      { steps: ["npm --prefix web run e2e -- --shard=1/2"], lines: browser("--shard=1/2", SUITES.main.slice(0, 1), []) },
      {
        steps: ["npm --prefix web run e2e -- --shard=2/2", STEPS.e2e[1]],
        lines: [...browser("--shard=2/2", second, SUITES.fresh), ...DOCTESTS],
      },
    ]);
  const checks = (part, passed) => ({
    steps: [STEPS.web[0], `${STEPS.web[1]} -- --shard=${part}/2`],
    lines: [
      ...group(STEPS.web[0]),
      ...group(`${STEPS.web[1]} -- --shard=${part}/2`),
      "> foundry-web@0.1.0 check",
      `> tsc --noEmit && eslint . && vitest run --shard=${part}/2`,
      `      Tests  ${passed} passed (${passed})`,
    ],
  });
  const lints = (id) => split(id, "lint", STEPS.lint.map((command) => ({ steps: [command], lines: group(command) })));

  test("a browser, web or lint job split into parts is compared as one", () => {
    const bySuite = (id) =>
      split(id, "e2e", [
        { steps: STEPS.e2e.slice(0, 1), lines: browser("", SUITES.main, SUITES.fresh) },
        { steps: STEPS.e2e.slice(1), lines: DOCTESTS },
      ]);
    const web = (id) => split(id, "web", [checks(1, 25), checks(2, 15)]);
    for (const make of [shards, bySuite, web, lints]) {
      for (const [candidate, base] of [
        [make("200"), evidence("100")],
        [evidence("200"), make("100")],
        [make("200"), make("100")],
      ]) {
        const run = only(judge(candidate, [base]));
        assert.deepEqual(run.reasons, []);
        assert.equal(run.verdict, "met");
      }
    }
  });

  test("work moved between the parts of a split job is not lost, and work every part did is", () => {
    const parts = (id, first, second) => split(id, "lint", [first, second].map((steps) => ({ steps, lines: steps.flatMap((step) => group(step)) })));
    const [one, two] = STEPS.lint;
    const moved = only(judge(parts("200", [one, two], [two]), [parts("100", [one], [two])]));
    assert.deepEqual(moved.reasons, []);
    const both = parts("100", [one, two], [one, two]);
    for (const base of [[both], [parts("101", [one, two], [two]), both]]) {
      unverified(
        parts("200", [one, two], [two]),
        /lint \(2\): step [^\n]* did not run[^]*lint \(2\): command [^\n]* is not in the log/,
        base,
      );
    }
  });

  test("a problem in a later part is flagged", () => {
    const edited = (from, to) => {
      const item = shards("200");
      editLog(item, "e2e (2)", from, to);
      return item;
    };
    unverified(edited("playwright.fresh.config.ts'", "playwright.fresh.config.ts --grep home'"), /playwright main: the selection changed/);
    unverified(edited("2 passed; 0 failed", "1 passed; 1 failed"), /doctest: its summary has failed tests/);
    const flaky = shards("200");
    editLog(flaky, "e2e (2)", "  1 passed (22.2m)", "  1 flaky\n  1 passed (22.2m)");
    unverified(flaky, /playwright main: 1 flaky/);
  });

  test("a skipped browser test keeps its name in whichever part it is", () => {
    const skipping = (id, title) => {
      const item = shards(id);
      const log = job(item, "e2e (2)").id;
      item.logs[log] = item.logs[log]
        .replace("Running 1 tests", "Running 2 tests")
        .replace("  1 passed (22.2m)", `  -    2 [desktop] › e2e/home.spec.ts:30:1 › ${title}\n  1 skipped\n  1 passed (22.2m)`);
      return item;
    };
    assert.deepEqual(only(judge(skipping("200", "later"), [skipping("100", "later")])).reasons, []);
    unverified(skipping("200", "other"), /playwright main: 1 base ignored test is gone: .*later/, [skipping("100", "later")]);
  });

  test("parts that show no test results on either side are unverified", () => {
    const silent = (id) => {
      const item = split(id, "web", [checks(1, 25), checks(2, 15)]);
      delete item.results.suites.vitest;
      for (const [name, passed] of [
        ["web (1)", 25],
        ["web (2)", 15],
      ]) {
        editLog(item, name, `Tests  ${passed} passed`, "~");
      }
      return item;
    };
    unverified(silent("200"), /vitest: no evidence that it ran/, [silent("100")]);
  });

  test("a faster setup action is not lost work", () => {
    const item = evidence("200");
    const text = item.logs[job(item, "lint").id];
    item.logs[job(item, "lint").id] = text.slice(text.indexOf("##[end-action"));
    assert.deepEqual(only(judge(item)).reasons, []);
  });

  test("work lost when a job was split is flagged", () => {
    unverified(shards("200", ["[desktop] › e2e/home.spec.ts:20:3 › other"]), /playwright main: 1 base test did not run/);
    unverified(shards("200", SUITES.main), /playwright main: .* ran twice/);
    unverified(split("200", "web", [checks(1, 25), checks(2, 14)]), /vitest: the supplied results and the log differ/);
    unverified(
      split("200", "lint", [1, 2].map(() => ({ steps: [STEPS.lint[0]], lines: group(STEPS.lint[0]) }))),
      /lint: step cargo clippy .* did not run[^]*lint: command cargo clippy .* is not in the log/,
    );
    for (const [make, name] of [
      [shards, "e2e (1)"],
      [lints, "lint (2)"],
    ]) {
      const item = make("200");
      delete item.logs[job(item, name).id];
      const run = only(judge(item));
      assert.equal(run.verdict, "unverified");
      assert.ok(run.reasons.includes(`${name}: no log`), run.reasons.join("\n"));
    }
  });

  test("skipped tests in every part are counted", () => {
    const skipping = (id) => {
      const item = split(id, "web", [checks(1, 25), checks(2, 15)]);
      for (const [name, passed] of [
        ["web (1)", 25],
        ["web (2)", 15],
      ]) {
        editLog(item, name, `${passed} passed (${passed})`, `${passed} passed | 1 skipped (${passed + 1})`);
      }
      item.results.suites.vitest.ignored = ["vitest one", "vitest two"];
      return item;
    };
    const run = only(judge(skipping("200"), [skipping("100")]));
    assert.deepEqual(run.reasons, []);
    assert.equal(suiteOf(run, "vitest").ignored, 2);
    const later = "[desktop] › e2e/home.spec.ts:30:1 › later";
    const browsers = shards("200");
    editLog(browsers, "e2e (1)", "  1 passed (22.2m)", `  -    2 ${later}\n  1 skipped\n  1 passed (22.2m)`);
    editLog(browsers, "e2e (1)", "Running 1 tests", "Running 2 tests");
    assert.equal(suiteOf(only(judge(browsers)), "playwright main").ignored, 1);
  });

  test("release-cfg and macOS tests split into partitions are compared", () => {
    for (const [name, key] of [
      ["release-cfg", "release"],
      ["macos-check", "macos"],
    ]) {
      const first = name === "release-cfg" ? "release-cfg (1)" : name;
      const parts = (id, count) => {
        const names = Array.from({ length: count }, (_, i) => (count === 1 ? first : `${name} (${i + 1})`));
        const required = REQUIRED.flatMap((entry) => (entry === first ? names : [entry]));
        const item = evidence(id, { required, config: configOf(required) });
        names.forEach((entry, i) => {
          const log = job(item, entry).id;
          const own = logLines(entry, { ...SUITES, [key]: [SUITES[key][i]] }, ALL);
          item.logs[log] = stamp(own).replaceAll("cargo nextest run", `cargo nextest run --partition hash:${i + 1}/2`);
        });
        return item;
      };
      const run = only(judge(parts("200", 2)));
      assert.deepEqual(run.reasons, []);
      assert.equal(run.verdict, "met");
      const alone = only(judge(parts("200", 1)));
      assert.equal(alone.verdict, "unverified");
      assert.match(alone.reasons.join("\n"), new RegExp(`${name}( \\(1\\))? ran partition 1 of 2`));
    }
  });

  const MAC = logLines("macos-check", SUITES, ALL);
  const MAC_TESTS = MAC.findIndex((line) => line.startsWith("##[group]Run cargo nextest run"));
  const [MAC_LINT, MAC_RUN] = STEPS["macos-check"];
  const macLint = { steps: [MAC_LINT], lines: MAC.slice(0, MAC_TESTS) };
  const macShare = (share, quote = "") => ({
    steps: [MAC_RUN],
    lines: nextest(MAC[MAC_TESTS + 1].replace(/\u001b\[[\d;]*m/g, "").replace("nextest run", `nextest run --partition ${quote}${share}${quote}`), [SUITES.macos[Number(share.at(5)) - 1]], 9, {
      RUSTFLAGS: "--cfg macos_check",
      MACOS_MODULES: "sessions|daemon",
    }),
  });
  const onMac = (item) => {
    for (const entry of jobsOf(item)) if (entry.name.startsWith("macos-check")) entry.labels = ["macos-15"];
    return item;
  };
  const macs = (id, ...parts) => onMac(split(id, "macos-check", parts));

  test("macOS checks split into a lint part and test parts are compared", () => {
    const whole = { steps: [MAC_RUN], lines: MAC.slice(MAC_TESTS) };
    const splits = [
      [macLint, whole],
      [whole, macLint],
      [macLint, macShare("hash:1/2"), macShare("hash:2/2")],
    ];
    for (const parts of splits) {
      for (const [candidate, base] of [
        [macs("200", ...parts), evidence("100")],
        [evidence("200"), macs("100", ...parts)],
      ]) {
        const run = only(judge(candidate, [base]));
        assert.deepEqual(run.reasons, []);
        assert.equal(run.verdict, "met");
      }
    }
  });

  test("work that moved to another platform is unverified", () => {
    const whole = { steps: [MAC_RUN], lines: MAC.slice(MAC_TESTS) };
    const moved = macs("200", macLint, whole);
    job(moved, "macos-check (1)").labels = ["ubuntu-latest"];
    unverified(moved, /macos-check: step cargo clippy on the macOS targets ran on linux, not macos/);
    unverified(moved, /macos-check: command cargo clippy [^\n]* ran on linux, not macos/);
    const lint = evidence("200");
    job(lint, "lint").labels = ["macos-15"];
    unverified(lint, /lint: step cargo fmt --all --check ran on macos, not linux/);
    const custom = evidence("200");
    job(custom, "web").labels = ["big-runner"];
    unverified(custom, /web: its runner labels name no platform/);
    const newer = evidence("200");
    job(newer, "macos-check").labels = ["macos-26"];
    assert.deepEqual(only(judge(newer)).reasons, []);
  });

  test("tests of a split job that ran on another platform are unverified", () => {
    const relabel = (item, ...names) => {
      for (const name of names) job(item, name).labels = ["macos-15"];
      return item;
    };
    const web = (id) => split(id, "web", [checks(1, 25), checks(2, 15)]);
    const both = (key) => new RegExp(`${key}: its tests ran on both linux and macos`);
    unverified(relabel(shards("200"), "e2e (2)"), both("playwright main"));
    unverified(relabel(shards("200"), "e2e (2)"), /playwright fresh: its tests ran on macos, not linux/);
    unverified(relabel(shards("200"), "e2e (2)"), /doctest: its tests ran on macos, not linux/);
    unverified(relabel(web("200"), "web (2)"), both("vitest"));
    const renamed = split("200", "web", [{ steps: STEPS.web, lines: [] }, { ...checks(1, 40), steps: ["Unit tests"] }]);
    unverified(relabel(renamed, "web (2)"), /vitest: its tests ran on macos, not linux/);
    const silent = evidence("100");
    editLog(silent, "web", "      Tests  40 passed (40)", "");
    unverified(evidence("200"), /base run 100: vitest: no log shows which platform its tests ran on/, [silent]);
    unverified(shards("200"), /base run 100: playwright main: its tests ran on both linux and macos/, [relabel(shards("100"), "e2e (2)")]);
    assert.deepEqual(only(judge(relabel(shards("200"), "e2e (1)", "e2e (2)"), [relabel(shards("100"), "e2e (1)", "e2e (2)")])).reasons, []);
  });

  test("a suite only results.json names is unverified, because no log shows its platform", () => {
    const unseen = (key) => new RegExp(`${key}: no log shows which platform its tests ran on`);
    const quiet = (item) => {
      for (const part of jobsOf(item).filter(({ name }) => name.startsWith("web"))) {
        item.logs[part.id] = item.logs[part.id].replace(/^.* Tests {2}\d+ passed \(\d+\)$/gm, "");
        assert.doesNotMatch(item.logs[part.id], / Tests {2}/);
      }
      return item;
    };
    const moved = quiet(split("200", "web", [checks(1, 25), checks(2, 15)]));
    job(moved, "web (2)").labels = ["macos-15"];
    unverified(moved, unseen("vitest"), [quiet(evidence("100"))]);
    unverified(evidence("200"), /base run 101: vitest: no log shows which platform/, [evidence("100"), quiet(evidence("101"))]);
    const undoc = (item) => {
      editLog(item, "e2e", "   Doc-tests ", "   hidden ");
      return item;
    };
    unverified(undoc(evidence("200")), unseen("doctest"), [undoc(evidence("100"))]);
    const unplayed = (item) => {
      const executed = SUITES.main.map((name) => name.replace(/:\d+:\d+ ›/, " ›"));
      item.results.suites["playwright main"] = { complete: true, selection: "all", executed, ignored: [] };
      item.logs[job(item, "e2e").id] = item.logs[job(item, "e2e").id].replace(/Running \d+ tests? using/g, "hidden");
      return item;
    };
    unverified(unplayed(evidence("200")), unseen("playwright main"), [unplayed(evidence("100"))]);
  });

  const BUILD = { steps: ["cargo build --workspace"], lines: group("cargo build --workspace") };
  const become = (item, name, { steps, lines }) => {
    const part = job(item, name);
    const kept = part.steps.filter((entry) => !STEPS[name.split(" ")[0]].some((title) => entry.name.startsWith(title)));
    part.steps = [...kept, ...steps.map((title) => ({ name: title, status: "completed", conclusion: "success", number: 9 }))];
    item.logs[part.id] = stamp(lines);
  };

  test("a build part beside the partitions of the Linux tests is not a partition", () => {
    const item = evidence("200");
    const jobs = jobsOf(item);
    for (const number of [4, 3, 2, 1]) job(item, `test (${number})`).name = `test (${number + 1})`;
    jobs.push({ ...structuredClone(job(item, "test (2)")), id: 20099, name: "test (1)" });
    item.attempts[1].jobs.total_count += 1;
    become(item, "test (1)", BUILD);
    item.config = configOf([...REQUIRED, "test (5)"]);
    const run = only(judge(item));
    assert.deepEqual(run.reasons, []);
    assert.equal(run.verdict, "met");
    assert.equal(suiteOf(run, "nextest linux dev/default").ignored, 3);
  });

  test("a build part beside the release-profile tests is not a partition", () => {
    const required = [...REQUIRED, "release-cfg (2)"];
    const item = evidence("200", { required, config: configOf(required) });
    become(item, "release-cfg (1)", BUILD);
    const run = only(judge(item));
    assert.deepEqual(run.reasons, []);
    assert.equal(run.verdict, "met");
  });

  test("a test part is known by its log, its number and a quoted partition too", () => {
    const named = { steps: ["Test on macOS"], lines: MAC.slice(MAC_TESTS) };
    assert.deepEqual(only(judge(macs("200", macLint, named), [macs("100", macLint, named)])).reasons, []);
    const quoted = macs("200", macLint, macShare("hash:1/2", "'"), macShare("hash:2/2", '"'));
    quoted.config = configOf(["macos-check (3)", "macos-check (2)", "macos-check (1)", ...REQUIRED.slice(0, -1)]);
    assert.deepEqual(only(judge(quoted, [evidence("100")])).reasons, []);
  });

  test("a split that lost, hid or repeated its test part is unverified", () => {
    const silent = { steps: [MAC_RUN], lines: group("cargo nextest run -p foundryd") };
    const whole = { steps: [MAC_RUN], lines: MAC.slice(MAC_TESTS) };
    unverified(macs("200", macLint, macLint), /macos-check: no nextest run in its log/);
    unverified(macs("200", macLint, silent), /macos-check \(2\): no nextest run in its log/);
    unverified(macs("200", whole, silent), /macos-check \(2\): no nextest run in its log/);
    unverified(macs("200", whole, whole), /macos-check \(1\) ran partition none of none/);
    unverified(macs("200", macLint, macShare("hash:1/2")), /macos-check \(2\) ran partition 1 of 2/);
    unverified(macs("200", macLint, macShare("hash:2/2"), macShare("hash:1/2")), /macos-check \(2\) ran partition 2 of 2/);
    const unsaved = macs("200", macLint, macShare("hash:1/2"), macShare("hash:2/2"));
    delete unsaved.logs[job(unsaved, "macos-check (3)").id];
    unverified(unsaved, /macos-check \(3\): no log[^]*1 of 2 partitions are in the logs/);
  });

  const ARCHIVE = { steps: STEPS["test-build"], lines: group(STEPS["test-build"][0]) };

  test("a test-build split into parts gives its archive and its time", () => {
    for (const parts of [
      [ARCHIVE, BUILD],
      [BUILD, ARCHIVE],
    ]) {
      const item = split("200", "test-build", parts);
      job(item, "test-build (2)").completed_at = at(60);
      const run = only(judge(item));
      assert.deepEqual(run.reasons, []);
      assert.equal(run.verdict, "met");
      assert.deepEqual(run.timing.path.segments.map(({ name }) => name), ["changes", "test-build (1)", "test (4)"]);
    }
  });

  test("a split test-build with two archives or an unsaved log says so", () => {
    unverified(split("200", "test-build", [ARCHIVE, ARCHIVE]), /test-build: 2 archive commands in its logs, so .* cannot be matched/);
    unverified(split("200", "test-build", [BUILD, BUILD]), /test-build: 0 archive commands in its logs/);
    for (const name of ["test-build (1)", "test-build (2)"]) {
      const item = split("200", "test-build", [ARCHIVE, BUILD]);
      delete item.logs[job(item, name).id];
      const { reasons } = only(judge(item));
      assert.ok(reasons.some((reason) => reason.startsWith(`${name}: no log`)), reasons.join("\n"));
    }
  });

  test("a share is ignored however it is written, in steps, commands and selections", () => {
    for (const share of ["--shard 1/2", "--shard='1/2'", '--partition "hash:1/2"', "--partition=slice:1/2"]) {
      const item = evidence("200");
      step(item, "web", STEPS.web[1]).name = `${STEPS.web[1]} -- ${share}`;
      editLog(item, "web", `${STEPS.web[1]}\u001b`, `${STEPS.web[1]} -- ${share}\u001b`);
      editLog(item, "web", "&& vitest run", `&& vitest run ${share}`);
      editLog(item, "e2e", "playwright.fresh.config.ts'", `playwright.fresh.config.ts ${share}'`);
      assert.deepEqual(only(judge(item)).reasons, [], share);
      editLog(item, "e2e", `playwright.fresh.config.ts ${share}'`, `playwright.fresh.config.ts -- ${share}'`);
      assert.deepEqual(only(judge(item)).reasons, [], `-- ${share}`);
    }
  });

  test("a required job the base does not have is unverified", () => {
    const required = [...REQUIRED, "lint-docs"];
    const item = evidence("200", { required: REQUIRED, config: configOf(required) });
    const extra = { ...structuredClone(job(item, "lint")), id: 999, name: "lint-docs" };
    jobsOf(item).push(extra);
    item.attempts[1].jobs.total_count += 1;
    item.logs[999] = stamp(STEPS.lint.flatMap((command) => group(command)));
    item.workflow = WORKFLOW.replace("\n  lint:\n", "\n  lint-docs:\n    needs: changes\n\n  lint:\n");
    unverified(item, /lint-docs: no base run did this work/);
  });

  const regrouped = (id, edit = () => {}) => {
    const suites = structuredClone(SUITES);
    edit(suites);
    halves(suites);
    const required = REQUIRED.filter((name) => !["test (3)", "test (4)"].includes(name));
    return evidence(id, { suites, required, config: configOf(required) });
  };

  test("the same tests in another number of partitions are compared", () => {
    for (const [candidate, base] of [
      [regrouped("200"), evidence("100")],
      [evidence("200"), regrouped("100")],
    ]) {
      const run = only(judge(candidate, [base]));
      assert.deepEqual(run.reasons, []);
      assert.equal(run.verdict, "met");
    }
    const swapped = regrouped("200", (suites) => (suites.linux[3] = ["foundry-holder protocol::other"]));
    unverified(swapped, /nextest linux dev\/default: 1 base test did not run/);
    const short = regrouped("200");
    removeJob(short, "test (2)");
    assert.equal(only(judge(short)).status, "missing data");
  });

  test("tests in one job instead of four partitions are compared", () => {
    const suites = { ...SUITES, linux: [SUITES.linux.flat()] };
    const required = REQUIRED.filter((name) => !/^test \([234]\)$/.test(name));
    const item = evidence("200", { suites, required, config: configOf(required) });
    assert.equal(only(judge(item)).verdict, "met");
    item.logs[job(item, "test (1)").id] = item.logs[job(item, "test (1)").id].replaceAll(" --partition hash:1/1", "");
    assert.equal(only(judge(item)).verdict, "met");
  });

  test("a check the base required and the candidate does not is flagged", () => {
    const required = REQUIRED.filter((name) => name !== "lint");
    const item = evidence("200", { required, config: configOf(required) });
    const run = only(judge(item));
    assert.equal(run.verdict, "unverified");
    assert.deepEqual(run.reasons, ["lint: required in the base and not here"]);
  });

  test("a run without its own config is read with the checkout's and says so", () => {
    const item = { ...evidence("200"), config: null };
    assert.match(render(judge(item)), /config\.yml was not saved, so the checkout's names the required checks/);
    assert.equal(only(judge(item)).verdict, "met");
  });

  test("another release of an action is the same step, and an installer is setup", () => {
    const action = (sha) => ({ name: `Run acme/scan@${sha}`, status: "completed", conclusion: "success", number: 9 });
    const base = evidence("100");
    job(base, "lint").steps.push(action("a".repeat(40)));
    const item = evidence("200");
    item.attempts[1].jobs.jobs.forEach((entry) => (entry.steps = entry.steps.filter((one) => one.name !== INSTALL)));
    job(item, "lint").steps.push(action("b".repeat(40)));
    assert.equal(only(judge(item, [base])).verdict, "met");
    unverified(evidence("200"), /lint: step Run acme\/scan did not run/, [base]);
  });

  test("an installer alone is not work", () => {
    const item = evidence("200");
    job(item, "lint").steps = job(item, "lint").steps.filter((entry) => !STEPS.lint.includes(entry.name));
    assert.notEqual(only(judge(item)).verdict, "met");
  });

  test("an empty saved workflow is read as the checkout's", () => {
    const item = { ...evidence("200"), workflow: "" };
    assert.equal(only(judge(item)).verdict, "met");
    assert.match(render(judge(item)), /check\.yml was not saved/);
  });

  test("no base evidence means no comparison", () => {
    unverified(evidence("200"), /nextest linux dev\/default: no base run to compare/, [
      evidence("100", { flags: { rust: false, web: true, e2e: true, release_cfg: false, macos: false } }),
    ]);
  });
});

describe("results supplied beside the logs", () => {
  const supply = (item, suites, over = {}) => {
    item.results = { run_id: item.run.id, run_attempt: 1, head_sha: item.run.head_sha, suites: { ...item.results.suites, ...suites }, ...over };
    return item;
  };
  const vitest = (...executed) => ({ vitest: { complete: true, selection: "all", executed, ignored: [] } });

  const ran = (id, count) => evidence(id, { suites: { ...SUITES, vitest: count } });

  test("supplied identities are compared", () => {
    const base = [supply(ran("100", 2), vitest("a", "b"))];
    assert.equal(only(judge(supply(ran("200", 3), vitest("b", "a", "c")), base)).verdict, "met");
    unverified(supply(ran("200", 2), vitest("a", "c")), /vitest: 1 base test did not run/, base);
    const swapped = evidence("200");
    swapped.results.suites.doctest.executed[0] = "doctest other";
    unverified(swapped, /doctest: 1 base test did not run/);
  });

  test("a supplied ignored contract stays distinct from one that ran", () => {
    const of = (executed, ignored) => ({ vitest: { complete: true, selection: "all", executed, ignored } });
    const skipping = (id) => {
      const item = ran(id, 1);
      editLog(item, "web", "1 passed (1)", "1 passed | 1 skipped (2)");
      return item;
    };
    const base = [supply(skipping("100"), of(["a"], ["contract"]))];
    assert.equal(only(judge(supply(skipping("200"), of(["a"], ["contract"])), base)).verdict, "met");
    unverified(supply(ran("200", 2), of(["a", "contract"], [])), /vitest: ignored test contract ran/, base);
    unverified(supply(skipping("200"), of(["a"], ["other"])), /vitest: 1 base ignored test is gone: contract/, base);
  });

  test("results that name fewer tests than the log counted are unverified", () => {
    unverified(supply(ran("200", 3), vitest("a", "b")), /vitest: the supplied results and the log differ/);
  });

  test("supplied ignored tests must be the ones the log ignored", () => {
    const differ = (key) => [`${key}: the supplied results and the log differ`];
    const linux = (ignored) => ({
      "nextest linux dev/default": { complete: true, selection: "all", executed: SUITES.linux.flat(), ...ignored },
    });
    const contracts = { ignored: ["foundryd::a one", "foundryd::a two", "foundryd::b one"] };
    const linuxBase = [supply(evidence("100"), linux(contracts))];
    assert.equal(only(judge(supply(evidence("200"), linux(contracts)), linuxBase)).verdict, "met");
    for (const ignored of [{}, { ignored: [] }, { ignored: contracts.ignored.slice(1) }]) {
      const { reasons } = only(judge(supply(evidence("200"), linux(ignored)), linuxBase));
      assert.ok(reasons.includes(differ("nextest linux dev/default")[0]), reasons.join("\n"));
    }

    const counted = evidence("200");
    editLog(counted, "web", "40 passed (40)", "40 passed | 1 skipped (41)");
    assert.ok(only(judge(counted)).reasons.includes(differ("vitest")[0]));
    counted.results.suites.vitest.ignored = ["vitest skipped"];
    assert.equal(only(judge(counted)).verdict, "met");

    const skipped = (id, ignored) => {
      const item = evidence(id);
      editLog(item, "e2e", "  1 passed (22.2m)", "  -    2 [first-run] › e2e/first-run.spec.ts:9:1 › later\n  1 skipped\n  1 passed (22.2m)");
      editLog(item, "e2e", "Running 1 tests", "Running 2 tests");
      const executed = ["[first-run] › e2e/first-run.spec.ts › pairs"];
      return supply(item, { "playwright fresh": { complete: true, selection: "all", executed, ignored } });
    };
    const later = "[first-run] › e2e/first-run.spec.ts › later";
    const base = [skipped("100", [later])];
    assert.deepEqual(only(judge(skipped("200", [later]), base)).reasons, []);
    assert.ok(only(judge(skipped("200", [`${later} on`]), base)).reasons.includes(differ("playwright fresh")[0]));
  });

  test("a supplied selection is compared when the log already names the tests", () => {
    const suites = {
      "playwright main": SUITES.main,
      "playwright fresh": SUITES.fresh,
      "nextest linux dev/default": SUITES.linux.flat(),
    };
    for (const [key, tests] of Object.entries(suites)) {
      const executed = tests.map((name) => name.replace(/:\d+:\d+ ›/, " ›"));
      const ignored = key.startsWith("nextest") ? ["foundryd::a one", "foundryd::a two", "foundryd::b one"] : [];
      const of = (selection) => ({ [key]: { complete: true, selection, executed, ignored } });
      const base = [supply(evidence("100"), of("all"))];
      const same = suiteOf(only(judge(supply(evidence("200"), of("all")), base)), key);
      assert.equal(same.state, "verified");
      assert.ok(same.selections.includes("all"));
      unverified(supply(evidence("200"), of("--grep opens")), new RegExp(`${key}: the selection changed in results.json`), base);
      const oneSided = new RegExp(`${key}: only one side's results.json gives its selection`);
      unverified(supply(evidence("200"), of("all")), oneSided);
      unverified(evidence("200"), oneSided, base);
    }
  });

  test("supplied results without a selection are unverified", () => {
    const without = vitest("a");
    delete without.vitest.selection;
    unverified(supply(ran("200", 1), without), /vitest: the supplied results give no selection/, [supply(ran("100", 1), without)]);
  });

  test("results of another run, attempt or revision are refused", () => {
    for (const over of [{ run_id: 1 }, { run_attempt: 2 }, { head_sha: "b" }]) {
      unverified(supply(evidence("200"), vitest("a"), over), /results.json: /);
    }
  });

  test("incomplete, repeated or contradicting results are unverified", () => {
    const incomplete = vitest("a");
    incomplete.vitest.complete = false;
    unverified(supply(evidence("200"), incomplete), /vitest: the supplied results are not complete/);
    unverified(supply(evidence("200"), vitest("a", "a")), /vitest: a ran twice/);
    const fresh = { "playwright fresh": { complete: true, selection: "", executed: ["nope"], ignored: [] } };
    unverified(supply(evidence("200"), fresh), /playwright fresh: the supplied results and the log differ/);
  });
});

describe("the documented collect function", () => {
  const tools = ["bash", "jq"].every((tool) => spawnSync(tool, ["--version"]).status === 0);
  const files = {
    "run.json": '{"id":7,"head_sha":"abc","run_attempt":1}',
    "check.yml": "jobs:",
    "config.yml": "factory:",
    "attempt-1.json": '{"id":7}',
    "attempt-1-jobs.json": '{"jobs":[{"id":5,"status":"completed"}]}',
    "logs/5.log": "passed",
  };
  const FAKE = `#!/bin/bash
for a; do case $a in repos/*) url=$a;; esac; done
case $url in
  */runs/7) name=run.json;;
  *check.yml*) name=check.yml;;
  *config.yml*) name=config.yml;;
  */attempts/1) name=attempt-1.json;;
  */attempts/1/jobs*) name=attempt-1-jobs.json;;
  */jobs/5/logs) name=logs/5.log;;
esac
if [ -n "$name" ] && [[ " $FAIL " != *" $name "* ]]; then cat "$SENT/$name"; else echo '{"message":"Bad gateway"}'; exit 1; fi
`;

  function collecting(body) {
    const root = mkdtempSync(path.join(tmpdir(), "ci collect-"));
    try {
      const [source] = readFileSync(path.join(ROOT, "perf/ci-timing.md"), "utf8").match(/^collect\(\) \{[^]*?^\}/m);
      for (const folder of ["bin", "sent/logs", "base"]) mkdirSync(path.join(root, folder), { recursive: true });
      writeFileSync(path.join(root, "bin/gh"), FAKE, { mode: 0o755 });
      for (const [name, text] of Object.entries(files)) writeFileSync(path.join(root, "sent", name), text);
      const collect = (fail, id = "7") =>
        spawnSync("bash", ["-c", `${source}\ncollect o/r "$1" "$2"`, "bash", path.join(root, "base"), id], {
          encoding: "utf8",
          env: { ...process.env, PATH: `${path.join(root, "bin")}:${process.env.PATH}`, SENT: path.join(root, "sent"), FAIL: fail.join(" ") },
        });
      const saved = () =>
        Object.fromEntries(
          readdirSync(path.join(root, "base"), { recursive: true, withFileTypes: true })
            .filter((entry) => entry.isFile())
            .map((entry) => path.join(entry.parentPath, entry.name))
            .map((file) => [path.relative(path.join(root, "base"), file), readFileSync(file, "utf8")]),
        );
      body({ root, collect, saved });
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
  const inRun = (entries) => Object.fromEntries(Object.entries(entries).map(([name, text]) => [`7/${name}`, text]));

  test("a file GitHub does not send is absent, and a run it does not send leaves no folder", { skip: !tools }, () => {
    collecting(({ root, collect, saved }) => {
      const failed = collect(["run.json"]);
      assert.equal(failed.status, 1);
      assert.match(failed.stderr, /run 7 was not collected/);
      assert.deepEqual(readdirSync(path.join(root, "base")), []);
      assert.equal(collect(["check.yml", "logs/5.log"]).status, 0);
      const { "check.yml": workflow, "logs/5.log": log, ...rest } = files;
      assert.deepEqual(saved(), inRun(rest));
      assert.ok(workflow && log);
      collect([]);
      assert.deepEqual(saved(), inRun(files));
    });
  });

  test("collecting again never loses what was saved", { skip: !tools }, () => {
    collecting(({ root, collect, saved }) => {
      collect([]);
      writeFileSync(path.join(root, "base/7/results.json"), "by hand");
      const before = saved();
      assert.equal(collect(["run.json"]).status, 1);
      assert.deepEqual(saved(), before);
      collect(Object.keys(files).filter((name) => name !== "run.json"));
      assert.deepEqual(saved(), before);
      assert.equal(collect([], "").status, 1);
      assert.deepEqual(saved(), before);
    });
  });
});

describe("the command", () => {
  const save = (side, item) => {
    const dir = path.join(side, item.dir);
    mkdirSync(path.join(dir, "logs"), { recursive: true });
    const json = (name, value) => writeFileSync(path.join(dir, name), JSON.stringify(value));
    json("run.json", item.run);
    if (item.results) json("results.json", item.results);
    for (const [name, text] of [
      ["check.yml", item.workflow],
      ["config.yml", item.config],
    ]) {
      if (text !== null) writeFileSync(path.join(dir, name), text);
    }
    for (const [n, attempt] of Object.entries(item.attempts)) {
      json(`attempt-${n}.json`, attempt.run);
      json(`attempt-${n}-jobs.json`, attempt.jobs);
    }
    for (const [id, text] of Object.entries(item.logs)) writeFileSync(path.join(dir, "logs", `${id}.log`), text);
  };
  const withSides = (base, candidate, body) => {
    const root = mkdtempSync(path.join(tmpdir(), "ci-timing-"));
    try {
      const sides = { base: path.join(root, "base"), candidate: path.join(root, "candidate") };
      for (const item of base) save(sides.base, item);
      for (const item of candidate) save(sides.candidate, item);
      const run = (...extra) =>
        spawnSync(process.execPath, [SCRIPT, "--base", sides.base, "--candidate", sides.candidate, ...extra], {
          encoding: "utf8",
        });
      body(run, sides);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  };

  test("exits 0 when the goal is met and 1 when it is missed", () => {
    withSides([evidence("100")], [evidence("200")], (run) => {
      const result = run();
      assert.equal(result.stderr, "");
      assert.equal(result.status, 0);
      assert.match(result.stdout, /goal: met/);
      assert.equal(JSON.parse(run("--json").stdout).goal.met, true);
    });
    withSides([evidence("100")], [evidence("200", { total: 300 })], (run) => assert.equal(run().status, 1));
  });

  test("exits 1 when a test was swapped or its name was not supplied", () => {
    const swapped = evidence("200");
    swapped.results.suites.vitest.executed[0] = "vitest other";
    withSides([evidence("100")], [swapped], (run) => {
      assert.equal(run().status, 1);
      assert.match(run().stdout, /vitest: 1 base test did not run/);
    });
    withSides([evidence("100")], [bare(evidence("200"))], (run) => {
      assert.equal(run().status, 1);
      assert.match(run().stdout, /vitest: no test identities, so parity is unproven/);
    });
  });

  test("runs the same when it is started through a symlink", () => {
    withSides([evidence("100")], [evidence("200")], (_, sides) => {
      const link = path.join(path.dirname(sides.base), "timing.mjs");
      symlinkSync(SCRIPT, link);
      const result = spawnSync(process.execPath, [link, "--base", sides.base, "--candidate", sides.candidate], {
        encoding: "utf8",
      });
      assert.equal(result.status, 0);
      assert.match(result.stdout, /goal: met/);
    });
  });

  test("exits 2 on evidence it cannot use", () => {
    const other = evidence("200");
    other.run.path = ".github/workflows/release.yml";
    withSides([evidence("100")], [other], (run) => {
      assert.equal(run().status, 2);
      assert.match(run().stderr, /only reads check\.yml/);
    });
    withSides([evidence("100")], [evidence("100")], (run) => assert.match(run().stderr, /both sides/));
    const renamed = { ...evidence("200"), dir: "201" };
    withSides([evidence("100")], [renamed], (run) => assert.match(run().stderr, /201.*holds run 200/));
    withSides([evidence("100")], [evidence("200")], (run, sides) => {
      writeFileSync(path.join(sides.candidate, "200", "run.json"), "{ghp_secret");
      assert.equal(run().status, 2);
      assert.match(run().stderr, /run\.json/);
      assert.doesNotMatch(run().stderr, /ghp_secret/);
      assert.equal(run("--nope").status, 2);
    });
  });

  test("--config names the checks of a run saved without its own, and the report says which file was used", () => {
    const stricter = (root) => {
      const file = path.join(root, "old.yml");
      writeFileSync(file, `factory:\n  required_checks: ${JSON.stringify([...REQUIRED, "audit"])}\n`);
      return file;
    };
    withSides([evidence("100")], [{ ...evidence("200"), config: null }], (run, sides) => {
      const file = stricter(path.dirname(sides.base));
      const report = JSON.parse(run("--config", file, "--json").stdout);
      assert.equal(only(report).verdict, "excluded");
      assert.match(only(report).reasons.join("\n"), /audit: missing/);
      const { stdout } = run("--config", file);
      assert.ok(stdout.includes(`config.yml was not saved, so ${file} names the required checks`));
      assert.doesNotMatch(stdout, /was not used/);
      assert.equal(only(JSON.parse(run("--json").stdout)).verdict, "met");
    });
    withSides([evidence("100")], [evidence("200")], (run, sides) => {
      const file = stricter(path.dirname(sides.base));
      const result = run("--config", file);
      assert.equal(result.status, 0);
      assert.ok(result.stdout.includes(`${file} was not used: every run has its own config.yml`));
      assert.doesNotMatch(run().stdout, /was not used/);
    });
  });

  test("an absent workflow falls back to the checkout's and says so", () => {
    withSides([evidence("100")], [evidence("200")], (run, sides) => {
      rmSync(path.join(sides.candidate, "200", "check.yml"));
      const result = run();
      assert.equal(result.status, 0);
      assert.match(result.stdout, /check\.yml was not saved/);
    });
  });

  test("names from the evidence cannot move the terminal's cursor", () => {
    const suites = structuredClone(SUITES);
    suites.main[0] = "[desktop] › e2e/home.spec.ts:10:1 › \u0007\u009b2Jopens";
    const report = compare({
      base: [evidence("100", { suites })],
      candidate: [evidence("200")],
      required: REQUIRED,
      workflow: WORKFLOW,
    });
    assert.doesNotMatch(render(report), /[\u0007\u001b\u009b]/);
  });

  test("the saved files load back as the same evidence", () => {
    withSides([evidence("100")], [evidence("200")], (_, sides) => {
      assert.deepEqual(loadSide(sides.candidate), [evidence("200")]);
    });
  });
});
