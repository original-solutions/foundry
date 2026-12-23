import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type KeyboardEvent, type PointerEvent, useRef, useState } from "react";
import type { SessionState } from "../api";
import { addsSteps, sessionGlyph } from "../labels";
import { gone, pollEvery, readAgainOnlyOnChange, useRereadTrailsOnChange } from "../poll";
import { useNow } from "../StepsPanel";
import { agoText, clock, took } from "../trail";
import { STEPS_EVERY, trailQuery } from "../trailRead";
import { LANE_NAMES, nearest, type Rhythm, rhythmOf, sameStep, type Step, type StepLane } from "./rhythm";

const MONO = "font-flow-mono text-[11px] leading-[normal]";

const WAITING: Rhythm["lanes"] = (["read", "edit", "run"] as const).map((key) => ({ key, name: LANE_NAMES[key] }));

const wordOf = (step: Step) => (step.lane === undefined ? "Prompt" : LANE_NAMES[step.lane]);

function when(step: Step, last: boolean, now: number): string {
  const said: string[] = [];
  if (step.next === "now") said.push("Now", `started ${agoText(step.mark.at, now)}`);
  else {
    if (last) said.push("Last step");
    said.push(clock(step.mark.at));
    if (step.lasted !== undefined) said.push(`${step.next === "end" ? "turn ended" : "next step"} ${took(step.lasted)} later`);
  }
  if (step.of > 1) said.push(`${step.lane === "edit" ? "edit" : "run"} ${step.nth} of ${step.of}`);
  return said.join(" · ");
}

function Track({ steps, bands, shown, lane }: { steps: Step[]; bands: Rhythm["bands"]; shown?: Step; lane: StepLane }) {
  return (
    <span className="relative block h-3.5">
      {bands.map((band, i) => (
        <span key={i} data-band className="absolute inset-y-0 rounded-[2px] bg-(--flow-raised)" style={{ left: `${band.left}%`, width: `${band.width}%` }} />
      ))}
      {steps
        .filter((step) => step.lane === lane)
        .map((step) => {
          const here = step === shown;
          const same = shown !== undefined && (here || sameStep(step, shown));
          return <span key={step.key} data-step data-same={same || undefined} className={`absolute rounded-full ${here ? "-inset-y-0.5 z-10 w-1 -translate-x-1/2 bg-(--flow-accent)" : same ? "inset-y-0 w-[3px] -translate-x-1/2 bg-(--flow-accent)" : "inset-y-0.5 w-0.5 -translate-x-1/2 bg-(--flow-muted)"}`} style={{ left: `${step.left}%` }} />;
        })}
    </span>
  );
}

function LaneNames({ lanes }: { lanes: Rhythm["lanes"] }) {
  return (
    <span aria-hidden className="flex w-14 shrink-0 flex-col gap-1">
      {lanes.map((lane) => (
        <span key={lane.key} data-lane-name className="flex h-3.5 items-center justify-between text-[11px] leading-none text-(--flow-muted)">
          {`${lane.name} `}
          {lane.count !== undefined && <span className="font-flow-mono text-(--flow-text)">{lane.count}</span>}
        </span>
      ))}
    </span>
  );
}

