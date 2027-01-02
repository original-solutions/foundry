import { useMutation, useMutationState, queryOptions, useQuery, type MutationState } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useRef, useState } from "react";
import { get, post, refused as refusedBy, type Project, type ProjectFactory } from "./api";
import { PrLink } from "./FactoryMark";
import { DIRECTOR_MODEL } from "./generated/limits";
import type { ConfigGate, ConfigLimit, ConfigProblem, ConfigProposed, FactoryConfig, ReviewMode } from "./generated/rest";
import type { FactorySettings } from "./generated/wire";
import { projectSpot, readProjectPart, useLanding } from "./landing";
import { field, primaryButton } from "./Modal";

const configPath = (project: string) => `/api/projects/${project}/factory-config`;

export const problemLine = (problem: ConfigProblem) => (problem.field ? `${problem.field}: ${problem.message}` : problem.message);

const isProblem = (value: unknown): value is ConfigProblem => typeof value === "object" && value !== null && typeof (value as ConfigProblem).message === "string";

const isLimit = (value: unknown): value is ConfigLimit => {
  if (typeof value !== "object" || value === null) return false;
  const limit = value as ConfigLimit;
  return typeof limit.key === "string" && typeof limit.value === "number" && typeof limit.default === "boolean";
};

const isGate = (value: unknown): value is ConfigGate => typeof value === "object" && value !== null && typeof (value as ConfigGate).commands === "number" && typeof (value as ConfigGate).in_ci === "boolean";

const REVIEW_MODES: Record<ReviewMode, true> = { off: true, "review-gate": true, council: true, shadow: true };

const isReview = (value: unknown): value is ReviewMode => typeof value === "string" && Object.hasOwn(REVIEW_MODES, value);

const unanswered = "the answer did not arrive, so a pull request may have been opened: look for a foundry/config-* branch and its pull request on GitHub before proposing again";

const unnamed = "the answer did not name the pull request it opened: look for a foundry/config-* branch and its pull request on GitHub before proposing again";

class ConfigRefusal extends Error {
  readonly lines: string[];
  readonly status: number | undefined;
  readonly reason: string | undefined;
  constructor(lines: string[], status: number | undefined, reason?: string) {
    super(lines.join("\n"));
    this.lines = lines;
    this.status = status;
    this.reason = reason;
  }
  get mayHaveRun() {
    return this.reason === "may_have_run" || this.status === undefined || (this.status >= 500 && this.status !== 503);
  }
}

const mayHaveRun = (error: Error | null) => error instanceof ConfigRefusal && error.mayHaveRun;

type Proposal = { text: string; head: string };

type Proposing = Pick<MutationState<ConfigProposed, Error, Proposal>, "status" | "data" | "error" | "variables">;

const proposeKey = (project: string) => ["factory-config-propose", project];

export async function readFactoryConfig(project: string): Promise<FactoryConfig> {
  const json = await get(configPath(project));
  if (typeof json.text !== "string" || typeof json.head !== "string" || typeof json.branch !== "string") throw new Error("This daemon gives no factory config.");
  return {
    text: json.text,
    head: json.head,
    branch: json.branch,
    errors: Array.isArray(json.errors) ? json.errors.filter(isProblem) : [],
    ...(json.arbiter_set === true ? { arbiter_set: true } : {}),
    ...(Array.isArray(json.limits) ? { limits: json.limits.filter(isLimit) } : {}),
    ...(Array.isArray(json.merge_notes) ? { merge_notes: json.merge_notes.filter((note: unknown): note is string => typeof note === "string") } : {}),
    ...(isGate(json.gate) ? { gate: json.gate } : {}),
    ...(isReview(json.review) ? { review: json.review } : {}),
    ...(json.review_set === true ? { review_set: true } : {}),
  };
}

async function proposeFactoryConfig(project: string, proposal: Proposal): Promise<ConfigProposed> {
  let answer: Awaited<ReturnType<typeof post>>;
  try {
    answer = await post(configPath(project), proposal);
  } catch {
    throw new ConfigRefusal([unanswered], undefined);
  }
  const { status, json } = answer;
  if (status === 200) {
    if (typeof json.url !== "string" || typeof json.number !== "number") throw new ConfigRefusal([unnamed], status, "may_have_run");
    return { url: json.url, number: json.number };
  }
  const problems = Array.isArray(json.errors) ? json.errors.filter(isProblem) : [];
  const refusal = refusedBy(status, json);
  throw new ConfigRefusal(problems.length > 0 ? problems.map(problemLine) : [refusal.message], status, refusal.reason);
}

