import { useMutation, useMutationState, useQuery, useQueryClient } from "@tanstack/react-query";
import { type ReactNode, type Ref, useEffect, useId, useRef, useState } from "react";
import { answerDecision, ApiError, type HeldUp, openDecision } from "../api";
import { issueShown } from "../factory";
import type { GivenDecision, OpenChoice, OpenDecision, OpenQuestion } from "../generated/rest";
import type { AnswerKind, GivenAnswer, RunDecision } from "../generated/wire";
import { lostFocus } from "../Modal";
import { pollEvery } from "../poll";
import { flowAttentionKey } from "./attention";
import { useCopied } from "./CopyLink";
import { forgetPicks, OTHER, type Pick, pickAnswer, usePicks } from "./decisionDraft";
import { LucideCopy } from "./icons";
import { look } from "./look";
import { TONE } from "./needText";
import type { FlowCard as Placed } from "./place";
import { Linked } from "./RunMessage";

const WORKING_EVERY = 2000;

const UNSURE = "arbiter-unsure";

export const questionOf = ({ code, decision }: HeldUp): RunDecision | undefined => {
  if (code !== undefined && code !== UNSURE) return undefined;
  return decision?.questions.some((question) => question.answer === undefined) ? decision : undefined;
};

export const decisionOf = (card: Placed) => (card.run?.held ? questionOf(card.run.item) : undefined);

function givenOf(question: OpenQuestion, pick: Pick | undefined): GivenAnswer | undefined {
  if (pick === undefined) return undefined;
  const typed = pick.text.trim();
  if (pick.at === OTHER) return pick.kind && typed ? { id: question.id, kind: pick.kind, text: typed } : undefined;
  const choice = question.choices[pick.at];
  if (choice === undefined || (choice.needs_text && !typed)) return undefined;
  return { id: question.id, kind: choice.kind, text: choice.needs_text ? typed : choice.text };
}

const HEAD = "text-[11px] leading-[normal] text-(--flow-muted)";
const FIELD = "w-full resize-y rounded-md border border-(--flow-border) bg-(--flow-bg) px-2.5 py-2 text-xs leading-[17px] text-(--flow-text) outline-none placeholder:text-(--flow-dim) focus:border-(--flow-muted) max-md:text-base";

function Said({ head, text }: { head: string; text: string | undefined }) {
  if (text === undefined) return null;
  return (
    <div className="flex flex-col gap-0.5">
      <h5 className={HEAD}>{head}</h5>
      <p className="break-words whitespace-pre-line">
        <Linked text={text} />
      </p>
    </div>
  );
}

function ChoiceButton({ on, disabled, onPick, children }: { on: boolean; disabled: boolean; onPick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      aria-pressed={on}
      disabled={disabled}
      onClick={onPick}
      className={`cursor-pointer rounded-md border bg-(--flow-card) px-2.5 py-1.5 text-left text-xs leading-[17px] break-words text-(--flow-text) disabled:cursor-default disabled:opacity-60 max-md:min-h-10 ${on ? "border-(--flow-accent) font-semibold" : "border-(--flow-border) hover:border-(--flow-muted)"}`}
    >
      {children}
    </button>
  );
}

