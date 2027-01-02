import { Link } from "@tanstack/react-router";
import { useId, type ComponentType, type ReactNode } from "react";
import type { Project } from "./api";
import type { FactoryConfig, ReviewMode } from "./generated/rest";
import type { DirectorSettings, DisputedFindingMode, NeedsInfoMode, ProjectFactory, StuckRetryMode } from "./generated/wire";
import { directorDefaults } from "./directorApi";
import { githubRepo } from "./integrations";
import { projectSpot } from "./landing";
import { problemLine, useFactoryConfig } from "./ProjectFactoryConfig";
import { linkButton } from "./Modal";
import { MERGE_QUEUES } from "./projectFields";
import { councilSeats } from "./settingSpots";
import type { PageProps } from "./SettingsRow";
import { ArrowLeftIcon, ArrowUpRightIcon, ChevronLeftIcon, ChevronRightIcon, FlaskConicalIcon, GitMergeIcon, HammerIcon, InboxIcon, LifeBuoyIcon, ScanEyeIcon, TicketIcon } from "./workflowIcons";

type Words = { value: string; help: string };
type Place = { category: string; hash: string; name: string; text: string };
type Icon = ComponentType<{ className?: string }>;
type Reviewer = { name: "Review Gate" | "Council"; decides: boolean; beside: boolean };

const reviewersOf: Record<ReviewMode, Reviewer[]> = {
  off: [],
  "review-gate": [{ name: "Review Gate", decides: true, beside: false }],
  council: [{ name: "Council", decides: true, beside: false }],
  shadow: [
    { name: "Review Gate", decides: true, beside: false },
    { name: "Council", decides: false, beside: true },
  ],
};

function gateWords({ commands, in_ci }: NonNullable<FactoryConfig["gate"]>): Words {
  if (in_ci) return { value: "CI is the gate", help: "A change goes back to Build when a check fails." };
  return commands === 1
    ? { value: "1 command from .dw/config.yml", help: "A change goes back to Build when it fails." }
    : { value: `${commands} commands from .dw/config.yml`, help: "A change goes back to Build when one fails." };
}

function landWords(own: ProjectFactory | undefined): Words {
  const mode = own?.merge_queue ?? "off";
  const label = MERGE_QUEUES.find((o) => o.value === mode)?.label ?? mode;
  const value = `Merge queue: ${label.charAt(0).toLowerCase()}${label.slice(1)}`;
  if (mode === "off") return { value, help: "A pull request merges without waiting in a queue." };
  return { value, help: own?.release_manager === false ? "The queue's own rules set the order." : "The Release Manager sets the order." };
}

const QUESTION_WORDS: Record<NeedsInfoMode, string> = { draft: "Drafts an answer when a run needs info.", off: "" };
const STUCK_WORDS: Record<StuckRetryMode, string> = {
  draft: "Drafts a retry when a run is stuck on a fault that is not its own.",
  send: "Sends a retry when a run is stuck on a fault that is not its own.",
  off: "",
};
const RULING_WORDS: Record<DisputedFindingMode, string> = { rule: "Rules on a finding a run disputes.", off: "" };

function directorDoes({ needs_info, stuck_retry, disputed_finding }: DirectorSettings): string {
  const stops = needs_info === "draft" && stuck_retry === "draft" ? ["Drafts an answer when a run stops."] : [QUESTION_WORDS[needs_info], STUCK_WORDS[stuck_retry]];
  return [...stops, RULING_WORDS[disputed_finding ?? "off"]].filter(Boolean).join(" ");
}

function recovery(director: DirectorSettings): { words: Words; hash: string } {
  const waits = "A run that stops waits for a person.";
  if (director.paused) return { words: { value: "The Director is paused", help: waits }, hash: "paused" };
  const does = directorDoes(director);
  if (!does) return { words: { value: "The Director is set to do nothing", help: waits }, hash: "needs_info" };
  return { words: { value: "Director", help: `${does} A person can always step in.` }, hash: "paused" };
}

