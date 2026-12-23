import { Dialog } from "radix-ui";
import { type KeyboardEvent, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Project } from "../api";
import { useReplyDraft } from "../composerDraft";
import type { MachineView } from "../fleet";
import { useReturnFocus } from "../Modal";
import { unreached, useReply } from "../Said";
import { typing } from "../shortcut";
import { answerAt, askWord, isQuiet, stepFrom, todosOf } from "./asks";
import { CardMenuButton, StopDialog, useCardActs } from "./CardMenu";
import { followed, idOf } from "./changes";
import { Head, liveOf, projectChip, rowLook, titleOf } from "./FlowCard";
import { holdsOf } from "./holds";
import { LucideChevronLeft, LucideChevronRight, LucideExternalLink, LucideX } from "./icons";
import { barLook, look } from "./look";
import { decidable, DirectorBlock, NeedActions, needOf, TONE, useShownDraft } from "./NeedYou";
import { onThis, PeekTerminal } from "./PeekTerminal";
import { ageText, COLUMN_NAMES, type FlowBoard, type FlowCard as Placed, issueOf, upNextGroups, waitedSince } from "./place";
import { Linked, RunMessage } from "./RunMessage";

const HEAD = "font-flow-mono text-[10px] leading-[normal] tracking-[1.5px] text-(--flow-muted)";
const NAMED = 3;

export function WalkButton({ onWalk }: { onWalk: () => void }) {
  return (
    <button
      type="button"
      aria-label="Go through what needs you, one by one"
      title="Go through what needs you, one by one (A)"
      onClick={onWalk}
      className="cursor-pointer max-md:h-10 max-md:rounded-lg max-md:bg-(--flow-raised) max-md:text-sm max-md:font-semibold md:absolute md:inset-x-0 md:top-0 md:h-[70px] md:rounded-t-[10px]"
    >
      <span aria-hidden className="md:hidden">
        Go through them one by one
      </span>
      <span aria-hidden className="invisible absolute top-2.5 right-2.5 flex items-center gap-1.5 rounded-md bg-(--flow-accent) px-2 py-1 text-[11px] leading-[normal] font-semibold text-(--flow-on-accent) group-focus-within/column:visible group-hover/column:visible max-md:hidden pointer-coarse:visible">
        One by one
        <kbd className="font-flow-mono text-[10px] font-normal opacity-70 pointer-coarse:hidden">A</kbd>
      </span>
    </button>
  );
}

function Rail({ need, at, back, projects, now, onGo }: { need: Placed[]; at: string; back: Map<string, Placed[]>; projects: Project[]; now: number; onGo: (card: Placed) => void }) {
  const current = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    current.current?.scrollIntoView?.({ block: "nearest" });
  }, [at]);
  return (
    <ol aria-label="What needs you" className="flex min-h-0 flex-col gap-0.5 overflow-y-auto border-r border-(--flow-border) p-2 max-md:hidden">
      {need.map((card) => {
        const chip = projectChip(card.project, projects);
        const issue = issueOf(card, projects)?.issue;
        const word = askWord(card);
        const since = waitedSince(card);
        const holds = back.get(card.key)?.length ?? 0;
        const on = card.key === at;
        return (
          <li key={card.key}>
            <button
              ref={on ? current : undefined}
              type="button"
              aria-current={on ? "true" : undefined}
              onClick={() => onGo(card)}
              className={`flex w-full cursor-pointer flex-col gap-1.5 rounded-md px-2.5 py-2 text-left leading-[normal] ${on ? "bg-(--flow-raised) outline-1 outline-offset-[-0.5px] outline-(--flow-accent) outline-solid" : "hover:bg-(--flow-raised)"}`}
            >
              <span className="flex w-full items-center gap-1.5 text-[11px]">
                {chip && <span className={chip.look}>{chip.letters}</span>}
                {issue !== undefined && <span className="font-flow-mono text-(--flow-muted)">#{issue}</span>}
                <span className={word.tone ? TONE[word.tone] : "text-(--flow-muted)"}>{word.text}</span>
                {since !== undefined && <span className="ml-auto font-flow-mono text-(--flow-muted)">{ageText(now - since)}</span>}
              </span>
              <span className="line-clamp-2 text-xs leading-4 break-words text-(--flow-text)">{titleOf(card)}</span>
              {holds > 0 && <span className="text-[11px] text-(--flow-accent-text)">{`holds back ${holds}`}</span>}
            </button>
          </li>
        );
      })}
    </ol>
  );
}