function Choices({ question, pick, disabled, onPick }: { question: OpenQuestion; pick: Pick | undefined; disabled: boolean; onPick: (pick: Pick) => void }) {
  const name = useId();
  const picked = typeof pick?.at === "number" ? question.choices[pick.at] : undefined;
  const typed = pick?.text ?? "";
  const field = (label: string, placeholder: string) =>
    pick && (
      <textarea aria-label={`${label} for ${question.id}`} rows={2} value={typed} disabled={disabled} placeholder={placeholder} onChange={(event) => onPick({ ...pick, text: event.target.value })} className={FIELD} />
    );
  const kinds: { kind: AnswerKind; words: string }[] = [
    { kind: "settle", words: "It settles the finding" },
    { kind: "fix", words: "It sends the finding back to be fixed" },
  ];
  return (
    <form aria-label={`Answers to ${question.id}`} onSubmit={(event) => event.preventDefault()} className="flex flex-col gap-1.5">
      {question.choices.map((choice: OpenChoice, at) => (
        <ChoiceButton key={at} on={pick?.at === at} disabled={disabled} onPick={() => onPick({ at, text: typed })}>
          {choice.text}
        </ChoiceButton>
      ))}
      <ChoiceButton on={pick?.at === OTHER} disabled={disabled} onPick={() => onPick({ at: OTHER, kind: pick?.kind, text: typed })}>
        Other
      </ChoiceButton>
      {picked?.needs_text && field("Instruction", "What the build session must do.")}
      {pick?.at === OTHER && (
        <>
          {field("Other answer", "Your answer, in your own words.")}
          <fieldset className="flex flex-col gap-1">
            <legend className={`${HEAD} pb-1`}>What does this answer do?</legend>
            {kinds.map(({ kind, words }) => (
              <label key={kind} className="flex items-center gap-2 max-md:min-h-10">
                <input type="radio" name={name} checked={pick.kind === kind} disabled={disabled} onChange={() => onPick({ ...pick, kind })} className="size-3.5 shrink-0 cursor-pointer accent-(--flow-accent)" />
                {words}
              </label>
            ))}
          </fieldset>
        </>
      )}
    </form>
  );
}

function Line({ line }: { line: string }) {
  const { said, copy } = useCopied(line);
  const does = said === "copied" ? "Copied" : said === "failed" ? "Could not copy" : "Copy";
  return (
    <li className="flex items-start gap-1.5">
      <code className="block min-w-0 flex-1 rounded border border-(--flow-border) bg-(--flow-bg) px-2 py-1 font-flow-mono text-[11px] break-words whitespace-pre-wrap select-all">{line}</code>
      <button type="button" aria-label={`${does} ${line}`} title={does} onClick={copy} className="flex min-h-6 shrink-0 cursor-pointer items-center gap-1 rounded px-1 text-[11px] text-(--flow-muted) hover:text-(--flow-text) max-md:min-h-10 max-md:min-w-10 max-md:justify-center">
        {said === undefined ? <LucideCopy className="size-3" /> : <span className={said === "copied" ? "text-(--flow-ok)" : "text-(--flow-err)"}>{does}</span>}
      </button>
    </li>
  );
}

function Lines({ lines }: { lines: string[] }) {
  return (
    <ul className="flex flex-col gap-1">
      {lines.map((line) => (
        <Line key={line} line={line} />
      ))}
    </ul>
  );
}

const DOES: Record<AnswerKind, string> = { settle: "settled", fix: "sent back to be fixed" };

function failureText(given: GivenDecision): string | undefined {
  if (given.failed === undefined) return undefined;
  return given.failed.part === "post"
    ? `Your answer is stored, but it could not be posted on the pull request: ${given.failed.reason}`
    : `Your answer is posted on the pull request, but the run could not be resumed: ${given.failed.reason}`;
}

interface Places {
  act: Ref<HTMLButtonElement>;
  said: Ref<HTMLParagraphElement>;
}

function Outcome({ given, sending, onRetry, act, said }: { given: GivenDecision; sending: boolean; onRetry: () => void } & Places) {
  const failure = failureText(given);
  return (
    <>
      <ul aria-label="Your answer" className="flex flex-col gap-1">
        {given.answers.map((answer) => (
          <li key={answer.id} className="break-words whitespace-pre-line">
            <span className="font-flow-mono text-[10px] text-(--flow-muted)">{answer.id}</span> {DOES[answer.kind]}: {answer.text}
          </li>
        ))}
      </ul>
      {failure !== undefined && !sending ? (
        <>
          <p role="alert" className={`break-words ${TONE.err}`}>
            <Linked text={failure} />
          </p>
          <div className="flex">
            <button ref={act} type="button" onClick={onRetry} className={look(true)} data-primary>
              Retry
            </button>
          </div>
        </>
      ) : (
        <p ref={said} tabIndex={-1} role="status" className="text-(--flow-muted) outline-none">
          {given.resumed ? "The question is answered, and the run goes on." : "Sending the answer…"}
        </p>
      )}
      {given.posted !== undefined && (
        <a href={given.posted} target="_blank" rel="noreferrer" className="self-start underline underline-offset-2">
          The posted answer
        </a>
      )}
    </>
  );
}

