import type { OpenDecision, OpenQuestion } from "../generated/rest";

export interface RecordedDecision {
  issue: number;
  run: string;
  title: string;
  told: OpenDecision;
}

const REPO = "https://github.com/original-solutions/foundry";

const asked = (id: string, words: Pick<OpenQuestion, "question" | "site" | "title" | "reasoning" | "objection">, settle: string, fix?: string): OpenQuestion => ({
  id,
  ...words,
  choices: [
    { kind: "settle", text: settle, needs_text: false },
    fix === undefined ? { kind: "fix", text: "Send it back with an instruction.", needs_text: true } : { kind: "fix", text: fix, needs_text: false },
  ],
  lines: [`settle ${id}: ${settle}`, `fix ${id}: ${fix ?? "<instruction>"}`],
});

const recorded = (issue: number, pr: number, title: string, question: OpenQuestion, report: string, decided: OpenDecision["decided"] = []): RecordedDecision => ({
  issue,
  run: `original-solutions__foundry__${issue}__1`,
  title,
  told: { issue, issue_url: `${REPO}/issues/${issue}`, pr, pr_url: `${REPO}/pull/${pr}`, questions: [question], decided, report },
});

export const RECORDED: RecordedDecision[] = [
  recorded(
    2098,
    2117,
    "A person's settle names the person",
    asked(
      "f3",
      {
        question: "Is the documented rollback restriction acceptable?",
        site: "crates/foundryd/src/factory/settle.rs:212",
        title: "A rollback reads the new login as a stranger",
        reasoning:
          "the rollback hazard is real and only documented, but no guard can be built in this change and the cause is the `person@foundry` login that issue criterion 4 fixes, so accepting the restriction or changing the issue is a person's product decision.",
        objection: "f3 isn't fixed and needs a person's decision: criterion 4 fixes the login.",
      },
      "The documented rollback restriction is accepted.",
    ),
    "One finding, f3, isn't fixed and needs a person's decision.",
  ),
  recorded(
    1991,
    2114,
    "The Director's events reach every machine",
    asked(
      "f11",
      {
        question: "Is the manual recovery after a rollback enough for this release?",
        site: "crates/foundryd/src/sync/factory.rs:88",
        title: "One unreadable row stops the factory sync after a rollback",
        reasoning:
          "the stall after a rollback is real, but it comes from the older release's deliberate never-skip rule, which this branch cannot change; whether to accept the documented manual recovery or first ship a release that skips unreadable own rows is a release-order decision for a person.",
        objection: "The behaviour it describes is real. I can't fix that on this branch.",
      },
      "The manual recovery is enough for this release.",
      "Skip a row the release cannot read and say so in the log.",
    ),
    "f11: the behaviour it describes is real. After a rollback to a release from before the thread, one `director_event` row stops that machine's factory sync until someone does the documented manual step.",
  ),
  recorded(
    1934,
    2069,
    "A machine without the build skill says how to install it",
    asked(
      "f2",
      {
        question: "Should the install command stay as the issue fixes it?",
        site: "crates/foundryd/src/factory/preflight.rs:41",
        title: "The install command fails when ~/rawphp-skills already exists",
        reasoning:
          "the command does fail when ~/rawphp-skills already exists, but issue criterion 1 and the approved spec's OP2 pin this exact literal, and the reviewer's first suggested form would exceed the 300-character reason cap, so changing it is a decision for the spec's owner.",
        objection: "The issue's first acceptance criterion fixes `FACTORY_BUILD_INSTALL`.",
      },
      "The command stays as the issue fixes it.",
    ),
    "f2: the finding asks for an install command that still works when `~/rawphp-skills` already exists. The issue's first acceptance criterion fixes `FACTORY_BUILD_INSTALL`.",
    [
      {
        id: "f1",
        ruling: "stands",
        reason: "with the detail before the command, any detail over about 10 characters pushed the 290-character reason past the 300-character cap and cut the install command; the head fixes it by putting the detail after the command.",
      },
    ],
  ),
  recorded(
    2041,
    2045,
    "A stale project edit is refused",
    asked(
      "f6",
      {
        question: "Should the two rules stay in this pull request?",
        site: "crates/foundryd/src/coordinator/edit_rules.rs",
        title: "The change edits a file the issue does not name",
        reasoning:
          "The premise is true and AGENTS.md's rule applies: #2041 does not name edit_rules.rs. But the two rules are the only fix for f4 and f1, because rename runs on the local machine's copy and only the acting coordinator can refuse a stale edit, so removing them reopens both.",
        objection: "I disagree. Those two rules are the fixes for review findings f4 and f1.",
      },
      "The two rules stay in this pull request.",
      "Take the two rules out and file a follow-up issue.",
    ),
    "f6: I disagree. It asks me to take the `project_removed` and `renamed_onto_another` rules out of `host_refusal`, because issue #2041 doesn't name that file. Those two rules are the fixes for review findings f4 and f1.",
  ),
];