function ReplyForm({ terminal, name }: { terminal: string; name: string }) {
  const [sent, setSent] = useState(false);
  const answer = useReply(terminal, () => setSent(true), useReplyDraft(terminal));
  return (
    <form
      className="flex flex-col gap-1.5"
      onSubmit={(event) => {
        event.preventDefault();
        void answer.send();
      }}
    >
      <div className="flex items-end gap-2">
        <textarea
          aria-label={`Reply to ${name}`}
          placeholder="Tell it what to do next…"
          rows={2}
          value={answer.draft}
          disabled={answer.sending}
          onChange={(event) => {
            setSent(false);
            answer.setDraft(event.target.value);
          }}
          onKeyDown={(event) => {
            if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
            event.preventDefault();
            void answer.send();
          }}
          className="min-w-0 flex-1 resize-y rounded-md border border-(--flow-border) bg-(--flow-raised) px-2.5 py-2 text-[13px] leading-[18px] text-(--flow-text) outline-none placeholder:text-(--flow-muted) focus:border-(--flow-accent) max-md:text-base"
        />
        <button type="submit" disabled={answer.sending || answer.draft.trim() === ""} className={`${look(true)} max-md:flex-none disabled:opacity-60`}>
          Send
        </button>
      </div>
      {answer.trouble && (
        <p role="alert" className={`text-xs ${TONE.err}`}>
          {unreached(name)}
        </p>
      )}
      {sent && (
        <p role="status" className="text-xs text-(--flow-muted)">
          Sent.
        </p>
      )}
    </form>
  );
}

function HoldsBack({ cards }: { cards: Placed[] }) {
  if (cards.length === 0) return null;
  return (
    <section>
      <h3 className={HEAD}>{`HOLDS BACK ${cards.length}`}</h3>
      <ul className="flex flex-col gap-1 pt-1.5 text-xs leading-[17px]">
        {cards.slice(0, NAMED).map((card) => (
          <li key={card.key} className="flex gap-2">
            <span className="shrink-0 font-flow-mono text-[11px] text-(--flow-muted)">#{card.issue}</span>
            <span className="min-w-0 break-words">{titleOf(card)}</span>
          </li>
        ))}
        {cards.length > NAMED && <li className="text-(--flow-muted)">{`and ${cards.length - NAMED} more`}</li>}
      </ul>
    </section>
  );
}

function Ask({ card }: { card: Placed }) {
  const need = needOf(card);
  const held = card.run?.held;
  const todos = todosOf(card);
  const answer = answerAt(card);
  const drafted = decidable(useShownDraft(card));
  return (
    <>
      {need && held && <RunMessage kind={held} text={need.reason} />}
      {need && !held && (
        <p data-reason className={`text-sm leading-5 break-words whitespace-pre-line ${TONE[need.tone]}`}>
          <Linked text={need.reason} />
        </p>
      )}
      {todos.length > 0 && (
        <section>
          <h3 className={HEAD}>{isQuiet(card) ? "WHY IT IS HERE" : "WHAT TO DO"}</h3>
          {todos.map((todo) => (
            <p key={todo} className="pt-1.5 text-sm leading-5 break-words">
              <Linked text={todo} />
            </p>
          ))}
        </section>
      )}
      <DirectorBlock card={card} />
      <div className="flex flex-wrap items-start gap-x-1.5 max-md:gap-x-2">
        {answer && (
          <a href={answer.url} target="_blank" rel="noreferrer" className={`${look(!drafted)} mt-1 gap-1.5 max-md:flex-none`}>
            {answer.words}
            <LucideExternalLink className={`size-3 ${drafted ? "" : "[&_path]:fill-(--flow-on-accent)"}`} />
          </a>
        )}
        <NeedActions card={card} second={answer !== undefined && !drafted} />
      </div>
    </>
  );
}

