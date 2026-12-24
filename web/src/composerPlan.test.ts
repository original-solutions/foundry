import { describe, expect, it } from "vitest";
import type { Project } from "./api";
import { composerPlan, machineOf, noSkill, scheduleOf, taskName, type PlanInput } from "./composerPlan";
import type { WorkspaceView } from "./fleet";
import type { CreateInput } from "./launch";
import { whenOf } from "./scheduleApi";

const project: Project = { id: "p1", name: "foundry", repo: "https://github.com/acme/foundry" };

function open(branch: string): WorkspaceView {
  return { id: `w-${branch}`, name: branch, branch, base: "main", project: "foundry", projectId: "p1", sessions: [], shells: [] };
}

function input(over: Partial<PlanInput> & { task?: string; name?: string; model?: string } = {}): PlanInput {
  const { task = "fix the login redirect", name = "", model = "opus", ...rest } = over;
  return {
    draft: { task, name, model },
    machine: undefined,
    repeating: false,
    split: false,
    attaching: false,
    busy: false,
    made: false,
    scheduled: false,
    tooBig: undefined,
    sending: undefined,
    sent: undefined,
    project,
    workspaces: [],
    launch: { pending: false, name: undefined },
    ...rest,
  };
}

const schedule = { project: "p1", base: "", name: "fix the login redirect", model: "opus", prompt: "fix the login redirect", when: { every: "day" as const, hour: 9, minute: 0 }, zone: "UTC" };

describe("composerPlan for a single task", () => {
  it("names the workspace from the task", () => {
    const plan = composerPlan(input());
    expect(plan.prompt).toBe("fix the login redirect");
    expect(plan.suggested).toBe("fix the login redirect");
    expect(plan.chosen).toBe("fix the login redirect");
    expect(plan.shown).toBe("fix the login redirect");
    expect(plan.branch).toBe("fix-the-login-redirect");
    expect(plan.plan).toBeUndefined();
    expect(plan.ready).toBe(true);
    expect(plan.startOff).toBeUndefined();
  });

  it("prefers the name typed over the one suggested", () => {
    const plan = composerPlan(input({ name: "  login  " }));
    expect(plan.chosen).toBe("login");
    expect(plan.suggested).toBe("fix the login redirect");
    expect(plan.ready).toBe(true);
  });

  it("refuses a typed name an open workspace of the project holds", () => {
    const plan = composerPlan(input({ name: "login", workspaces: [open("login")] }));
    expect(plan.taken?.branch).toBe("login");
    expect(plan.ready).toBe(false);
  });

  it("does not count a workspace of another project", () => {
    const other = { ...open("login"), project: "other" };
    const plan = composerPlan(input({ name: "login", workspaces: [other] }));
    expect(plan.taken).toBeUndefined();
    expect(plan.ready).toBe(true);
  });

  it("suggests the next number past an open workspace", () => {
    const plan = composerPlan(input({ workspaces: [open("fix-the-login-redirect")] }));
    expect(plan.suggestions.slice(0, 2)).toEqual(["fix the login redirect 2", "fix the login redirect 3"]);
    expect(plan.suggested).toBe("fix the login redirect 2");
    expect(plan.taken).toBeUndefined();
    expect(plan.ready).toBe(true);
  });

  it("is not ready, and says nothing, without a project", () => {
    const plan = composerPlan(input({ project: undefined, model: "" }));
    expect(plan.ready).toBe(false);
    expect(plan.startOff).toBeUndefined();
  });

  it("asks for the model when it is blank", () => {
    const plan = composerPlan(input({ model: "  " }));
    expect(plan.ready).toBe(false);
    expect(plan.startOff).toBe("Name the model to run");
  });

  it("asks for a task or a name when both are empty", () => {
    const plan = composerPlan(input({ task: "" }));
    expect(plan.ready).toBe(false);
    expect(plan.startOff).toBe("Write a task, or name the workspace, to start");
  });

  it("is ready with a name alone", () => {
    const plan = composerPlan(input({ task: "", name: "scratch" }));
    expect(plan.prompt).toBeUndefined();
    expect(plan.ready).toBe(true);
  });

  it("is not ready while busy or once made, and then says nothing", () => {
    expect(composerPlan(input({ busy: true }))).toMatchObject({ ready: false, startOff: undefined });
    expect(composerPlan(input({ made: true }))).toMatchObject({ ready: false, startOff: undefined });
    expect(composerPlan(input({ busy: true, model: "" }))).toMatchObject({ ready: false, startOff: undefined });
    expect(composerPlan(input({ made: true, task: "" }))).toMatchObject({ ready: false, startOff: undefined });
  });

  it("shows the name being launched while it is pending or made", () => {
    const pending = composerPlan(input({ launch: { pending: true, name: "fix the login redirect 2" } }));
    expect(pending.shown).toBe("fix the login redirect 2");
    expect(pending.branch).toBe("fix-the-login-redirect-2");
    const made = composerPlan(input({ made: true, launch: { pending: false, name: "sent name" } }));
    expect(made.shown).toBe("sent name");
    const idle = composerPlan(input({ launch: { pending: false, name: "sent name" } }));
    expect(idle.shown).toBe("fix the login redirect");
  });

  it("takes the first five words of a task for its name", () => {
    expect(taskName("Fix the login redirect, please now and then more")).toBe("fix the login redirect, please");
  });
});