export const factoryConfigQuery = (project: string) =>
  queryOptions({
    queryKey: ["factory-config", project],
    queryFn: () => readFactoryConfig(project),
    retry: false,
    gcTime: 0,
    staleTime: Infinity,
    refetchOnMount: "always",
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });

export const useFactoryConfig = (project: string, enabled = true) => useQuery({ ...factoryConfigQuery(project), enabled });

export function FactoryConfigBlock({ project, own, fleet }: { project: Project; own: ProjectFactory | undefined; fleet: FactorySettings }) {
  const read = useFactoryConfig(project.id);
  const block = useRef<HTMLDivElement>(null);
  useLanding(block, "factory-config", readProjectPart);
  return (
    <div ref={block}>
      <InEffect project={project} own={own} fleet={fleet} loaded={read.data} />
      <div data-testid="factory-config-block" data-land={read.isPending ? undefined : projectSpot(project.id, "factory-config")} className="mt-3 border-t border-(--set-border) pt-3">
        <h4 className="text-xs font-semibold tracking-wide text-(--set-muted) uppercase">Factory config</h4>
        {read.isError && (
          <p role="alert" className="mt-2 text-xs text-(--set-err)">
            {read.error.message}
          </p>
        )}
        {read.data ? (
          <ConfigEditor project={project} loaded={read.data} onMoved={() => void read.refetch()} />
        ) : (
          read.isPending && <p className="mt-2 text-xs text-(--set-dim)">Loading…</p>
        )}
      </div>
    </div>
  );
}

const effectTerm = "text-(--set-muted)";
const effectTag = "ml-2 rounded border border-(--set-border) px-1 text-[10px] tracking-wide text-(--set-muted) uppercase";

function InEffect({ project, own, fleet, loaded }: { project: Project; own: ProjectFactory | undefined; fleet: FactorySettings; loaded: FactoryConfig | undefined }) {
  const build = fleet.codex ?? { model: own?.model || fleet.model, effort: own?.effort || fleet.effort };
  const from = { model: !fleet.codex && own?.model ? "project" : "fleet", effort: !fleet.codex && own?.effort ? "project" : "fleet" };
  const heading = useId();
  return (
    <section aria-labelledby={heading} data-testid="in-effect-block" className="mt-1 border-t border-(--set-border) pt-3">
      <h4 id={heading} className="text-xs font-semibold tracking-wide text-(--set-muted) uppercase">
        In effect
      </h4>
      <dl className="mt-2 grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-xs">
        <div className="contents">
          <dt className={effectTerm}>
            <Link to="/settings/$category" params={{ category: "factory" }} className="text-(--set-accent-text) hover:underline">
              Factory
            </Link>
          </dt>
          <dd className="text-(--set-text)">
            <span className="font-mono">{build.model}</span>
            {from.model !== from.effort && <span className={effectTag}>{from.model}</span>}
            <span className="font-mono">{` · ${build.effort}`}</span>
            <span className={effectTag}>{from.effort}</span>
          </dd>
        </div>
        <div className="contents">
          <dt className={effectTerm}>
            <Link to="/settings/$category" params={{ category: "factory" }} className="text-(--set-accent-text) hover:underline">
              Director
            </Link>
          </dt>
          <dd className="text-(--set-text)">
            <span className="font-mono">{`${DIRECTOR_MODEL} · ${own?.effort || fleet.effort}`}</span>
          </dd>
        </div>
        {loaded?.limits?.map((limit) => (
          <div key={limit.key} className="contents">
            <dt className={`${effectTerm} font-mono`}>{limit.key}</dt>
            <dd className="text-(--set-text)">
              <span className="font-mono">{limit.value}</span>
              {limit.default && <span className={effectTag}>default</span>}
            </dd>
          </div>
        ))}
        {loaded && (
          <div className="contents">
            <dt className={effectTerm}>Config</dt>
            <dd>
              {loaded.errors.length === 0 ? (
                <span className="text-(--set-ok)">Loads</span>
              ) : (
                <div className="text-(--set-warn)">
                  <p>This config does not load:</p>
                  <ul aria-label={`Errors in the factory config for ${project.name}`} className="mt-1 space-y-0.5 font-mono">
                    {loaded.errors.map((problem, i) => (
                      <li key={i}>{problemLine(problem)}</li>
                    ))}
                  </ul>
                </div>
              )}
            </dd>
          </div>
        )}
      </dl>
      {loaded?.arbiter_set && (
        <p className="mt-2 text-xs text-(--set-muted)">
          <code>factory.arbiter</code> is ignored. Turn rulings on in Settings → Director.
        </p>
      )}
      {loaded?.merge_notes?.map((note, i) => (
        <p key={i} className="mt-2 text-xs text-(--set-muted)">
          {note}
        </p>
      ))}
    </section>
  );
}