function Report({ text }: { text: string }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="flex flex-col gap-1">
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className="cursor-pointer self-start text-(--flow-muted) underline underline-offset-2">
        {open ? "Hide the session's report" : "Show the session's report"}
      </button>
      {open && <p className="max-h-60 overflow-y-auto break-words whitespace-pre-line">{text}</p>}
    </div>
  );
}

function Pasting({ told, said }: { told: OpenDecision; said: Ref<HTMLParagraphElement> | undefined }) {
  const lines = told.given?.lines;
  return (
    <div className="flex flex-col gap-1.5">
      <p ref={said} tabIndex={-1} role="alert" className={`break-words outline-none ${TONE.warn}`}>
        <Linked text={`Foundry cannot post the answer: ${told.cannot_post}`} />
      </p>
      <p>
        {"An instructor can answer on the "}
        <a href={told.pr_url} target="_blank" rel="noreferrer" className="underline underline-offset-2">
          pull request
        </a>
        {lines ? ": paste this there, then set factory:ready on the issue." : ": paste one line for each question there, with your own words in place of <instruction> or <reason>, then set factory:ready on the issue."}
      </p>
      {lines ? <Lines lines={lines} /> : told.questions.map((question) => <Lines key={question.id} lines={question.lines} />)}
    </div>
  );
}

const sentence = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

export function DecisionPart({ card }: { card: Placed }) {
  const waits = decisionOf(card);
  const run = card.run?.held ? card.run.item.run : undefined;
  return waits && run !== undefined ? <Decision key={run} run={run} waits={waits} issueUrl={card.issueUrl} /> : null;
}

