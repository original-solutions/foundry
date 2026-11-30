import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useLayoutEffect, useRef } from "react";
import { workspaceShipping, type PullRequest, type Shipping } from "./api";
import { plural, words } from "./labels";
import { buttonShape } from "./Modal";
import { pollEvery } from "./poll";

export const shippingQuery = (workspace: string) => ({ queryKey: ["pr", workspace], queryFn: () => workspaceShipping(workspace) });

export const CHECKS_EVERY = 60_000;

export const SHIPPING_STALE = 30_000;

export const checksPending = (s: Shipping | undefined) => s?.pr?.state === "open" && s.pr.checks === "pending";

export function useReadOnChange(workspace: string, change: string) {
  const client = useQueryClient();
  const last = useRef(change);
  useLayoutEffect(() => {
    if (last.current === change) return;
    last.current = change;
    const { queryKey } = shippingQuery(workspace);
    const query = () => client.getQueryCache().find({ queryKey, exact: true });
    const updates = () => (query()?.state.dataUpdateCount ?? 0) + (query()?.state.errorUpdateCount ?? 0);
    const before = { read: query()?.promise, updates: updates() };
    let live = true;
    const settle = () => {
      if (!live) return;
      const read = query()?.promise;
      if (read !== undefined && read === before.read) {
        void read.then(settle, settle);
        return;
      }
      const readSince = read !== undefined || (before.read === undefined && updates() !== before.updates);
      if (!readSince) void client.invalidateQueries({ queryKey, exact: true });
    };
    const wait = setTimeout(settle, 0);
    return () => {
      live = false;
      clearTimeout(wait);
    };
  }, [change, client, workspace]);
}

export type Tone = "quiet" | "warn" | "bad" | "good" | "merged";

interface Note {
  text: string;
  tone: Tone;
}

export interface Line {
  lead: string;
  tone: Tone;
  notes: Note[];
  pr?: PullRequest;
  done: boolean;
}

const checks: Record<PullRequest["checks"], Note | undefined> = {
  none: undefined,
  pending: { text: "Checks running", tone: "warn" },
  passing: { text: "Checks pass", tone: "good" },
  failing: { text: "Checks failing", tone: "bad" },
};

const review: Record<PullRequest["review"], Note | undefined> = {
  none: undefined,
  required: { text: "Review required", tone: "quiet" },
  approved: { text: "Approved", tone: "good" },
  changes_requested: { text: "Changes requested", tone: "warn" },
};

export function shipLine(s: Shipping): Line | undefined {
  const unpushed: Note[] = s.unpushed > 0 ? [{ text: `${plural(s.unpushed, "commit")} not pushed`, tone: "warn" }] : [];
  const { pr } = s;
  if (pr?.state === "merged") return { lead: `PR #${pr.number} merged`, tone: "merged", notes: unpushed, pr, done: unpushed.length === 0 };
  if (pr?.state === "closed") return { lead: `PR #${pr.number} closed`, tone: "quiet", notes: unpushed, pr, done: false };
  if (pr) {
    const notes = [checks[pr.checks], review[pr.review], ...unpushed].filter((n): n is Note => n !== undefined);
    const tone = notes.some((n) => n.tone === "bad") ? "bad" : notes.some((n) => n.tone === "warn") ? "warn" : notes.some((n) => n.tone === "good") ? "good" : "quiet";
    return { lead: `${pr.draft ? "Draft PR" : "PR"} #${pr.number}`, tone, notes, pr, done: false };
  }
  if (!s.pushed) {
    if (s.unpushed === 0) return undefined;
    return { lead: "Not pushed", tone: "quiet", notes: [{ text: `${plural(s.unpushed, "commit")} only here`, tone: "warn" }], done: false };
  }
  if (s.unreachable) return { lead: "Pushed", tone: "quiet", notes: [{ text: "GitHub not reachable", tone: "quiet" }, ...unpushed], done: false };
  return { lead: "Pushed", tone: "quiet", notes: [{ text: "No PR yet", tone: "quiet" }, ...unpushed], done: false };
}

export interface Standing {
  text: string;
  tone: Tone;
  pr?: PullRequest;
}

