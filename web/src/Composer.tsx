import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { AttachButton, addFiles, FileChips } from "./Attachments";
import { cannotFetch, listMachines, type Project, type When } from "./api";
import { safeBranch, sameBranch } from "./branch";
import {
  clearComposerDraft,
  forgetSentDraft,
  useComposerDraft,
  type Draft,
} from "./composerDraft";
import { promptOf, sendKey, SparkIcon } from "./FirstPrompt";
import type { WorkspaceView } from "./fleet";
import { jumpKey, SearchIcon } from "./JumpPalette";
import { inlineField, primaryButton } from "./Modal";
import { makeWorkspace, SessionNotStarted, type CreateInput } from "./launch";
import { Projects } from "./Projects";
import {
  BranchIcon,
  leftOver,
  PlannedList,
  SplitButton,
  useStartEach,
  type Planned,
} from "./SplitTasks";
import { ITEM, listOf } from "./tasks";
import { ProjectFace } from "./ProjectFace";
import {
  browserZone,
  createSchedule,
  days,
  scheduleStem,
  slotText,
  whenOf,
  type Day,
  type NewSchedule,
} from "./scheduleApi";

/**
 * Makes a workspace, then starts a session in it (`makeWorkspace`), saying which `step` it is on
 * and the `name` it is sent or was made under: the first of the input's names the daemon does not
 * refuse as taken. `made` is true once the workspace exists, even when its session then failed to
 * start, since a second try would only find its name taken.
 */
export function useCreateWorkspace() {
  const [step, setStep] = useState<"branch" | "session">("branch");
  /** The name the create of `input` is on now. A create that waits offline has not set it yet. */
  const [trying, setTrying] = useState<{
    input: CreateInput;
    name: string;
  } | null>(null);
  const client = useQueryClient();
  const create = useMutation({
    mutationFn: (input: CreateInput) => {
      setStep("branch");
      return makeWorkspace(input, client, {
        onName: (name) => setTrying({ input, name }),
        onSession: () => setStep("session"),
      });
    },
  });
  const made = create.isSuccess || create.error instanceof SessionNotStarted;
  const name =
    create.variables &&
    (trying?.input === create.variables ? trying.name : create.variables.name);
  return { create, step, made, name };
}

/** A create in hand: the mutation, its step and whether the workspace exists yet. */
export type Launch = ReturnType<typeof useCreateWorkspace>;

/** Why Start is off with files attached and no task, and with files attached and the machine left to Foundry. */
const filesNeedTask = "Say what Claude should do with the files";
const filesNeedMachine = "Pick a machine to send files with the task";

/** A name made from a task takes this many words at most, and this many characters. */
const NAME_WORDS = 5;
const NAME_AT_MOST = 40;

