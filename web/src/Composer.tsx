import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useContext, useEffect, useLayoutEffect, useRef, useState, type MutableRefObject, type ReactNode } from "react";
import { accountsRead, addedLogin, agentsOn, ANTIGRAVITY_SKILLS, antigravityLogin, antigravityLogins, antigravityPays, antigravityPick, antigravityRefusal, CODEX_SKILLS, codexAccounts, codexPick, defaultAccount, defaultProvider, GROK_BUTTONS, GROK_DEFAULT_MODEL, GROK_SKILLS, grokAccounts, grokPick, grokRefusal, noClaudeAccount, providerLabel, providerOn, sessionDefaults, startableCodex, startEffort, takesAntigravityAccounts, type SessionProvider } from "./accounts";
import { AddAccount, useAntigravitySignIn, Words, type AddAccountOpen } from "./AddAccount";
import { ChevronIcon, ChevronUpIcon } from "./accountIcons";
import { AttachButton, addFiles, FileChips, removeFile } from "./Attachments";
import { cannotFetch, listMachines, MAX_CARRIED_FILE, type FactoryStatus, type MachineHeld, type ManualWorkspace, type Project, type SharedSettings, usedStoredToken, type When } from "./api";
import { useComposerDraft, useComposerDrafts, type Draft } from "./composerDraft";
import { composerPlan, filesNeedMachine, filesNeedTask, filesTooBig, machineOf } from "./composerPlan";
import { EffortPicker } from "./EffortPicker";
import { sendKey } from "./FirstPrompt";
import type { WorkspaceView } from "./fleet";
import { inlineField, primaryButton } from "./Modal";
import { MachineOptions } from "./MachineOptions";
import { effortTaken, makeWorkspace, SessionNotStarted, vimsOffered, whereOf, type CreateInput } from "./launch";
import type { AgentHeld } from "./generated/wire";
import { ModelPicker } from "./ModelPicker";
import { Projects } from "./Projects";
import { BranchIcon, leftOver, PlannedList, SplitButton, useStartEach } from "./SplitTasks";
import { ProjectFace } from "./ProjectFace";
import { idleSchedule, ScheduleFields, type ScheduleHandle } from "./ScheduleFields";
import { FleetViewContext } from "./FleetView";
import { useAllAttention } from "./flow/attention";
import { hubOf, hubSkills, skillCommand, useSkillSuggest } from "./slashSkills";
import { sendsNow } from "./shortcut";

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
  id,
  projects,
  workspaces,
  launch,
  onCreated,
  doneLabel,
  onDone,
  keep = true,
  initialTask = "",
  initialMachine,
  schedulable = false,
  attachable = false,
  initialFiles,
  initialRepeat,
  initialProject,
  initialName,
  initialPr,
  settings,
  held,
  backRef,
  heading,
}: {
  id: string;
  projects: Project[];
  workspaces: WorkspaceView[];
  launch: Launch;
  onCreated: (session: string, warning: string | null) => void;
  doneLabel: string;
  onDone?: () => void;
  keep?: boolean;
  initialTask?: string;
  initialMachine?: string;
  schedulable?: boolean;
  attachable?: boolean;
  initialFiles?: File[];
  initialRepeat?: When;
  initialProject?: string;
  initialName?: string;
  initialPr?: number;
  settings?: SharedSettings;
  held?: MachineHeld;
  backRef?: MutableRefObject<() => boolean>;
  heading?: (provider: SessionProvider) => ReactNode;
}) {
  const drafts = useComposerDrafts();
  const [draft, change] = useComposerDraft(id, { task: initialTask, machine: initialMachine, projectId: initialProject, name: initialName, pr: initialPr }, keep);
  const { task, name, base, model, projectId, machine: drafted, pr } = draft;
  const onPr = pr !== undefined;
  const setTask = (value: string) => change({ task: value });
  const box = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const end = box.current?.value.length ?? 0;
    if (end > 0) box.current?.setSelectionRange(end, end);
  }, []);
  const attachInput = useRef<HTMLInputElement>(null);
  const view = useContext(FleetViewContext);
  const [managing, setManaging] = useState(false);
  const [split, setSplit] = useState(false);
  const each = useStartEach();
  const [sched, setSched] = useState(idleSchedule);
  const scheduler = useRef<ScheduleHandle>(null);
  const schedules = schedulable && !onPr;
  const repeating = schedules && sched.repeating;
  const [files, setFiles] = useState<File[]>(() => (attachable && initialFiles ? addFiles([], initialFiles).files : []));
  const [refusals, setRefusals] = useState<string[]>([]);
  const attaching = files.length > 0;
  const project = projects.find((p) => p.id === projectId) ?? projects[0];
  const vims = !onPr && project !== undefined && vimsOffered(project, settings, held);
  const machine = onPr && drafted === "choose" ? undefined : machineOf(drafted, vims);
  const listed = useQuery({ queryKey: ["machines"], queryFn: listMachines, retry: false });
  const everyHeld = view?.state.held ?? {};
  const fleet = listed.data;
  const heldHubs = fleet ? Object.fromEntries(Object.entries(everyHeld).filter(([id]) => id === fleet.me || fleet.machines.some((m) => m.id === id))) : everyHeld;
  const allSkills = hubSkills(heldHubs);
  const machineSkills = repeating ? undefined : hubOf(heldHubs, machine, listed.data?.me);
  const runsOn = repeating || machine === "choose" || machine === "vims" ? undefined : (machine ?? view?.here ?? listed.data?.me);
  const listedName = listed.data?.machines.find((m) => m.id === (machine ?? listed.data?.me))?.name ?? machine;
  const runsOnName = listedName ?? "this machine";
  const on = agentsOn(view?.state, view?.here, runsOn, runsOnName);
  const attention = useAllAttention();
  const accounts = accountsRead(view?.state);
  const accountSettings = view?.state.settings.accounts;
  const gateway = runsOn === undefined ? undefined : everyHeld[runsOn]?.gateway?.url;
  const starts = { on, here: view?.here ?? listed.data?.me, machine: runsOn, name: runsOnName, accounts, settings: accountSettings, gateway, attention };
  const unpicked = defaultProvider(starts);
  const provider = providerOn(on, draft.provider ?? unpicked);
  const antigravity = provider === "antigravity" ? on.agents.antigravity : undefined;
  const grok = provider === "grok" ? on.agents.grok : undefined;
  const agent = antigravity ? antigravityPick(antigravity.models, draft.antigravityModel) : grok ? grokPick(grok.models, draft.grokModel, draft.grokEffort) : provider === "codex" ? codexPick(on.agents.codex?.models, draft.codexModel, draft.codexEffort) : undefined;
  const grokHeld = grok && runsOn !== undefined ? grokAccounts(accounts, runsOn) : [];
  const accountOn = (next: SessionProvider) => {
    const held = runsOn === undefined ? [] : next === "grok" ? grokAccounts(accounts, runsOn) : next === "codex" ? codexAccounts(runsOn, accounts, accountSettings) : [];
    return held.find((record) => record.identity === (next === "grok" ? draft.grokAccount : draft.codexAccount)) ?? defaultAccount(next, unpicked, starts);
  };
  const holdLogin = (id: string, identity: string) => ({ antigravityAccounts: { ...draft.antigravityAccounts, [id]: identity } });
  const pin = (next: SessionProvider): Pick<Draft, "provider" | "codexAccount" | "grokAccount" | "antigravityAccounts"> => {
    if (next === "antigravity") {
      const agent = on.agents.antigravity;
      const identity = agent && runsOn !== undefined && takesAntigravityAccounts(agent) ? loginOn(agent, runsOn).login?.identity : undefined;
      return { provider: next, ...(identity === undefined || runsOn === undefined ? {} : holdLogin(runsOn, identity)) };
    }
    const identity = accountOn(next)?.identity;
    return { provider: next, ...(identity === undefined ? {} : next === "grok" ? { grokAccount: identity } : { codexAccount: identity }) };
  };
  const pinAgain = (next: SessionProvider) => {
    const kept = pin(next);
    if (next !== "codex" || runsOn === undefined || kept.codexAccount === undefined) return kept;
    const able = startableCodex(runsOn, accounts, accountSettings).map((record) => record.identity);
    return { ...kept, codexAccount: able.includes(kept.codexAccount) ? kept.codexAccount : (able[0] ?? kept.codexAccount) };
  };
  const loginOn = (agent: AgentHeld, id: string) => {
    const logins = antigravityLogins(accounts, agent, id);
    return { logins, login: antigravityLogin(logins, draft.antigravityAccounts?.[id]) };
  };
  const { logins, login } = antigravity && runsOn !== undefined ? loginOn(antigravity, runsOn) : { logins: [], login: undefined };
  const added = addedLogin(login);
  const picksLogin = antigravity !== undefined && (login === null || takesAntigravityAccounts(antigravity));
  const account = antigravity ? added : accountOn(provider);
  const pinHolds = draft.provider !== undefined && (!antigravity || (runsOn !== undefined && draft.antigravityAccounts?.[runsOn] !== undefined));
  const pinned = pinHolds || runsOn === undefined ? {} : pin(provider);
  const unheld = draft.provider === "antigravity" && "antigravityAccounts" in pinned;
  useEffect(() => {
    if (unheld) change(pinned);
  });
  const antigravityBlocked = antigravity && antigravityRefusal(antigravity, runsOnName, login);
  const grokBlocked = grok && grokRefusal(grok, runsOnName, accountOn(provider));
  const refusal = antigravityBlocked ?? grokBlocked;
  const noClaude = provider === "claude" && noClaudeAccount(attention, runsOn);
  const [signingIn, setSigningIn] = useState<AddAccountOpen>();
  const antigravitySignIn = useAntigravitySignIn({ here: view?.here });
  const { matches, at, active, optionId, complete, dismiss, suggesting } = useSkillSuggest({ id, task, setTask, hub: agent ? [] : (machineSkills ?? allSkills), box });
  useEffect(() => {
    if (backRef) backRef.current = dismiss;
  });
  const machineName = machine === "vims" ? "Vims" : (listedName ?? "This machine");
  const { create, step, made } = launch;
  const warning = create.data?.warning ?? null;
  const capabilities = view?.state.capabilities ?? {};
  const here = view?.here;
  const takesEffort = repeating || effortTaken(machine, { capabilities, here });
  const effort = draft.effort ?? startEffort(sessionDefaults(settings?.accounts).effort);
  const sentEffort = agent ? agent.effort : takesEffort ? effort : undefined;
  const shownModel = agent ? agent.model : model;
  const startModel = shownModel.trim();
  const namedModel = shownModel || (grok ? GROK_DEFAULT_MODEL : "");
  const startName = startModel || providerLabel(provider);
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
  const { prompt, suggestions, suggested, chosen, taken, shown, branch, items, plan, ready, startOff, noSkill } = composerPlan({
    draft: agent ? { ...draft, model: grok ? startName : agent.model } : draft,
    machine,
    repeating,
    split: split && !onPr,
    attaching,
    busy,
    made,
    scheduled: sched.scheduled,
    tooBig,
    sending: sched.sending,
    limitOff: sched.limitOff,
    sent,
    project,
    workspaces,
    launch: { pending: create.isPending, name: launch.name },
    agent: providerLabel(provider),
    skills: agent ? { all: [], there: undefined } : { all: allSkills, there: machineSkills && { name: machineName, hub: machineSkills } },
  });
  const filesHint = startOff === filesNeedTask(providerLabel(provider)) || startOff === filesNeedMachine || (tooBig && startOff === filesTooBig(tooBig.name)) ? startOff : undefined;
  const ended = each.run.data;
  const trouble = ended && (ended.missed.length > 0 || ended.warned.length > 0) ? ended : undefined;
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

  const submit = (tryAgain?: true) => {
    if (!ready || !project || antigravityBlocked) return;
    if (grokBlocked && !(tryAgain && grokBlocked.button === "try_again")) return;
    if (repeating) {
      scheduler.current?.send();
      return;
    }
    sentDraft.current = draft;
    each.run.reset();
    if (plan) {
      const inputs = plan.map((p) => ({ project: project.id, base: base.trim(), name: p.name, then: p.then, where: whereOf(machine), model: startModel, effort: sentEffort, provider, account: account?.identity, tryAgain, capabilities, here, prompt: p.prompt }));
      each.run.mutate(inputs, {
        onSuccess: ({ missed, warned }) => (missed.length > 0 || warned.length > 0 ? change({ task: leftOver(missed) }) : done()),
      });
      return;
    }
    create.mutate(
      {
        project: project.id,
        base: onPr ? "" : base.trim(),
        name: chosen,
        where: whereOf(machine),
        model: startModel,
        effort: sentEffort,
        provider,
        account: account?.identity,
        tryAgain,
        capabilities,
        here,
        prompt,
        files: attaching ? files : undefined,
        then: name.trim() || onPr ? undefined : suggestions.slice(1),
        pr,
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
      {heading?.(provider)}
      <form
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
        onKeyDown={(event) => {
          if (event.defaultPrevented || !sendsNow(event)) return;
          event.preventDefault();
          submit();
        }}
        className="space-y-3"
      >
        <div className="rounded-2xl border bg-neutral-900 focus-within:border-neutral-400 border-neutral-700 shadow-2xl shadow-black/30">
          <div className="flex items-start">
            <textarea
              ref={box}
              id={id}
              name="task"
              aria-autocomplete="list"
              aria-controls={matches.length > 0 ? `${id}-skills` : undefined}
              aria-activedescendant={active}
              autoFocus
              rows={3}
              value={task}
              onChange={(e) => setTask(e.target.value)}
              onPaste={(e) => {
                if (!takesFiles || e.clipboardData.files.length === 0) return;
                e.preventDefault();
                attach(Array.from(e.clipboardData.files));
              }}
              onKeyDown={(e) => {
                if (suggesting(e)) return;
                if (sendsNow(e)) {
                  e.preventDefault();
                  submit();
                }
              }}
              placeholder="Fix the login redirect, add a dark mode, tidy the README…"
              className="block w-full min-w-0 flex-1 resize-none bg-transparent text-base leading-relaxed text-neutral-100 outline-none [field-sizing:content] placeholder:text-neutral-600 max-h-72 min-h-28 rounded-t-2xl px-5 pt-4 pb-2 sm:text-lg"
            />
            {attachable && !repeating && <AttachButton onFiles={attach} disabled={busy || made} inputRef={attachInput} />}
          </div>
          {matches.length > 0 && (
            <ul id={`${id}-skills`} role="listbox" aria-label="Skills" className="max-h-64 overflow-y-auto border-t border-neutral-800 py-1">
              {matches.map((s, n) => (
                <li
                  key={s.name}
                  id={optionId(n)}
                  role="option"
                  aria-selected={n === at}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => complete(s.name)}
                  className={`flex cursor-pointer items-baseline gap-3 px-4 py-1.5 text-sm ${n === at ? "bg-neutral-800" : "hover:bg-neutral-800/60"}`}
                >
                  <code className="shrink-0 font-mono text-emerald-300">{skillCommand(s.name).trim()}</code>
                  <span className="min-w-0 truncate text-neutral-400">{s.description.split("\n")[0]}</span>
                </li>
              ))}
            </ul>
          )}
          <div className="flex flex-wrap items-center gap-x-3 gap-y-2 border-t border-neutral-800 px-3 py-2.5 text-xs text-neutral-400">
            {projects.length > 0 && (
              <div role="radiogroup" aria-label="Project" className="flex min-w-0 flex-wrap gap-1 *:max-w-full">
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
                      <span className="min-w-0 truncate" title={p.name}>
                        {p.name}
                      </span>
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
            {onPr ? (
              <span className="flex items-center gap-1.5">
                <span>On PR #{pr}'s branch</span>
                <button type="button" onClick={() => change({ pr: undefined })} className="rounded px-1.5 py-0.5 text-neutral-400 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100">
                  Remove PR #{pr}
                </button>
              </span>
            ) : (
              <label className="flex items-center gap-1.5">
                from
                <input name="base" aria-label="Base" value={base} placeholder="default branch" onChange={(e) => change({ base: e.target.value })} style={{ width: `${Math.max(base.length || 14, 4) + 2.5}ch` }} className={inlineField} />
              </label>
            )}
            <span className="flex items-center gap-1.5">
              with
              <ModelPicker
                model={shownModel}
                models={agent?.models}
                providers={{
                  current: provider,
                  offered: on.offered,
                  missing: on.missing,
                  onPick: (picked) => change(pinAgain(picked)),
                }}
                onModel={(picked) => change({ ...pinned, ...{ claude: { model: picked }, codex: { codexModel: picked }, antigravity: { antigravityModel: picked }, grok: { grokModel: picked } }[provider] })}
                trigger={(open) => (
                  <button type="button" aria-label={`Model ${namedModel}`} className={`${inlineField} flex items-center gap-1`}>
                    {namedModel || (agent ? "Model name" : "")}
                    {open ? <ChevronUpIcon className="text-(--set-muted)" /> : <ChevronIcon className="text-(--set-muted)" />}
                  </button>
                )}
              />
            </span>
            {picksLogin ? (
              <label className="flex items-center gap-1.5">
                on
                <select
                  aria-label="Account"
                  value={login?.identity ?? ""}
                  onChange={(e) => runsOn !== undefined && change({ provider, ...holdLogin(runsOn, e.target.value) })}
                  className={`${inlineField} max-w-48 truncate font-sans`}
                >
                  {login === null && (
                    <option value="" disabled>
                      Pick an account
                    </option>
                  )}
                  {logins.map(({ identity, email }) => (
                    <option key={identity} value={identity}>
                      {email}
                    </option>
                  ))}
                </select>
              </label>
            ) : antigravity ? (
              <span>{antigravityPays(runsOnName)}</span>
            ) : (
              <EffortPicker
                aria-label="Effort"
                value={sentEffort}
                unset={agent ? "auto" : undefined}
                efforts={agent?.efforts}
                disabled={agent ? agent.efforts.length === 0 : !takesEffort}
                onChange={(picked) => change(grok ? { grokEffort: picked } : agent ? { codexEffort: picked } : { effort: picked })}
                className={`${inlineField} font-sans`}
              />
            )}
            {grokHeld.length > 0 && (
              <label className="flex items-center gap-1.5">
                on
                <select aria-label="Account" value={account?.identity} onChange={(e) => change({ provider, grokAccount: e.target.value })} className={`${inlineField} max-w-48 truncate font-sans`}>
                  {grokHeld.map((record) => (
                    <option key={record.identity} value={record.identity}>
                      {record.email}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {schedules && (
              <ScheduleFields
                ref={scheduler}
                initial={initialRepeat}
                project={project}
                base={base}
                name={chosen}
                model={model}
                effort={effort}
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
                <select name="machine" aria-label="Machine" value={machine ?? ""} onChange={(e) => change({ machine: e.target.value || undefined })} className={`${inlineField} font-sans`}>
                  <option value="">this machine</option>
                  {others.length > 0 && !onPr && <option value="choose">let Foundry choose</option>}
                  <MachineOptions machines={others} />
                  {vims && <option value="vims">Vims</option>}
                </select>
              </label>
            )}
            <span className="ml-auto flex items-center gap-2">
              <kbd className="rounded border border-neutral-700 px-1.5 py-0.5 text-[10px] text-neutral-500 pointer-coarse:hidden">
                {sendKey}
              </kbd>
              <button type="submit" disabled={!ready || refusal !== undefined} title={refusal?.words.replaceAll("`", "") ?? startOff} className={`${primaryButton} px-3 py-1 pointer-coarse:min-h-10 pointer-coarse:px-5`}>
                {repeating ? "Schedule" : plan ? `Start ${plan.length}` : "Start"}
              </button>
            </span>
          </div>
        </div>
        {attaching && (
          <FileChips
            files={files}
            after={attachInput}
            disabled={busy || made}
            onRemove={(gone) => {
              const next = removeFile(files, refusals, gone);
              setFiles(next.files);
              setRefusals(next.refused);
            }}
          />
        )}
        {refusals.map((refusal) => (
          <p key={refusal} role="alert" className="px-1 text-xs text-red-400">
            {refusal}
          </p>
        ))}
        {attaching && filesHint && <p className="px-1 text-xs text-amber-300">{filesHint}</p>}
        {noSkill && <p className="px-1 text-xs text-amber-300">{noSkill}</p>}
        {agent && machineSkills && machineSkills.length > 0 && <p className="px-1 text-xs text-neutral-400">{antigravity ? ANTIGRAVITY_SKILLS : grok ? GROK_SKILLS : CODEX_SKILLS}</p>}
        {refusal && (
          <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-1 text-xs">
            <p role="alert" className="text-red-400">
              <Words>{refusal.words}</Words>
            </p>
            {antigravityBlocked?.signIn && runsOn !== undefined && (
              <button type="button" onClick={() => (added ? setSigningIn({ provider: "antigravity", selected: runsOn, email: added.email }) : antigravitySignIn.signIn({ id: runsOn, name: runsOnName }))} className="font-medium text-neutral-200 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100">
                {added ? GROK_BUTTONS.sign_in : "Sign in"}
              </button>
            )}
            {grokBlocked?.button && (
              <button
                type="button"
                disabled={grokBlocked.button === "try_again" && !ready}
                onClick={() => (grokBlocked.button === "try_again" ? submit(true) : setSigningIn({ provider: "grok", selected: runsOn, ...(grokBlocked.button === "sign_in" ? { email: account?.email } : {}) }))}
                className="font-medium text-neutral-200 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100 disabled:cursor-not-allowed disabled:opacity-50"
              >
                {GROK_BUTTONS[grokBlocked.button]}
              </button>
            )}
          </div>
        )}
        {noClaude && (
          <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-1 text-sm">
            <p role="status" className="text-amber-300">
              No Claude account is signed in on {runsOnName}.
            </p>
            <button type="button" onClick={() => setSigningIn({ provider: "claude", selected: runsOn })} className="font-medium text-neutral-200 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100">
              Sign in
            </button>
          </div>
        )}

        {plan && (
          <div className="space-y-2">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 px-1 text-xs text-neutral-500">
              <SplitButton count={plan.length} split disabled={busy} onToggle={() => setSplit(false)} />
              <span>A workspace for each item, with {providerLabel(provider)} at work on it.</span>
            </div>
            <PlannedList plan={plan} at={sent ? each.at : undefined} started={each.started} />
          </div>
        )}
        {!plan && (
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
            {shown && !onPr && (
              <>
                <span>on</span>
                <code aria-label="Branch" className={`min-w-0 truncate rounded px-1.5 py-0.5 font-mono ${taken ? "bg-amber-400/15 text-amber-300" : "bg-emerald-400/10 text-emerald-300"}`}>
                  {branch}
                </code>
              </>
            )}
            {items && !repeating && !attaching && !onPr && <SplitButton count={items.length} split={false} disabled={busy} onToggle={() => setSplit(true)} />}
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
        <p aria-live="polite" className="px-1 text-xs text-neutral-400 min-h-4">
          {create.isPending && (step === "branch" ? (onPr ? `Making ${shown} on PR #${pr}'s branch…` : `Making ${branch} from ${base.trim() || "the default branch"}…`) : prompt ? `Starting ${startName} on your task…` : `Starting ${startName}…`)}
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
              {project && trouble.missed.some((m) => m.unfetched) && <Unfetched project={project} storedToken={trouble.missed.some((m) => m.storedToken)} onProjects={() => setManaging(true)} />}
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
                <Unfetched project={project} storedToken={usedStoredToken(create.error)} onProjects={() => setManaging(true)} />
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
      <Projects open={managing} onOpenChange={setManaging} projects={projects} onAdded={(added) => change({ projectId: added })} hosts={settings?.project_host} vimsLogin={settings?.host?.vims?.login} />
      {antigravitySignIn.dialog}
      {signingIn && (
        <AddAccount
          open={signingIn}
          onClose={() => setSigningIn(undefined)}
          machines={view?.machines ?? []}
          here={view?.here}
          fleet={view?.state}
        />
      )}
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

function Unfetched({ project, storedToken, onProjects }: { project: Project; storedToken: boolean; onProjects: () => void }) {
  return (
    <p className="text-neutral-300">
      Foundry could not fetch the repo of {project.name}, <code className="font-mono text-neutral-200">{project.repo}</code>. Check the address and that this machine can reach it.{" "}
      {storedToken ? (
        <>
          If the host refused the stored token named above, store a new one on this machine with <code className="font-mono text-neutral-200">foundryd secret set &lt;name&gt;</code>, or remove it with <code className="font-mono text-neutral-200">foundryd secret clear &lt;name&gt;</code>.
        </>
      ) : (
        <>
          If the repo is private, git on this machine also needs a login that can read it, such as the one <code className="font-mono text-neutral-200">gh auth login</code> makes.
        </>
      )}{" "}
      A wrong address is fixed in{" "}
      <button type="button" onClick={onProjects} className="underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100">
        Projects
      </button>
      , by removing the project and adding it again.
    </p>
  );
}
