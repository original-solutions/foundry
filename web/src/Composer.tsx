import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState, type KeyboardEvent as KeyEvent, type MutableRefObject } from "react";
import { AttachButton, addFiles, FileChips } from "./Attachments";
import { cannotFetch, listMachines, MAX_CARRIED_FILE, type FactoryStatus, type MachineHeld, type ManualWorkspace, type Project, type SharedSettings } from "./api";
import { useComposerDraft, useComposerDrafts, type Draft } from "./composerDraft";
import { composerPlan, filesNeedMachine, filesNeedTask, filesTooBig, machineOf } from "./composerPlan";
import { sendKey, SparkIcon } from "./FirstPrompt";
import { LucideSparkles } from "./flow/icons";
import type { WorkspaceView } from "./fleet";
import { jumpKey, SearchIcon } from "./JumpPalette";
import { inlineField, primaryButton } from "./Modal";
import { makeWorkspace, SessionNotStarted, vimsOffered, whereOf, type CreateInput } from "./launch";
import { Projects } from "./Projects";
import { BranchIcon, leftOver, PlannedList, SplitButton, useStartEach } from "./SplitTasks";
import { ProjectFace } from "./ProjectFace";
import { idleSchedule, ScheduleFields, type ScheduleHandle } from "./ScheduleFields";
import { skillCommand, skillMatches } from "./slashSkills";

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

export function showsLaunchpad(
  fleet: { workspaces: WorkspaceView[]; hostWorkspaces?: ManualWorkspace[]; factory?: Record<string, FactoryStatus> },
  launch: Launch,
  busy: (status: FactoryStatus) => boolean = (status) => status.runs.length > 0,
): boolean {
  const empty = fleet.workspaces.length === 0 && !(fleet.hostWorkspaces ?? []).some((w) => !w.removed) && !Object.values(fleet.factory ?? {}).some(busy);
  return empty || launch.create.isPending || (launch.made && launch.create.isError);
}

export type Launch = ReturnType<typeof useCreateWorkspace>;