const card = "rounded-xl border border-(--set-border) bg-(--set-card)";
const phoneCard = "max-md:overflow-hidden max-md:rounded-xl max-md:border max-md:border-(--set-border) max-md:bg-(--set-card)";
const plainOnPhone = "max-md:border-0 max-md:bg-transparent max-md:px-0 max-md:hover:bg-transparent";
const deskRow = "md:flex md:gap-4 md:py-[13px] md:pr-5 md:pl-[18px]";
const phoneRow = "max-md:relative max-md:flex max-md:items-center max-md:gap-2.5 max-md:px-[15px] max-md:py-3";
const deskLabel = "md:w-26 md:shrink-0 md:text-[15px] md:font-semibold";
const phoneHeading = "max-md:px-0.5 max-md:pt-1.5 max-md:text-[17px] max-md:font-semibold";
const valueLook = "break-words md:text-[14px] md:leading-[normal] md:font-medium md:text-(--set-text)";
const helpLook = "text-[13px] leading-[normal] text-(--set-muted)";
const phoneTitle = "max-md:text-[15px] max-md:leading-[normal] max-md:font-medium max-md:text-(--set-text)";
const phoneSub = "max-md:text-[12.5px] max-md:leading-[18px] max-md:text-(--set-muted)";

function Go({ to }: { to: Place }) {
  return (
    <Link
      to="/settings/$category"
      params={{ category: to.category }}
      hash={to.hash}
      aria-label={to.name}
      className={`${linkButton} ${plainOnPhone} text-(--set-muted) max-md:h-auto max-md:after:absolute max-md:after:inset-0`}
    >
      <span className="text-(--set-text) max-md:hidden">{to.text}</span>
      <ArrowUpRightIcon className="max-md:hidden" />
      <ChevronRightIcon className="md:hidden" />
    </Link>
  );
}

function Marker({ icon: Drawing }: { icon: Icon }) {
  return (
    <span aria-hidden="true" className="relative flex size-7 shrink-0 items-center justify-center rounded-full border border-(--set-border) bg-(--set-raised) text-(--set-accent-text) max-md:hidden">
      <Drawing />
    </span>
  );
}

function Rail({ part }: { part: "first" | "middle" | "last" }) {
  return <span aria-hidden="true" className={`absolute left-[31.5px] w-px bg-(--set-border) max-md:hidden ${part === "first" ? "top-8 bottom-0" : part === "middle" ? "inset-y-0" : "top-0 h-1/2"}`} />;
}

const Divider = ({ className }: { className: string }) => (
  <div aria-hidden="true" className={className}>
    <div className="h-px bg-(--set-border)" />
  </div>
);

function Stage({ name, icon, words, to, part = "middle", leads = false }: { name: string; icon: Icon; words: Words; to?: Place; part?: "first" | "middle" | "last"; leads?: boolean }) {
  const heading = useId();
  return (
    <section aria-labelledby={heading} className="relative">
      <Rail part={part} />
      {part !== "first" && <Divider className={`pl-[15px] md:pl-[60px] ${leads ? "max-md:hidden" : ""}`} />}
      <div className={`${deskRow} ${phoneRow} md:items-center`}>
        <Marker icon={icon} />
        <div className="min-w-0 max-md:flex max-md:flex-1 max-md:flex-col max-md:gap-[5px] md:contents">
          <h3 id={heading} className={`leading-[normal] text-(--set-text) max-md:text-[15px] max-md:font-medium ${deskLabel}`}>
            {name}
          </h3>
          <div className="min-w-0 md:flex md:flex-1 md:flex-col md:gap-1">
            <p className={`${valueLook} ${phoneSub}`}>{words.value}</p>
            <p className={`${helpLook} max-md:hidden`}>{words.help}</p>
          </div>
        </div>
        {to && <Go to={to} />}
      </div>
    </section>
  );
}

function Alone({ words, to }: { words: Words; to?: Place }) {
  return (
    <div className={`${phoneRow} md:flex md:items-center md:gap-4`}>
      <div className="flex min-w-0 flex-1 flex-col gap-1 max-md:gap-[5px]">
        <p className={`${valueLook} ${phoneTitle}`}>{words.value}</p>
        <p className={`${helpLook} ${phoneSub}`}>{words.help}</p>
      </div>
      {to && <Go to={to} />}
    </div>
  );
}

