import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Fragment, useId, useState, type ReactNode } from "react";
import { ApiError, directorThread, directorWork, isNotCarried, isOffline, sendDirectorMessage, type DirectorThreadEntry, type IssueKey } from "./api";
import { choiceOf, voterOf } from "./councilVote";
import { DirectorProposals } from "./DirectorProposals";
import { inRepo, issueShown, issueUrl, parseRun } from "./factory";
import { DIRECTOR_MESSAGE_LIMIT, DIRECTOR_MOST_ACTIONS } from "./generated/limits";
import type { DirectorActionLine, DirectorEventEntry, DirectorReplyEntry, DirectorThreadList } from "./generated/rest";
import type { CouncilPlace, DirectorAct, RulingEnd } from "./generated/wire";
import { couldNot } from "./labels";
import { button, field, primaryButton } from "./Modal";
import { BOARD_BUSY_EVERY, pollEvery } from "./poll";
import { ReplyText } from "./ReplyText";
import { sendsNow } from "./shortcut";

const WAITING_EVERY = 3000;
const threadKey = ["director-thread"];
const count = new Intl.NumberFormat("en-GB");
const REASONING = "Claude Code does not record the model's hidden reasoning, so nothing is shown as thinking.";
const alertLook = "rounded-lg border border-amber-400/30 bg-amber-400/10 px-3 py-2 text-xs text-amber-300";
const prose = "text-sm whitespace-pre-line break-words text-neutral-200";
const dated = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

type Entry = DirectorThreadEntry;

interface Props {
  machines: { id: string; name: string; workspaces?: { sessions: { id: string; name: string; terminal: string }[] }[] }[];
  connected: boolean;
}

export function DirectorPage({ machines, connected }: Props) {
  const thread = useQuery({
    queryKey: threadKey,
    queryFn: directorThread,
    retry: false,
    refetchInterval: (query) => pollEvery(moves(query.state.data?.entries) ? WAITING_EVERY : BOARD_BUSY_EVERY, connected)(query),
  });
  const [open, setOpen] = useState<string>();
  const entries = thread.data?.entries;
  const conversation = thread.data?.conversation;
  const waiting = waitingIn(entries);
  const newest = entries?.filter((entry) => entry.kind === "summary").at(-1);
  return (
    <div className="absolute inset-0 overflow-y-auto">
      <div className="mx-auto flex max-w-3xl flex-col gap-5 px-4 pt-4 pb-16 md:px-6 md:pt-6">
        <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
          <h1 className="text-lg font-semibold text-neutral-100">Director</h1>
          {conversation && (
            <Link to="/terminals/$terminalId" params={{ terminalId: conversation.terminal }} className="text-xs text-sky-300 hover:underline">
              Open the conversation's terminal
            </Link>
          )}
        </div>
        {thread.data?.paused && <p className={alertLook}>The Director is paused. It still answers here. The hand-off waits until Run the Director is on.</p>}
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
                  <ThreadEntry entry={entry} entries={entries} machines={machines} open={open === key} onToggle={() => setOpen(open === key ? undefined : key)}>
                    {entry.kind === "message" && waiting.has(entry.id) && <Waiting list={thread.data} id={entry.id} />}
                    {entry === newest && <DirectorProposals summary={newest} />}
                  </ThreadEntry>
                </li>
              );
            })}
          </ol>
        )}
        <MessageBox />
      </div>
    </div>
  );
}

function waitingIn(entries: Entry[] | undefined): Set<string> {
  const waiting = new Set<string>();
  for (const entry of entries ?? []) if (entry.kind === "message") waiting.add(entry.id);
  for (const entry of entries ?? []) if (entry.kind === "reply") waiting.delete(entry.message);
  return waiting;
}

function moves(entries: Entry[] | undefined): boolean {
  if (waitingIn(entries).size > 0) return true;
  if ((entries ?? []).some((entry) => entry.kind === "event" && entry.actions?.some(({ state }) => state === "asked"))) return true;
  const replies = (entries ?? []).filter((entry) => entry.kind === "reply");
  const told = new Set(replies.filter((reply) => reply.follow_up).map((reply) => reply.message));
  const acted = new Set(replies.flatMap(({ decision }) => (decision ? [placeOf(decision.reply, decision.index)] : [])));
  if (replies.some(({ stamp, actions = [] }) => actions.some(({ council }, index) => council?.decided !== undefined && !acted.has(placeOf(stamp, index))))) return true;
  return replies.some(({ message, follow_up, actions = [] }) => actions.some(({ state }) => state === "asked" || (state !== "done" && !follow_up && !told.has(message))));
}