export function standing(s: Shipping, working: boolean): Standing | undefined {
  const { pr } = s;
  if (pr?.state === "merged") return { text: `PR #${pr.number} merged`, tone: "merged", pr };
  if (pr?.state === "closed") return { text: `PR #${pr.number} closed`, tone: "quiet", pr };
  if (pr) {
    const lead = `${pr.draft ? "Draft PR" : "PR"} #${pr.number}`;
    if (pr.checks === "failing") return { text: `${lead} · Checks failing`, tone: "bad", pr };
    if (pr.review === "changes_requested") return { text: `${lead} · Changes requested`, tone: "warn", pr };
    if (pr.checks === "pending") return { text: `${lead} · Checks running`, tone: "warn", pr };
    if (pr.draft) return { text: lead, tone: "quiet", pr };
    if (pr.review === "required") return { text: `${lead} · Review required`, tone: "quiet", pr };
    return { text: `${lead} · Ready to merge`, tone: "good", pr };
  }
  if (working) return { text: "Building", tone: "quiet" };
  if (s.pushed && s.unreachable) return { text: "Pushed", tone: "quiet" };
  if (s.pushed) return { text: "Pushed · No PR yet", tone: "quiet" };
  if (s.unpushed > 0) return { text: "Not pushed", tone: "warn" };
  return undefined;
}

export const toneText: Record<Tone, string> = {
  quiet: "text-neutral-400",
  warn: "text-amber-300",
  bad: "text-red-400",
  good: "text-emerald-400",
  merged: "text-violet-300",
};

const PR_ICON = "M4 5.5v5M12 10.5V7a2.5 2.5 0 0 0-2.5-2.5H7m1.5-1.5L7 4.5 8.5 6";

export function ShipLine({
  workspace,
  name,
  enabled,
  every,
  onArchive,
  className = "",
}: {
  workspace: string;
  name: string;
  enabled: boolean;
  every?: number;
  onArchive?: () => void;
  className?: string;
}) {
  const { data } = useQuery({
    ...shippingQuery(workspace),
    enabled,
    staleTime: SHIPPING_STALE,
    retry: false,
    refetchInterval: (query) => pollEvery(every ?? CHECKS_EVERY, enabled && (every !== undefined || checksPending(query.state.data)))(query),
  });
  const line = data && shipLine(data);
  if (!line) return null;
  const lead = (
    <>
      <svg viewBox="0 0 16 16" className="size-3.5 shrink-0" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <circle cx="4" cy="3.5" r="1.5" />
        <circle cx="4" cy="12" r="1.5" />
        <circle cx="12" cy="12" r="1.5" />
        <path d={PR_ICON} />
      </svg>
      <span className="font-medium">{line.lead}</span>
    </>
  );
  return (
    <div className={`flex min-w-0 items-center gap-2 text-xs ${className}`}>
      {line.pr ? (
        <a
          href={line.pr.url}
          target="_blank"
          rel="noreferrer"
          title={`${line.pr.title} (open on GitHub)`}
          className={`flex shrink-0 items-center gap-1.5 rounded hover:underline hover:underline-offset-4 ${toneText[line.tone]}`}
        >
          {lead}
        </a>
      ) : (
        <span className={`flex shrink-0 items-center gap-1.5 ${toneText[line.tone]}`} title={`Branch ${data.branch}`}>
          {lead}
        </span>
      )}
      <span className="min-w-0 flex-1 truncate" title={[...line.notes.map((n) => n.text), line.pr?.title].filter(Boolean).join(" · ")}>
        {line.notes.map((n) => (
          <span key={n.text}>
            <span aria-hidden="true" className="text-neutral-600">
              {" · "}
            </span>
            <span className={toneText[n.tone]}>{n.text}</span>
          </span>
        ))}
        {line.pr && <span className="pl-1.5 text-neutral-500">{line.pr.title}</span>}
      </span>
      {line.done && onArchive && (
        <button
          type="button"
          onClick={onArchive}
          aria-label={`Archive ${name}: its pull request merged`}
          title={`Its pull request merged. ${words.archive}`}
          className={`${buttonShape} shrink-0 border-violet-400/40 bg-violet-400/10 font-medium text-violet-200 transition-colors hover:bg-violet-400/20`}
        >
          Archive
        </button>
      )}
    </div>
  );
}
