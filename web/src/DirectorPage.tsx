import { useQuery } from "@tanstack/react-query";
import { useId, useState } from "react";
import { directorThread, directorWork, isNotCarried, isOffline, type DirectorThreadEntry } from "./api";
import { parseRun } from "./factory";
import type { DirectorEventEntry, DirectorReplyEntry } from "./generated/rest";
import type { RulingEnd } from "./generated/wire";
import { couldNot } from "./labels";
import { button } from "./Modal";
import { BOARD_BUSY_EVERY, pollEvery } from "./poll";

const REASONING = "Claude Code does not record the model's hidden reasoning, so nothing is shown as thinking.";
const alertLook = "rounded-lg border border-amber-400/30 bg-amber-400/10 px-3 py-2 text-xs text-amber-300";
const prose = "text-sm whitespace-pre-line break-words text-neutral-200";
const dated = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

type Entry = DirectorThreadEntry;

interface Props {
  machines: { id: string; name: string }[];
  connected: boolean;
}

export function DirectorPage({ machines, connected }: Props) {
  const thread = useQuery({ queryKey: ["director-thread"], queryFn: directorThread, retry: false, refetchInterval: pollEvery(BOARD_BUSY_EVERY, connected) });
  const [open, setOpen] = useState<string>();
  const entries = thread.data;
  return (
    <div className="absolute inset-0 overflow-y-auto">
      <div className="mx-auto flex max-w-3xl flex-col gap-5 px-4 pt-4 pb-16 md:px-6 md:pt-6">
        <h1 className="text-lg font-semibold text-neutral-100">Director</h1>
        {thread.isError && (
          <p role="alert" className={alertLook}>
            {couldNot("read the Director's thread", thread.error)}
          </p>
        )}
        {thread.isPending && <p className="text-sm text-neutral-400">Reading the thread…</p>}
        {entries?.length === 0 && <p className="text-sm text-neutral-400">Nothing here yet. The Director's drafts and rulings show here as they happen.</p>}
        {!!entries?.length && (
          <ol className="flex flex-col divide-y divide-neutral-800">
            {entries.map((entry) => {
              const key = keyOf(entry);
              return (
                <li key={key} className="py-4 first:pt-0">
                  <ThreadEntry entry={entry} machines={machines} open={open === key} onToggle={() => setOpen(open === key ? undefined : key)} />
                </li>
              );
            })}
          </ol>
        )}
      </div>
    </div>
  );
}

const keyOf = ({ stamp }: Entry) => `${stamp.seq}:${stamp.by}`;

function ThreadEntry({ entry, machines, open, onToggle }: { entry: Entry; machines: Props["machines"]; open: boolean; onToggle: () => void }) {
  const title = useId();
  return (
    <article aria-labelledby={title} className="flex flex-col gap-2">
      <header className="flex flex-wrap items-baseline gap-x-3 gap-y-1 text-xs text-neutral-400">
        <h2 id={title} className="text-sm font-medium text-neutral-100">
          {titleOf(entry)}
        </h2>
        {entry.kind === "event" && <About entry={entry} />}
        <time dateTime={entry.at} className="tabular-nums sm:ml-auto">
          {dateOf(entry.at)}
        </time>
      </header>
      {entry.kind === "reply" ? <Reply entry={entry} /> : entry.text && <p className={prose}>{entry.text}</p>}
      {(entry.kind === "event" || entry.kind === "reply") && entry.work !== undefined && <Work entry={entry} machine={entry.work} machines={machines} open={open} onToggle={onToggle} />}
    </article>
  );
}

function About({ entry }: { entry: DirectorEventEntry }) {
  return (
    <>
      {entry.project !== undefined && <span>{entry.project_name ?? "a removed project"}</span>}
      {entry.issue !== undefined && <span className="tabular-nums">{`#${entry.issue}`}</span>}
      {entry.run !== undefined && <span className="tabular-nums">{`run ${parseRun(entry.run)?.attempt ?? entry.run}`}</span>}
    </>
  );
}

function Reply({ entry }: { entry: DirectorReplyEntry }) {
  return (
    <>
      <blockquote className="line-clamp-3 border-l-2 border-neutral-700 pl-3 text-xs whitespace-pre-line break-words text-neutral-400">{entry.asked}</blockquote>
      {entry.state === "answered" && <p className={prose}>{entry.text}</p>}
      {entry.state === "failed" && <p className={prose}>{`The reply failed: ${entry.reason}`}</p>}
      {entry.state === "unknown" && <p className={prose}>A newer Foundry wrote this reply, and this one cannot read it.</p>}
    </>
  );
}

function Work({ entry, machine, machines, open, onToggle }: { entry: Entry; machine: string; machines: Props["machines"]; open: boolean; onToggle: () => void }) {
  return (
    <>
      <button type="button" aria-expanded={open} className={`${button} self-start text-neutral-300`} onClick={onToggle}>
        {open ? "Hide work" : "Show work"}
      </button>
      {open && (
        <section aria-label="Work" className="flex flex-col gap-2 rounded-lg border border-neutral-800 bg-neutral-900/50 px-3 py-3">
          <WorkShown entry={entry} machine={machine} name={machines.find((m) => m.id === machine)?.name} />
        </section>
      )}
    </>
  );
}

function WorkShown({ entry: { stamp }, machine, name }: { entry: Entry; machine: string; name?: string }) {
  const work = useQuery({ queryKey: ["director-work", machine, stamp.by, stamp.seq], queryFn: ({ signal }) => directorWork(machine, stamp, signal), retry: false });
  const plain = "text-xs text-neutral-400";
  if (work.isPending) return <p className={plain}>Reading the work…</p>;
  if (work.isLoadingError && isOffline(work.error)) return <p className={plain}>{name ? `This work is on ${name}, which is offline.` : "This work is on a machine that is offline."}</p>;
  if (work.isLoadingError && isNotCarried(work.error)) {
    return <p className={plain}>{name ? `This work is on ${name}, which runs an older Foundry. Update it to see this work.` : "This work is on a machine that runs an older Foundry. Update it to see this work."}</p>;
  }
  if (work.isLoadingError) {
    return (
      <p role="alert" className={alertLook}>
        {couldNot("show this work", work.error)}
      </p>
    );
  }
  if (work.data.state === "gone") return <p className={plain}>This work is no longer kept.</p>;
  return (
    <>
      {work.data.steps.length === 0 && <p className={plain}>The session wrote nothing and called no tool.</p>}
      {work.data.steps.map((step, at) =>
        step.kind === "said" ? (
          <p key={at} className={prose}>
            {step.text}
          </p>
        ) : (
          <p key={at} className="font-mono text-xs break-all text-neutral-400">
            {step.line}
          </p>
        ),
      )}
      <p className="border-t border-neutral-800 pt-2 text-xs text-neutral-500">{REASONING}</p>
    </>
  );
}

const events: Record<Exclude<DirectorEventEntry["event"]["kind"], "ruling_ended" | "conversation_rebuilt" | "unknown">, string> = {
  draft_made: "Draft made",
  draft_edited: "Draft edited",
  draft_sent: "Draft sent",
  draft_left: "Draft left",
  draft_refused: "Draft refused",
  ruling_asked: "Ruling asked",
  ruling_saved: "Ruling saved",
};

const ends: Record<RulingEnd, string> = {
  before_post: "Ruling ended: stopped before any post",
  posting: "Ruling ended: a post had already begun",
  finished: "Ruling ended: finished",
  unknown: "Ruling ended",
};

function titleOf(entry: Entry): string {
  if (entry.kind === "message") return "Message to the Director";
  if (entry.kind === "reply") return "The Director's reply";
  if (entry.kind === "summary") return "Summary";
  const { event } = entry;
  if (event.kind === "ruling_ended") return ends[event.answer ?? "unknown"];
  if (event.kind === "conversation_rebuilt") return `Conversation rebuilt: ${event.reason}`;
  if (event.kind === "unknown") return "An event a newer Foundry wrote";
  return events[event.kind];
}

function dateOf(at: string): string {
  const ms = Date.parse(at);
  return Number.isNaN(ms) ? at : dated.format(ms);
}