function Waiting({ list, id }: { list: DirectorThreadList | undefined; id: string }) {
  const says = list?.replying === id ? "The Director is replying" : list?.held ? `Waiting for a reply: ${list.held}` : "Waiting for a reply";
  return (
    <p role="status" className="text-xs text-neutral-400">
      {says}
    </p>
  );
}

function useSend(onSent?: (text: string) => void) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: sendDirectorMessage,
    onSuccess: (_, text) => {
      onSent?.(text);
      return client.invalidateQueries({ queryKey: threadKey });
    },
  });
}

function NotSent({ error }: { error: Error }) {
  return (
    <p role="alert" className={alertLook}>
      {error instanceof ApiError ? error.message : couldNot("send the message", error)}
    </p>
  );
}

function MessageBox() {
  const id = useId();
  const [text, setText] = useState("");
  const send = useSend((sent) => setText((now) => (now === sent ? "" : now)));
  const length = [...text].length;
  const long = length > DIRECTOR_MESSAGE_LIMIT;
  const ready = text.trim() !== "" && !long && !send.isPending;
  return (
    <form
      className="flex flex-col gap-2 border-t border-neutral-800 pt-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (ready) send.mutate(text);
      }}
    >
      <label htmlFor={id} className="text-xs font-medium text-neutral-300">
        Message to the Director
      </label>
      <textarea
        id={id}
        rows={4}
        value={text}
        aria-invalid={long}
        aria-describedby={long ? `${id}-line ${id}-long` : `${id}-line`}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (!sendsNow(event)) return;
          event.preventDefault();
          event.currentTarget.form?.requestSubmit();
        }}
        className={`${field} resize-y`}
      />
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
        <p id={`${id}-line`} className="text-xs text-neutral-400">
          The Director answers and acts here. It never merges or changes settings.
        </p>
        <button type="submit" disabled={!ready} className={primaryButton}>
          Send
        </button>
      </div>
      {long && (
        <p id={`${id}-long`} role="status" className="text-xs text-amber-300">
          {`A message is at most ${count.format(DIRECTOR_MESSAGE_LIMIT)} characters. This one has ${count.format(length)}.`}
        </p>
      )}
      {send.isError && <NotSent error={send.error} />}
    </form>
  );
}

function SendAgain({ text }: { text: string }) {
  const send = useSend();
  return (
    <>
      <button type="button" disabled={send.isPending} className={`${button} self-start text-neutral-300`} onClick={() => send.mutate(text)}>
        Send again
      </button>
      {send.isError && <NotSent error={send.error} />}
    </>
  );
}

const keyOf = ({ stamp }: Entry) => `${stamp.seq}:${stamp.by}`;

const placeOf = ({ seq, by }: Entry["stamp"], index: number) => `${seq}:${by}:${index}`;

function questionOf({ reply: { seq, by }, index }: CouncilPlace, entries: Entry[]): string | undefined {
  const reply = entries.find(({ kind, stamp }) => kind === "reply" && stamp.seq === seq && stamp.by === by);
  const act = reply?.kind === "reply" ? reply.actions?.[index]?.act : undefined;
  return act?.do === "council" ? act.question : undefined;
}

function ThreadEntry({ entry, entries, machines, open, onToggle, children }: { entry: Entry; entries: Entry[]; machines: Props["machines"]; open: boolean; onToggle: () => void; children?: ReactNode }) {
  const title = useId();
  return (
    <article aria-labelledby={title} className="flex flex-col gap-2">
      <header className="flex flex-wrap items-baseline gap-x-3 gap-y-1 text-xs text-neutral-400">
        <h2 id={title} className="text-sm font-medium text-neutral-100">
          {titleOf(entry, entries)}
        </h2>
        {entry.kind === "event" && <About entry={entry} />}
        <time dateTime={entry.at} className="tabular-nums sm:ml-auto">
          {dateOf(entry.at)}
        </time>
      </header>
      {entry.kind === "reply" ? <Reply entry={entry} machines={machines} /> : entry.text && <p className={prose}>{entry.text}</p>}
      {entry.kind === "event" && <Actions lines={entry.actions} machines={machines} />}
      {children}
      {(entry.kind === "event" || entry.kind === "reply") && entry.work !== undefined && <Work entry={entry} machine={entry.work} machines={machines} open={open} onToggle={onToggle} />}
    </article>
  );
}

function About({ entry }: { entry: DirectorEventEntry }) {
  return (
    <>
      {entry.project !== undefined && <span>{entry.project_name ?? "a removed project"}</span>}
      {entry.issue !== undefined && <span className="tabular-nums">{issueShown(entry.issue)}</span>}
      {entry.run !== undefined && <span className="tabular-nums">{`run ${parseRun(entry.run)?.attempt ?? entry.run}`}</span>}
    </>
  );
}

