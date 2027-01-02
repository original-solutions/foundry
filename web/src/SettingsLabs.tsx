import { Link } from "@tanstack/react-router";
import { type FC, type ReactNode, useContext, useEffect, useId, useRef, useState } from "react";
import { Refusal } from "./accountParts";
import type { Project } from "./api";
import { type ExperimentKey, experiments, setExperiment, useEnabledExperiments } from "./experiments";
import { issueShown } from "./factory";
import { lookAtColumn } from "./flow/columnInView";
import { filterBoard, useFlowFilter } from "./flow/filter";
import { BUILDING_SHOWN, type FlowCard } from "./flow/place";
import { namesOf } from "./flow/Unlocked";
import { firstNamed, useShownGroups } from "./flow/UpNext";
import { FlowBoardContext } from "./flow/useFlowBoard";
import { ArrowRightIcon, CloseIcon, FlaskConicalIcon, GitForkIcon, MonitorIcon, MousePointerClickIcon } from "./icons";
import { setDetailedSessions } from "./labsApi";
import { useLanding } from "./landing";
import { MD, useMediaQuery } from "./media";
import { filledLinkButton, linkButton } from "./Modal";
import { type Access, actingCoordinator, settingAccess } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { detailedSessionsCopy, spotOn } from "./settingSpots";
import { Page, type PageProps } from "./SettingsRow";
import { Switch } from "./Switch";

const PERSONAL = "text-(--set-personal)";
const HEAD = "[&>section>header]:-mt-px [&>section>header]:items-start [&>section>header>div:first-child]:gap-2.5 [&>section>header+div]:mt-0 [&>section>header_h2]:text-[26px] [&>section>header_h2]:font-bold [&>section>header_h2+p]:text-[15px] [&>section>header_h2+p]:leading-[normal] max-[719px]:[&>section>header_h2+p]:text-[14px]";
const CARD = "rounded-[14px] border border-(--set-border) bg-(--set-card) px-[29px] pt-[27px] leading-[normal] max-[719px]:px-[15px] max-[719px]:pt-[17px] max-[719px]:pb-4";
const LINE = "absolute rounded-[1px] bg-current";
const JUNCTION = "absolute size-2 rounded-full bg-current";
const DOTS = "absolute inset-0 bg-size-[17px_17px] bg-position-[0_0] @min-[700px]:bg-position-[0_6px]";

function DotGrid() {
  return (
    <div aria-hidden="true" className="pointer-events-none absolute inset-0 opacity-25">
      <div className={`${DOTS} bg-[radial-gradient(circle_at_9.5px_50%,var(--set-muted)_0.6px,transparent_0.6px)] mask-[radial-gradient(circle_190px,black_100%,transparent)] @min-[700px]:mask-[radial-gradient(circle_384px,black_100%,transparent)]`} />
      <div className={`${DOTS} bg-[radial-gradient(circle_at_8.5px_50%,var(--set-muted)_0.6px,transparent_0.6px)] mask-[radial-gradient(circle_82px,black_100%,transparent)] @min-[700px]:mask-[radial-gradient(circle_165px,black_100%,transparent)]`} />
    </div>
  );
}

function SampleBox({ issue, title, mark, tone }: { issue: string; title: string; mark: ReactNode; tone: string }) {
  return (
    <div
      data-sample={issue}
      className="min-h-[78px] min-w-0 rounded-[10px] border border-(--set-border) bg-(--set-card) px-[11px] pt-[9px] pb-2 leading-[normal] @min-[700px]:min-h-[99px] @min-[700px]:px-4 @min-[700px]:pt-[14px]"
    >
      <div className="flex items-baseline justify-between gap-2">
        <span className="font-flow-mono text-[12px] text-(--set-muted) @min-[700px]:text-[14px]">{issue}</span>
        <span className={`min-w-20 text-[11px] font-semibold @min-[700px]:min-w-0 @min-[700px]:text-[13px] @min-[1000px]:w-[105px] ${tone}`}>{mark}</span>
      </div>
      <p className="mt-3 text-[13px] font-semibold break-words text-(--set-text) @min-[700px]:mt-[19px] @min-[700px]:text-[16px]">{title}</p>
    </div>
  );
}