function Scrubber({ rhythm, busy, stale, now }: { rhythm: Rhythm; busy: boolean; stale: boolean; now: number }) {
  const { steps, lanes, bands } = rhythm;
  const [picked, setPicked] = useState<string>();
  const strip = useRef<HTMLDivElement>(null);
  const latest = steps.length - 1;
  const found = picked === undefined ? -1 : steps.findIndex((s) => s.key === picked);
  const at = found < 0 ? latest : found;
  const shown = steps[at];
  const pick = (i: number) => setPicked(i >= latest ? undefined : steps[Math.max(i, 0)].key);
  const follow = (event: PointerEvent<HTMLDivElement>) => {
    if (event.pointerType !== "mouse" && event.buttons === 0) return;
    const box = event.currentTarget.getBoundingClientRect();
    if (box.width > 0) pick(nearest(steps, ((event.clientX - box.left) / box.width) * 100));
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    const to = { ArrowLeft: at - 1, ArrowDown: at - 1, ArrowRight: at + 1, ArrowUp: at + 1, Home: 0, End: latest }[event.key];
    if (to === undefined) return;
    event.preventDefault();
    pick(to);
  };
  const said = when(shown, at === latest, now);
  const { longest } = rhythm;
  return (
    <>
      <div data-readout className="flex min-w-0 flex-col gap-1 leading-[normal]">
        <p className="flex min-w-0 items-baseline gap-2">
          <span className={`shrink-0 text-[12px] font-semibold ${at === latest && busy ? "text-(--flow-accent-text)" : "text-(--flow-muted)"}`}>{wordOf(shown)}</span>
          <span title={shown.text} className="min-w-0 truncate font-flow-mono text-[12px] text-(--flow-text)">
            {shown.text}
          </span>
        </p>
        <p className="flex gap-2 text-[11px] text-(--flow-muted)">
          <span>{said}</span>
          {stale && <span className="ml-auto shrink-0 text-(--flow-warn)">Could not read newer steps</span>}
        </p>
      </div>
      <div className="flex gap-3">
        <LaneNames lanes={lanes} />
        <div
          ref={strip}
          role="slider"
          tabIndex={0}
          aria-label="Steps, by time"
          aria-valuemin={1}
          aria-valuemax={steps.length}
          aria-valuenow={at + 1}
          aria-valuetext={`${wordOf(shown)} ${shown.text}, ${said}`}
          onKeyDown={onKeyDown}
          onPointerDown={follow}
          onPointerMove={follow}
          onPointerLeave={(event) => {
            if (event.pointerType === "mouse" && document.activeElement !== event.currentTarget) setPicked(undefined);
          }}
          onBlur={() => setPicked(undefined)}
          className="relative flex min-w-0 flex-1 cursor-pointer touch-pan-y flex-col gap-1 rounded-[3px] outline-offset-4"
        >
          {steps
            .filter((step) => step.lane === undefined)
            .map((step) => (
              <span key={step.key} data-prompt className={`absolute -inset-y-1 w-px ${step === shown ? "bg-(--flow-accent)" : "bg-(--flow-dim)"}`} style={{ left: `${step.left}%` }} />
            ))}
          {lanes.map((lane) => (
            <Track key={lane.key} lane={lane.key} steps={steps} bands={bands} shown={shown} />
          ))}
        </div>
      </div>
      <div className={`flex items-center gap-3 pl-17 text-(--flow-dim) ${MONO}`}>
        <span>{clock(rhythm.from)}</span>
        {longest && (
          <button
            type="button"
            onClick={() => {
              strip.current?.focus();
              setPicked(longest.key);
            }}
            className="mx-auto min-w-0 cursor-pointer truncate font-flow text-(--flow-muted) hover:text-(--flow-text) hover:underline max-md:py-2"
          >
            {`Longest step ${took(longest.lasted ?? 0)}: ${longest.text}`}
          </button>
        )}
        <span className={longest ? undefined : "ml-auto"}>{busy ? "now" : clock(rhythm.to)}</span>
      </div>
    </>
  );
}

export function StepsPart({ session, state }: { session: string; state: SessionState }) {
  const client = useQueryClient();
  const glyph = sessionGlyph[state];
  const busy = addsSteps.includes(glyph);
  const { data, error, isPending } = useQuery({
    ...trailQuery(session),
    ...readAgainOnlyOnChange(client, trailQuery(session).queryKey),
    refetchInterval: pollEvery(STEPS_EVERY, busy),
    retry: false,
  });
  useRereadTrailsOnChange(`${session}=${glyph}`);
  const now = useNow();
  const rhythm = data && rhythmOf(data, busy, now);
  const failed = data === undefined && error !== null && !gone(error);
  if (!isPending && !rhythm && !failed) return null;
  return (
    <section aria-label="What it has done" aria-busy={isPending || undefined} className="flex flex-col gap-2.5 border-b border-(--flow-border) px-3 py-2.5">
      {rhythm ? (
        <Scrubber rhythm={rhythm} busy={busy} stale={error !== null} now={now} />
      ) : failed ? (
        <p className="text-xs leading-4 text-(--flow-warn)">Could not read its steps</p>
      ) : (
        <div aria-hidden className="flex flex-col gap-2.5">
          <span className="h-[33px]" />
          <div className="flex gap-3">
            <LaneNames lanes={WAITING} />
            <span className="flex min-w-0 flex-1 flex-col gap-1">
              {WAITING.map((lane) => (
                <Track key={lane.key} lane={lane.key} steps={[]} bands={[{ left: 0, width: 100 }]} />
              ))}
            </span>
          </div>
          <span className="h-[14px]" />
        </div>
      )}
    </section>
  );
}