describe("composerPlan in split mode", () => {
  const list = "- fix login\n- add dark mode\n- tidy readme";

  it("plans a workspace for each item", () => {
    const plan = composerPlan(input({ task: list, split: true }));
    expect(plan.items).toEqual(["fix login", "add dark mode", "tidy readme"]);
    expect(plan.plan?.map((p) => p.name)).toEqual(["fix login", "add dark mode", "tidy readme"]);
    expect(plan.plan?.map((p) => p.prompt)).toEqual(["fix login", "add dark mode", "tidy readme"]);
    expect(plan.ready).toBe(true);
  });

  it("gives items that read alike different names", () => {
    const plan = composerPlan(input({ task: "- fix login\n- fix login", split: true }));
    const names = plan.plan?.map((p) => p.name) ?? [];
    expect(new Set(names).size).toBe(2);
    expect(names.every(Boolean)).toBe(true);
  });

  it("offers no plan until split is on", () => {
    const plan = composerPlan(input({ task: list }));
    expect(plan.items).toHaveLength(3);
    expect(plan.plan).toBeUndefined();
  });

  it("keeps the plan that was sent while it is pending, even if the task changed", () => {
    const sent: CreateInput[] = [
      { project: "p1", base: "", name: "first", then: ["first 2"], where: { on: "here" }, model: "opus", prompt: "do first" },
      { project: "p1", base: "", name: "second", where: { on: "here" }, model: "opus" },
    ];
    const plan = composerPlan(input({ task: "something else", split: true, busy: true, sent }));
    expect(plan.plan).toEqual([
      { name: "first", then: ["first 2"], prompt: "do first" },
      { name: "second", then: undefined, prompt: "" },
    ]);
    expect(plan.ready).toBe(false);
  });

  it("makes no plan when files are attached", () => {
    const plan = composerPlan(input({ task: list, split: true, attaching: true }));
    expect(plan.plan).toBeUndefined();
    expect(plan.items).toHaveLength(3);
  });

  it("is not ready when an item has no name", () => {
    const plan = composerPlan(input({ task: "- ...\n- fix login", split: true }));
    expect(plan.plan?.[0].name).toBe("");
    expect(plan.ready).toBe(false);
  });

  it("is not ready without a model", () => {
    const plan = composerPlan(input({ task: list, split: true, model: "" }));
    expect(plan.ready).toBe(false);
    expect(plan.startOff).toBe("Name the model to run");
  });
});