function ConfigEditor({ project, loaded, onMoved }: { project: Project; loaded: FactoryConfig; onMoved: () => void }) {
  const [text, setText] = useState(loaded.text);
  const [seen, setSeen] = useState(loaded);
  const [held, setHeld] = useState<string | undefined>(undefined);
  const [changed, setChanged] = useState<FactoryConfig | undefined>(undefined);
  if (seen !== loaded) {
    setSeen(loaded);
    if (text === seen.text) setText(loaded.text);
    else if (loaded.text !== seen.text) {
      setChanged(loaded);
      setHeld(text);
    }
  }
  const mutationKey = proposeKey(project.id);
  const propose = useMutation({
    mutationKey,
    gcTime: Infinity,
    mutationFn: (proposal: Proposal) => proposeFactoryConfig(project.id, proposal),
    onSuccess: () => {
      setHeld(undefined);
      setChanged(undefined);
    },
    onError: (error) => {
      if (error instanceof ConfigRefusal && error.status === 409 && !error.mayHaveRun) onMoved();
    },
  });
  const proposals = useMutationState<Proposing>({ filters: { mutationKey }, select: ({ state }) => state as Proposing });
  const latest = proposals.at(-1);
  const opened = new Set(proposals.filter((p) => p.status === "success" || mayHaveRun(p.error)).map((p) => p.variables?.text));
  const lasting = latest && (latest.status === "pending" || latest.status === "success" || (latest.status === "error" && mayHaveRun(latest.error)));
  const shown: Proposing | undefined = propose.status !== "idle" ? propose : lasting ? latest : undefined;
  const refusal = shown?.error ? (shown.error instanceof ConfigRefusal ? shown.error.lines : [shown.error.message]) : [];
  return (
    <>
      <textarea
        aria-label={`Factory config for ${project.name}`}
        autoComplete="off"
        spellCheck={false}
        rows={16}
        value={text}
        onChange={(e) => setText(e.target.value)}
        className={`${field} font-mono text-xs`}
      />
      {refusal.length > 0 && (
        <ul role="alert" className="mt-1 space-y-0.5 text-xs text-(--set-err)">
          {refusal.map((line, i) => (
            <li key={i}>{line}</li>
          ))}
        </ul>
      )}
      {changed === loaded && (
        <div className="mt-1 text-xs text-(--set-warn)">
          <p>{`The config on ${loaded.branch} changed since you read it, and your edit does not have those changes. Propose change waits until you edit it again. It now reads:`}</p>
          <pre aria-label={`Factory config on ${loaded.branch}`} className="mt-1 max-h-64 overflow-auto rounded border border-(--set-border) bg-(--set-bg) p-2 font-mono whitespace-pre text-(--set-text)">
            {loaded.text}
          </pre>
        </div>
      )}
      {shown?.status === "success" && shown.data && (
        <p className="mt-1 flex items-center gap-1.5 text-xs text-(--set-text)">
          <span>Pull request opened:</span>
          <PrLink url={shown.data.url} number={shown.data.number} />
        </p>
      )}
      <div className="mt-2 flex justify-end">
        <button
          type="button"
          disabled={text === loaded.text || shown?.status === "pending" || text === held || opened.has(text)}
          onClick={() => propose.mutate({ text, head: loaded.head })}
          className={primaryButton}
        >
          Propose change
        </button>
      </div>
    </>
  );
}
