import { useQuery } from "@tanstack/react-query";
import { useId, useRef, useState } from "react";
import { runEvents, type RunEvent } from "./api";
import { FactoryMark, RunPr } from "./FactoryMark";
import { parseRun } from "./factory";
import type { FactoryRun } from "./fleet";
import { plural } from "./labels";
import type { HostRunItem, Lane } from "./lanes";
import { button } from "./Modal";
import { ProjectFace } from "./ProjectFace";

export interface GateTail {
  gate: number;
  text: string;
  code?: number;
}

const TAIL_LINES = 20;

export function gateTail(run: string, events: RunEvent[]): GateTail | undefined {
  const parts = parseRun(run);
  const name = parts ? new RegExp(`^fac/${parts.issue}-${parts.attempt}-g(\\d+)$`) : /^fac\/\d+-\d+-g(\d+)$/;
  let newest: GateTail | undefined;
  const codes = new Map<number, number>();
  for (const { event, data } of events) {
    if (event === "gate_cleanup_failed" && typeof data.dir === "string" && typeof data.error === "string") {
      const gate = name.exec(data.dir)?.[1];
      if (gate !== undefined) newest = { gate: Number(gate), text: data.error };
    } else if (event === "step_changed" && typeof data.step === "string") {
      const ended = /^gate-ended (\d+) (-?\d+)$/.exec(data.step);
      if (ended) codes.set(Number(ended[1]), Number(ended[2]));
    }
  }
  if (!newest) return undefined;
  const code = codes.get(newest.gate);
  return code === undefined ? newest : { ...newest, code };
}

const tailLanes: Lane[] = ["gate", "building"];

const shows = (lane: Lane, tail: GateTail | undefined): tail is GateTail =>
  tail !== undefined && (lane === "gate" || (tail.code !== undefined && tail.code !== 0));

const accent: Partial<Record<Lane, string>> = { gate: "bg-violet-500/70", review: "bg-emerald-500/70" };

function useGateTail(run: HostRunItem): GateTail | undefined {
  const asks = tailLanes.includes(run.lane);
  const { data } = useQuery({
    queryKey: ["runEvents", run.run, run.step, run.gating, run.gateTries],
    queryFn: () => runEvents(run.run),
    enabled: asks,
    retry: false,
  });
  const tail = asks && data ? gateTail(run.run, data) : undefined;
  return shows(run.lane, tail) ? tail : undefined;
}

function waitsOn(host: HostRunItem["host"]): string | undefined {
  if (host.waits_on) return `Waits on ${host.waits_on}`;
  if (host.unreachable) return "Waits on Vims, which is not answering";
  return undefined;
}

function ShellCommand({ workspace }: { workspace: string }) {
  const command = `vims shell ${workspace}`;
  const code = useRef<HTMLElement>(null);
  const [copied, setCopied] = useState<"copied" | "selected" | null>(null);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(command);
      setCopied("copied");
    } catch {
      const range = document.createRange();
      if (code.current) range.selectNodeContents(code.current);
      window.getSelection()?.removeAllRanges();
      window.getSelection()?.addRange(range);
      setCopied("selected");
    }
  };
  return (
    <span className="flex min-w-0 flex-col gap-0.5">
      <span className="flex min-w-0 items-center gap-2">
        <code ref={code} className="min-w-0 truncate rounded bg-neutral-950 px-1.5 py-0.5 font-mono text-xs text-neutral-300">
          {command}
        </code>
        <button type="button" className={button} onClick={() => void copy()}>
          {copied === "copied" ? "Copied" : "Copy"}
        </button>
      </span>
      {copied === "selected" && <span className="text-xs text-neutral-500">Selected: press Ctrl+C or ⌘C to copy it.</span>}
    </span>
  );
}