describe("composerPlan for a repeating schedule", () => {
  it("suggests the stem of the task name and does not renumber", () => {
    const plan = composerPlan(input({ repeating: true, workspaces: [open("fix-the-login-redirect")] }));
    expect(plan.suggestions).toEqual(["fix the login redirect"]);
    expect(plan.suggested).toBe("fix the login redirect");
    expect(plan.taken).toBeUndefined();
  });

  it("previews the branch with the run's stamp", () => {
    const plan = composerPlan(input({ repeating: true }));
    expect(plan.branch).toBe("fix-the-login-redirect-YYMMDD-HHMM");
  });

  it("suggests nothing for an empty task", () => {
    expect(composerPlan(input({ repeating: true, task: "" })).suggestions).toEqual([]);
  });

  it("is ready once a schedule can be sent", () => {
    const plan = composerPlan(input({ repeating: true, sending: schedule }));
    expect(plan.ready).toBe(true);
    expect(plan.startOff).toBeUndefined();
  });

  it("is not ready while busy", () => {
    expect(composerPlan(input({ repeating: true, sending: schedule, busy: true })).ready).toBe(false);
    expect(composerPlan(input({ repeating: true, busy: true })).startOff).toBeUndefined();
  });

  it("is not ready, and says nothing, once scheduled", () => {
    const plan = composerPlan(input({ repeating: true, sending: schedule, scheduled: true }));
    expect(plan.ready).toBe(false);
    expect(plan.startOff).toBeUndefined();
    expect(composerPlan(input({ repeating: true, scheduled: true })).startOff).toBeUndefined();
  });

  it("says nothing without a project", () => {
    expect(composerPlan(input({ repeating: true, project: undefined })).startOff).toBeUndefined();
  });

  it("says what is missing, in order", () => {
    expect(composerPlan(input({ repeating: true, task: "" })).startOff).toBe("Write the task to schedule");
    expect(composerPlan(input({ repeating: true, task: "", name: "nightly" })).startOff).toBe("Write the task to schedule");
    expect(composerPlan(input({ repeating: true, task: "...", name: "" })).startOff).toBe("Name the workspace to schedule it");
    expect(composerPlan(input({ repeating: true, model: " " })).startOff).toBe("Name the model to run");
    expect(composerPlan(input({ repeating: true })).startOff).toBe("Set the time it runs at");
  });
});

describe("composerPlan with files attached", () => {
  const files = { attaching: true };

  it("asks what Claude should do with the files", () => {
    const plan = composerPlan(input({ ...files, task: "", name: "scratch" }));
    expect(plan.ready).toBe(false);
    expect(plan.startOff).toBe("Say what Claude should do with the files");
  });

  it("asks for a machine when Foundry would choose one", () => {
    const plan = composerPlan(input({ ...files, machine: "choose" }));
    expect(plan.ready).toBe(false);
    expect(plan.startOff).toBe("Pick a machine to send files with the task");
  });

  it("asks for a machine when the machine is Vims", () => {
    const plan = composerPlan(input({ ...files, machine: "vims" }));
    expect(plan.ready).toBe(false);
    expect(plan.startOff).toBe("Pick a machine to send files with the task");
  });

  it("refuses a file over what another machine takes", () => {
    const plan = composerPlan(input({ ...files, machine: "m2", tooBig: { name: "big.bin" } }));
    expect(plan.ready).toBe(false);
    expect(plan.startOff).toBe("big.bin is over 4 MB, the most sent to another machine");
  });

  it("is ready on this machine", () => {
    const plan = composerPlan(input({ ...files }));
    expect(plan.ready).toBe(true);
    expect(plan.startOff).toBeUndefined();
  });

  it("is ready on a named machine", () => {
    const plan = composerPlan(input({ ...files, machine: "m2" }));
    expect(plan.ready).toBe(true);
  });

  it("does not need a machine without files", () => {
    expect(composerPlan(input({ machine: "choose" })).ready).toBe(true);
  });
});

