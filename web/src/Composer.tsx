import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { AttachButton, addFiles, FileChips } from "./Attachments";
import { cannotFetch, listMachines, MAX_CARRIED_FILE, type MachineHeld, type Project, type SharedSettings, type When } from "./api";
import { safeBranch, sameBranch } from "./branch";
import { useComposerDraft, useComposerDrafts, type Draft } from "./composerDraft";
import { promptOf, sendKey, SparkIcon } from "./FirstPrompt";
import type { WorkspaceView } from "./fleet";
import { jumpKey, SearchIcon } from "./JumpPalette";
import { inlineField, primaryButton } from "./Modal";
import { makeWorkspace, SessionNotStarted, vimsOffered, whereOf, type CreateInput } from "./launch";
import { Projects } from "./Projects";
import { BranchIcon, leftOver, PlannedList, SplitButton, useStartEach, type Planned } from "./SplitTasks";
import { ITEM, listOf } from "./tasks";
import { ProjectFace } from "./ProjectFace";
import { browserZone, createSchedule, days, scheduleStem, slotText, whenOf, type Day, type NewSchedule } from "./scheduleApi";

export function useCreateWorkspace() {
  const [step, setStep] = useState<"branch" | "session">("branch");
  const [trying, setTrying] = useState<{ input: CreateInput; name: string } | null>(null);
  const client = useQueryClient();
  const create = useMutation({
    mutationFn: (input: CreateInput) => {
      setStep("branch");
      return makeWorkspace(input, client, { onName: (name) => setTrying({ input, name }), onSession: () => setStep("session") });
    },
  });
  const made = create.isSuccess || create.error instanceof SessionNotStarted;
  const name = create.variables && (trying?.input === create.variables ? trying.name : create.variables.name);
  return { create, step, made, name };
}

export type Launch = ReturnType<typeof useCreateWorkspace>;

const filesNeedTask = "Say what Claude should do with the files";
const filesNeedMachine = "Pick a machine to send files with the task";
const filesTooBig = (name: string) => `${name} is over ${MAX_CARRIED_FILE >> 20} MB, the most sent to another machine`;

const NAME_WORDS = 5;
const NAME_AT_MOST = 40;