function Reply({ entry, machines }: { entry: DirectorReplyEntry; machines: Props["machines"] }) {
  return (
    <>
      <blockquote className="line-clamp-3 border-l-2 border-neutral-700 pl-3 text-xs whitespace-pre-line break-words text-neutral-400">{entry.asked}</blockquote>
      {entry.state === "answered" && <ReplyText text={entry.text} />}
      {entry.state === "failed" && (
        <>
          <p className={prose}>{`The reply failed: ${entry.reason}`}</p>
          <SendAgain text={entry.asked} />
        </>
      )}
      {entry.state === "unknown" && <p className={prose}>A newer Foundry wrote this reply, and this one cannot read it.</p>}
      <Actions lines={entry.actions} machines={machines} />
      {!!entry.left && <p className="text-xs text-amber-300">{leftOf(entry.left)}</p>}
    </>
  );
}

const leftOf = (left: number) => `The Director does the first ${DIRECTOR_MOST_ACTIONS} actions of a message. ${left === 1 ? "1 action is" : `${count.format(left)} actions are`} left.`;

function Actions({ lines, machines }: { lines: DirectorActionLine[] | undefined; machines: Props["machines"] }) {
  if (!lines?.length) return null;
  return (
    <ul aria-label="Actions" className="flex flex-col gap-2 border-l-2 border-neutral-800 pl-3 text-xs">
      {lines.map((line, at) => (
        <Action key={at} line={line} machines={machines} />
      ))}
    </ul>
  );
}

function Action({ line, machines }: { line: DirectorActionLine; machines: Props["machines"] }) {
  const { act } = line;
  const says = wordsOf(act);
  return (
    <li aria-label={act.do === "council" ? deedOf(act) : undefined} className="flex flex-col gap-0.5">
      <p className="flex flex-wrap items-baseline gap-x-2 break-words text-neutral-300">
        <span className="min-w-0 break-words">{deedOf(act)}</span>
        <Target act={act} machines={machines} />
        <span className={`min-w-0 break-words ${stateLook[line.state]}`}>{stateOf(line)}</span>
      </p>
      {act.do === "close" && act.reason !== "other" && (
        <p className="break-words text-neutral-400">
          {closedAs[act.reason]}
          {act.other && <IssueLink name={act.other} />}
        </p>
      )}
      {says && <p className="line-clamp-3 whitespace-pre-line break-words text-neutral-400">{says}</p>}
      {!!line.releases?.length && (
        <p className="break-words text-neutral-400">
          {"It was blocking "}
          {line.releases.map((name, at) => (
            <Fragment key={name}>
              {at > 0 && ", "}
              <IssueLink name={name} />
            </Fragment>
          ))}
        </p>
      )}
      {act.do === "message" && line.result !== undefined && (
        <blockquote aria-label="The session's answer" className="border-l-2 border-neutral-700 pl-3">
          <ReplyText text={line.result} />
        </blockquote>
      )}
      {act.do === "council" && <Council act={act} asked={line.council} />}
      {act.do !== "message" && line.result && <p className="whitespace-pre-line break-words text-neutral-300">{act.do === "queue_note" ? `Release Manager: ${line.result}` : line.result}</p>}
    </li>
  );
}

function Council({ act, asked }: { act: Extract<DirectorAct, { do: "council" }>; asked: DirectorActionLine["council"] }) {
  const { question, choices, leaning, why, issues = [], runs = [] } = act;
  const votes = asked?.votes ?? [];
  return (
    <div className="flex flex-col gap-1 break-words text-neutral-400">
      <p className="whitespace-pre-line text-neutral-200">{question}</p>
      <ul aria-label="Choices">
        {choices.map((_, at) => (
          <li key={at}>{choiceOf(choices, at + 1)}</li>
        ))}
      </ul>
      <p className="whitespace-pre-line">{leaning === 0 ? `The Director was unsure: ${why}` : `The Director leans to: ${choices[leaning - 1] ?? choiceOf(choices, leaning)}. ${why}`}</p>
      {issues.length + runs.length > 0 && (
        <p className="flex flex-wrap gap-x-2">
          About
          {issues.map(({ repo, issue }) => (
            <IssueAt key={`${repo}#${issue}`} repo={repo} issue={issue} />
          ))}
          {runs.map((run) => (
            <RunAt key={run} run={run} />
          ))}
        </p>
      )}
      {votes.length > 0 && (
        <ul aria-label="Votes" className="flex flex-col gap-1 border-l-2 border-neutral-800 pl-3">
          {votes.map((vote) => (
            <li key={vote.member}>
              <p className="flex flex-wrap gap-x-2">
                <span>{vote.member}</span>
                <span className="min-w-0 break-words">{voterOf(vote)}</span>
                <span className="min-w-0 break-words text-neutral-200">{choiceOf(choices, vote.choice)}</span>
              </p>
              <p className="whitespace-pre-line">{vote.why}</p>
            </li>
          ))}
        </ul>
      )}
      {asked?.decided !== undefined && <p className="text-neutral-200">{`The council decided: ${choiceOf(choices, asked.decided)}`}</p>}
    </div>
  );
}