describe("machineOf", () => {
  it("drops Vims when it is not offered", () => {
    expect(machineOf("vims", false)).toBeUndefined();
  });

  it("keeps Vims when it is offered", () => {
    expect(machineOf("vims", true)).toBe("vims");
  });

  it("keeps any other machine and none", () => {
    expect(machineOf("m2", false)).toBe("m2");
    expect(machineOf("choose", false)).toBe("choose");
    expect(machineOf(undefined, true)).toBeUndefined();
  });
});

describe("scheduleOf", () => {
  const typed = { project, base: " main ", name: "fix the login redirect", model: " opus ", prompt: "fix the login redirect", when: whenOf("day", "09:00", "mon"), zone: "UTC" };

  it("builds the schedule to send, with the base and model trimmed", () => {
    expect(scheduleOf(typed)).toEqual({ ...schedule, base: "main" });
  });

  it("keeps the day of a weekly schedule", () => {
    expect(scheduleOf({ ...typed, when: whenOf("week", "18:30", "fri") })?.when).toEqual({ every: "week", day: "fri", hour: 18, minute: 30 });
  });

  it("builds nothing while anything it needs is missing", () => {
    expect(scheduleOf({ ...typed, project: undefined })).toBeUndefined();
    expect(scheduleOf({ ...typed, prompt: undefined })).toBeUndefined();
    expect(scheduleOf({ ...typed, name: "" })).toBeUndefined();
    expect(scheduleOf({ ...typed, model: "  " })).toBeUndefined();
    expect(scheduleOf({ ...typed, when: undefined })).toBeUndefined();
  });

  it("builds nothing from a blank or impossible time, so the plan asks for the time", () => {
    for (const time of ["", "24:00", "9"]) {
      const sending = scheduleOf({ ...typed, when: whenOf("day", time, "mon") });
      expect(sending).toBeUndefined();
      expect(composerPlan(input({ repeating: true, sending })).startOff).toBe("Set the time it runs at");
    }
  });

  it("makes the plan ready once the time is set", () => {
    expect(composerPlan(input({ repeating: true, sending: scheduleOf(typed) })).ready).toBe(true);
  });
});