function TailView({ tail }: { tail: GateTail }) {
  const lines = tail.text.split("\n");
  return (
    <section aria-label="Gate output" className="flex flex-col gap-1">
      <span className="flex items-center gap-2 text-xs text-neutral-400">
        Gate output
        {tail.code !== undefined && tail.code !== 0 && <span className="text-amber-300">Exit code {tail.code}</span>}
      </span>
      <pre className="max-h-40 overflow-auto rounded bg-neutral-950 px-2 py-1.5 font-mono text-[11px] leading-4 whitespace-pre-wrap text-neutral-300">
        {lines.slice(-TAIL_LINES).join("\n")}
      </pre>
    </section>
  );
}

export function HostRunCard({ run, machine, list = false }: { run: HostRunItem; machine?: string; list?: boolean }) {
  const id = useId();
  const tail = useGateTail(run);
  const factory: FactoryRun = { run: run.run, issue: run.issue, url: run.url, step: run.step, gating: run.gating, ...(run.pr && { prUrl: run.pr.url }) };
  const name = run.title || (run.issue === undefined ? run.run : `Issue ${run.issue}`);
  const title = run.pr ? (
    <a href={run.pr.url} target="_blank" rel="noreferrer" className="hover:underline hover:decoration-neutral-600 hover:underline-offset-4">
      {name}
    </a>
  ) : (
    name
  );
  const power = run.host.power ?? "unknown";
  const waits = waitsOn(run.host);
  const project = (
    <span className="flex min-w-0 items-center gap-1.5">
      <ProjectFace project={run.project} />
      <span className="truncate">{run.project}</span>
    </span>
  );
  const place = (
    <span className="flex min-w-0 items-center gap-1.5">
      <span className="shrink-0 text-neutral-400">Vims</span>
      <span className="truncate font-mono text-neutral-300">{run.host.workspace}</span>
      <span className="text-neutral-600">·</span>
      <span className="shrink-0 rounded border border-neutral-700 px-1 text-[11px] text-neutral-300">{power}</span>
    </span>
  );
  const facts = (
    <>
      {run.pr && <RunPr run={factory} />}
      {run.pr && <span className="text-neutral-600">·</span>}
      <span className="shrink-0">{plural(run.minutes, "min")}</span>
      {machine && <span className="shrink-0">· {machine}</span>}
    </>
  );
  if (list)
    return (
      <article aria-labelledby={id} className="flex flex-col gap-1.5 px-4 py-2.5">
        <span className="flex items-center gap-3">
          <h3 id={id} className="min-w-0 flex-1 truncate text-sm font-medium text-neutral-100" title={run.title}>
            {title}
          </h3>
          <FactoryMark run={factory} compact />
        </span>
        <span className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 text-xs text-neutral-500">
          {place}
          {waits && <span className="text-amber-300">{waits}</span>}
          <ShellCommand workspace={run.host.workspace} />
          <span className="hidden min-w-0 items-center gap-1.5 sm:flex">
            {project}
            <span className="text-neutral-600">·</span>
            {facts}
          </span>
        </span>
        {tail && <TailView tail={tail} />}
      </article>
    );
  return (
    <article aria-labelledby={id} className="relative flex flex-col gap-1.5 overflow-hidden rounded-xl border border-neutral-800 bg-neutral-900/60 px-4 py-3">
      <span aria-hidden="true" className={`absolute inset-y-0 left-0 w-1 ${accent[run.lane] ?? "bg-sky-500/70"}`} />
      <div className="flex items-baseline gap-2">
        <h3 id={id} className="line-clamp-2 min-w-0 flex-1 text-[15px] font-semibold text-neutral-100" title={run.title}>
          {title}
        </h3>
        <FactoryMark run={factory} compact />
      </div>
      <span className="flex min-w-0 flex-col gap-1 text-xs text-neutral-500">
        {place}
        {waits && <span className="text-amber-300">{waits}</span>}
        <ShellCommand workspace={run.host.workspace} />
        {project}
        <span className="flex min-w-0 items-center gap-1.5">{facts}</span>
      </span>
      {tail && <TailView tail={tail} />}
    </article>
  );
}