const githubLink = /^https?:\/\/(?:www\.)?github\.com\/[^/]+\/[^/]+\/(pull|issues)\/(\d+)(?:[/?#]\S*)?$/;
const reference = /^(pr|issue)#(\d+)$/;
const number = /^#(\d+)$/;

const bare = (word: string) => word.replace(/^[(<[]+/, "").replace(/[)>\].!?,;:…]+$/u, "");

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

export function taskName(task: string): string {
  const line = task.split("\n").find((l) => l.trim() !== "") ?? "";
  let name = "";
  for (const word of nameWords(line.trim().replace(ITEM, "")).slice(0, NAME_WORDS)) {
    const next = name ? `${name} ${word}` : word;
    if (next.length > NAME_AT_MOST) break;
    name = next;
  }
  return name.replace(/[.!?,;:…]+$/u, "");
}

function holder(name: string, project: Project | undefined, workspaces: WorkspaceView[]) {
  const branch = safeBranch(name);
  return project ? workspaces.find((w) => w.project === project.name && w.branch !== null && sameBranch(w.branch, branch)) : undefined;
}

const NAME_TRIES = 20;

function freeNames(name: string, project: Project | undefined, workspaces: WorkspaceView[]): string[] {
  if (!name) return [];
  const names: string[] = [];
  const branches: string[] = [];
  for (let n = 1; n <= NAME_TRIES + workspaces.length && names.length < NAME_TRIES; n++) {
    const next = n === 1 ? name : `${name} ${n}`;
    const branch = safeBranch(next);
    if (branches.some((b) => sameBranch(b, branch))) continue;
    branches.push(branch);
    if (!holder(next, project, workspaces)) names.push(next);
  }
  return names;
}

function planOf(items: string[], project: Project | undefined, workspaces: WorkspaceView[]): Planned[] {
  const plan: Planned[] = [];
  for (const prompt of items) {
    const before = plan.map((p) => safeBranch(p.name));
    const [name = "", ...then] = freeNames(taskName(prompt), project, workspaces).filter((next) => !before.some((b) => sameBranch(b, safeBranch(next))));
    plan.push({ name, then, prompt });
  }
  return plan;
}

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
  initialMachine,
  schedulable = false,
  attachable = false,
  initialFiles,
  settings,
  held,
}: {
  mode: "page" | "bar";
  id: string;
  projects: Project[];
  workspaces: WorkspaceView[];
  launch: Launch;
  onCreated: (session: string, warning: string | null) => void;
  onJump?: () => void;
  doneLabel: string;
  onDone?: () => void;
  keep?: boolean;
  initialTask?: string;
  initialMachine?: string;
  schedulable?: boolean;
  attachable?: boolean;
  initialFiles?: File[];
  settings?: SharedSettings;
  held?: MachineHeld;
}) {
  const drafts = useComposerDrafts();
  const [draft, change] = useComposerDraft(id, { task: initialTask, machine: initialMachine }, keep);
  const { task, name, base, model, projectId, machine: drafted } = draft;
  const setTask = (value: string) => change({ task: value });
  const [focused, setFocused] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  const pressing = useRef(false);
  const [managing, setManaging] = useState(false);
  const [split, setSplit] = useState(false);
  const each = useStartEach();
  const [repeat, setRepeat] = useState<"" | When["every"]>("");
  const [time, setTime] = useState("09:00");
  const [day, setDay] = useState<Day>("mon");
  const schedule = useMutation({ mutationFn: createSchedule });
  const repeating = schedulable && repeat !== "";
  const [files, setFiles] = useState<File[]>(() => (attachable && initialFiles ? addFiles([], initialFiles).files : []));
  const [refusals, setRefusals] = useState<string[]>([]);
  const attaching = files.length > 0;
  const project = projects.find((p) => p.id === projectId) ?? projects[0];
  const vims = project !== undefined && vimsOffered(project, settings, held);
  const machine = drafted === "vims" && !vims ? undefined : drafted;
  const prompt = promptOf(task);
  const suggestions = repeating ? [scheduleStem(taskName(task))].filter(Boolean) : freeNames(taskName(task), project, workspaces);
  const suggested = suggestions[0] ?? "";
  const chosen = name.trim() || suggested;
  const unfree = !suggested && taskName(task) ? taskName(task) : "";
  const taken = repeating ? undefined : name.trim() ? holder(name.trim(), project, workspaces) : unfree ? holder(unfree, project, workspaces) : undefined;
  const { create, step, made } = launch;
  const warning = create.data?.warning ?? null;
  const models = [...new Set(["opus", "sonnet", ...workspaces.flatMap((w) => w.sessions.map((s) => s.model))])];
  const shown = (create.isPending || made) && launch.name ? launch.name : chosen;
  const branch = repeating ? `${safeBranch(shown)}-YYMMDD-HHMM` : safeBranch(shown);
  const items = listOf(task);
  const sent = each.run.isPending ? each.run.variables : undefined;
  const plan = sent ? sent.map((input) => ({ name: input.name, then: input.then, prompt: input.prompt ?? "" })) : split && items && !attaching ? planOf(items, project, workspaces) : undefined;
  const busy = create.isPending || each.run.isPending || schedule.isPending;
  const tooBig = attaching && machine !== undefined && machine !== "choose" && machine !== "vims" ? files.find((f) => f.size > MAX_CARRIED_FILE) : undefined;
  const takesFiles = attachable && !repeating && !busy && !made;
  const attach = (added: File[]) => {
    if (!takesFiles || added.length === 0) return;
    const next = addFiles(files, added);
    setRefusals(next.refused);
    setFiles(next.files);
    if (next.files.length > 0) setSplit(false);
  };
  const when = repeating ? whenOf(repeat, time, day) : undefined;
  const sending: NewSchedule | undefined =
    project && prompt && chosen && model.trim() && when ? { project: project.id, base: base.trim(), name: chosen, model: model.trim(), prompt, when, zone: browserZone() } : undefined;
  const scheduled = repeating && schedule.isSuccess && sending !== undefined && JSON.stringify(schedule.variables) === JSON.stringify(sending);
  const ready = repeating
    ? sending !== undefined && !busy && !scheduled
    : plan
      ? Boolean(project && model.trim()) && plan.every((p) => p.name) && !busy
      : Boolean(project && chosen && model.trim()) && !taken && !busy && !made && (!attaching || (Boolean(prompt) && machine !== "choose" && machine !== "vims" && !tooBig));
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
          : attaching && (machine === "choose" || machine === "vims")
            ? filesNeedMachine
            : tooBig
              ? filesTooBig(tooBig.name)
        : !plan && !chosen
          ? "Write a task, or name the workspace, to start"
          : !model.trim()
            ? "Name the model to run"
            : undefined;
  const filesHint = startOff === filesNeedTask || startOff === filesNeedMachine || (tooBig && startOff === filesTooBig(tooBig.name)) ? startOff : undefined;
  const bar = mode === "bar";
  const open = !bar || focused || managing || task !== "" || name !== "" || busy || create.isError || each.run.isSuccess || schedule.isError || schedule.isSuccess;
  const ended = each.run.data;
  const trouble = ended && (ended.missed.length > 0 || ended.warned.length > 0) ? ended : undefined;
  const listed = useQuery({ queryKey: ["machines"], queryFn: listMachines, retry: false, enabled: open });
  const sentDraft = useRef<Draft | null>(null);
  const spent = useRef(false);
  useEffect(() => {
    spent.current = busy || made;
  }, [busy, made]);
  useEffect(
    () => () => {
      if (spent.current && sentDraft.current) drafts.forgetSent(id, sentDraft.current);
    },
    [drafts, id],
  );
  useEffect(() => {
    if (!bar || !focused) return;
    const down = (event: PointerEvent) => {
      const inside = (node: EventTarget | null) => node instanceof Node && Boolean(form.current?.contains(node));
      pressing.current = inside(event.target);
      if (!pressing.current && !inside(document.activeElement)) setFocused(false);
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
  useEffect(() => {
    if (!attachable) return;
    const carrying = (event: DragEvent) => Boolean(event.dataTransfer?.types.includes("Files"));
    const over = (event: DragEvent) => {
      if (!carrying(event)) return;
      event.preventDefault();
      if (event.dataTransfer) event.dataTransfer.dropEffect = takesFiles ? "copy" : "none";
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
  }, [attachable, files, takesFiles]);
  const others = listed.data ? listed.data.machines.filter((m) => m.id !== listed.data.me) : [];

  const submit = () => {
    if (!ready || !project) return;
    if (repeating) {
      if (sending) schedule.mutate(sending);
      return;
    }
    sentDraft.current = draft;
    each.run.reset();
    if (plan) {
      const inputs = plan.map((p) => ({ project: project.id, base: base.trim(), name: p.name, then: p.then, where: whereOf(machine), model: model.trim(), prompt: p.prompt }));
      each.run.mutate(inputs, {
        onSuccess: ({ missed, warned }) => (missed.length > 0 || warned.length > 0 ? change({ task: leftOver(missed) }) : done()),
      });
      return;
    }
    create.mutate(
      {
        project: project.id,
        base: base.trim(),
        name: chosen,
        where: whereOf(machine),
        model: model.trim(),
        prompt,
        files: attaching ? files : undefined,
        then: name.trim() ? undefined : suggestions.slice(1),
      },
      {
        onSuccess: ({ session, warning }) => {
          if (session) {
            drafts.clear(id);
            onCreated(session, warning);
          } else if (!warning) done();
        },
      },
    );
  };
  const done = () => {
    if (onDone) {
      drafts.clear(id);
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
          if (event.relatedTarget === null && pressing.current) return;
          setFocused(false);
        }}
        className={bar ? "space-y-2" : "space-y-3"}
      >
        <div
          className={`rounded-2xl border bg-neutral-900 focus-within:border-neutral-400 ${
            bar ? "border-neutral-700/70 shadow-lg shadow-black/40 hover:border-neutral-500" : "border-neutral-700 shadow-2xl shadow-black/30"
          }`}
        >
          <div className="flex items-start">
            {bar && <SparkIcon className={`mt-3.5 ml-4 size-5 shrink-0 ${task.trim() ? "text-emerald-400" : "text-neutral-500"}`} />}
            <textarea
              id={id}
              name="task"
              aria-label={bar ? "New task" : undefined}
              autoFocus={!bar}
              rows={bar ? 1 : 3}
              value={task}
              onChange={(e) => setTask(e.target.value)}
              onPaste={(e) => {
                if (!takesFiles || e.clipboardData.files.length === 0) return;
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
              placeholder={bar ? "Give Claude a new task…" : "Fix the login redirect, add a dark mode, tidy the README…"}
              className={`block w-full min-w-0 flex-1 resize-none bg-transparent text-base leading-relaxed text-neutral-100 outline-none [field-sizing:content] placeholder:text-neutral-600 ${
                bar ? `max-h-60 px-3 py-3 ${focused ? "placeholder:text-neutral-500" : "placeholder:text-neutral-400"}` : "max-h-72 min-h-28 rounded-t-2xl px-5 pt-4 pb-2 sm:text-lg"
              }`}
            />
            {attachable && !repeating && <AttachButton onFiles={attach} disabled={busy || made} />}
            {bar && onJump && (
              <button
                type="button"
                onClick={onJump}
                aria-label="Jump to a session or shell"
                title="Jump to a session or shell"
                className="m-2 flex shrink-0 items-center gap-2 rounded-lg px-2.5 py-1.5 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100"
              >
                <SearchIcon className="size-4" />
                <kbd className="rounded border border-neutral-700 px-1.5 py-0.5 text-xs pointer-coarse:hidden">{jumpKey}</kbd>
              </button>
            )}
          </div>
          {open && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2 border-t border-neutral-800 px-3 py-2.5 text-xs text-neutral-400">
              {projects.length > 0 && (
                <div role="radiogroup" aria-label="Project" className="flex flex-wrap gap-1">
                  {projects.map((p) => {
                    const on = p.id === project?.id;
                    return (
                      <label
                        key={p.id}
                        className={`flex cursor-pointer items-center gap-1.5 rounded-full border py-1 pr-2.5 pl-1 font-medium has-[:focus-visible]:ring-2 has-[:focus-visible]:ring-neutral-400 ${
                          on ? "border-neutral-300 bg-neutral-100 text-neutral-900" : "border-neutral-700 text-neutral-300 hover:border-neutral-500"
                        }`}
                      >
                        <input type="radio" name="project" value={p.id} checked={on} onChange={() => change({ projectId: p.id })} className="sr-only" />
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
                <input name="base" aria-label="Base" value={base} placeholder="default branch" onChange={(e) => change({ base: e.target.value })} style={{ width: `${Math.max(base.length || 14, 4) + 2.5}ch` }} className={inlineField} />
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
                  <select name="day" aria-label="Day" value={day} disabled={busy} onChange={(e) => setDay(e.target.value as typeof day)} className={`${inlineField} font-sans`}>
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
                  <input type="time" name="time" aria-label="Time" required value={time} disabled={busy} onChange={(e) => setTime(e.target.value)} className={inlineField} />
                  <span>{browserZone()}</span>
                </label>
              )}
              {repeating ? (
                <span>Runs on any machine with room</span>
              ) : others.length === 0 && !vims ? (
                <span>on this machine</span>
              ) : (
                <label className="flex items-center gap-1.5">
                  on
                  <select name="machine" aria-label="Machine" value={machine ?? ""} onChange={(e) => change({ machine: e.target.value || undefined })} className={`${inlineField} font-sans`}>
                    <option value="">this machine</option>
                    {others.length > 0 && <option value="choose">let Foundry choose</option>}
                    {others.map((m) => (
                      <option key={m.id} value={m.id} disabled={!m.online}>
                        {m.online ? m.name : `${m.name} (offline)`}
                      </option>
                    ))}
                    {vims && <option value="vims">Vims</option>}
                  </select>
                </label>
              )}
              <span className="ml-auto flex items-center gap-2">
                <kbd className="rounded border border-neutral-700 px-1.5 py-0.5 text-[10px] text-neutral-500 pointer-coarse:hidden">{sendKey}</kbd>
                <button type="submit" disabled={!ready} title={startOff} className={`${primaryButton} px-3 py-1`}>
                  {repeating ? "Schedule" : plan ? `Start ${plan.length}` : "Start"}
                </button>
              </span>
            </div>
          )}
        </div>
        {attaching && <FileChips files={files} disabled={busy || made} onRemove={(gone) => setFiles(files.filter((f) => f !== gone))} />}
        {refusals.map((refusal) => (
          <p key={refusal} role="alert" className="px-1 text-xs text-red-400">
            {refusal}
          </p>
        ))}
        {attaching && filesHint && <p className="px-1 text-xs text-amber-300">{filesHint}</p>}

        {open && plan && (
          <div className="space-y-2">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 px-1 text-xs text-neutral-500">
              <SplitButton count={plan.length} split disabled={busy} onToggle={() => setSplit(false)} />
              <span>A workspace for each item, with Claude at work on it.</span>
            </div>
            <PlannedList plan={plan} at={sent ? each.at : undefined} started={each.started} />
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
              placeholder={(name.trim() ? suggested : shown) || "named from the task"}
              className={`${inlineField} w-48 max-w-full font-sans`}
            />
            {shown && (
              <>
                <span>on</span>
                <code aria-label="Branch" className={`min-w-0 truncate rounded px-1.5 py-0.5 font-mono ${taken ? "bg-amber-400/15 text-amber-300" : "bg-emerald-400/10 text-emerald-300"}`}>
                  {branch}
                </code>
              </>
            )}
            {items && !repeating && !attaching && <SplitButton count={items.length} split={false} disabled={busy} onToggle={() => setSplit(true)} />}
          </div>
        )}

        {taken && project && (
          <p className="px-1 text-xs text-amber-300">
            {project.name} already has a workspace on {taken.branch}. Pick another name.
          </p>
        )}
        {projects.length === 0 && (
          <p className="px-1 text-sm text-amber-300">
            No projects yet. A project is a repo and a name in the fleet's shared settings; once one is added, start its first task here.{" "}
            <button type="button" onClick={() => setManaging(true)} className="font-medium text-amber-200 underline decoration-amber-400/50 underline-offset-4 hover:text-amber-100">
              Add a project
            </button>
          </p>
        )}
        <p aria-live="polite" className={`px-1 text-xs text-neutral-400 ${bar ? "empty:hidden" : "min-h-4"}`}>
          {create.isPending && (step === "branch" ? `Making ${branch} from ${base.trim() || "the default branch"}…` : prompt ? `Starting ${model.trim()} on your task…` : `Starting ${model.trim()}…`)}
          {sent && `Starting ${each.at + 1} of ${sent.length}: ${sent[each.at]?.name}…`}
        </p>
        {trouble && (
          <div role={trouble.missed.length > 0 ? "alert" : "status"} className={`flex flex-wrap items-start gap-2 px-1 text-sm ${trouble.missed.length > 0 ? "text-red-400" : "text-amber-300"}`}>
            <div className="min-w-0 flex-1 space-y-0.5">
              <p>
                Started {trouble.of - trouble.missed.length} of {trouble.of}.
              </p>
              {byWhy(trouble.missed).map(({ names, why }) => (
                <p key={why}>
                  {names.join(", ")}: {why}
                </p>
              ))}
              {project && trouble.missed.some((m) => m.unfetched) && <Unfetched project={project} onProjects={() => setManaging(true)} />}
              {trouble.warned.map((w) => (
                <p key={w} className="text-amber-300">
                  {w}
                </p>
              ))}
            </div>
            <button type="button" onClick={done} className="text-neutral-300 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100">
              {doneLabel}
            </button>
          </div>
        )}
        {(create.isError || warning) && (
          <div role={create.isError ? "alert" : "status"} className={`flex flex-wrap items-center gap-2 px-1 text-sm ${create.isError ? "text-red-400" : "text-amber-300"}`}>
            <span className="min-w-0 flex-1">{create.isError ? create.error?.message : warning}</span>
            {create.isError && !made && project && cannotFetch(create.error) && (
              <div className="basis-full">
                <Unfetched project={project} onProjects={() => setManaging(true)} />
              </div>
            )}
            {made && (
              <button type="button" onClick={done} className="text-neutral-300 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100">
                {doneLabel}
              </button>
            )}
          </div>
        )}
        {scheduled && schedule.data && (
          <div role="status" className="flex flex-wrap items-center gap-2 px-1 text-sm text-emerald-300">
            <span className="min-w-0 flex-1">{schedule.data.next === null ? "Scheduled." : `Scheduled. Next run ${slotText(schedule.data.next, schedule.variables?.zone ?? browserZone())}.`}</span>
            <button type="button" onClick={done} className="text-neutral-300 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100">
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
      <Projects open={managing} onOpenChange={setManaging} projects={projects} onAdded={(added) => change({ projectId: added })} />
    </>
  );
}

function byWhy(missed: { name: string; why: string }[]): { names: string[]; why: string }[] {
  const groups: { names: string[]; why: string }[] = [];
  for (const m of missed) {
    const group = groups.find((g) => g.why === m.why);
    if (group) group.names.push(m.name);
    else groups.push({ names: [m.name], why: m.why });
  }
  return groups;
}

function Unfetched({ project, onProjects }: { project: Project; onProjects: () => void }) {
  return (
    <p className="text-neutral-300">
      Foundry could not fetch the repo of {project.name}, <code className="font-mono text-neutral-200">{project.repo}</code>. Check the address and that this machine can reach it. A wrong address is fixed in{" "}
      <button type="button" onClick={onProjects} className="underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100">
        Projects
      </button>
      , by removing the project and adding it again.
    </p>
  );
}
