# Build workflows

A build session runs a skill that takes one issue to a draft pull request. That skill is `factory-build` unless the project names another, its **build workflow**. This page says what a skill has to do to be one.

You need a build workflow of your own only to change how an issue is built. A build session already sees every skill in the machine's skills hub, so a tool the build should be able to use is just a skill in the hub, and needs no setting.

## Choose one

1. Put the skill in the skills hub of each machine that should build the project: a folder named after the skill, with a `SKILL.md` in it. Foundry does not copy it from one machine to another. [Installing foundryd](../install.md#the-factory-build-skill) says where the hub is.
2. In **Settings → Projects**, open the project and choose the skill under **Build workflow**. [Settings](settings.md#override-a-default-for-one-project) says what the row shows and when it can be saved.

A build goes only to a machine that has the skill. A run keeps the build workflow it was claimed with.

Keep `factory-build` on the machines that gate the project. A gate that runs its checks on a machine, and not in GitHub Actions, still goes only to a machine that has `factory-build`, whatever the project's build workflow is.

## What the skill is given

The session's first message is one line:

```text
/<skill> <owner>/<repo>#<N> <path>
```

- `<owner>/<repo>#<N>` is the issue to build. For a ticket from a [tracker](trackers.md), `<N>` is its key, such as `ISS-123`. Foundry does not build from a tracker yet.
- `<path>` is a file on the machine: the brief. The skill has to read it.

Claude Code loads the skill from the `/<skill>` at the start of the line. A build on Codex is told to read the skill's own `SKILL.md` and follow it with the same two arguments.

The brief says what holds for this run:

- to stay on the branch the workspace was started on, and to push it with `git push origin HEAD`. When the brief names a branch to push to, the run goes on with a pull request that is already open: push to that branch with `git push origin HEAD:<branch>`, and open no second pull request;
- the base branch to open the pull request against, only when the issue's `## Base` names one other than `factory.base` in the repo's `.dw/config.yml`. When the brief names none, it is the issue's `## Base`, or `factory.base` when the issue has none. It is not GitHub's default branch, which can be another one;
- which GitHub login the session acts as, and to stop when `gh api user --jq .login` prints another;
- which folders the sandbox keeps closed;
- on a run that goes on from an earlier one, what it goes on from, and on a feedback round, the feedback;
- for a ticket from a tracker, the ticket itself, in a last section `## The issue`: its key, its address, its title, its body and the comments that instruct. The skill reads the ticket from there, not from GitHub, and the pull request names the key and the address and has no `Closes` line.

The first launch, a run started again and a feedback round all begin with this line. Other messages can arrive later in the same session without it: a failed check or gate, the findings of a review, a ruling, an instructor's comment, or a person's **Resume** of a stuck run. A Resume asks the session to read its last result again, or the file that holds the person's message when they wrote one, and to carry on to one of the last lines below. The skill has to say what to do with those too, and a turn that answers one ends as any other does.

## How a turn ends

Foundry reads the last line of the message that ends the turn. It has to be one of these three:

| Last line | When | What Foundry does |
|-----------|------|-------------------|
| `FACTORY-DONE: <PR URL>` | A draft pull request in the project's repo is open, it is against the base branch the brief names, or when it names none, the issue's `## Base` or else `factory.base`, and its head is the workspace's last commit, pushed. One against another base makes the run stuck | Gates the pull request |
| `FACTORY-STOP: needs-info` | The issue cannot be built as written. The questions are above the line | Posts the questions and moves the issue to `factory:needs-info`. An answer and `factory:ready` start a new run |
| `FACTORY-STOP: stuck` | The build cannot go on. The reason is above the line | Posts the reason and moves the issue to `factory:stuck` |

A turn that ends without one of them gets one reminder. A second such turn makes the run stuck. So does a run that goes over its time limit. The rules are the same for `factory-build`.

A session must not end its turn while work it started is still running: Foundry reads that as a turn with no result.

## What stays Foundry's

These are the same for every build workflow, and the skill must leave them alone:

- the issue: its labels, its comments and who it is assigned to;
- the workspace and its branch;
- the gate, its commands and the review;
- marking the pull request ready, and merging it;
- the session's sandbox, its permissions and its GitHub token;
- the model and the effort, which the project's settings choose.