describe("composerPlan with a skill command", () => {
  const skill = (name: string) => ({ name, description: "" });
  const all = [skill("bold-ux-loop"), skill("weekly-deps")];
  const lacking = { name: "foundry-w3", hub: [skill("weekly-deps")] };
  const holding = { name: "mac", hub: all };
  const loop = "/bold-ux-loop --rounds 25";

  it("words the line the way the spec quotes it", () => {
    expect(noSkill("foundry-w3", "bold-ux-loop")).toBe("foundry-w3 has no bold-ux-loop skill. Pick a machine that has it, or let Foundry choose.");
  });

  it("keeps Start off, and says why, when the machine picked lacks the skill the prompt names", () => {
    for (const machine of ["w3", undefined, "vims"]) {
      const plan = composerPlan(input({ task: loop, machine, skills: { all, there: lacking } }));
      expect(plan.ready).toBe(false);
      expect(plan.noSkill).toBe(noSkill("foundry-w3", "bold-ux-loop"));
      expect(plan.startOff).toBe(noSkill("foundry-w3", "bold-ux-loop"));
    }
  });

  it("reads the prompt as it is sent, with the space around it trimmed", () => {
    const plan = composerPlan(input({ task: "  /bold-ux-loop  ", machine: "w3", skills: { all, there: lacking } }));
    expect(plan.ready).toBe(false);
    expect(plan.noSkill).toBe(noSkill("foundry-w3", "bold-ux-loop"));
  });

  it("starts when the machine picked holds the skill", () => {
    const plan = composerPlan(input({ task: loop, machine: "mac", skills: { all, there: holding } }));
    expect(plan.ready).toBe(true);
    expect(plan.noSkill).toBeUndefined();
    expect(plan.startOff).toBeUndefined();
  });

  it("disables nothing when Foundry chooses", () => {
    const plan = composerPlan(input({ task: loop, machine: "choose", skills: { all, there: undefined } }));
    expect(plan.ready).toBe(true);
    expect(plan.noSkill).toBeUndefined();
  });

  it("disables nothing for a repeating schedule, which runs on any machine with room", () => {
    const sending = { ...schedule, prompt: loop };
    const plan = composerPlan(input({ task: loop, repeating: true, sending, skills: { all, there: lacking } }));
    expect(plan.ready).toBe(true);
    expect(plan.noSkill).toBeUndefined();
  });

  it("checks each split task's prompt, and keeps Start off when any names a skill the machine lacks", () => {
    const list = "- fix the login page\n- /bold-ux-loop --rounds 5\n- /bold-ux-loop --rounds 9";
    const off = composerPlan(input({ task: list, split: true, machine: "w3", skills: { all, there: lacking } }));
    expect(off.plan?.map((p) => p.prompt)).toEqual(["fix the login page", "/bold-ux-loop --rounds 5", "/bold-ux-loop --rounds 9"]);
    expect(off.ready).toBe(false);
    expect(off.noSkill).toBe(noSkill("foundry-w3", "bold-ux-loop"));
    expect(off.startOff).toBe(noSkill("foundry-w3", "bold-ux-loop"));

    const on = composerPlan(input({ task: list, split: true, machine: "mac", skills: { all, there: holding } }));
    expect(on.ready).toBe(true);
    expect(on.noSkill).toBeUndefined();

    const chosen = composerPlan(input({ task: list, split: true, machine: "choose", skills: { all, there: undefined } }));
    expect(chosen.ready).toBe(true);
    expect(chosen.noSkill).toBeUndefined();
  });

  it("never checks a command no hub holds, on any machine", () => {
    for (const [machine, there] of [["w3", lacking], [undefined, lacking], ["vims", lacking], ["choose", undefined]] as const) {
      for (const task of ["/code-review", "/loop 5m", "/Users/x", "Fix the login page."]) {
        const plan = composerPlan(input({ task, machine, skills: { all, there } }));
        expect(plan.ready, `${task} on ${machine}`).toBe(true);
        expect(plan.noSkill).toBeUndefined();
      }
    }
  });
});

describe("unattended work", () => {
  const typed = { project, base: "", name: "fix the login redirect", model: "opus", prompt: "fix the login redirect", when: whenOf("day", "09:00", "mon"), zone: "UTC" };

  it("sends no limit fields with the defaults, and only what differs from them", () => {
    expect(scheduleOf({ ...typed, limit: { minutes: 120, then: "stop" } })).toEqual(schedule);
    expect(scheduleOf({ ...typed, limit: { minutes: 45, then: "notify" } })).toEqual({ ...schedule, limit_minutes: 45, on_limit: "notify" });
    expect(scheduleOf({ ...typed, limit: { minutes: 45, then: "stop" } })).toEqual({ ...schedule, limit_minutes: 45 });
    expect(scheduleOf({ ...typed, limit: { minutes: 120, then: "notify" } })).toEqual({ ...schedule, on_limit: "notify" });
  });

  it("takes 1 and 1440 minutes, and builds nothing outside them", () => {
    expect(scheduleOf({ ...typed, limit: { minutes: 1, then: "stop" } })?.limit_minutes).toBe(1);
    expect(scheduleOf({ ...typed, limit: { minutes: 1440, then: "stop" } })?.limit_minutes).toBe(1440);
    for (const minutes of [0, 1441, undefined]) expect(scheduleOf({ ...typed, limit: { minutes, then: "stop" } }), String(minutes)).toBeUndefined();
  });

  it("keeps Schedule off for a limit out of range, and says that and not the time is why", () => {
    const plan = composerPlan(input({ repeating: true, sending: undefined, limitOff: "Stop after is 1 to 1440 minutes." }));
    expect(plan.ready).toBe(false);
    expect(plan.startOff).toBe("Stop after is 1 to 1440 minutes.");
  });
});