function UnlocksDrawing({ tone }: { tone: string }) {
  const ready = (
    <>
      <span className="@max-[700px]:hidden">Ready next</span>
      <span className="@min-[700px]:hidden">Ready</span>
    </>
  );
  return (
    <>
      <p className="sr-only">Sample: when #2411 API reference access rules finishes, #2424 Publish the API reference and #2427 Test guest access are ready next.</p>
      <div data-drawing aria-hidden="true" className="relative flex flex-col leading-[normal] @min-[700px]:flex-row @min-[700px]:items-center">
        <div className="min-w-0 @min-[700px]:-mt-px @min-[700px]:flex-[335]">
          <SampleBox issue="#2411" title="API reference access rules" mark="Up next" tone={PERSONAL} />
        </div>
        <div data-drawing-lines className={`relative shrink-0 [--bend:33px] @min-[700px]:-mr-[5px] @min-[700px]:w-[133px] @min-[700px]:self-stretch @min-[1000px]:w-[242px] @min-[1000px]:[--bend:117px] ${tone}`}>
          <div className="absolute inset-0 @max-[700px]:hidden">
            <span className="absolute bottom-1/2 left-[13px] mb-[17px] text-[13px] whitespace-nowrap text-(--set-muted)">After #2411</span>
            <span className={`${LINE} top-[calc(50%-1px)] right-(--bend) left-0 h-0.5`} />
            <span className={`${LINE} top-[calc(25%-9px)] right-(--bend) bottom-[calc(25%-9px)] w-0.5`} />
            <span className={`${LINE} top-[calc(25%-9px)] right-[5px] left-[calc(100%-var(--bend)-1px)] h-0.5`} />
            <span className={`${LINE} right-[5px] bottom-[calc(25%-10px)] left-[calc(100%-var(--bend)-1px)] h-0.5`} />
            <span className={`${JUNCTION} top-[calc(50%-4px)] right-[calc(var(--bend)-3px)]`} />
            <span className={`${JUNCTION} top-[calc(25%-12px)] right-[2px]`} />
            <span className={`${JUNCTION} right-[2px] bottom-[calc(25%-13px)]`} />
          </div>
          <div className="relative h-[68px] @min-[700px]:hidden">
            <span className={`${LINE} top-0 bottom-0 left-6 w-0.5`} />
            <span className="absolute top-[22px] left-[42px] text-[13px] whitespace-nowrap text-(--set-muted)">When #2411 finishes</span>
          </div>
        </div>
        <div className="flex min-w-0 flex-col @min-[700px]:flex-[352] @min-[700px]:gap-[34px]">
          {[
            { issue: "#2424", title: "Publish the API reference" },
            { issue: "#2427", title: "Test guest access" },
          ].map((box) => (
            <div key={box.issue} className="group/box relative @max-[700px]:pb-[30px] @max-[700px]:pl-[50px] @max-[700px]:last:pb-0">
              <div className={`@min-[700px]:hidden ${tone}`}>
                <span className={`${LINE} top-0 bottom-0 left-6 w-0.5 group-last/box:bottom-auto group-last/box:h-10`} />
                <span className={`${LINE} top-[39px] left-6 h-0.5 w-7`} />
                <span className={`${JUNCTION} top-9 left-[21px]`} />
              </div>
              <SampleBox {...box} mark={ready} tone={tone} />
            </div>
          ))}
        </div>
      </div>
    </>
  );
}

const WORDS = "h-1.5 rounded-full bg-(--set-border)";

function SampleColumn({ cards }: { cards: number }) {
  return (
    <div className="flex min-w-0 flex-1 flex-col gap-2 self-stretch @min-[700px]:gap-3">
      <span className={`${WORDS} w-2/3`} />
      {Array.from({ length: cards }, (_, at) => (
        <div key={at} className="flex flex-col gap-2 rounded-lg border border-(--set-border) bg-(--set-card) px-2 py-2.5 @min-[700px]:px-3 @min-[700px]:py-3.5">
          <span className={`${WORDS} w-1/2`} />
          <span className={`${WORDS} w-full`} />
        </div>
      ))}
    </div>
  );
}

