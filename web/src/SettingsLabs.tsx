import { Link } from "@tanstack/react-router";
import { type FC, type ReactNode, useId, useRef } from "react";
import { type ExperimentKey, experiments, setExperiment, useEnabledExperiments } from "./experiments";
import { lookAtColumn } from "./flow/columnInView";
import { FlaskConicalIcon, GitForkIcon, MonitorIcon } from "./icons";
import { useLanding } from "./landing";
import { spotOn } from "./settingSpots";
import { Page, type PageProps } from "./SettingsRow";
import { Switch } from "./Switch";

const PERSONAL = "text-(--set-personal)";
const LINES = "absolute bg-current";
const DOT = "absolute size-[7px] rounded-full bg-current";

function SampleBox({ issue, title, mark, tone }: { issue: string; title: string; mark: ReactNode; tone: string }) {
  return (
    <div className="flex min-w-0 flex-col justify-center gap-1 rounded-[10px] border border-(--set-border) bg-(--set-card) px-3 py-2.5">
      <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 text-[11px] leading-4">
        <span className="font-flow-mono text-(--set-muted)">{issue}</span>
        <span className={`font-semibold ${tone}`}>{mark}</span>
      </div>
      <p className="text-[13px] leading-[18px] break-words text-(--set-text)">{title}</p>
    </div>
  );
}