/** A GitHub pull request or issue link, with whatever path, query, fragment or full stop follows it. */
const githubLink =
  /^https?:\/\/(?:www\.)?github\.com\/[^/]+\/[^/]+\/(pull|issues)\/(\d+)(?:[/?#]\S*)?$/;
/** `pr#12` or `issue#12`, and the `#12` of `pr #12`. */
const reference = /^(pr|issue)#(\d+)$/;
const number = /^#(\d+)$/;

/** `word` without the brackets around it or the punctuation that closes a sentence after it. */
const bare = (word: string) =>
  word.replace(/^[(<[]+/, "").replace(/[)>\].!?,;:…]+$/u, "");

/**
 * The words of a task's first line a name is made of: a GitHub pull request or issue link is
 * `pr <n>` or `issue <n>`, so are `PR#<n>` and `issue #<n>`, any other link is dropped, and a first
 * word that is a slash command loses its slash.
 */
function nameWords(line: string): string[] {
  const words = line.trim().toLowerCase().split(/\s+/);
  if (words[0]?.startsWith("/")) words[0] = words[0].slice(1);
  const kept: string[] = [];
  for (let i = 0; i < words.length; i++) {
    const word = bare(words[i]);
    const link = githubLink.exec(word);
    const ref = reference.exec(word);
    const next = number.exec(bare(words[i + 1] ?? ""));
    if (link) kept.push(link[1] === "pull" ? "pr" : "issue", link[2]);
    else if (ref) kept.push(ref[1], ref[2]);
    else if ((word === "pr" || word === "issue") && next) {
      kept.push(word, next[1]);
      i++;
    } else if (!/^https?:\/\//.test(word) && words[i]) kept.push(words[i]);
  }
  return kept;
}

/**
 * The workspace name a task gives: the first words of its first line (`nameWords`), in lower
 * case, cut at a word to 40 characters, without the punctuation that closes a sentence. Empty for
 * a blank task.
 */
export function taskName(task: string): string {
  const line = task.split("\n").find((l) => l.trim() !== "") ?? "";
  let name = "";
  for (const word of nameWords(line.trim().replace(ITEM, "")).slice(
    0,
    NAME_WORDS,
  )) {
    const next = name ? `${name} ${word}` : word;
    if (next.length > NAME_AT_MOST) break;
    name = next;
  }
  return name.replace(/[.!?,;:…]+$/u, "");
}

/** The workspace of `project` already on the branch `name` makes, if there is one. */
function holder(
  name: string,
  project: Project | undefined,
  workspaces: WorkspaceView[],
) {
  const branch = safeBranch(name);
  return project
    ? workspaces.find(
        (w) => w.project === project.name && sameBranch(w.branch, branch),
      )
    : undefined;
}

/** How many names a create made from a task tries before it gives up. */
const NAME_TRIES = 20;

/**
 * The names to try for `name`, in turn: `name`, then `name 2`, `name 3`…, 20 at most, skipping
 * those the project already has a workspace on the branch of and those whose branch an earlier
 * one has (a long name's branch is cut before its number). Empty for an empty name.
 */
function freeNames(
  name: string,
  project: Project | undefined,
  workspaces: WorkspaceView[],
): string[] {
  if (!name) return [];
  const names: string[] = [];
  const branches: string[] = [];
  for (
    let n = 1;
    n <= NAME_TRIES + workspaces.length && names.length < NAME_TRIES;
    n++
  ) {
    const next = n === 1 ? name : `${name} ${n}`;
    const branch = safeBranch(next);
    if (branches.some((b) => sameBranch(b, branch))) continue;
    branches.push(branch);
    if (!holder(next, project, workspaces)) names.push(next);
  }
  return names;
}

/**
 * The workspace each item of a split task makes, named from its item and numbered past the
 * project's workspaces and the items before it, with the names to try in turn when the daemon
 * refuses one as taken, as a single task's suggested name has.
 */
function planOf(
  items: string[],
  project: Project | undefined,
  workspaces: WorkspaceView[],
): Planned[] {
  const plan: Planned[] = [];
  for (const prompt of items) {
    const before = plan.map((p) => safeBranch(p.name));
    const [name = "", ...then] = freeNames(
      taskName(prompt),
      project,
      workspaces,
    ).filter((next) => !before.some((b) => sameBranch(b, safeBranch(next))));
    plan.push({ name, then, prompt });
  }
  return plan;
}

/**
 * The box a task is given to Claude in: the task names the workspace and its branch as it is
 * typed (numbered when that branch is taken in the project's repo), the project, base and model
 * sit under it, and Start (or Cmd+Enter) makes the workspace and starts Claude Code on the task,
 * handing the session to `onCreated` so the layout lands in it. The workspace is made on this
 * machine, or on another listed one when the fleet has one and it is picked, or on the one
 * Foundry picks when it is let choose; an offline machine is shown but cannot be picked. When
 * the machine list cannot be read, only this machine is offered.
 *
 * On the first-run page and in the New task dialog (`page`) it is open and big. At the top of
 * the board (`bar`) it is one line beside a way to jump until it is used, so starting the next
 * task is a click away from everything already running. It is the one way a workspace is made.
 *
 * A task written as a list offers to split: each item then makes its own workspace and session
 * with the same project, base, model and machine, one after another, and none is landed in.
 *
 * What is written (task, name, base, model, project and machine) is a draft kept outside the box
 * (`useComposerDraft`, by `id`), so it survives the box leaving the screen (a trip to Settings)
 * and the box comes back as it was left. A task starting clears the whole draft (task, name,
 * project, base, model and machine) when the box goes away: a session started, the page's
 * `onDone` took it away, or the box left while a start was in flight or after its workspace was
 * made. A box that stays and resets in place clears only its task and name,
 * keeping its project, base, model and machine. A box in a dialog passes `keep={false}`: each
 * opening starts from what it is given. The Projects chip and "Add a project" open the Projects
 * dialog, and a project added there is the one chosen.
 *
 * An `attachable` box (the New task dialog's) takes images and other files with the task: picked
 * with the paperclip, pasted into the task box or dropped on the page. Each shows as a chip under
 * the box, and Start sends them to the workspace before its session starts, which is given the
 * task and the files' paths. Files are not part of the draft, so a box that is reopened starts with
 * none; `initialFiles` gives it some. With files the task must say what to do with them, the machine
 * must be picked (not left to Foundry), and the split is hidden. A repeat takes no files.
 *
 * A `schedulable` box (the New task dialog's) has a Repeat control. With a repeat chosen the task
 * is not started but scheduled: a time (and a day, for Every week) is asked for, it runs on any
 * machine with room, it is one task (no split), and its name is a stem each run adds its date to,
 * so it is sent as the task names it, with no check against the open workspaces. Schedule sends it
 * to `POST /api/schedules` in the browser's zone, and the box stays to say its next run, with the
 * `doneLabel` button, or the daemon's refusal. A change to anything it was sent with makes Schedule
 * send a new one.
 */
export function Composer({
  mode,
  id,
  projects,
  workspaces,
  launch,
  onCreated,
  onJump,
  doneLabel,
  onDone,
  keep = true,
  initialTask = "",
  initialMachine = "",
  schedulable = false,
  attachable = false,
  initialFiles,
}: {
  mode: "page" | "bar";
  /** The task box's id, so a heading elsewhere can label it. */
  id: string;
  projects: Project[];
  /** The workspaces open now, so a name a project already has is never sent. */
  workspaces: WorkspaceView[];
  launch: Launch;
  /** Called with the new session, and the daemon's words when the workspace's setup did not start. */
  onCreated: (session: string, warning: string | null) => void;
  /** Opens the jump palette, from the bar. */
  onJump?: () => void;
  /** The button shown once a workspace was made but went wrong: its session or its setup did not start. */
  doneLabel: string;
  /** What that button does; by default it clears the box for the next task. */
  onDone?: () => void;
  /** Whether the draft is kept while the box is gone; false starts each mount from what it is given. */
  keep?: boolean;
  /** The task the box opens with. */
  initialTask?: string;
  /** The machine the box opens set to: empty for this machine, `"choose"`, or another machine's id. */
  initialMachine?: string;
  /** Whether the task can repeat on a schedule instead of starting now. */
  schedulable?: boolean;
  /** Whether files can be attached to the task: a paperclip, paste into the task box, and drop on the page. */
  attachable?: boolean;
  /** The files the box opens with, as a share sheet hands them over; used only when `attachable`. */
  initialFiles?: File[];
}) {
  const [draft, change] = useComposerDraft(
    id,
    { task: initialTask, machine: initialMachine },
    keep,
  );
  const { task, name, base, model, projectId, machine } = draft;
  const setTask = (value: string) => change({ task: value });
  /**
   * Whether the bar is in use: focus came into the box and has not gone out of it by a press
   * outside the box, a blur that no press inside the box began, or Escape.
   */
  const [focused, setFocused] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  /**
   * Whether a press inside the box is under way. iOS Safari does not focus a tapped label, radio or
   * button, so a tap on a project chip or on Projects blurs the task box to nothing; the bar must
   * stay open for that tap's click to land.
   */
  const pressing = useRef(false);
  /** Whether the Projects dialog is open. */
  const [managing, setManaging] = useState(false);
  /** Whether a task written as a list makes a workspace per item. */
  const [split, setSplit] = useState(false);
  const each = useStartEach();
  /** How the task repeats, when it is scheduled: empty to start it now. */
  const [repeat, setRepeat] = useState<"" | When["every"]>("");
  /** The time a repeat runs at, as `HH:MM`, and the day of a weekly one. */
  const [time, setTime] = useState("09:00");
  const [day, setDay] = useState<Day>("mon");
  const schedule = useMutation({ mutationFn: createSchedule });
  const repeating = schedulable && repeat !== "";
  /** The files attached, and why the last add refused some. Never part of the draft. */
  const [files, setFiles] = useState<File[]>(() =>
    attachable && initialFiles ? addFiles([], initialFiles).files : [],
  );
  const [refusals, setRefusals] = useState<string[]>([]);
  const attaching = files.length > 0;
  const project = projects.find((p) => p.id === projectId) ?? projects[0];
  const prompt = promptOf(task);
  // A schedule's name is a stem each run adds its date and time to: it is not checked against the open workspaces, nor numbered.
  // It is cut to the bytes the daemon allows a schedule's name.
  const suggestions = repeating
    ? [scheduleStem(taskName(task))].filter(Boolean)
    : freeNames(taskName(task), project, workspaces);
  const suggested = suggestions[0] ?? "";
  const chosen = name.trim() || suggested;
  // A suggested name is taken only when no number frees it: its branch is cut before the number.
  const unfree = !suggested && taskName(task) ? taskName(task) : "";
  const taken = repeating
    ? undefined
    : name.trim()
      ? holder(name.trim(), project, workspaces)
      : unfree
        ? holder(unfree, project, workspaces)
        : undefined;
  const { create, step, made } = launch;
  const warning = create.data?.warning ?? null;
  const models = [
    ...new Set([
      "opus",
      "sonnet",
      ...workspaces.flatMap((w) => w.sessions.map((s) => s.model)),
    ]),
  ];
  // Once sent, the name is the one sent: the new workspace arriving must not renumber it.
  // A suggested name the daemon refused as taken is shown numbered as it was made.
  const shown =
    (create.isPending || made) && launch.name ? launch.name : chosen;
  // A schedule's runs each add their date and time to its name.
  const branch = repeating
    ? `${safeBranch(shown)}-YYMMDD-HHMM`
    : safeBranch(shown);
  const items = listOf(task);
  // While a split start runs, the plan is the one sent, so workspaces arriving do not renumber it.
  const sent = each.run.isPending ? each.run.variables : undefined;
  const plan = sent
    ? sent.map((input) => ({
        name: input.name,
        then: input.then,
        prompt: input.prompt ?? "",
      }))
    : split && items && !attaching
      ? planOf(items, project, workspaces)
      : undefined;
  const busy = create.isPending || each.run.isPending || schedule.isPending;
  /** Adds files to those attached, unless the box takes none now. */
  const attach = (added: File[]) => {
    if (!attachable || repeating || busy || made || added.length === 0) return;
    const next = addFiles(files, added);
    setRefusals(next.refused);
    setFiles(next.files);
    if (next.files.length > 0) setSplit(false);
  };
  /** When a schedule runs, from the Repeat, time and day chosen; undefined with no repeat or no time. */
  const when = repeating ? whenOf(repeat, time, day) : undefined;
  /** The schedule Schedule would send now; undefined while something it needs is missing. */
  const sending: NewSchedule | undefined =
    project && prompt && chosen && model.trim() && when
      ? {
          project: project.id,
          base: base.trim(),
          name: chosen,
          model: model.trim(),
          prompt,
          when,
          zone: browserZone(),
        }
      : undefined;
  // What was scheduled stays scheduled, with Schedule off and the line saying so, until anything it was sent with is changed.
  const scheduled =
    repeating &&
    schedule.isSuccess &&
    sending !== undefined &&
    JSON.stringify(schedule.variables) === JSON.stringify(sending);
  const ready = repeating
    ? sending !== undefined && !busy && !scheduled
    : plan
      ? Boolean(project && model.trim()) && plan.every((p) => p.name) && !busy
      : Boolean(project && chosen && model.trim()) &&
        !taken &&
        !busy &&
        !made &&
        (!attaching || (Boolean(prompt) && machine !== "choose"));
  // Why Start is off, on its tooltip, for the gaps the box does not already point at (a taken name has its amber line, and no project its own).
  const startOff =
    ready || busy || made || !project || scheduled
      ? undefined
      : repeating
        ? !prompt
          ? "Write the task to schedule"
          : !chosen
            ? "Name the workspace to schedule it"
            : !model.trim()
              ? "Name the model to run"
              : !when
                ? "Set the time it runs at"
                : undefined
        : attaching && !prompt
          ? filesNeedTask
          : attaching && machine === "choose"
            ? filesNeedMachine
            : !plan && !chosen
              ? "Write a task, or name the workspace, to start"
              : !model.trim()
                ? "Name the model to run"
                : undefined;
  /** Why files cannot be started yet, shown on screen as well as on Start's tooltip, since a touch screen has none. */
  const filesHint =
    startOff === filesNeedTask || startOff === filesNeedMachine
      ? startOff
      : undefined;
  const bar = mode === "bar";
  const open =
    !bar ||
    focused ||
    managing ||
    task !== "" ||
    name !== "" ||
    busy ||
    create.isError ||
    each.run.isSuccess ||
    schedule.isError ||
    schedule.isSuccess;
  const ended = each.run.data;
  const trouble =
    ended && (ended.missed.length > 0 || ended.warned.length > 0)
      ? ended
      : undefined;
  // Read only once the box is open: the board's closed bar shows no machine.
  const listed = useQuery({
    queryKey: ["machines"],
    queryFn: listMachines,
    retry: false,
    enabled: open,
  });
  // A box that goes away with a start in flight, or with a workspace made, forgets its draft if it
  // still holds exactly what was sent: a start's own callbacks do not run once the box is gone, and
  // the box that comes back must not send it again. A draft changed since (a new task typed) is kept.
  const sentDraft = useRef<Draft | null>(null);
  const spent = useRef(false);
  useEffect(() => {
    spent.current = busy || made;
  }, [busy, made]);
  useEffect(
    () => () => {
      if (spent.current && sentDraft.current)
        forgetSentDraft(id, sentDraft.current);
    },
    [id],
  );
  // While the bar is in use, a press inside the box marks the blur it brings as its own, and a press
  // outside closes it once focus is already gone from the box (a tapped chip took it to nothing).
  // With focus still in the box, a press that moves it out blurs the box, and one that leaves it
  // there (a scroll of the Board) keeps the bar open. A press never outlives the listeners that
  // track it: one cut short by focus leaving the box must not spare a later blur.
  useEffect(() => {
    if (!bar || !focused) return;
    const down = (event: PointerEvent) => {
      const inside = (node: EventTarget | null) =>
        node instanceof Node && Boolean(form.current?.contains(node));
      pressing.current = inside(event.target);
      if (!pressing.current && !inside(document.activeElement))
        setFocused(false);
    };
    const up = () => {
      pressing.current = false;
    };
    document.addEventListener("pointerdown", down, true);
    document.addEventListener("click", up);
    document.addEventListener("pointercancel", up);
    return () => {
      document.removeEventListener("pointerdown", down, true);
      document.removeEventListener("click", up);
      document.removeEventListener("pointercancel", up);
      pressing.current = false;
    };
  }, [bar, focused]);
  // Files dropped anywhere on the page are taken; the browser never opens one in place of the app.
  useEffect(() => {
    if (!attachable) return;
    const carrying = (event: DragEvent) =>
      Boolean(event.dataTransfer?.types.includes("Files"));
    const over = (event: DragEvent) => {
      if (!carrying(event)) return;
      event.preventDefault();
      if (event.dataTransfer)
        event.dataTransfer.dropEffect =
          repeating || busy || made ? "none" : "copy";
    };
    const drop = (event: DragEvent) => {
      if (!carrying(event)) return;
      event.preventDefault();
      attach(Array.from(event.dataTransfer?.files ?? []));
    };
    window.addEventListener("dragover", over);
    window.addEventListener("drop", drop);
    return () => {
      window.removeEventListener("dragover", over);
      window.removeEventListener("drop", drop);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `attach` is rebuilt from the same values listed here
  }, [attachable, files, repeating, busy, made]);
  const others = listed.data
    ? listed.data.machines.filter((m) => m.id !== listed.data.me)
    : [];

  const submit = () => {
    if (!ready || !project) return;
    if (repeating) {
      if (sending) schedule.mutate(sending);
      return;
    }
    sentDraft.current = draft;
    each.run.reset();
    if (plan) {
      const inputs = plan.map((p) => ({
        project: project.id,
        base: base.trim(),
        name: p.name,
        then: p.then,
        machine: machine || undefined,
        model: model.trim(),
        prompt: p.prompt,
      }));
      each.run.mutate(inputs, {
        // Each one shows up on the board as it starts, so nothing is landed in; what did not start stays in the box.
        onSuccess: ({ missed, warned }) =>
          missed.length > 0 || warned.length > 0
            ? change({ task: leftOver(missed) })
            : done(),
      });
      return;
    }
    create.mutate(
      {
        project: project.id,
        base: base.trim(),
        name: chosen,
        machine: machine || undefined,
        model: model.trim(),
        prompt,
        files: attaching ? files : undefined,
        then: name.trim() ? undefined : suggestions.slice(1),
      },
      {
        // A request that waits is shown in the waiting list; the box is done with it.
        onSuccess: ({ session, warning }) => {
          if (session) {
            clearComposerDraft(id);
            onCreated(session, warning);
          } else done();
        },
      },
    );
  };
  /**
   * A task is through. The page's `onDone` takes the box away, so the whole draft goes; without
   * it the box stays and resets in place, clearing the task and name and keeping its project,
   * base, model and machine.
   */
  const done = () => {
    if (onDone) {
      clearComposerDraft(id);
      onDone();
    } else {
      change({ task: "", name: "" });
      setFiles([]);
      setRefusals([]);
      create.reset();
      each.run.reset();
      schedule.reset();
      setSplit(false);
    }
  };

  return (
    <>
      <form
        ref={form}
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
        onFocus={() => setFocused(true)}
        onBlur={(event) => {
          if (event.currentTarget.contains(event.relatedTarget)) return;
          // A press inside the box took focus to nothing (iOS Safari): its click is still to land.
          if (event.relatedTarget === null && pressing.current) return;
          setFocused(false);
        }}
        className={bar ? "space-y-2" : "space-y-3"}
      >
        <div
          className={`rounded-2xl border bg-neutral-900 focus-within:border-neutral-400 ${
            bar
              ? "border-neutral-700/70 shadow-lg shadow-black/40 hover:border-neutral-500"
              : "border-neutral-700 shadow-2xl shadow-black/30"
          }`}
        >
          <div className="flex items-start">
            {bar && (
              <SparkIcon
                className={`mt-3.5 ml-4 size-5 shrink-0 ${task.trim() ? "text-emerald-400" : "text-neutral-500"}`}
              />
            )}
            <textarea
              id={id}
              name="task"
              aria-label={bar ? "New task" : undefined}
              autoFocus={!bar}
              rows={bar ? 1 : 3}
              value={task}
              onChange={(e) => setTask(e.target.value)}
              onPaste={(e) => {
                if (
                  !attachable ||
                  repeating ||
                  e.clipboardData.files.length === 0
                )
                  return;
                e.preventDefault();
                attach(Array.from(e.clipboardData.files));
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  submit();
                } else if (e.key === "Escape" && bar && task === "") {
                  pressing.current = false;
                  e.currentTarget.blur();
                }
              }}
              placeholder={
                bar
                  ? "Give Claude a new task…"
                  : "Fix the login redirect, add a dark mode, tidy the README…"
              }
              className={`block w-full min-w-0 flex-1 resize-none bg-transparent text-base leading-relaxed text-neutral-100 outline-none [field-sizing:content] placeholder:text-neutral-600 ${
                bar
                  ? `max-h-60 px-3 py-3 ${focused ? "placeholder:text-neutral-500" : "placeholder:text-neutral-400"}`
                  : "max-h-72 min-h-28 rounded-t-2xl px-5 pt-4 pb-2 sm:text-lg"
              }`}
            />
            {attachable && !repeating && (
              <AttachButton onFiles={attach} disabled={busy || made} />
            )}
            {bar && onJump && (
              <button
                type="button"
                onClick={onJump}
                aria-label="Jump to a session or shell"
                title="Jump to a session or shell"
                className="m-2 flex shrink-0 items-center gap-2 rounded-lg px-2.5 py-1.5 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100"
              >
                <SearchIcon className="size-4" />
                <kbd className="rounded border border-neutral-700 px-1.5 py-0.5 text-xs pointer-coarse:hidden">
                  {jumpKey}
                </kbd>
              </button>
            )}
          </div>
          {open && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2 border-t border-neutral-800 px-3 py-2.5 text-xs text-neutral-400">
              {projects.length > 0 && (
                <div
                  role="radiogroup"
                  aria-label="Project"
                  className="flex flex-wrap gap-1"
                >
                  {projects.map((p) => {
                    const on = p.id === project?.id;
                    return (
                      <label
                        key={p.id}
                        className={`flex cursor-pointer items-center gap-1.5 rounded-full border py-1 pr-2.5 pl-1 font-medium has-[:focus-visible]:ring-2 has-[:focus-visible]:ring-neutral-400 ${
                          on
                            ? "border-neutral-300 bg-neutral-100 text-neutral-900"
                            : "border-neutral-700 text-neutral-300 hover:border-neutral-500"
                        }`}
                      >
                        <input
                          type="radio"
                          name="project"
                          value={p.id}
                          checked={on}
                          onChange={() => change({ projectId: p.id })}
                          className="sr-only"
                        />
                        <ProjectFace project={p.name} />
                        {p.name}
                      </label>
                    );
                  })}
                </div>
              )}
              <button
                type="button"
                onClick={() => setManaging(true)}
                className="rounded-full border border-dashed border-neutral-700 px-2.5 py-1 text-neutral-400 hover:border-neutral-500 hover:text-neutral-200"
              >
                Projects
              </button>
              <label className="flex items-center gap-1.5">
                from
                <input
                  name="base"
                  aria-label="Base"
                  value={base}
                  placeholder="default branch"
                  onChange={(e) => change({ base: e.target.value })}
                  style={{ width: `${Math.max(base.length || 14, 4) + 2.5}ch` }}
                  className={inlineField}
                />
              </label>
              <label className="flex items-center gap-1.5">
                with
                <input
                  name="model"
                  aria-label="Model"
                  list={`${id}-models`}
                  value={model}
                  onChange={(e) => change({ model: e.target.value })}
                  style={{ width: `${Math.max(model.length, 4) + 4}ch` }}
                  className={`${inlineField} [&::-webkit-calendar-picker-indicator]:hidden`}
                />
                <datalist id={`${id}-models`}>
                  {models.map((m) => (
                    <option key={m} value={m} />
                  ))}
                </datalist>
              </label>
              {schedulable && (
                <label className="flex items-center gap-1.5">
                  <select
                    name="repeat"
                    aria-label="Repeat"
                    value={repeat}
                    disabled={busy}
                    onChange={(e) => {
                      const next = e.target.value as typeof repeat;
                      setRepeat(next);
                      schedule.reset();
                      // A repeated task is one task: the split is hidden, and cleared so it does not come back on its own.
                      if (next !== "") {
                        setSplit(false);
                        setFiles([]);
                        setRefusals([]);
                      }
                    }}
                    className={`${inlineField} font-sans`}
                  >
                    <option value="">Don't repeat</option>
                    <option value="day">Every day</option>
                    <option value="weekday">Weekdays</option>
                    <option value="week">Every week</option>
                  </select>
                </label>
              )}
              {repeating && repeat === "week" && (
                <label className="flex items-center gap-1.5">
                  on
                  <select
                    name="day"
                    aria-label="Day"
                    value={day}
                    disabled={busy}
                    onChange={(e) => setDay(e.target.value as typeof day)}
                    className={`${inlineField} font-sans`}
                  >
                    {days.map((d) => (
                      <option key={d.day} value={d.day}>
                        {d.label}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              {repeating && (
                <label className="flex items-center gap-1.5">
                  at
                  <input
                    type="time"
                    name="time"
                    aria-label="Time"
                    required
                    value={time}
                    disabled={busy}
                    onChange={(e) => setTime(e.target.value)}
                    className={inlineField}
                  />
                  {/* The zone the schedule is kept in: this browser's, which may not be where the person means. */}
                  <span>{browserZone()}</span>
                </label>
              )}
              {repeating ? (
                <span>Runs on any machine with room</span>
              ) : others.length === 0 ? (
                <span>on this machine</span>
              ) : (
                <label className="flex items-center gap-1.5">
                  on
                  <select
                    name="machine"
                    aria-label="Machine"
                    value={machine}
                    onChange={(e) => change({ machine: e.target.value })}
                    className={`${inlineField} font-sans`}
                  >
                    <option value="">this machine</option>
                    <option value="choose">let Foundry choose</option>
                    {others.map((m) => (
                      <option key={m.id} value={m.id} disabled={!m.online}>
                        {m.online ? m.name : `${m.name} (offline)`}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <span className="ml-auto flex items-center gap-2">
                <kbd className="rounded border border-neutral-700 px-1.5 py-0.5 text-[10px] text-neutral-500 pointer-coarse:hidden">
                  {sendKey}
                </kbd>
                <button
                  type="submit"
                  disabled={!ready}
                  title={startOff}
                  className={`${primaryButton} px-3 py-1`}
                >
                  {repeating
                    ? "Schedule"
                    : plan
                      ? `Start ${plan.length}`
                      : "Start"}
                </button>
              </span>
            </div>
          )}
        </div>
        {attaching && (
          <FileChips
            files={files}
            disabled={busy || made}
            onRemove={(gone) => setFiles(files.filter((f) => f !== gone))}
          />
        )}
        {refusals.map((refusal) => (
          <p key={refusal} role="alert" className="px-1 text-xs text-red-400">
            {refusal}
          </p>
        ))}
        {attaching && filesHint && (
          <p className="px-1 text-xs text-amber-300">{filesHint}</p>
        )}

        {open && plan && (
          <div className="space-y-2">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 px-1 text-xs text-neutral-500">
              <SplitButton
                count={plan.length}
                split
                disabled={busy}
                onToggle={() => setSplit(false)}
              />
              <span>A workspace for each item, with Claude at work on it.</span>
            </div>
            <PlannedList
              plan={plan}
              at={sent ? each.at : undefined}
              started={each.started}
            />
          </div>
        )}
        {open && !plan && (
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 px-1 text-xs text-neutral-500">
            <BranchIcon className="size-3.5 shrink-0" />
            <label htmlFor={`${id}-name`}>Workspace</label>
            <input
              id={`${id}-name`}
              aria-label="Workspace name"
              autoComplete="off"
              spellCheck={false}
              value={name}
              onChange={(e) => change({ name: e.target.value })}
              placeholder={
                (name.trim() ? suggested : shown) || "named from the task"
              }
              className={`${inlineField} w-48 max-w-full font-sans`}
            />
            {shown && (
              <>
                <span>on</span>
                <code
                  aria-label="Branch"
                  className={`min-w-0 truncate rounded px-1.5 py-0.5 font-mono ${taken ? "bg-amber-400/15 text-amber-300" : "bg-emerald-400/10 text-emerald-300"}`}
                >
                  {branch}
                </code>
              </>
            )}
            {items && !repeating && !attaching && (
              <SplitButton
                count={items.length}
                split={false}
                disabled={busy}
                onToggle={() => setSplit(true)}
              />
            )}
          </div>
        )}

        {taken && project && (
          <p className="px-1 text-xs text-amber-300">
            {project.name} already has a workspace on {taken.branch}. Pick
            another name.
          </p>
        )}
        {projects.length === 0 && (
          <p className="px-1 text-sm text-amber-300">
            No projects yet. A project is a repo and a name in the fleet's
            shared settings; once one is added, start its first task here.{" "}
            <button
              type="button"
              onClick={() => setManaging(true)}
              className="font-medium text-amber-200 underline decoration-amber-400/50 underline-offset-4 hover:text-amber-100"
            >
              Add a project
            </button>
          </p>
        )}
        <p
          aria-live="polite"
          className={`px-1 text-xs text-neutral-400 ${bar ? "empty:hidden" : "min-h-4"}`}
        >
          {create.isPending &&
            (step === "branch"
              ? `Making ${branch} from ${base.trim() || "the default branch"}…`
              : prompt
                ? `Starting ${model.trim()} on your task…`
                : `Starting ${model.trim()}…`)}
          {sent &&
            `Starting ${each.at + 1} of ${sent.length}: ${sent[each.at]?.name}…`}
        </p>
        {trouble && (
          <div
            role={trouble.missed.length > 0 ? "alert" : "status"}
            className={`flex flex-wrap items-start gap-2 px-1 text-sm ${trouble.missed.length > 0 ? "text-red-400" : "text-amber-300"}`}
          >
            <div className="min-w-0 flex-1 space-y-0.5">
              <p>
                Started {trouble.of - trouble.missed.length} of {trouble.of}.
              </p>
              {/* Items that failed for one reason share a line, so a reason they all hit reads once. */}
              {byWhy(trouble.missed).map(({ names, why }) => (
                <p key={why}>
                  {names.join(", ")}: {why}
                </p>
              ))}
              {project && trouble.missed.some((m) => m.unfetched) && (
                <Unfetched
                  project={project}
                  onProjects={() => setManaging(true)}
                />
              )}
              {trouble.warned.map((w) => (
                <p key={w} className="text-amber-300">
                  {w}
                </p>
              ))}
            </div>
            <button
              type="button"
              onClick={done}
              className="text-neutral-300 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100"
            >
              {doneLabel}
            </button>
          </div>
        )}
        {(create.isError || warning) && (
          <div
            role={create.isError ? "alert" : "status"}
            className={`flex flex-wrap items-center gap-2 px-1 text-sm ${create.isError ? "text-red-400" : "text-amber-300"}`}
          >
            <span className="min-w-0 flex-1">
              {create.isError ? create.error?.message : warning}
            </span>
            {/* A repo git cannot fetch is the project's address or access, which the task cannot fix: say so, with Projects beside it. */}
            {create.isError &&
              !made &&
              project &&
              cannotFetch(create.error) && (
                <div className="basis-full">
                  <Unfetched
                    project={project}
                    onProjects={() => setManaging(true)}
                  />
                </div>
              )}
            {made && (
              <button
                type="button"
                onClick={done}
                className="text-neutral-300 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100"
              >
                {doneLabel}
              </button>
            )}
          </div>
        )}
        {scheduled && schedule.data && (
          <div
            role="status"
            className="flex flex-wrap items-center gap-2 px-1 text-sm text-emerald-300"
          >
            <span className="min-w-0 flex-1">
              {schedule.data.next === null
                ? "Scheduled."
                : `Scheduled. Next run ${slotText(schedule.data.next, schedule.variables?.zone ?? browserZone())}.`}
            </span>
            <button
              type="button"
              onClick={done}
              className="text-neutral-300 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100"
            >
              {doneLabel}
            </button>
          </div>
        )}
        {repeating && schedule.isError && (
          <p role="alert" className="px-1 text-sm text-red-400">
            {schedule.error.message}
          </p>
        )}
      </form>
      <Projects
        open={managing}
        onOpenChange={setManaging}
        projects={projects}
        onAdded={(added) => change({ projectId: added })}
      />
    </>
  );
}

/** Items that failed, one entry per reason, in the order each reason first came. */
function byWhy(
  missed: { name: string; why: string }[],
): { names: string[]; why: string }[] {
  const groups: { names: string[]; why: string }[] = [];
  for (const m of missed) {
    const group = groups.find((g) => g.why === m.why);
    if (group) group.names.push(m.name);
    else groups.push({ names: [m.name], why: m.why });
  }
  return groups;
}

/** What a repo git cannot fetch means: the project's address or access, which no task can fix, with Projects one click away. */
function Unfetched({
  project,
  onProjects,
}: {
  project: Project;
  onProjects: () => void;
}) {
  return (
    <p className="text-neutral-300">
      Foundry could not fetch the repo of {project.name},{" "}
      <code className="font-mono text-neutral-200">{project.repo}</code>. Check
      the address and that this machine can reach it. A wrong address is fixed
      in{" "}
      <button
        type="button"
        onClick={onProjects}
        className="underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100"
      >
        Projects
      </button>
      , by removing the project and adding it again.
    </p>
  );
}