function ClickAwayDrawing({ tone }: { tone: string }) {
  return (
    <>
      <p className="sr-only">Sample: a click on empty space between the board's columns closes the peek at #2411 API reference access rules.</p>
      <div data-drawing aria-hidden="true" className="relative flex items-stretch gap-3 leading-[normal] @min-[700px]:gap-8">
        <div className="flex min-w-0 flex-1 items-center gap-2 @min-[700px]:gap-4">
          <SampleColumn cards={2} />
          <span data-drawing-click className={`grid size-9 shrink-0 place-items-center rounded-full border-2 border-current @min-[700px]:size-12 ${tone}`}>
            <MousePointerClickIcon size="size-[18px] @min-[700px]:size-6" />
          </span>
          <SampleColumn cards={1} />
        </div>
        <div className="flex w-[118px] shrink-0 flex-col rounded-[10px] border border-dashed border-(--set-border) bg-(--set-card) px-[11px] pt-[9px] pb-3 @min-[700px]:w-[38%] @min-[700px]:px-4 @min-[700px]:pt-[14px]">
          <div className="flex items-center justify-between gap-2 text-(--set-muted)">
            <span className="font-flow-mono text-[12px] @min-[700px]:text-[14px]">#2411</span>
            <span className={tone}>
              <CloseIcon />
            </span>
          </div>
          <p className="mt-3 text-[13px] font-semibold break-words text-(--set-text) @min-[700px]:text-[16px]">API reference access rules</p>
          <span className={`${WORDS} mt-4 w-full`} />
          <span className={`${WORDS} mt-2 w-2/3`} />
        </div>
      </div>
    </>
  );
}

interface Face {
  Icon: FC<{ size?: string }>;
  place: string;
  Drawing: FC<{ tone: string }>;
  off: string;
  On: FC<{ projects: Project[] }>;
  Open: FC<{ on: boolean; projects: Project[] }>;
}

function useFirstNamed(projects: Project[]): Pick<FlowCard, "column" | "issue"> | undefined {
  const all = useContext(FlowBoardContext);
  const filter = useFlowFilter();
  const phone = !useMediaQuery(MD, true);
  const shown = useShownGroups();
  if (!all) return undefined;
  const { columns } = filterBoard(all, filter);
  const started = [...columns.building.slice(0, BUILDING_SHOWN), ...columns.gate, ...columns.merge, ...columns.need];
  return firstNamed(columns.next, projects, { phone, open: false, shown }) ?? started.find((card) => namesOf(card, all.columns.next, projects).length > 0);
}

function UnlocksOn({ projects }: { projects: Project[] }) {
  const issue = useFirstNamed(projects)?.issue;
  return <>{issue === undefined ? "Open the board to see the issue names below each blocker." : `Open the board to see the issues under ${issueShown(issue)}.`}</>;
}

function BoardLink({ filled, onClick, children }: { filled: boolean; onClick?: () => void; children: string }) {
  return (
    <Link
      to="/"
      onClick={onClick}
      className={`${filled ? filledLinkButton : `${linkButton} text-(--set-text)`} h-11! min-w-[182px] gap-2.5! rounded-lg! text-[14px]! max-[719px]:w-full`}
    >
      {children}
      <ArrowRightIcon />
    </Link>
  );
}

function OpenBoard({ on, projects }: { on: boolean; projects: Project[] }) {
  const named = useFirstNamed(projects)?.column;
  const column = on && named ? named : "next";
  return (
    <BoardLink filled={on} onClick={() => lookAtColumn(column)}>
      Open the board
    </BoardLink>
  );
}

