import type { PullRequest } from "./api";
import { prNumber } from "./factory";
import { runStage, type FactoryRun } from "./fleet";

export const factoryBadge = "shrink-0 rounded border border-violet-500/40 px-1 text-[10px] leading-4 font-medium text-violet-300";

export function FactoryMark({ run, compact = false }: { run: FactoryRun; compact?: boolean }) {
  const full = run.issue === undefined ? "factory" : `factory #${run.issue}`;
  const text = compact && run.issue !== undefined ? `#${run.issue}` : full;
  const label = text === full ? undefined : full;
  const stage = runStage(run)?.full;
  if (!run.url)
    return (
      <span aria-label={label} title={stage && `Factory run, ${stage}`} className={factoryBadge}>
        {text}
      </span>
    );
  return (
    <a href={run.url} target="_blank" rel="noreferrer" aria-label={label} title={stage ? `Factory run, ${stage}: open its issue` : "Built by the factory: open its issue"} className={`${factoryBadge} hover:bg-violet-500/10`}>
      {text}
    </a>
  );
}

export function RunPr({ run }: { run: FactoryRun }) {
  const number = prNumber(run.prUrl);
  if (!run.prUrl || number === undefined) return null;
  return <PrLink url={run.prUrl} number={number} />;
}

export function OpenPrLink({ pr }: { pr: PullRequest | undefined }) {
  if (pr?.state !== "open") return null;
  return <PrLink url={pr.url} number={pr.number} />;
}

export function PrLink({ url, number }: { url: string; number: number }) {
  return (
    <a href={url} target="_blank" rel="noreferrer" title="Open its pull request" className="shrink-0 text-xs font-medium text-emerald-300 hover:underline">
      PR #{number}
    </a>
  );
}

export function FactoryIcon({ className }: { className?: string }) {
  return (
    <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" className={className}>
      <path d="M2 14V7l4 2.5V7l4 2.5V3h4v11z" />
    </svg>
  );
}