export { taskName } from "./composerPlan";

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
  backRef,
  look,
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
  backRef?: MutableRefObject<() => boolean>;
  look?: "flow";
}) {
  const drafts = useComposerDrafts();
  const [draft, change] = useComposerDraft(id, { task: initialTask, machine: initialMachine }, keep);
  const { task, name, base, model, projectId, machine: drafted } = draft;
  const setTask = (value: string) => change({ task: value });
  const [focused, setFocused] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  const [pick, setPick] = useState({ task: "", at: 0, hidden: false });
  const matches = pick.task === task && pick.hidden ? [] : skillMatches(task, Object.values(settings?.skills ?? {}), settings?.stamps);
  const at = pick.task === task ? Math.min(pick.at, matches.length - 1) : 0;
  const optionId = (n: number) => `${id}-skill-${n}`;
  const active = matches.length > 0 ? optionId(at) : undefined;
  const complete = (name: string) => {
    setTask(skillCommand(name));
    box.current?.focus();
  };
  const dismiss = () => {
    if (matches.length === 0) return false;
    setPick({ task, at, hidden: true });
    return true;
  };
  useEffect(() => {
    if (backRef) backRef.current = dismiss;
  });
  const suggesting = (e: KeyEvent<HTMLTextAreaElement>): boolean => {
    if (matches.length === 0 || e.nativeEvent.isComposing) return false;
    const plain = !e.shiftKey && !e.altKey && !e.metaKey && !e.ctrlKey;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") setPick({ task, at: (at + (e.key === "ArrowDown" ? 1 : matches.length - 1)) % matches.length, hidden: false });
    else if ((e.key === "Tab" || e.key === "Enter") && plain) complete(matches[at]!.name);
    else if (e.key === "Escape") dismiss();
    else return false;
    e.preventDefault();
    return true;
  };
  useEffect(() => {
    if (active) document.getElementById(active)?.scrollIntoView?.({ block: "nearest" });
  }, [active]);
  const pressing = useRef(false);
  const [managing, setManaging] = useState(false);
  const [split, setSplit] = useState(false);
  const each = useStartEach();
  const [sched, setSched] = useState(idleSchedule);
  const scheduler = useRef<ScheduleHandle>(null);
  const repeating = schedulable && sched.repeating;
  const [files, setFiles] = useState<File[]>(() => (attachable && initialFiles ? addFiles([], initialFiles).files : []));
  const [refusals, setRefusals] = useState<string[]>([]);
  const attaching = files.length > 0;
  const project = projects.find((p) => p.id === projectId) ?? projects[0];
  const vims = project !== undefined && vimsOffered(project, settings, held);
  const machine = machineOf(drafted, vims);
  const { create, step, made } = launch;
  const warning = create.data?.warning ?? null;
  const models = [...new Set(["opus", "sonnet", ...workspaces.flatMap((w) => w.sessions.map((s) => s.model))])];
  const sent = each.run.isPending ? each.run.variables : undefined;
  const busy = create.isPending || each.run.isPending || sched.pending;
  const tooBig = attaching && machine !== undefined && machine !== "choose" && machine !== "vims" ? files.find((f) => f.size > MAX_CARRIED_FILE) : undefined;
  const takesFiles = attachable && !repeating && !busy && !made;
  const attach = (added: File[]) => {
    if (!takesFiles || added.length === 0) return;
    const next = addFiles(files, added);
    setRefusals(next.refused);
    setFiles(next.files);
    if (next.files.length > 0) setSplit(false);
  };
  const { prompt, suggestions, suggested, chosen, taken, shown, branch, items, plan, ready, startOff } = composerPlan({
    draft,
    machine,
    repeating,
    split,
    attaching,
    busy,
    made,
    scheduled: sched.scheduled,
    tooBig,
    sending: sched.sending,
    sent,
    project,
    workspaces,
    launch: { pending: create.isPending, name: launch.name },
  });
  const filesHint = startOff === filesNeedTask || startOff === filesNeedMachine || (tooBig && startOff === filesTooBig(tooBig.name)) ? startOff : undefined;
  const bar = mode === "bar";
  const flow = bar && look === "flow";
  const field = flow ? `${flowField} font-flow-mono` : inlineField;
  const open = !bar || focused || managing || task !== "" || name !== "" || busy || create.isError || each.run.isSuccess || sched.settled;
  const ended = each.run.data;
  const trouble = ended && (ended.missed.length > 0 || ended.warned.length > 0) ? ended : undefined;
  const listed = useQuery({ queryKey: ["machines"], queryFn: listMachines, retry: false, enabled: open });
  const outcome = useRef<HTMLDivElement>(null);
  const triedOther = create.isError && !made && create.variables?.project !== project?.id;
  const { reset } = create;
  useEffect(() => {
    if (triedOther) reset();
  }, [triedOther, reset]);
  const said = create.isError ? create.error?.message : warning;
  useEffect(() => {
    if (said) outcome.current?.scrollIntoView?.({ block: "nearest" });
  }, [said]);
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
      scheduler.current?.send();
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
      scheduler.current?.reset();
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
        className={flow ? "flex flex-col gap-2" : bar ? "space-y-2" : "space-y-3"}
      >
        <div
          className={
            flow
              ? "rounded-lg bg-(--flow-card) font-flow leading-[normal] outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-solid focus-within:outline-(--flow-muted) hover:outline-(--flow-muted)"
              : `rounded-2xl border bg-neutral-900 focus-within:border-neutral-400 ${
                  bar ? "border-neutral-700/70 shadow-lg shadow-black/40 hover:border-neutral-500" : "border-neutral-700 shadow-2xl shadow-black/30"
                }`
          }
        >
          <div className={flow ? "flex items-center gap-2.5 px-3.5" : "flex items-start"}>
            {flow && <LucideSparkles className={`size-3.5 shrink-0 ${task.trim() ? "text-(--flow-accent)" : "text-(--flow-dim)"}`} />}
            {bar && !flow && <SparkIcon className={`mt-3.5 ml-4 size-5 shrink-0 ${task.trim() ? "text-emerald-400" : "text-neutral-500"}`} />}
            <textarea
              ref={box}
              id={id}
              name="task"
              aria-autocomplete="list"
              aria-controls={matches.length > 0 ? `${id}-skills` : undefined}
              aria-activedescendant={active}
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
                if (suggesting(e)) return;
                if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  submit();
                } else if (e.key === "Escape" && bar && task === "") {
                  pressing.current = false;
                  e.currentTarget.blur();
                }
              }}
              placeholder={bar ? "Give Claude a new task…" : "Fix the login redirect, add a dark mode, tidy the README…"}
              className={
                flow
                  ? "block max-h-60 min-h-11 w-full min-w-0 flex-1 resize-none bg-transparent py-3.5 text-[13px] leading-4 text-(--flow-text) outline-none [field-sizing:content] placeholder:text-(--flow-dim)"
                  : `block w-full min-w-0 flex-1 resize-none bg-transparent text-base leading-relaxed text-neutral-100 outline-none [field-sizing:content] placeholder:text-neutral-600 ${
                      bar ? `max-h-60 px-3 py-3 ${focused ? "placeholder:text-neutral-500" : "placeholder:text-neutral-400"}` : "max-h-72 min-h-28 rounded-t-2xl px-5 pt-4 pb-2 sm:text-lg"
                    }`
              }
            />
            {flow && (
              <span aria-hidden className="shrink-0 font-[JetBrains_Mono,system-ui,sans-serif] text-[11px] text-(--flow-dim)">
                ↵ start
              </span>
            )}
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
          {matches.length > 0 && (
            <ul id={`${id}-skills`} role="listbox" aria-label="Skills" className={flow ? "max-h-64 overflow-y-auto border-t border-(--flow-border) py-1" : "max-h-64 overflow-y-auto border-t border-neutral-800 py-1"}>
              {matches.map((s, n) => (
                <li
                  key={s.id}
                  id={optionId(n)}
                  role="option"
                  aria-selected={n === at}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => complete(s.name)}
                  className={`flex cursor-pointer items-baseline gap-3 px-4 py-1.5 text-sm ${
                    flow ? (n === at ? "bg-(--flow-raised)" : "hover:bg-(--flow-raised)/60") : n === at ? "bg-neutral-800" : "hover:bg-neutral-800/60"
                  }`}
                >
                  <code className={flow ? "shrink-0 font-flow-mono text-(--flow-accent)" : "shrink-0 font-mono text-emerald-300"}>{skillCommand(s.name).trim()}</code>
                  <span className={flow ? "min-w-0 truncate text-(--flow-muted)" : "min-w-0 truncate text-neutral-400"}>{s.description.split("\n")[0]}</span>
                </li>
              ))}
            </ul>
          )}
          {open && (
            <div className={`flex flex-wrap items-center gap-x-3 gap-y-2 border-t ${flow ? "border-(--flow-border)" : "border-neutral-800"} px-3 py-2.5 text-xs ${flow ? "text-(--flow-muted)" : "text-neutral-400"}`}>
              {projects.length > 0 && (
                <div role="radiogroup" aria-label="Project" className="flex flex-wrap gap-1">
                  {projects.map((p) => {
                    const on = p.id === project?.id;
                    return (
                      <label
                        key={p.id}
                        className={`flex cursor-pointer items-center gap-1.5 rounded-full border py-1 pr-2.5 pl-1 font-medium has-[:focus-visible]:ring-2 ${
                          flow
                            ? `has-[:focus-visible]:ring-(--flow-muted) ${on ? "border-(--flow-accent-line) bg-(--flow-accent-wash) text-(--flow-accent)" : "border-(--flow-border) text-(--flow-text) hover:border-(--flow-muted)"}`
                            : `has-[:focus-visible]:ring-neutral-400 ${on ? "border-neutral-300 bg-neutral-100 text-neutral-900" : "border-neutral-700 text-neutral-300 hover:border-neutral-500"}`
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
                className={
                  flow
                    ? "rounded-full border border-dashed border-(--flow-border) px-2.5 py-1 text-(--flow-muted) hover:border-(--flow-muted) hover:text-(--flow-text)"
                    : "rounded-full border border-dashed border-neutral-700 px-2.5 py-1 text-neutral-400 hover:border-neutral-500 hover:text-neutral-200"
                }
              >
                Projects
              </button>
              <label className="flex items-center gap-1.5">
                from
                <input name="base" aria-label="Base" value={base} placeholder="default branch" onChange={(e) => change({ base: e.target.value })} style={{ width: `${Math.max(base.length || 14, 4) + 2.5}ch` }} className={field} />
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
                  className={`${field} [&::-webkit-calendar-picker-indicator]:hidden`}
                />
                <datalist id={`${id}-models`}>
                  {models.map((m) => (
                    <option key={m} value={m} />
                  ))}
                </datalist>
              </label>
              {schedulable && (
                <ScheduleFields
                  ref={scheduler}
                  project={project}
                  base={base}
                  name={chosen}
                  model={model}
                  prompt={prompt}
                  busy={busy}
                  onRepeat={() => {
                    setSplit(false);
                    setFiles([]);
                    setRefusals([]);
                  }}
                  onState={setSched}
                />
              )}
              {repeating ? (
                <span>Runs on any machine with room</span>
              ) : others.length === 0 && !vims ? (
                <span>on this machine</span>
              ) : (
                <label className="flex items-center gap-1.5">
                  on
                  <select name="machine" aria-label="Machine" value={machine ?? ""} onChange={(e) => change({ machine: e.target.value || undefined })} className={flow ? `${flowField} font-flow` : `${inlineField} font-sans`}>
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
                <kbd className={flow ? "rounded border border-(--flow-border) px-1.5 py-0.5 font-flow-mono text-[10px] text-(--flow-dim) pointer-coarse:hidden" : "rounded border border-neutral-700 px-1.5 py-0.5 text-[10px] text-neutral-500 pointer-coarse:hidden"}>
                  {sendKey}
                </kbd>
                <button type="submit" disabled={!ready} title={startOff} className={`${flow ? flowButton : primaryButton} px-3 py-1`}>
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
          <div ref={outcome} role={create.isError ? "alert" : "status"} className={`flex flex-wrap items-center gap-2 px-1 text-sm ${create.isError ? "text-red-400" : "text-amber-300"}`}>
            <span className="min-w-0 flex-1">{said}</span>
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
        {sched.outcome && (
          <div role="status" className="flex flex-wrap items-center gap-2 px-1 text-sm text-emerald-300">
            <span className="min-w-0 flex-1">{sched.outcome}</span>
            <button type="button" onClick={done} className="text-neutral-300 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100">
              {doneLabel}
            </button>
          </div>
        )}
        {sched.refusal && (
          <p role="alert" className="px-1 text-sm text-red-400">
            {sched.refusal}
          </p>
        )}
      </form>
      <Projects open={managing} onOpenChange={setManaging} projects={projects} onAdded={(added) => change({ projectId: added })} />
    </>
  );
}

const flowField = "rounded border border-(--flow-border) bg-(--flow-card) px-1.5 py-0.5 text-(--flow-text) placeholder:text-(--flow-dim) focus:border-(--flow-muted)";
const flowButton = "rounded border border-(--flow-accent) bg-(--flow-accent) text-xs font-semibold text-(--flow-on-accent) hover:opacity-90 disabled:opacity-50";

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