function ReviewStage({ reviewers, config, council }: { reviewers: Reviewer[]; config: Place; council: Place }) {
  const heading = useId();
  return (
    <section aria-labelledby={heading} className="relative">
      <Rail part="middle" />
      <Divider className="pl-[60px] max-md:hidden" />
      <div className={`${deskRow} max-md:flex max-md:flex-col max-md:gap-3.5 md:items-start`}>
        <Marker icon={ScanEyeIcon} />
        <h3 id={heading} className={`leading-[normal] text-(--set-text) md:flex md:h-7 md:items-center ${deskLabel} ${phoneHeading}`}>
          Review
        </h3>
        <div className={`min-w-0 md:flex-1 ${phoneCard}`}>
          {reviewers.length === 0 ? (
            <Alone words={{ value: "No reviewer", help: "Nobody reviews a change before it lands." }} to={config} />
          ) : (
            <ul>
              {reviewers.map((r, i) => (
                <li key={r.name}>
                  {i > 0 && <Divider className="max-md:pl-[15px]" />}
                  <div className={`${phoneRow} md:flex md:h-[50px] md:items-center md:gap-3`}>
                    <div className="flex min-w-0 flex-1 flex-col gap-[5px] md:gap-[3px]">
                      <p className={`${phoneTitle} text-(--set-text) md:text-[14px] md:leading-[normal] md:font-semibold`}>{r.name}</p>
                      <p className={`${phoneSub} text-(--set-muted) max-md:first-letter:uppercase md:text-[12px] md:leading-[normal]`}>
                        {r.beside ? (
                          <>
                            <span className="max-md:hidden">Built in · </span>runs beside Review Gate
                          </>
                        ) : (
                          "Built in"
                        )}
                      </p>
                    </div>
                    <div className="flex shrink-0 md:mr-[84px] md:w-20">
                      <span data-role={r.decides ? "decides" : "advises"} className={`rounded-[5px] px-2 py-[3px] text-[12px] leading-[normal] font-semibold ${r.decides ? "bg-(--set-accent)/15 text-(--set-accent-text)" : "bg-(--set-raised) text-(--set-muted)"}`}>
                        {r.decides ? "Decides" : "Advises"}
                      </span>
                    </div>
                    <div className="flex shrink-0 justify-end md:w-21">
                      <Go to={{ ...(r.name === "Council" ? council : config), name: `Open ${r.name}`, text: "Open" }} />
                    </div>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
    </section>
  );
}

function Notice({ to, lines, listed }: { to?: Place; lines: string[]; listed: boolean }) {
  return (
    <div className="relative">
      <Rail part="middle" />
      <Divider className="pl-[60px] max-md:hidden" />
      <div role="alert" className={`${phoneCard} px-[15px] py-3 text-[13px] leading-[18px] text-(--set-text) md:flex md:items-center md:gap-4 md:py-[13px] md:pr-5 md:pl-[62px]`}>
        <div className="min-w-0 flex-1">
          <p className="font-medium">The factory config cannot be read, so the gate and the reviewers are not shown.</p>
          {!listed ? (
            <p className="mt-1 break-words text-(--set-err)">{lines[0]}</p>
          ) : (
            <ul className="mt-1 space-y-0.5 text-(--set-err)">
              {lines.map((line, i) => (
                <li key={i} className="break-words">
                  {line}
                </li>
              ))}
            </ul>
          )}
        </div>
        {to && (
          <Link to="/settings/$category" params={{ category: to.category }} hash={to.hash} className={`${linkButton} text-(--set-text) max-md:mt-3`}>
            {to.text}
            <ArrowUpRightIcon className="text-(--set-muted)" />
          </Link>
        )}
      </div>
    </div>
  );
}

function Frame({ name, title, trail, back, children }: { name: string; title: ReactNode; trail: ReactNode; back: { name: string; hash?: string }; children: ReactNode }) {
  return (
    <section aria-label={name} className="flex flex-col gap-5 max-md:gap-3.5">
      <header className="flex items-center gap-4 max-md:flex-col max-md:items-start max-md:gap-3.5">
        <div className="flex min-w-0 flex-1 flex-col gap-[7px] max-md:px-0.5">
          <h2 className="text-[22px] leading-[normal] font-semibold break-words text-(--set-text) max-md:text-[26px]">
            {title}
          </h2>
          <p className="text-[13px] leading-[normal] text-(--set-muted) max-md:text-[14px] max-md:leading-[20px]">{trail}</p>
        </div>
        <Link
          to="/settings/$category"
          params={{ category: "projects" }}
          hash={back.hash}
          aria-label={`Back to ${back.name}`}
          className={`${linkButton} ${plainOnPhone} max-w-full max-md:order-first max-md:h-[26px] max-md:gap-1 max-md:text-[14px] max-md:text-(--set-accent-text) md:max-w-[50%] md:text-(--set-text)`}
        >
          <ArrowLeftIcon className="text-(--set-muted) max-md:hidden" />
          <ChevronLeftIcon className="md:hidden" />
          <span className="truncate">
            <span className="max-md:hidden">Back to </span>
            {back.name}
          </span>
        </Link>
      </header>
      {children}
    </section>
  );
}

export function ProjectWorkflow({ state, projectId }: PageProps & { projectId: string }) {
  const project = state.settings.projects.find((p) => p.id === projectId);
  if (project) return <Workflow key={project.id} project={project} state={state} />;
  return (
    <Frame name="Workflow" title="Workflow" trail={state.synced ? `No project ${projectId} in this fleet` : "Loading…"} back={{ name: "Projects" }}>
      {null}
    </Frame>
  );
}

function Workflow({ project, state }: { project: Project; state: PageProps["state"] }) {
  const repo = githubRepo(project.repo);
  const read = useFactoryConfig(project.id, repo !== undefined);
  const own = state.settings.project_factory?.[project.id];
  const config: Place = { category: "projects", hash: projectSpot(project.id, "factory-config"), name: "Factory config", text: "Factory config" };
  const seat = councilSeats(state.settings.council)[0]!;
  const council: Place = { category: "council-gate", hash: `${seat.id}_agent`, name: "Open Council", text: "Open" };
  const gate = read.data?.gate;
  const reviewers = read.data?.review && reviewersOf[read.data.review];
  const recover = recovery({ ...(state.settings.director ?? directorDefaults), ...own?.director_responses });
  const known = !read.isError && gate !== undefined && reviewers !== undefined;
  const refusal = !repo ? ["The repository is not on GitHub."] : read.isError ? [read.error.message] : read.data?.errors.length ? read.data.errors.map(problemLine) : ["This daemon does not say what the gate and the review run."];
  const problems = read.data !== undefined && !read.isError && read.data.errors.length > 0;
  return (
    <Frame
      name={`${project.name} · Workflow`}
      title={
        <>
          <span className="max-md:hidden">{`${project.name} · `}</span>Workflow
        </>
      }
      trail={
        <>
          <span className="max-md:hidden">
            <Link to="/settings/$category" params={{ category: "projects" }} className="hover:underline">
              Projects
            </Link>
            {` / ${project.name} / `}
          </span>
          What runs on each ticket, in order
        </>
      }
      back={{ name: project.name, hash: projectSpot(project.id) }}
    >
      <div className="flex flex-col max-md:gap-3.5 md:overflow-hidden md:rounded-xl md:border md:border-(--set-border) md:bg-(--set-card)">
        <div className={phoneCard}>
          <Stage name="Intake" icon={InboxIcon} part="first" words={{ value: "Approval, triage", help: "A person asked for the work, and it can be built." }} />
          <Stage name="Build" icon={HammerIcon} words={{ value: own?.builder || "factory-build", help: "The skill that opens the pull request." }} to={{ category: "projects", hash: projectSpot(project.id, "build-workflow"), name: "Change build workflow", text: "Change" }} />
          {known && <Stage name="Gate" icon={FlaskConicalIcon} words={gateWords(gate)} to={config} />}
        </div>
        {known ? (
          <ReviewStage reviewers={reviewers} config={config} council={council} />
        ) : repo && read.isPending ? (
          <div className="relative">
            <Rail part="middle" />
            <Divider className="pl-[60px] max-md:hidden" />
            <p role="status" className="px-0.5 text-[13px] leading-[18px] text-(--set-muted) md:py-[13px] md:pr-5 md:pl-[62px]">
              Reading the factory config…
            </p>
          </div>
        ) : (
          <Notice lines={refusal} listed={problems} to={repo && config} />
        )}
        <p aria-hidden="true" className={`leading-[normal] text-(--set-text) md:hidden ${phoneHeading}`}>
          After review
        </p>
        <div className={phoneCard}>
          <Stage name="Land" icon={GitMergeIcon} leads words={landWords(own)} to={{ category: "projects", hash: projectSpot(project.id, "merge-queue"), name: "Run settings", text: "Run settings" }} />
          <Stage name="Recover" icon={LifeBuoyIcon} part="last" words={recover.words} to={{ category: "director", hash: recover.hash, name: "Director", text: "Director" }} />
        </div>
      </div>
      <Issues words={repo ? { value: "GitHub Issues", help: `The issues of ${repo.owner}/${repo.repo} on GitHub.` } : { value: "No issues", help: "The repository is not on GitHub." }} />
    </Frame>
  );
}

function Issues({ words }: { words: Words }) {
  const heading = useId();
  return (
    <section aria-labelledby={heading} className={`max-md:flex max-md:flex-col max-md:gap-3.5 md:flex md:items-center md:gap-4 md:py-4 md:pr-5 md:pl-[18px] ${card} max-md:rounded-none max-md:border-0 max-md:bg-transparent`}>
      <Marker icon={TicketIcon} />
      <h3 id={heading} className={`leading-[normal] text-(--set-text) ${deskLabel} ${phoneHeading}`}>
        Issues
      </h3>
      <div className={`min-w-0 md:flex-1 ${phoneCard}`}>
        <Alone words={words} />
      </div>
    </section>
  );
}