const linkLook = "min-w-0 break-all text-sky-300 hover:underline";

const closedAs = { duplicate: "duplicate of ", replaced: "replaced by ", not_needed: "not needed" };

function IssueLink({ name }: { name: string }) {
  const [repo, issue] = name.split("#");
  if (!issue) return <span className="min-w-0 break-all">{name}</span>;
  return <IssueAt repo={repo} issue={Number(issue)} />;
}

function IssueAt({ repo: at, issue }: { repo: string; issue: IssueKey }) {
  const [owner, repo] = at.split("/");
  const href = issueUrl({ owner, repo, issue });
  const named = inRepo(at, issue);
  if (!href) return <span className="min-w-0 break-all">{named}</span>;
  return (
    <a href={href} target="_blank" rel="noreferrer" className={linkLook}>
      {named}
    </a>
  );
}

function Target({ act, machines }: { act: DirectorAct; machines: Props["machines"] }) {
  if ("issue" in act) return <IssueAt repo={act.repo} issue={act.issue} />;
  if (act.do === "message") {
    const session = machines.flatMap((machine) => (machine.workspaces ?? []).flatMap((workspace) => workspace.sessions)).find(({ id }) => id === act.session);
    if (!session) return <span className="tabular-nums">{act.session.slice(0, 8)}</span>;
    return (
      <Link to="/terminals/$terminalId" params={{ terminalId: session.terminal }} className={linkLook}>
        {session.name}
      </Link>
    );
  }
  if (act.do === "queue_note") return <span className="min-w-0 break-all text-neutral-300">{act.repo}</span>;
  if (!("run" in act)) return null;
  return <RunAt run={act.run} />;
}

function RunAt({ run: id }: { run: string }) {
  const run = parseRun(id);
  return (
    <Link to="/" search={{ card: id }} className={linkLook}>
      {run ? `${inRepo(`${run.owner}/${run.repo}`, run.issue)}, run ${run.attempt}` : id}
    </Link>
  );
}

const deeds = { retry: "Retry", resume: "Resume", answer: "Send answer", stop: "Stop", comment: "Comment on", close: "Close", message: "Message a session", queue_note: "Note to the merge queue", council: "Ask the council" };

function deedOf(act: DirectorAct): string {
  if (act.do === "label") return `Label ${act.label}`;
  if (act.do === "not_taken") return act.name;
  if (act.do === "unknown") return "An action a newer Foundry wrote";
  return deeds[act.do];
}

function wordsOf(act: DirectorAct): string | undefined {
  if (act.do === "resume") return act.message;
  if (act.do === "comment") return act.text;
  if (act.do === "close") return act.why;
  if (act.do === "message") return act.text;
  if (act.do === "queue_note") return act.note;
  if (act.do === "answer") return [act.text, ...(act.answers ?? []).map(({ id, text }) => `${id}: ${text}`)].filter(Boolean).join("\n");
  return undefined;
}

const stateLook: Record<DirectorActionLine["state"], string> = {
  asked: "text-neutral-400",
  done: "text-emerald-300",
  refused: "text-amber-300",
  unknown: "text-amber-300",
  later: "text-amber-300",
};

function stateOf(line: DirectorActionLine): string {
  if (line.state === "asked") return "Doing";
  if (line.state === "done") return "Done";
  if (line.state === "refused") return `Refused: ${line.reason}`;
  return `Not known: ${line.state === "unknown" ? line.reason : "a newer Foundry wrote the result"}`;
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

function replyTitle({ follow_up, decision }: DirectorReplyEntry, entries: Entry[]): string {
  if (follow_up) return "What the Director's actions did";
  if (!decision) return "The Director's reply";
  const question = questionOf(decision, entries);
  return `What the Director did with the council's decision${question === undefined ? "" : ` on: ${question}`}`;
}

function titleOf(entry: Entry, entries: Entry[]): string {
  if (entry.kind === "message") return "Message to the Director";
  if (entry.kind === "reply") return replyTitle(entry, entries);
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
