import type { LiveRun } from "../api";
import { stepStage } from "../factory";
import { clock } from "../trail";
import { about, type RunAhead } from "./ahead";
import { type FlowCard, minutesText } from "./place";

const STAGES = ["Claimed", "Built", "Gate", "Merge"] as const;

type Stage = { name: (typeof STAGES)[number]; state: "done" | "current" | "todo"; time?: string; likely?: string };

function currentStage(card: FlowCard, live: LiveRun): number {
  if (live.gating === true || card.column === "gate") return 2;
  const stage = stepStage(live);
  if (stage === "review" || card.column === "merge") return 3;
  return stage === "triage" ? 0 : 1;
}

function stagesOf(card: FlowCard, live: LiveRun, ahead: RunAhead | undefined): Stage[] {
  const at = currentStage(card, live);
  const times = [live.claimed_at, live.built_at, live.gate_at, undefined];
  const likely = [undefined, undefined, ahead?.build?.left, ahead?.ready?.left];
  return STAGES.map((name, i) => {
    const state = i < at ? "done" : i === at ? "current" : "todo";
    const left = likely[i];
    if (state === "todo") return { name, state, ...(left !== undefined && { likely: about(left) }) };
    if (name === "Gate" && state === "current") return { name, state, time: "now" };
    const ms = times[i];
    return { name, state, time: ms === undefined ? undefined : clock(ms) };
  });
}

const TIME = "font-flow-mono text-[10px]";

function Track({ stages }: { stages: Stage[] }) {
  return (
    <ol aria-label="Stages" className="flex items-center gap-1.5 text-[12px] leading-[normal] max-md:flex-wrap max-md:gap-1">
      {stages.map((stage, i) => (
        <li key={stage.name} data-stage={stage.name} data-state={stage.state} className="contents">
          {i > 0 && <span data-line aria-hidden className={`min-w-3 flex-1 max-md:min-w-1 ${stages[i - 1].state === "current" ? "h-0.5 border-t-2 border-dashed border-(--flow-warn)" : "h-px bg-(--flow-border)"}`} />}
          <span data-dot aria-hidden className={`size-2 shrink-0 rounded-full ${stage.state === "done" ? "bg-(--flow-ok)" : stage.state === "current" ? "bg-(--flow-warn)" : "outline-1 outline-offset-[-0.5px] outline-(--flow-dim) outline-solid"}`} />
          <span className={stage.state === "todo" ? "text-(--flow-dim)" : stage.state === "current" ? "font-semibold text-(--flow-text)" : "text-(--flow-text)"}>{stage.name}</span>
          {stage.time !== undefined && (
            <span data-time className={`${TIME} text-(--flow-dim)`}>
              {stage.time}
            </span>
          )}
          {stage.likely !== undefined && (
            <span data-time className={`${TIME} whitespace-nowrap text-(--flow-text)`}>
              <span className="max-md:sr-only">in </span>~{stage.likely}
            </span>
          )}
        </li>
      ))}
    </ol>
  );
}

function Basis({ ahead: { build, ready }, project }: { ahead: RunAhead; project: string }) {
  const late = (build ?? ready)?.left === undefined;
  const usual = [build && `${minutesText(build.usual)} to a pull request`, ready && `${minutesText(ready.usual)} to ready for merge`].filter(Boolean).join(" and ");
  return <p className={`text-[11px] leading-[15px] ${late ? "text-(--flow-warn)" : "text-(--flow-muted)"}`}>{late ? `Taking longer than ${project} usually does, so there is no estimate` : `${project} usually takes ${usual}`}</p>;
}

export function PeekStages({ card, live, ahead, project }: { card: FlowCard; live: LiveRun; ahead: RunAhead | undefined; project: string }) {
  return (
    <>
      <Track stages={stagesOf(card, live, ahead)} />
      {ahead && <Basis ahead={ahead} project={project} />}
    </>
  );
}