function Detail({ card, left, back, projects, machines, here, now }: { card: Placed; left: string | undefined; back: Placed[]; projects: Project[]; machines: MachineView[]; here: string | undefined; now: number }) {
  const [stopping, setStopping] = useState(false);
  const acts = useCardActs(card, projects, () => setStopping(true));
  const word = askWord(card);
  const since = waitedSince(card);
  const lead = card.lead?.kind === "session" ? card.lead : undefined;
  const row = lead && rowLook(lead, card, now);
  const place = card.workspaces[0];
  return (
    <div className="flex flex-col gap-4 px-6 py-5 max-md:px-4 max-md:py-4">
      <div className="group/card flex flex-col gap-2">
        <div className="flex items-center gap-2">
          <Head card={card} projects={projects} machines={machines} peek />
          {left === undefined && (
            <span className="text-xs leading-[normal]">
              <span className={word.tone ? TONE[word.tone] : "text-(--flow-muted)"}>{word.text}</span>
              {since !== undefined && <span className="text-(--flow-muted)">{` for ${ageText(now - since)}`}</span>}
            </span>
          )}
          {card.kind !== "alert" && acts.length > 0 && (
            <span className="ml-auto">
              <CardMenuButton acts={acts} />
            </span>
          )}
        </div>
        <h3 className="text-[20px] leading-[26px] font-semibold break-words">{titleOf(card)}</h3>
      </div>
      {left === undefined ? (
        <Ask card={card} />
      ) : (
        <p role="status" className="rounded-md bg-(--flow-raised) px-3 py-2.5 text-sm leading-5">
          {left}
        </p>
      )}
      {left === undefined && <HoldsBack cards={back} />}
      {lead && row && (
        <section aria-label="Its terminal" className="overflow-hidden rounded-lg bg-(--flow-card) outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-solid">
          <p className="flex items-baseline gap-2 px-3 py-2 text-xs leading-[normal]">
            <span className="font-semibold">{row.name}</span>
            <span className={`text-[11px] ${row.labelLook}`}>{row.label}</span>
            {place && <span className="ml-auto min-w-0 truncate font-flow-mono text-[11px] text-(--flow-muted)">{[place.machine?.name, place.workspace.branch].filter(Boolean).join(" · ")}</span>}
          </p>
          <PeekTerminal terminal={lead} name={row.name} here={here} readOnly={liveOf(card)?.gating === true} />
        </section>
      )}
      {lead && isQuiet(card) && lead.state === "idle" && lead.relay !== true && onThis(lead.machine, here) && <ReplyForm terminal={lead.terminal} name={titleOf(card)} />}
      <StopDialog card={card} open={stopping} onOpenChange={setStopping} />
    </div>
  );
}

