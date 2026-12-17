import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { PullRequest, Shipping } from "./api";
import { prNumber } from "./factory";
import type { Located } from "./fleet";
import { plural, type Glyph } from "./labels";
import { keepGone, pollEvery, useRereadOnChange } from "./poll";
import { checksPending, CHECKS_EVERY, SHIPPING_STALE, shippingQuery } from "./shippingRead";

type Tone = "quiet" | "warn" | "bad" | "good" | "merged";

interface Note {
  text: string;
  tone: Tone;
}

interface Line {
  lead: string;
  tone: Tone;
  notes: Note[];
  pr?: PullRequest;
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
  if (pr?.state === "merged") return { lead: `PR #${pr.number} merged`, tone: "merged", notes: unpushed, pr };
  if (pr?.state === "closed") return { lead: `PR #${pr.number} closed`, tone: "quiet", notes: unpushed, pr };
  if (pr) {
    const notes = [checks[pr.checks], review[pr.review], ...unpushed].filter((n): n is Note => n !== undefined);
    const tone = notes.some((n) => n.tone === "bad") ? "bad" : notes.some((n) => n.tone === "warn") ? "warn" : notes.some((n) => n.tone === "good") ? "good" : "quiet";
    return { lead: `${pr.draft ? "Draft PR" : "PR"} #${pr.number}`, tone, notes, pr };
  }
  if (!s.pushed) {
    if (s.unpushed === 0) return undefined;
    return { lead: "Not pushed", tone: "quiet", notes: [{ text: `${plural(s.unpushed, "commit")} only here`, tone: "warn" }] };
  }
  if (s.unreachable) return { lead: "Pushed", tone: "quiet", notes: [{ text: "GitHub not reachable", tone: "quiet" }, ...unpushed] };
  return { lead: "Pushed", tone: "quiet", notes: [{ text: "No PR yet", tone: "quiet" }, ...unpushed] };
}

const toneText: Record<Tone, string> = {
  quiet: "text-neutral-400",
  warn: "text-amber-300",
  bad: "text-red-400",
  good: "text-emerald-400",
  merged: "text-violet-300",
};

const PR_ICON = "M4 5.5v5M12 10.5V7a2.5 2.5 0 0 0-2.5-2.5H7m1.5-1.5L7 4.5 8.5 6";

function PrIcon() {
  return (
    <svg viewBox="0 0 16 16" className="size-3.5 shrink-0" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <circle cx="4" cy="3.5" r="1.5" />
      <circle cx="4" cy="12" r="1.5" />
      <circle cx="12" cy="12" r="1.5" />
      <path d={PR_ICON} />
    </svg>
  );
}

export function ShipLine({
  workspace,
  enabled,
  every,
  className = "",
}: {
  workspace: string;
  enabled: boolean;
  every?: number;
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
      <PrIcon />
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
    </div>
  );
}

const chip = "flex shrink-0 items-center gap-1.5 text-xs";

export function ShipChip({ located }: { located: Located }) {
  const prUrl = located.workspace.factory?.prUrl;
  if (located.relay) return <FactoryPr url={prUrl} />;
  return <ShippingChip workspace={located.workspace.id} glyph={located.glyph} prUrl={prUrl} />;
}

function FactoryPr({ url }: { url: string | undefined }) {
  const number = prNumber(url);
  if (!url || number === undefined) return null;
  return (
    <a href={url} target="_blank" rel="noreferrer" className={`${chip} rounded text-neutral-400 hover:underline hover:underline-offset-4`}>
      <PrIcon />
      <span className="font-medium">PR #{number}</span>
    </a>
  );
}

function ShippingChip({ workspace, glyph, prUrl }: { workspace: string; glyph: Glyph; prUrl: string | undefined }) {
  const client = useQueryClient();
  const { queryKey } = shippingQuery(workspace);
  const { data, isError } = useQuery({
    ...shippingQuery(workspace),
    ...keepGone(client, queryKey),
    staleTime: SHIPPING_STALE,
    retry: false,
    refetchInterval: (query) => pollEvery(CHECKS_EVERY, checksPending(query.state.data))(query),
  });
  useRereadOnChange(queryKey, glyph);
  if (isError) return <FactoryPr url={prUrl} />;
  if (!data) return null;
  const line = data.pr ? shipLine(data) : undefined;
  if (line?.pr)
    return (
      <a
        href={line.pr.url}
        target="_blank"
        rel="noreferrer"
        title={[line.pr.title, ...line.notes.map((n) => n.text)].join(" · ")}
        className={`${chip} rounded hover:underline hover:underline-offset-4 ${toneText[line.tone]}`}
      >
        <PrIcon />
        <span className="font-medium">{line.lead}</span>
      </a>
    );
  if (prUrl) return <FactoryPr url={prUrl} />;
  const why = !data.pushed ? " · not pushed" : data.unreachable ? " · GitHub not reachable" : "";
  return (
    <span className={`${chip} text-neutral-500`} title={`Branch ${data.branch}${why}`}>
      No PR
    </span>
  );
}