const faces: Record<ExperimentKey, Face> = {
  unlocks: {
    Icon: GitForkIcon,
    place: "UP NEXT",
    Drawing: UnlocksDrawing,
    off: "Turn on to see the issue names below each blocker on the board.",
    On: UnlocksOn,
    Open: OpenBoard,
  },
  clickAway: {
    Icon: MousePointerClickIcon,
    place: "BOARD",
    Drawing: ClickAwayDrawing,
    off: "Turn on to close a card's peek by clicking empty space on the board.",
    On: () => "Click empty space on the board to close a card's peek.",
    Open: ({ on }) => <BoardLink filled={on}>Open the board</BoardLink>,
  },
};

function CardHead({ id, title, help, on, heading: Heading = "h3", disabled, pending, onChange }: { id: string; title: string; help: string; on: boolean; heading?: "h3" | "h4"; disabled?: boolean; pending?: boolean; onChange: (on: boolean) => void }) {
  return (
    <>
      <div className="mt-[5px] mr-0.5 flex items-start gap-4 max-[719px]:mt-2 max-[719px]:mr-0">
        <Heading id={id} className="mt-4 min-w-0 flex-1 text-[24px] break-words text-(--set-text) max-[719px]:mt-[9px] max-[719px]:text-[19px]">
          {title}
        </Heading>
        <div className="flex shrink-0 items-center gap-2.5">
          <span aria-hidden="true" className={`mb-0.5 w-6 text-[15px] whitespace-nowrap ${on ? "text-(--set-ok-text)" : "text-(--set-muted)"}`}>
            {on ? "On" : "Off"}
          </span>
          <Switch label={title} tone="experiment" checked={on} disabled={disabled} pending={pending} onChange={onChange} />
        </div>
      </div>
      <p className="mt-[15px] text-[15px] text-(--set-muted) max-[719px]:mt-4 max-[719px]:text-[14px]">{help}</p>
    </>
  );
}

function ExperimentCard({ experiment: { key, title, help }, on, projects }: { experiment: (typeof experiments)[number]; on: boolean; projects: Project[] }) {
  const id = useId();
  const face = faces[key];
  return (
    <section aria-labelledby={id} data-land={key} data-row="" className={`${CARD} pb-12`}>
      <p className={`flex h-[18px] items-center gap-2 font-flow-mono text-[12px] font-bold ${PERSONAL}`}>
        <face.Icon size="size-[18px]" />
        {face.place}
      </p>
      <CardHead id={id} title={title} help={help} on={on} onChange={(next) => setExperiment(key, next)} />
      <div
        data-testid="labs-preview"
        className="@container relative mt-[34px] overflow-hidden rounded-[10px] border border-(--set-border) bg-(--set-bg) max-[719px]:mt-[29px]"
      >
        <DotGrid />
        <p className="absolute top-[14px] left-[15px] font-flow-mono text-[12px] font-semibold text-(--set-muted) @min-[700px]:top-[19px] @min-[700px]:left-[23px]">PREVIEW</p>
        <div className="px-[13px] pt-[49px] pb-[45px] @min-[700px]:pt-11 @min-[700px]:pr-[60px] @min-[700px]:pb-[42px] @min-[700px]:pl-[54px]">
          <face.Drawing tone={on ? "text-(--set-ok-text)" : PERSONAL} />
        </div>
      </div>
      <div className="mt-[34px] flex items-start gap-4 max-[719px]:mt-[19px] max-[719px]:flex-col max-[719px]:items-stretch max-[719px]:gap-[13px]">
        <div className="min-w-0 flex-1">
          <p className={`text-[15px] ${on ? "text-(--set-ok-text)" : "text-(--set-text)"}`}>{on ? "Preview enabled" : "Off by default"}</p>
          <p className="mt-[11px] text-[14px] text-(--set-muted) max-[719px]:mt-1.5 max-[719px]:text-[13px]">{on ? <face.On projects={projects} /> : face.off}</p>
        </div>
        <div className="mt-2 flex max-[719px]:mt-0">
          <face.Open on={on} projects={projects} />
        </div>
      </div>
    </section>
  );
}

interface Saving {
  pressed?: boolean;
  sent?: { value: boolean; seq: number };
  error?: string;
}

