import { useQuery } from "@tanstack/react-query";
import { memo } from "react";
import { ARCHIVE_ICON, startsIn, TerminalMenu, useCardCommands, WorkspaceMenu } from "./TerminalMenu";
import type { Card } from "./lanes";
import { StepChips } from "./NextSteps";
import { nextSteps } from "./next";
import { ShipLine } from "./Shipping";
import { shippingQuery } from "./shippingRead";
import { branchOf, type EndedSession } from "./fleet";
import { FactoryMark, OpenPrLink, RunPr } from "./FactoryMark";
import { PEEKS, usePeeking } from "./BoardPeek";
import { needsYou, sessionGlyph, sessionLabel, words, type Glyph } from "./labels";
import { useNow } from "./StepsPanel";
import { inState } from "./trail";
import { glyphFill, glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { Named, Now } from "./Now";
import { reply } from "./reply";
import { Said } from "./Said";
import { useCardChanges, useCardPr, useOnScreen } from "./cardChanges";
import { TerminalLink } from "./TerminalLink";
import { sameShown, type ShownProps } from "./BoardList";
import { ProjectFace } from "./ProjectFace";

const ROWS_SHOWN = 4;

function CardPrBadge({ card, leaving, known }: { card: Card; leaving: boolean; known: boolean }) {
  const pr = useCardPr(card, true, leaving, known);
  return <OpenPrLink pr={pr} />;
}

function CardIdleSteps({ card, row, leaving, statesKey }: { card: Card; row: Card["rows"][number]; leaving: boolean; statesKey: string }) {
  const { data: changes } = useCardChanges(card, true, leaving);
  const { data: shipping } = useQuery({ ...shippingQuery(card.workspace.id), enabled: false });
  const steps = changes ? nextSteps(changes, shipping) : [];
  if (steps.length === 0) return null;
  return (
    <div className="pt-1 pb-1.5 pl-9">
      <StepChips key={statesKey} steps={steps} name={row.name} send={(prompt) => reply(row.terminal, prompt)} look="card" />
    </div>
  );
}

export const WorkspaceCard = memo(function WorkspaceCard({ card, showMachine, arrived = false, leaving, hereId, knownHere, onNavigate }: ShownProps) {
  const [ref, onScreen] = useOnScreen<HTMLElement>();
  const { workspace, machine, rows, lead } = card;
  const id = `ws-card-${workspace.id}`;
  const shown = rows.slice(0, ROWS_SHOWN);
  const commands = useCardCommands();
  const here = hereId === machine.id;
  const starts = !!commands && startsIn(machine, hereId) && !leaving;
  const idle = here && !leaving ? rows.find((r) => r.session && r.glyph === "ready") : undefined;
  const peeking = usePeeking();
  const run = workspace.factory;
  const showPr = onScreen && !leaving && workspace.factory?.prUrl === undefined;
  const openTerminal = peeking ? peeking.peek : onNavigate;
  const opener = (text: string) =>
    lead ? (
      <TerminalLink terminal={lead.terminal} onOpen={openTerminal} {...PEEKS} className="hover:underline hover:decoration-neutral-600 hover:underline-offset-4">
        {text}
      </TerminalLink>
    ) : (
      text
    );
  const archive = commands && (
    <button
      type="button"
      aria-label={`Archive ${workspace.name}`}
      title={words.archive}
      onClick={() => commands.archive(workspace.id)}
      className="-my-1 grid size-6 shrink-0 place-items-center self-center rounded text-neutral-500 hover:bg-neutral-800 hover:text-neutral-100 pointer-fine:opacity-0 pointer-fine:group-focus-within/card:opacity-100 pointer-fine:group-hover/card:opacity-100"
    >
      <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <path d={ARCHIVE_ICON} />
      </svg>
    </button>
  );
  return (
    <WorkspaceMenu workspace={workspace}>
    <article
      ref={ref}
      {...(run ? { "aria-label": workspace.name } : { "aria-labelledby": id })}
      data-arrived={arrived || undefined}
      className={`group/card relative flex flex-col overflow-hidden rounded-xl border border-neutral-800 bg-neutral-900/60 transition-colors [content-visibility:auto] [contain-intrinsic-size:auto_132px] hover:border-neutral-700 ${arrived ? "motion-safe:animate-arrive" : ""}`}
    >
      <span aria-hidden="true" className={`absolute inset-y-0 left-0 w-1 ${lead ? glyphFill[lead.glyph] : "bg-neutral-800"}`} />
      {run ? (
        <header className="flex flex-col gap-1 px-4 pt-3 pb-2">
          <div className="flex items-center gap-2">
            <ProjectFace project={workspace.project} />
            <h3 id={id} className="min-w-0 flex-1 truncate text-[15px] font-semibold text-neutral-100">
              {opener(workspace.project)}
            </h3>
            {archive}
          </div>
          <p className="flex min-w-0 items-center gap-2 text-xs text-neutral-500">
            <FactoryMark run={run} compact />
            <RunPr run={run} />
            {showPr && <CardPrBadge card={card} leaving={leaving} known={knownHere} />}
            <span className="truncate" title={`Runs on ${machine.id}`}>
              {machine.name}
            </span>
          </p>
        </header>
      ) : (
        <header className="flex flex-col gap-0.5 px-4 pt-3 pb-2">
          <div className="flex items-baseline gap-2">
            <h3 id={id} className="min-w-0 flex-1 truncate text-[15px] font-semibold text-neutral-100">
              {opener(workspace.name)}
            </h3>
            {showPr && <CardPrBadge card={card} leaving={leaving} known={knownHere} />}
            {showMachine && (
              <span className="shrink-0 text-xs text-neutral-500" title={`Runs on ${machine.id}`}>
                {machine.name}
              </span>
            )}
            {archive}
          </div>
          <p className="flex min-w-0 items-center gap-1.5 font-mono text-xs text-neutral-500">
            <ProjectFace project={workspace.project} />
            <span className="truncate">
              {workspace.project} · {branchOf(workspace)}
            </span>
          </p>
        </header>
      )}
      <ul className="flex flex-col px-2 pb-2">
        {shown.map((row) => (
          <li key={row.terminal}>
            <TerminalMenu id={row.terminal}>
              <TerminalLink
                terminal={row.terminal}
                onOpen={openTerminal}
                title={row.title ? `${row.name}: ${row.title}` : undefined}
                {...PEEKS}
                aria-current={peeking?.peeked === row.terminal ? "true" : undefined}
                className={`flex items-start gap-2.5 rounded-md px-2 py-1 text-sm hover:bg-neutral-800/80 ${peeking?.peeked === row.terminal ? "bg-neutral-800 shadow-[inset_2px_0_0] shadow-sky-400" : ""} ${row.glyph === "done" || row.glyph === "away" ? "text-neutral-500" : "text-neutral-200"}`}
              >
                <span className="flex h-5 shrink-0 items-center">
                  <StateGlyph glyph={row.glyph} />
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex items-baseline gap-2 leading-5">
                    <Named name={row.name} title={row.title} />
                    <StateLabel of={row} className={`shrink-0 text-xs ${glyphText[row.glyph]}`} />
                    {row.since !== undefined && <InState since={row.since} glyph={row.glyph} />}
                  </span>
                  {row.now && <Now step={row.now} />}
                </span>
              </TerminalLink>
            </TerminalMenu>
            {row.said && <Said said={row.said} name={row.name} terminal={row.terminal} canReply={row.glyph === "ready"} />}
            {onScreen && row === idle && <CardIdleSteps card={card} row={row} leaving={leaving} statesKey={rows.map((r) => r.glyph).join(" ")} />}
          </li>
        ))}
        {rows.length > shown.length && <li className="px-2 py-1 text-xs text-neutral-500">+{rows.length - shown.length} more</li>}
        {rows.length === 0 && workspace.ended && <EndedRow ended={workspace.ended} />}
        {rows.length === 0 && (!workspace.ended || starts) && (
          <li className="flex flex-wrap items-baseline gap-x-3 px-2 py-1 text-xs text-neutral-500">
            {!workspace.ended && "No terminals"}
            {starts && (
              <>
                <button type="button" aria-label={`New session in ${workspace.name}`} onClick={() => commands.onNewSession(workspace.id, workspace.name)} className="text-sky-400 hover:text-sky-300">
                  New session
                </button>
                <button type="button" aria-label={`New shell in ${workspace.name}`} onClick={() => commands.shell(workspace.id)} className="text-sky-400 hover:text-sky-300">
                  New shell
                </button>
              </>
            )}
          </li>
        )}
      </ul>
      {commands && here && !leaving ? (
        onScreen ? (
          <ShipLine
            workspace={workspace.id}
            name={workspace.name}
            enabled
            onArchive={() => commands.archive(workspace.id)}
            className="mt-auto border-t border-neutral-800/70 bg-neutral-950/40 px-4 py-2"
          />
        ) : null
      ) : (
        leaving && <p className="mt-auto border-t border-neutral-800 bg-neutral-950/40 px-4 py-2.5 text-xs text-neutral-500">Archiving…</p>
      )}
    </article>
    </WorkspaceMenu>
  );
}, sameShown);

function EndedRow({ ended }: { ended: EndedSession }) {
  const glyph = sessionGlyph[ended.state];
  const label = sessionLabel[ended.state];
  return (
    <li aria-label={`${ended.model} ${label}`} className="flex items-baseline gap-2.5 px-2 py-1 text-sm text-neutral-500">
      <span className="flex h-5 shrink-0 items-center self-start">
        <StateGlyph glyph={glyph} still />
      </span>
      <span className="min-w-0 flex-1 truncate">{ended.model}</span>
      <span className={`shrink-0 text-xs ${glyphText[glyph]}`}>{label}</span>
      {ended.since !== undefined && <InState since={ended.since} glyph={glyph} />}
    </li>
  );
}

const LONG_WAIT = 30 * 60_000;
const sinceFormat = new Intl.DateTimeFormat(undefined, {
  year: "numeric",
  month: "numeric",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
  second: "2-digit",
});
const sinceText = new Map<number, string>();

function formatSince(since: number): string {
  let text = sinceText.get(since);
  if (text === undefined) {
    if (sinceText.size >= 2000) sinceText.clear();
    text = `Since ${sinceFormat.format(since)}`;
    sinceText.set(since, text);
  }
  return text;
}

function InState({ since, glyph }: { since: number; glyph: Glyph }) {
  const now = useNow(30_000);
  const long = needsYou.includes(glyph) && now - since >= LONG_WAIT;
  return (
    <span
      data-in-state
      data-long={long || undefined}
      title={formatSince(since)}
      className={`shrink-0 font-mono text-[11px] tabular-nums ${long ? `font-medium ${glyphText[glyph]}` : "text-neutral-500"}`}
    >
      {inState(since, now)}
    </span>
  );
}
