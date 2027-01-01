import { useMutation, useQuery } from "@tanstack/react-query";
import { useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { accountsRead, agentsOn, claudeLoggedOut, defaultProvider, recordsHoldNoClaude, usesGateway } from "./accounts";
import { AddClaudeAccount } from "./AddAccount";
import type { MachineHeld, Project, SharedSettings } from "./api";
import { Composer, type Launch } from "./Composer";
import { useComposerDrafts, type ComposerDrafts } from "./composerDraft";
import { FirstRepo } from "./FirstRepo";
import type { WorkspaceView } from "./fleet";
import { FleetViewContext } from "./FleetView";
import { useAttention } from "./flow/attention";
import { repoConfig, repoKey, repoUrl, type ListedRepo } from "./githubRepos";
import { githubRepo } from "./integrations";
import type { Glyph } from "./labels";
import { Mark } from "./Mark";
import { primaryButton } from "./Modal";
import { ProjectFace } from "./ProjectFace";
import { addProject, downloadProject, newId } from "./projectApi";
import { RepoPicker, Retry } from "./RepoPicker";
import { SignInWithGithub } from "./SignInWithGithub";
import { glyphText, StateGlyph } from "./StateGlyph";

const states: { glyph: Glyph; title: string; text: string }[] = [
  { glyph: "working", title: "Working", text: "Claude is on it. Its dots ripple for as long as it runs." },
  { glyph: "waiting", title: "Needs you", text: "It asked something or wants a permission. Its row turns amber." },
  { glyph: "ready", title: "Ready", text: "Its turn is done. Look over its changes, then give it the next thing." },
];

const TASK = "launch-task";
type StepName = "claude" | "github" | "repo" | "task";

const CHECKING = "Checking the Claude sign-in on this machine…";
const LATER = "Not signed in. You can do this later in Settings.";

const textLink = "rounded text-sm text-neutral-300 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-50";

function useClaudeStep(signedInNow: boolean, name: string, settings: SharedSettings | undefined, held: MachineHeld | undefined) {
  const fleet = useContext(FleetViewContext);
  const answer = useAttention();
  const attention = answer?.loginPending ? undefined : answer?.items;
  const here = fleet?.here;
  const gateway = usesGateway(held?.gateway?.url);
  const records = accountsRead(fleet?.state);
  const accounts = fleet?.state.settings.accounts ?? settings?.accounts;
  const mine = (records ?? []).filter((record) => record.owner === here && record.provider === "claude" && !record.removed);
  const named = mine.filter((record) => record.status !== "signed_out" && record.email !== "");
  const account = (named.find((record) => record.default_login) ?? named.at(0))?.email;
  const known = signedInNow || gateway || attention !== undefined || mine.length > 0;
  const loggedOut = claudeLoggedOut(attention, here);
  const usable = here !== undefined && records !== undefined && !recordsHoldNoClaude(records, accounts, here);
  const missing = attention === undefined ? !usable : loggedOut !== undefined && (loggedOut.no_account === true || !usable);
  const done = signedInNow || gateway || (known && !missing);
  const unchecked = done || loggedOut?.no_account === true ? undefined : loggedOut?.what;
  const on = agentsOn(fleet?.state, here, here, name);
  const starts = defaultProvider({ on, here, machine: here, name, accounts: records, settings: accounts, gateway: held?.gateway?.url, attention });
  return {
    done,
    canWait: starts !== "claude" || !known || unchecked !== undefined,
    trouble: done ? undefined : (unchecked ?? (known ? undefined : CHECKING)),
    text: gateway ? "Through this machine's gateway" : (account ?? "Signed in on this machine"),
  };
}

interface Pick {
  machine: string;
  repo: ListedRepo;
  id: string;
}

type Picked = { empty: true } | { empty: false; id: string; task: string };

function untouched(drafts: ComposerDrafts) {
  const { projectId, task } = drafts.read(TASK);
  return projectId === undefined && task.trim() === "";
}

const withSetup = (project: string, task: string) => ({ task, setup: { project, task } });

function useSetupTask(machine: string | undefined, project: Project | undefined) {
  const drafts = useComposerDrafts();
  const of = project && githubRepo(project.repo);
  const { data: config } = useQuery({
    queryKey: ["setup-task", machine, project?.login, project?.repo],
    queryFn: () => repoConfig(machine!, { login: project!.login!, owner: of!.owner, name: of!.repo }),
    enabled: () => machine !== undefined && project?.login !== undefined && of !== undefined && untouched(drafts),
    retry: false,
    staleTime: Infinity,
    gcTime: 0,
  });
  const id = project?.id;
  useEffect(() => {
    if (id !== undefined && config?.state === "absent" && untouched(drafts)) drafts.change(TASK, { projectId: id, ...withSetup(id, config.setup_task) });
  }, [drafts, id, config]);
}

async function addPicked({ machine, repo, id }: Pick): Promise<Picked> {
  const config = await repoConfig(machine, repo);
  if (config.state === "empty") return { empty: true };
  await addProject({ name: repo.name, repo: repoUrl(repo), login: repo.login, id, anyway: true });
  return { empty: false, id, task: config.state === "absent" ? config.setup_task : "" };
}

export function Launchpad({
  projects,
  workspaces,
  launch,
  onCreated,
  onMenu,
  settings,
  held,
}: {
  projects: Project[];
  workspaces: WorkspaceView[];
  launch: Launch;
  onCreated: (session: string, warning: string | null) => void;
  onMenu: () => void;
  settings?: SharedSettings;
  held?: MachineHeld;
}) {
  const fleet = useContext(FleetViewContext);
  const machine = fleet?.machines.find(({ id }) => id === fleet.here);
  const drafts = useComposerDrafts();
  const [added, setAdded] = useState<string>();
  const [toDownload, setToDownload] = useState<string>();
  const [byAddress, setByAddress] = useState(false);
  const [signing, setSigning] = useState<"claude" | "github">();
  const [claudeIn, setClaudeIn] = useState(false);
  const [githubIn, setGithubIn] = useState<string>();
  const claude = useClaudeStep(claudeIn, machine?.name ?? "this machine", settings, held);
  const known = held?.logins ?? [];
  const logins = githubIn === undefined || known.some((login) => login.toLowerCase() === githubIn.toLowerCase()) ? known : [...known, githubIn];

  const start = (id: string, task = "") => {
    setAdded(id);
    drafts.change(TASK, { projectId: id, ...(task !== "" && drafts.read(TASK).task.trim() === "" && withSetup(id, task)) });
  };
  const lastPick = useRef<Pick>(undefined);
  const pick = useMutation({
    mutationFn: addPicked,
    onSuccess: (picked) => {
      if (picked.empty) return;
      start(picked.id, picked.task);
      setToDownload(picked.id);
    },
  });
  const choose = (repo: ListedRepo) => {
    if (!machine) return;
    const last = lastPick.current;
    const next = last && repoKey(last.repo) === repoKey(repo) ? last : { machine: machine.id, repo, id: newId() };
    lastPick.current = next;
    pick.mutate(next);
  };

  const download = useMutation({ mutationFn: downloadProject });
  const { mutate: fetchRepo } = download;
  const downloadable = toDownload !== undefined && projects.some(({ id }) => id === toDownload) ? toDownload : undefined;
  const downloading = useRef<string>(undefined);
  useEffect(() => {
    if (downloadable === undefined || downloading.current === downloadable) return;
    downloading.current = downloadable;
    fetchRepo(downloadable);
  }, [downloadable, fetchRepo]);

  const present = added !== undefined && projects.some(({ id }) => id === added);
  const arrived = useRef<string>(undefined);
  useEffect(() => {
    const { setup, task, projectId } = drafts.read(TASK);
    if (!setup || projects.some(({ id }) => id === setup.project)) return;
    if (setup.project === added && arrived.current !== added) return;
    drafts.change(TASK, { setup: undefined, ...(task === setup.task && { task: "" }), ...(projectId === setup.project && { projectId: undefined }) });
  }, [drafts, projects, added]);
  const { reset: forgetPick } = pick;
  const { reset: forgetDownload } = download;
  useEffect(() => {
    if (present) {
      arrived.current = added;
      return;
    }
    if (added === undefined || arrived.current !== added) return;
    lastPick.current = undefined;
    forgetPick();
    forgetDownload();
    setToDownload(undefined);
    setAdded(undefined);
  }, [added, present, forgetPick, forgetDownload]);

  const arriving = pick.isPending || (added !== undefined && !present);
  const repo = arriving ? undefined : (projects.find(({ id }) => id === added) ?? projects.at(0));
  const done: Record<StepName, boolean> = { claude: claude.done, github: logins.length > 0, repo: repo !== undefined, task: false };
  const firstNotDone = (): StepName => {
    if (!done.claude && !(repo && claude.canWait)) return "claude";
    if (repo) return "task";
    return arriving || byAddress || done.github ? "repo" : "github";
  };
  const open = signing ?? firstNotDone();
  useSetupTask(machine?.id, open === "task" ? repo : undefined);
  const at = (name: StepName) => (name === open ? "now" : done[name] ? "done" : "next");
  const addressLink = (
    <button
      type="button"
      className={textLink}
      onClick={() => {
        pick.reset();
        setByAddress(true);
      }}
    >
      Use a repo address instead
    </button>
  );

  return (
    <div className="absolute inset-0 overflow-y-auto">
      <button
        type="button"
        onClick={onMenu}
        aria-label="Sessions"
        className="absolute top-3 left-3 rounded p-1.5 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100 md:hidden"
      >
        <svg viewBox="0 0 16 16" className="size-4" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
          <path d="M2.5 4h11M2.5 8h11M2.5 12h11" strokeLinecap="round" />
        </svg>
      </button>
      <div className="mx-auto flex min-h-full w-full max-w-2xl flex-col justify-center gap-7 px-4 pt-14 pb-12 sm:px-6 md:pt-10">
        <div className="space-y-3">
          <div className="flex items-center gap-2.5 text-neutral-400">
            <Mark className="size-6 text-emerald-400" />
            <span className="text-xs font-semibold tracking-[0.25em] uppercase">Foundry</span>
          </div>
          <h2 className="text-3xl leading-tight font-semibold tracking-tight text-balance text-neutral-50 sm:text-4xl">
            Four steps to Claude at work
          </h2>
          <p className="max-w-xl text-sm leading-relaxed text-pretty text-neutral-400">
            Each task gets a branch and a folder of its own, with Claude Code already at work in it. You follow it from here.
          </p>
        </div>

        <ol aria-label="Getting started" className="space-y-2">
          <Step n={1} at={at("claude")} title="Sign in to Claude">
            {open === "claude" ? (
              <>
                <p className="mb-3 text-sm text-neutral-400">Foundry runs Claude Code on your own Claude account.</p>
                {claude.trouble && <p className="mb-3 text-sm break-words text-neutral-400">{claude.trouble}</p>}
                {machine && (
                  <button type="button" autoFocus className={primaryButton} onClick={() => setSigning("claude")}>
                    Sign in to Claude
                  </button>
                )}
              </>
            ) : (
              <p className={`text-sm ${done.claude ? "truncate text-neutral-400" : "break-words text-neutral-500"}`}>{done.claude ? claude.text : (claude.trouble ?? LATER)}</p>
            )}
          </Step>
          <Step n={2} at={at("github")} title="Sign in to GitHub">
            {open === "github" ? (
              <div className="space-y-3">
                {machine && (
                  <SignInWithGithub
                    machine={machine}
                    editable
                    here={fleet?.here}
                    first={{ onSignedIn: setGithubIn, onOpen: (shown) => setSigning(shown ? "github" : undefined) }}
                  />
                )}
                {addressLink}
              </div>
            ) : done.github ? (
              <p className="text-sm break-words text-neutral-400">{logins.join(", ")}</p>
            ) : (
              <p className="text-sm text-neutral-500">{repo || byAddress ? LATER : "Then Foundry can list your repos."}</p>
            )}
          </Step>
          <Step n={3} at={at("repo")} title="Pick a repo">
            {open === "repo" ? (
              byAddress ? (
                <div className="space-y-3">
                  <FirstRepo onAdded={(id) => start(id)} />
                  {!arriving && (
                    <button type="button" className={textLink} onClick={() => setByAddress(false)}>
                      {done.github ? "Choose from my repos" : "Sign in to GitHub instead"}
                    </button>
                  )}
                </div>
              ) : (
                <RepoPicker machine={machine?.id} logins={logins} busy={arriving} onPick={choose}>
                  <PickNotice picked={pick.variables?.repo.name} arriving={arriving} empty={pick.data?.empty === true} error={pick.error} retry={() => pick.variables && pick.mutate(pick.variables)} />
                  {!arriving && addressLink}
                </RepoPicker>
              )
            ) : repo ? (
              <div className="space-y-2">
                <p className="flex min-w-0 items-center gap-2 text-sm">
                  <ProjectFace project={repo.name} className="size-5 text-[9px]" />
                  <span className="min-w-0 truncate font-medium text-neutral-100">{repo.name}</span>
                  <span className="min-w-0 truncate font-mono text-xs text-neutral-500" title={repo.repo}>
                    {repo.repo}
                  </span>
                </p>
                {download.isPending && (
                  <p role="status" className="text-sm break-words text-neutral-400">
                    {`Downloading ${repo.name}…`}
                  </p>
                )}
                {download.error && <Retry reason={download.error.message} retry={() => download.mutate(download.variables)} />}
              </div>
            ) : (
              <p className="text-sm text-neutral-500">The repo Claude works in.</p>
            )}
          </Step>
          <Step n={4} at={at("task")} title="Start your first task" last>
            {open === "task" ? (
              <div className="space-y-2">
                <h3 className="text-sm text-neutral-300">
                  <label htmlFor={TASK}>What should Claude work on?</label>
                </h3>
                <Composer id={TASK} projects={projects} workspaces={workspaces} launch={launch} onCreated={(session, warning) => onCreated(session, warning)} doneLabel="Go to the board" settings={settings} held={held} />
              </div>
            ) : (
              <p className="text-sm text-neutral-500">Once the repo is in, the task goes here. Claude starts on it in a branch of its own.</p>
            )}
          </Step>
        </ol>
        {machine && signing === "claude" && (
          <AddClaudeAccount
            open={{}}
            machines={[machine]}
            here={fleet?.here}
            onClose={() => setSigning(undefined)}
            onSignedIn={() => {
              setClaudeIn(true);
              setSigning(undefined);
            }}
          />
        )}

        <ul aria-label="What you will see" className="grid gap-px overflow-hidden rounded-xl border border-neutral-800 bg-neutral-800 sm:grid-cols-3">
          {states.map((s) => (
            <li key={s.glyph} className="flex gap-3 bg-neutral-950 p-4 sm:flex-col sm:gap-2">
              <span className="pt-0.5 [&_svg]:size-5">
                <StateGlyph glyph={s.glyph} still />
              </span>
              <span className="space-y-1">
                <span className={`block text-sm font-medium ${glyphText[s.glyph]}`}>{s.title}</span>
                <span className="block text-xs leading-relaxed text-neutral-400">{s.text}</span>
              </span>
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}

function Step({ n, at, title, last = false, children }: { n: number; at: "done" | "now" | "next"; title: string; last?: boolean; children: ReactNode }) {
  return (
    <li aria-current={at === "now" ? "step" : undefined} className="relative grid grid-cols-[1.75rem_1fr] gap-x-3 gap-y-3 pb-4">
      {!last && <span aria-hidden="true" className={`absolute top-8 bottom-0 left-[0.8125rem] hidden w-px sm:block ${at === "done" ? "bg-emerald-500/50" : "bg-neutral-800"}`} />}
      <span
        aria-hidden="true"
        className={`grid size-7 place-items-center rounded-full border text-xs font-semibold ${
          at === "done"
            ? "border-emerald-500 bg-emerald-500 text-neutral-950 motion-safe:animate-state-in"
            : at === "now"
              ? "border-emerald-400 text-emerald-300 shadow-[0_0_0_4px] shadow-emerald-400/15"
              : "border-neutral-700 text-neutral-500"
        }`}
      >
        {at === "done" ? (
          <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="2.25" strokeLinecap="round" strokeLinejoin="round">
            <path d="M3.5 8.5 6.5 11.5 12.5 4.5" />
          </svg>
        ) : (
          n
        )}
      </span>
      <h3 className={`self-center text-lg font-semibold tracking-tight ${at === "next" ? "text-neutral-500" : "text-neutral-50"}`}>
        {title}
        {at === "done" && <span className="sr-only"> (done)</span>}
      </h3>
      <div className="col-span-2 min-w-0 sm:col-start-2 sm:col-span-1">{children}</div>
    </li>
  );
}

function PickNotice({ picked, arriving, empty, error, retry }: { picked: string | undefined; arriving: boolean; empty: boolean; error: Error | null; retry: () => void }) {
  if (arriving) {
    return (
      <p role="status" className="text-sm break-words text-neutral-400">
        {`Adding ${picked} to the fleet…`}
      </p>
    );
  }
  if (error) return <Retry reason={error.message} retry={retry} />;
  if (!empty) return null;
  return (
    <p role="alert" className="text-sm break-words text-amber-300">
      {`${picked} has no commits yet. Push one, then pick it again.`}
    </p>
  );
}