function UnlocksDrawing({ tone }: { tone: string }) {
  const ready = (
    <>
      <span className="max-[719px]:hidden">Ready next</span>
      <span className="min-[720px]:hidden">Ready</span>
    </>
  );
  return (
    <>
      <p className="sr-only">Sample: when #2411 API reference access rules finishes, #2424 Publish the API reference and #2427 Test guest access are ready next.</p>
      <div data-drawing aria-hidden="true" className="flex max-[719px]:flex-col min-[720px]:items-center">
        <div className="min-w-0 min-[720px]:flex-1">
          <SampleBox issue="#2411" title="API reference access rules" mark="Up next" tone={PERSONAL} />
        </div>
        <div data-drawing-lines className={`relative shrink-0 min-[720px]:w-[128px] min-[720px]:self-stretch ${tone}`}>
          <div className="absolute inset-0 max-[719px]:hidden">
            <span className="absolute right-9 bottom-1/2 left-2 mb-2 text-center text-[11px] leading-4 font-semibold">After #2411</span>
            <span className={`${LINES} top-1/2 right-7 left-0 h-px`} />
            <span className={`${DOT} top-[calc(50%-3px)] right-[25px]`} />
            <span className={`${LINES} top-[calc(25%-3px)] right-7 bottom-[calc(25%-3px)] w-px`} />
            <span className={`${LINES} top-[calc(25%-3px)] right-0 h-px w-7`} />
            <span className={`${LINES} right-0 bottom-[calc(25%-3px)] h-px w-7`} />
            <span className={`${DOT} top-[calc(25%-6px)] right-0`} />
            <span className={`${DOT} right-0 bottom-[calc(25%-6px)]`} />
          </div>
          <div className="relative flex h-11 items-center pl-7 min-[720px]:hidden">
            <span className={`${LINES} top-0 bottom-0 left-3 w-px`} />
            <span className={`${DOT} top-[calc(50%-3px)] left-[9px]`} />
            <span className="text-[12px] leading-4 font-semibold">When #2411 finishes</span>
          </div>
        </div>
        <div className="flex min-w-0 flex-col min-[720px]:flex-1 min-[720px]:gap-3">
          {[
            { issue: "#2424", title: "Publish the API reference" },
            { issue: "#2427", title: "Test guest access" },
          ].map((box) => (
            <div key={box.issue} className="group/box relative max-[719px]:pb-3 max-[719px]:pl-7 max-[719px]:last:pb-0">
              <div className={`min-[720px]:hidden ${tone}`}>
                <span className={`${LINES} top-0 bottom-0 left-3 w-px group-last/box:bottom-auto group-last/box:h-6`} />
                <span className={`${LINES} top-6 left-3 h-px w-4`} />
                <span className={`${DOT} top-[21px] left-[21px]`} />
              </div>
              <SampleBox {...box} mark={ready} tone={tone} />
            </div>
          ))}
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
  on: string;
  Open: FC<{ filled: boolean }>;
}

function OpenUpNext({ filled }: { filled: boolean }) {
  return (
    <Link
      to="/"
      onClick={() => lookAtColumn("next")}
      className={`flex h-9 shrink-0 items-center justify-center gap-1.5 rounded-md border px-3.5 text-[13px] font-semibold whitespace-nowrap max-[719px]:h-11 max-[719px]:w-full ${filled ? "border-(--set-accent) bg-(--set-accent) text-(--set-on-accent) hover:brightness-110" : "border-(--set-border) text-(--set-text) hover:bg-(--set-raised)"}`}
    >
      Open Up next <span aria-hidden="true">→</span>
    </Link>
  );
}

const faces: Record<ExperimentKey, Face> = {
  unlocks: {
    Icon: GitForkIcon,
    place: "UP NEXT",
    Drawing: UnlocksDrawing,
    off: "Turn on to see the issue names below each blocker in Up next.",
    on: "Open Up next to see the issue names below each blocker.",
    Open: OpenUpNext,
  },
};

function ExperimentCard({ experiment: { key, title, help }, on }: { experiment: (typeof experiments)[number]; on: boolean }) {
  const id = useId();
  const face = faces[key];
  return (
    <section aria-labelledby={id} data-land={key} data-row="" className="flex flex-col gap-4 rounded-[14px] border border-(--set-border) bg-(--set-card) p-6 max-[719px]:p-4">
      <p className={`flex items-center gap-2 text-[11px] leading-4 font-bold tracking-[1px] ${PERSONAL}`}>
        <face.Icon />
        {face.place}
      </p>
      <div className="flex flex-col gap-2">
        <div className="flex items-center gap-4">
          <h3 id={id} className="min-w-0 flex-1 text-[24px] leading-[30px] font-semibold break-words text-(--set-text)">
            {title}
          </h3>
          <div className="flex shrink-0 items-center gap-2.5">
            <span aria-hidden="true" className="text-[13px] font-medium text-(--set-muted)">
              {on ? "On" : "Off"}
            </span>
            <Switch label={title} checked={on} onChange={(next) => setExperiment(key, next)} />
          </div>
        </div>
        <p className="text-[14px] leading-5 text-(--set-muted)">{help}</p>
      </div>
      <div className="flex flex-col gap-3 rounded-[10px] border border-(--set-border) bg-(--set-bg) p-4">
        <p className="text-[11px] leading-4 font-bold tracking-[1px] text-(--set-muted)">PREVIEW</p>
        <face.Drawing tone={on ? "text-(--set-ok-text)" : PERSONAL} />
      </div>
      <div className="flex items-center gap-4 max-[719px]:flex-col max-[719px]:items-stretch">
        <div className="flex min-w-0 flex-1 flex-col gap-0.5 text-[13px] leading-[18px]">
          <p className={`font-semibold ${on ? "text-(--set-ok-text)" : "text-(--set-text)"}`}>{on ? "Preview enabled" : "Off by default"}</p>
          <p className="text-(--set-muted)">{on ? face.on : face.off}</p>
        </div>
        <face.Open filled={on} />
      </div>
    </section>
  );
}

export const SettingsLabs: FC<PageProps> = () => {
  const root = useRef<HTMLDivElement>(null);
  const enabled = useEnabledExperiments();
  useLanding(root, "labs", spotOn("labs"));
  return (
    <div ref={root}>
      <Page
        title="Labs"
        intro="Try new features in this browser. Every experiment starts off and can be turned off at any time."
        action={
          <p className="flex items-center gap-2 text-[13px] text-(--set-muted)">
            <FlaskConicalIcon />
            {`${enabled.length} of ${experiments.length} enabled`}
          </p>
        }
      >
        <div className="flex flex-col gap-4">
          {experiments.map((experiment) => (
            <ExperimentCard key={experiment.key} experiment={experiment} on={enabled.includes(experiment.key)} />
          ))}
          <p className="flex items-start gap-2.5 text-[13px] leading-[18px] text-(--set-muted)">
            <span className="flex h-[18px] shrink-0 items-center">
              <MonitorIcon />
            </span>
            Your choice applies only to this browser. Other people and machines keep their own settings.
          </p>
        </div>
      </Page>
    </div>
  );
};