export function NeedView({
  board,
  all,
  at,
  projects,
  machines,
  here,
  now,
  onGo,
  onClose,
}: {
  board: FlowBoard;
  all: FlowBoard;
  at: string;
  projects: Project[];
  machines: MachineView[];
  here: string | undefined;
  now: number;
  onGo: (card: Placed) => void;
  onClose: () => void;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const focus = useReturnFocus();
  const body = useRef<HTMLDivElement>(null);
  const need = board.columns.need;
  const back = useMemo(() => {
    const { holds } = holdsOf(upNextGroups(all.columns.next).waiting, { ...board, columns: { ...board.columns, next: all.columns.next } }, projects);
    return new Map(holds.flatMap(({ card, behind }): [string, Placed[]][] => (card ? [[card.key, behind.map((one) => one.card)]] : [])));
  }, [board, all, projects]);
  const [held, setHeld] = useState<Placed>();
  const kept = held?.key === at ? held : undefined;
  const found = followed(all, at, kept && idOf(kept));
  if (found?.key === at && found !== held) setHeld(found);
  const card = found?.key === at ? found : kept;
  const again = found !== undefined && found.key !== at && found.column === "need" ? found : undefined;
  useLayoutEffect(() => {
    if (again) onGo(again);
  }, [again, onGo]);
  const place = need.findIndex((one) => one.key === at);
  const [spot, setSpot] = useState(Math.max(place, 0));
  if (place >= 0 && place !== spot) setSpot(place);
  const left = place >= 0 || found?.column === "need" ? undefined : found ? `It no longer needs you. It is in ${COLUMN_NAMES[found.column]} now.` : "It no longer needs you, and it has left the board.";
  const before = stepFrom(need, at, spot, -1);
  const after = stepFrom(need, at, spot, 1);
  const count = need.length === 0 ? "Nothing needs you" : place >= 0 ? `${place + 1} of ${need.length}` : `${need.length} left`;
  useEffect(() => {
    if (body.current) body.current.scrollTop = 0;
  }, [at]);
  const step = (to: Placed | undefined) => {
    if (!to) return;
    onGo(to);
    panel.current?.focus();
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.metaKey || event.ctrlKey || event.altKey || typing(event.target) || !panel.current?.contains(event.target as Node)) return;
    const key = event.key.toLowerCase();
    const to = key === "j" || key === "arrowright" ? after : key === "k" || key === "arrowleft" ? before : null;
    if (to === null) return;
    event.preventDefault();
    step(to);
  };
  return (
    <Dialog.Root open onOpenChange={(open) => !open && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-30 bg-black/60" />
        <Dialog.Content
          ref={panel}
          tabIndex={-1}
          aria-describedby={undefined}
          onKeyDown={onKeyDown}
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            panel.current?.focus();
          }}
          {...focus}
          onEscapeKeyDown={(event) => {
            event.stopPropagation();
            if (!(event.target instanceof HTMLTextAreaElement) || event.target.closest("form") === null || event.target.value === "") return;
            event.preventDefault();
            panel.current?.focus();
          }}
          className="motion-safe:animate-dock-in fixed inset-0 z-30 m-auto flex flex-col overflow-hidden bg-(--flow-bg) font-flow leading-[normal] text-(--flow-text) outline-none md:h-[min(820px,calc(100dvh-48px))] md:w-[min(1080px,calc(100vw-48px))] md:rounded-xl md:shadow-[0_16px_60px_var(--flow-shadow)] md:outline-1 md:outline-(--flow-border) md:outline-solid"
        >
          <div className="flex shrink-0 items-center gap-3 border-b border-(--flow-border) px-5 py-3 max-md:px-4">
            <Dialog.Title className="flex items-center gap-1.75 font-flow-mono text-[10px] font-normal tracking-[1.5px] text-(--flow-muted)">
              <span aria-hidden className="size-1.5 rounded-full bg-(--flow-accent)" />
              NEED YOU
            </Dialog.Title>
            <span className="font-flow-mono text-xs text-(--flow-accent-text)">{count}</span>
            <span aria-live="polite" className="sr-only">
              {card && `${count}: ${titleOf(card)}`}
            </span>
            <Dialog.Close aria-label="Back to the board" title="Back to the board (Esc)" className="-m-1 ml-auto grid size-6 cursor-pointer place-items-center rounded-sm text-(--flow-muted) hover:text-(--flow-text) max-md:-m-3 max-md:ml-auto max-md:size-10">
              <LucideX className="size-4" />
            </Dialog.Close>
          </div>
          <div className="grid min-h-0 flex-1 grid-rows-[minmax(0,1fr)] md:grid-cols-[272px_minmax(0,1fr)]">
            <Rail need={need} at={at} back={back} projects={projects} now={now} onGo={onGo} />
            <div ref={body} className="min-h-0 overflow-y-auto">
              {card && <Detail key={card.key} card={card} left={left} back={back.get(card.key) ?? []} projects={projects} machines={machines} here={here} now={now} />}
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-2 border-t border-(--flow-border) px-5 py-3 max-md:px-4">
            <button type="button" disabled={!before} onClick={() => step(before)} className={`${barLook(false)} max-md:flex-1`}>
              <LucideChevronLeft className="size-3.5" />
              Previous
            </button>
            <button type="button" disabled={!after} onClick={() => step(after)} className={`${barLook(left !== undefined && after !== undefined)} max-md:flex-1`}>
              Next
              <LucideChevronRight className="size-3.5" />
            </button>
            <span className="ml-auto text-[11px] text-(--flow-muted) max-md:hidden">J next · K previous · Esc back to the board</span>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