function Decision({ run, waits, issueUrl }: { run: string; waits: RunDecision; issueUrl: string | undefined }) {
  const client = useQueryClient();
  const head = useId();
  const queryKey = ["run-decision", run];
  const mutationKey = ["run-answer", run];
  const read = useQuery({
    queryKey,
    queryFn: () => openDecision(run),
    retry: false,
    refetchInterval: (query) => pollEvery(WORKING_EVERY, query.state.data?.given?.working === true)(query),
  });
  const picks = usePicks(run);
  const sendingHere = useMutationState({ filters: { mutationKey, status: "pending" } }).length > 0;
  const answering = useMutation({
    mutationKey,
    mutationFn: (answers: GivenAnswer[] | undefined) => answerDecision(run, answers),
    onSuccess: (told) => {
      client.setQueryData(queryKey, told);
      if (told.given) forgetPicks(run);
    },
    onError: () => client.invalidateQueries({ queryKey }),
    onSettled: () => client.invalidateQueries({ queryKey: flowAttentionKey }),
  });
  const told = read.data;
  const sending = sendingHere || told?.given?.working === true;
  const act = useRef<HTMLButtonElement>(null);
  const said = useRef<HTMLParagraphElement>(null);
  const acted = useRef(false);
  const go = (answers: GivenAnswer[] | undefined) => {
    acted.current = true;
    answering.mutate(answers);
  };
  useEffect(() => {
    if (!acted.current) return;
    if (lostFocus()) (act.current ?? said.current)?.focus();
    if (!sending) acted.current = false;
  }, [sending, told, answering.error]);
  const refused = answering.error && (
    <p role="alert" className={`break-words ${TONE.err}`}>
      {sentence(answering.error.message)}
    </p>
  );
  const frame = (children: ReactNode) => (
    <section aria-labelledby={head} data-decision className="flex min-w-0 flex-col gap-2.5 rounded-md border border-(--flow-border) bg-(--flow-raised) px-3 py-2.5 text-xs leading-[17px] text-(--flow-text)">
      <div className="flex flex-wrap items-baseline justify-between gap-x-2">
        <h3 id={head} className="font-semibold">
          The Director asks
        </h3>
        <a href={told?.pr_url ?? waits.pr_url} target="_blank" rel="noreferrer" className="underline underline-offset-2">
          {told ? `Pull request #${told.pr}` : "Pull request"}
        </a>
      </div>
      {children}
    </section>
  );
  if (told === undefined) {
    if (!read.error)
      return frame(
        <p role="status" className="text-(--flow-muted)">
          Reading the question…
        </p>,
      );
    const over = read.error instanceof ApiError && read.error.status === 409;
    return frame(
      <>
        {refused}
        <p role="alert" className={`break-words ${over ? "text-(--flow-muted)" : TONE.err}`}>
          {over ? sentence(read.error.message) : `The question could not be read: ${read.error.message}`}
        </p>
        {!over && (
          <>
            {waits.questions
              .filter((question) => question.answer === undefined)
              .map((question) => (
                <p key={question.id} data-asked className="font-semibold break-words whitespace-pre-line">
                  {question.question}
                </p>
              ))}
            <p>
              {"The factory's comment on the "}
              {issueUrl === undefined ? (
                "issue"
              ) : (
                <a href={issueUrl} target="_blank" rel="noreferrer" className="underline underline-offset-2">
                  issue
                </a>
              )}
              {" gives the lines to paste on the "}
              <a href={waits.pr_url} target="_blank" rel="noreferrer" className="underline underline-offset-2">
                pull request
              </a>
              .
            </p>
          </>
        )}
        <button type="button" disabled={read.isFetching} onClick={() => void read.refetch()} className={`${look(false)} self-start disabled:opacity-60`}>
          Read it again
        </button>
      </>,
    );
  }
  const { given } = told;
  const answers = told.questions.map((question) => givenOf(question, picks[question.id]));
  const ready = answers.every((answer) => answer !== undefined);
  const asking = given === undefined && told.cannot_post === undefined;
  return frame(
    <>
      {told.questions.map((question) => (
        <div key={question.id} data-question={question.id} className="flex flex-col gap-1.5">
          <h4 className="flex flex-col gap-0.5">
            <span className="flex flex-wrap gap-x-2 font-flow-mono text-[10px] text-(--flow-muted)">
              <span>{question.id}</span>
              {question.site !== undefined && <span className="break-all">{question.site}</span>}
            </span>
            {question.title !== undefined && <span className="break-words">{question.title}</span>}
          </h4>
          <Said head="The Director's reasoning" text={question.reasoning} />
          <Said head="The build session's objection" text={question.objection} />
          <p data-asked className="font-semibold break-words whitespace-pre-line">
            {question.question}
          </p>
          {asking && (
            <Choices
              question={question}
              pick={picks[question.id]}
              disabled={sending}
              onPick={(pick) => {
                if (answering.error) answering.reset();
                pickAnswer(run, question.id, pick);
              }}
            />
          )}
        </div>
      ))}
      {told.decided.length > 0 && (
        <div data-decided className="flex flex-col gap-1">
          <h4 className={HEAD}>Already decided</h4>
          <ul className="flex flex-col gap-1">
            {told.decided.map((ruling) => (
              <li key={ruling.id} className="break-words">
                <span className="font-flow-mono text-[10px] text-(--flow-muted)">{ruling.id}</span> {ruling.ruling === "stands" ? "is to be fixed" : "needs no fix"}: {ruling.reason}
              </li>
            ))}
          </ul>
        </div>
      )}
      {told.report !== undefined && <Report text={told.report} />}
      {refused}
      {given && <Outcome given={given} sending={sending} onRetry={() => go(undefined)} act={act} said={said} />}
      {told.cannot_post !== undefined && given?.resumed !== true && <Pasting told={told} said={given ? undefined : said} />}
      {given?.resumed !== true && (
        <p className="text-(--flow-muted)">
          {"Answering does not edit the issue: to change what the issue asks for, edit "}
          {told.issue_url ? (
            <a href={told.issue_url} target="_blank" rel="noreferrer" className="underline underline-offset-2">
              {`issue ${issueShown(told.issue)}`}
            </a>
          ) : (
            `issue ${issueShown(told.issue)}`
          )}
          .
        </p>
      )}
      {asking && (
        <div className="flex">
          <button ref={act} type="button" disabled={!ready || sending} aria-busy={sending || undefined} onClick={() => go(answers.filter((answer) => answer !== undefined))} className={`${look(true)} disabled:opacity-60`} data-primary>
            {sending ? "Sending the answer…" : "Continue"}
          </button>
        </div>
      )}
    </>,
  );
}