function useDetailedSessions(fleet: boolean, seq: number) {
  const [saving, setSaving] = useState<Saving>({});
  const latest = useRef(seq);
  const awaited = useRef<{ value: boolean; since: number; arrived: boolean }>(undefined);
  useEffect(() => {
    latest.current = seq;
    const edit = awaited.current;
    if (edit && seq > edit.since && fleet === edit.value) edit.arrived = true;
  }, [fleet, seq]);
  const choose = async (on: boolean) => {
    const edit = { value: on, since: seq, arrived: false };
    awaited.current = edit;
    setSaving({ sent: saving.sent, pressed: on });
    try {
      await setDetailedSessions(on);
      setSaving(edit.arrived ? {} : { sent: { value: on, seq: latest.current } });
    } catch (e) {
      setSaving({ sent: saving.sent, error: e instanceof Error ? e.message : "Detailed sessions was not saved." });
    }
  };
  const sent = saving.sent?.seq === seq ? saving.sent.value : undefined;
  return { on: saving.pressed ?? sent ?? fleet, pending: saving.pressed !== undefined, error: saving.error, choose };
}

function EveryMachine({ fleet, seq, access }: { fleet: boolean; seq: number; access: Access }) {
  const id = useId();
  const { on, pending, error, choose } = useDetailedSessions(fleet, seq);
  return (
    <section aria-labelledby={id} className="mt-7 flex flex-col gap-4 max-[719px]:mt-4">
      <h3 id={id} className="text-[18px] leading-[normal] font-semibold text-(--set-text)">
        On every machine
      </h3>
      <section aria-labelledby={`${id}-card`} data-land={detailedSessionsCopy.key} data-row="" className={`${CARD} pb-[27px]`}>
        <CardHead id={`${id}-card`} title={detailedSessionsCopy.label} help={detailedSessionsCopy.help} on={on} heading="h4" disabled={!access.editable} pending={pending} onChange={(next) => void choose(next)} />
        <p className="mt-[11px] text-[14px] text-(--set-muted) max-[719px]:mt-1.5 max-[719px]:text-[13px]">Applies to every machine and to Claude sessions started from now on. Sessions already running don’t change.</p>
        <LockedReason reason={access.editable ? undefined : access.reason} className="mt-[11px]" />
        {error && <Refusal message={error} className="mt-[11px]" />}
      </section>
    </section>
  );
}

export const SettingsLabs: FC<PageProps> = ({ state, machines, here }) => {
  const root = useRef<HTMLDivElement>(null);
  const enabled = useEnabledExperiments();
  useLanding(root, "labs", spotOn("labs"));
  return (
    <div ref={root} className={HEAD}>
      <Page
        title="Labs"
        intro="Try new features before they change Foundry for everyone. Every experiment starts off and can be turned off at any time."
        action={
          <p className="mt-[7px] flex w-[147px] items-center gap-2.5 text-[14px] leading-[normal] text-(--set-muted)">
            <span className="mt-0.5 text-(--set-personal)">
              <FlaskConicalIcon size="size-[17px]" />
            </span>
            {`${enabled.length} of ${experiments.length} enabled`}
          </p>
        }
      >
        <div className="mt-[41px] flex flex-col gap-4 max-[719px]:mt-[27px]">
          {experiments.map((experiment) => (
            <ExperimentCard key={experiment.key} experiment={experiment} on={enabled.includes(experiment.key)} projects={state.settings.projects} />
          ))}
          <p className="mt-[18px] flex items-start gap-[11px] pl-px text-[14px] leading-[normal] text-(--set-muted) max-[719px]:mt-0">
            <span className="shrink-0">
              <MonitorIcon size="size-[18px]" />
            </span>
            Your choice applies only to this browser. Other people and machines keep their own settings.
          </p>
          <EveryMachine
            fleet={state.settings.detailed_sessions === true}
            seq={state.settings.seq}
            access={settingAccess("detailed_sessions", actingCoordinator(machines, here), state.protocols, state.protocol)}
          />
        </div>
      </Page>
    </div>
  );
};
