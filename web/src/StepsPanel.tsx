import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { ApiError, type Mark } from "./api";
import { buttonShape, pressed } from "./Modal";
import { CloseIcon } from "./icons";
import { addsSteps, busy, type Glyph } from "./labels";
import { refocusTerminal } from "./panes";
import { pollEvery, readAgainOnlyOnChange, useRereadTrailsOnChange } from "./poll";
import { StateGlyph } from "./StateGlyph";
import { StepsFiles, type Lens } from "./StepsFiles";
import { readStored, store } from "./storage";
import { pathOf } from "./touched";
import { TRAIL_LONGEST } from "./generated/limits";
import { agoText, kindOf, tally, took, turns, type StepKind, type Turn } from "./trail";
import { STEPS_EVERY, trailQuery } from "./trailRead";
import { createListeners } from "./listeners";

export type StepsOf =
  | { kind: "session"; id: string; name: string; title?: string; glyph: Glyph; label: string; workspace?: string }
  | { kind: "shell"; name: string };

const LENS = "foundry.steps";

function loadLens(): Lens {
  return readStored(LENS) === "files" ? "files" : "turns";
}


const chip: Record<StepKind, { mark: string; tone: string }> = {
  command: { mark: "$", tone: "bg-emerald-400/15 text-emerald-300" },
  edit: { mark: "±", tone: "bg-amber-400/15 text-amber-300" },
  read: { mark: "R", tone: "bg-neutral-700/60 text-neutral-300" },
  search: { mark: "S", tone: "bg-violet-400/15 text-violet-300" },
  web: { mark: "W", tone: "bg-sky-400/15 text-sky-300" },
  agent: { mark: "A", tone: "bg-violet-400/15 text-violet-300" },
  ask: { mark: "?", tone: "bg-amber-400/20 text-amber-300" },
  other: { mark: "·", tone: "bg-neutral-700/60 text-neutral-400" },
};

export function StepsPanel({ of, onClose, stale, onFile, focusClose = false, onFocused }: { of: StepsOf; onClose: () => void; stale?: boolean; onFile?: (path: string) => void; focusClose?: boolean; onFocused?: () => void }) {
  const [lens, setLens] = useState<Lens>(loadLens);
  const close = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (!focusClose) return;
    close.current?.focus();
    onFocused?.();
  }, [focusClose, onFocused]);
  const choose = (next: Lens) => {
    setLens(next);
    store(LENS, next);
  };
  return (
    <aside aria-label="Steps" data-fleet data-stale={stale || undefined} className="fixed inset-0 z-30 flex flex-col bg-neutral-950 text-sm text-neutral-100 md:static md:z-auto md:w-[22rem] md:shrink-0 md:border-l md:border-neutral-800 motion-safe:md:animate-sheet-in">
      <header className="flex h-11 shrink-0 items-center gap-2 border-b border-neutral-800 bg-neutral-900 px-3 md:h-9 md:bg-neutral-950">
        <StepsIcon className="size-4 text-neutral-400" />
        <h2 className="font-medium">Steps</h2>
        <span className="min-w-0 flex-1 truncate text-neutral-400" title={of.kind === "session" ? of.title : undefined}>
          {of.name}
          {of.kind === "session" && of.title && <span className="text-neutral-500"> · {of.title}</span>}
        </span>
        <button
          ref={close}
          type="button"
          aria-label="Close steps"
          onClick={() => {
            onClose();
            refocusTerminal();
          }}
          className="-mr-1 rounded p-1.5 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100"
        >
          <CloseIcon />
        </button>
      </header>
      {of.kind === "session" && (
        <div role="group" aria-label="Show steps by" className="flex shrink-0 gap-1.5 border-b border-neutral-800 px-3 py-1.5">
          {(["turns", "files"] as const).map((each) => (
            <button
              key={each}
              type="button"
              aria-pressed={lens === each}
              onClick={() => choose(each)}
              className={`${buttonShape} ${pressed} border-neutral-700 text-neutral-300 hover:bg-neutral-800`}
            >
              {each === "turns" ? "Turns" : "Files"}
            </button>
          ))}
        </div>
      )}
      {of.kind === "shell" ? <Note>A shell has no hooks, so it has no steps to show. Open a session to follow what it does.</Note> : <Trail session={of} lens={lens} onFile={onFile} />}
    </aside>
  );
}

function Note({ children }: { children: React.ReactNode }) {
  return <p className="p-4 text-neutral-500">{children}</p>;
}

function Trail({ session, lens, onFile }: { session: Extract<StepsOf, { kind: "session" }>; lens: Lens; onFile?: (path: string) => void }) {
  const client = useQueryClient();
  const { data, error, isPending } = useQuery({
    ...trailQuery(session.id),
    ...readAgainOnlyOnChange(client, trailQuery(session.id).queryKey),
    refetchInterval: pollEvery(STEPS_EVERY, addsSteps.includes(session.glyph)),
    retry: false,
  });
  useRereadTrailsOnChange(`${session.id}=${session.glyph}`);

  if (error) {
    const status = error instanceof ApiError ? error.status : undefined;
    if (status === 404) return <Note>This session's steps are gone: it ended, or its machine's daemon restarted since it started.</Note>;
    if (status === 400) return <Note>The machine that runs this session runs an older Foundry, which cannot send its steps here.</Note>;
    return <Note>{error.message}</Note>;
  }
  if (isPending) return <Note>Reading steps…</Note>;
  return (
    <>
      {data.length >= TRAIL_LONGEST && <p className="shrink-0 border-b border-neutral-800 px-3 py-1.5 text-xs text-neutral-500">Only the newest {TRAIL_LONGEST} steps are kept.</p>}
      {lens === "files" && data.length > 0 ? (
        <StepsFiles trail={data} workspace={session.workspace} glyph={session.glyph} onFile={onFile} />
      ) : (
        <Turns trail={data} session={session} onFile={onFile} />
      )}
    </>
  );
}

function Turns({ trail, session, onFile }: { trail: Mark[]; session: Extract<StepsOf, { kind: "session" }>; onFile?: (path: string) => void }) {
  const now = useNow();
  const scroller = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && pinned.current) el.scrollTop = el.scrollHeight;
  }, [trail, session.id]);
  const all = turns(trail);
  if (all.length === 0) return <Note>No steps yet. Each prompt you send, tool it runs and question it asks shows here as it happens.</Note>;
  return (
    <div
      ref={scroller}
      onScroll={(e) => {
        const el = e.currentTarget;
        pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
      }}
      className="min-h-0 flex-1 overflow-y-auto p-3"
    >
      <ol className="space-y-2">
        {all.map((turn, i) => (
          <TurnCard key={`${turn.start}-${i}`} turn={turn} newest={i === all.length - 1} session={session} now={now} onFile={onFile} />
        ))}
      </ol>
    </div>
  );
}

function TurnCard({ turn, newest, session, now, onFile }: { turn: Turn; newest: boolean; session: Extract<StepsOf, { kind: "session" }>; now: number; onFile?: (path: string) => void }) {
  const [open, setOpen] = useState(newest);
  const [wasNewest, setWasNewest] = useState(newest);
  if (wasNewest !== newest) {
    setWasNewest(newest);
    setOpen(newest);
  }
  const running = newest && turn.end === undefined && busy.includes(session.glyph);
  const heading = turn.prompt ?? "Earlier steps";
  const span = turn.end !== undefined ? took(turn.end - turn.start) : running ? took(now - turn.start) : undefined;
  return (
    <li aria-label={heading} className={`rounded-lg border bg-neutral-900/60 ${running ? "border-sky-400/30" : "border-neutral-800"}`}>
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className="flex w-full items-start gap-2 rounded-lg px-3 py-2 text-left hover:bg-neutral-800/50">
        <svg viewBox="0 0 16 16" className={`mt-0.5 size-3.5 shrink-0 text-neutral-500 transition-transform ${open ? "rotate-90" : ""}`} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
          <path d="M6 4l4 4-4 4" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <span className="min-w-0 flex-1">
          <span className={`line-clamp-2 ${turn.prompt ? "text-neutral-100" : "text-neutral-400 italic"}`}>{turn.prompt ? `“${turn.prompt}”` : heading}</span>
          <span className="mt-0.5 flex flex-wrap gap-x-2 text-xs text-neutral-500">
            <span>{tally(turn.steps)}</span>
            {span && <span className="font-mono">{span}</span>}
            <span className="ml-auto">{agoText(turn.start, now)}</span>
          </span>
        </span>
      </button>
      {open && (
        <div className="px-3 pb-2.5">
          {turn.steps.length > 0 && (
            <ol aria-label="Steps of this turn" className="ml-1.5 border-l border-neutral-800 pl-3">
              {turn.steps.map((step, i) => (
                <StepRow key={i} step={step} now={now} onFile={onFile} withError />
              ))}
            </ol>
          )}
          <End turn={turn} running={running} newest={newest} session={session} />
        </div>
      )}
    </li>
  );
}

export function StepRow({ step, now, onFile, withError = false }: { step: Mark; now: number; onFile?: (path: string) => void; withError?: boolean }) {
  const kind = kindOf(step);
  const look = chip[kind];
  const text = kind === "command" ? step.text.slice(2) : step.text;
  const path = kind === "edit" && onFile ? pathOf(step) : undefined;
  const failed = step.outcome === "failed";
  const outcome = failed ? (step.code === undefined ? "Failed" : `Exit ${step.code}`) : step.outcome === "stopped" ? "Stopped" : undefined;
  return (
    <li className="relative py-0.5">
      <div className="flex items-start gap-2">
        <span aria-hidden="true" className={`mt-px grid size-4 shrink-0 place-items-center rounded font-mono text-[10px] leading-none font-semibold ${failed ? "bg-red-400/15 text-red-300" : look.tone}`}>
          {look.mark}
        </span>
        {path !== undefined ? (
          <button
            type="button"
            aria-label={`${text}: open its diff`}
            onClick={() => onFile!(path)}
            className={`min-w-0 flex-1 rounded-sm text-left font-mono text-[11px] leading-5 break-words underline underline-offset-2 hover:decoration-amber-300 ${failed ? "text-red-300 decoration-red-300/50 hover:text-red-200" : "text-neutral-300 decoration-neutral-700 hover:text-neutral-100"}`}
          >
            {text}
          </button>
        ) : (
          <span className={`min-w-0 flex-1 text-xs leading-5 break-words ${kind === "ask" ? "text-amber-300" : `font-mono text-[11px] ${failed ? "text-red-300" : "text-neutral-300"}`}`}>{text}</span>
        )}
        {outcome !== undefined && <span className={`shrink-0 text-[11px] leading-5 ${failed ? "text-red-300" : "text-neutral-300"}`}>{outcome}</span>}
        <span className="shrink-0 text-[11px] leading-5 text-neutral-600">{agoText(step.at, now)}</span>
      </div>
      {withError && step.error !== undefined && <ErrorEnd text={step.error} />}
    </li>
  );
}

function ErrorEnd({ text }: { text: string }) {
  const box = useRef<HTMLPreElement>(null);
  useLayoutEffect(() => {
    const el = box.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [text]);
  return (
    <pre ref={box} role="group" aria-label="The end of the error" tabIndex={0} className="mt-0.5 ml-6 max-h-24 overflow-y-auto rounded-sm font-mono text-[11px] leading-4 break-words whitespace-pre-wrap text-red-300">
      {text}
    </pre>
  );
}

function Said({ text }: { text: string }) {
  const box = useRef<HTMLParagraphElement>(null);
  const [whole, setWhole] = useState(false);
  const [cut, setCut] = useState(false);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el || whole) return;
    const measure = () => setCut(el.scrollHeight > el.clientHeight);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const seen = new ResizeObserver(measure);
    seen.observe(el);
    return () => seen.disconnect();
  }, [text, whole]);
  const showAll = () => {
    setWhole(true);
    box.current?.focus({ preventScroll: true });
  };
  return (
    <div className="mt-1.5">
      <p ref={box} tabIndex={-1} className={`text-xs leading-5 break-words whitespace-pre-wrap text-neutral-300 ${whole ? "" : "line-clamp-12"}`}>
        {text}
      </p>
      {cut && !whole && (
        <button type="button" onClick={showAll} className="mt-0.5 rounded-sm text-xs text-sky-300 hover:text-sky-200">
          Show all
        </button>
      )}
    </div>
  );
}

function End({ turn, running, newest, session }: { turn: Turn; running: boolean; newest: boolean; session: Extract<StepsOf, { kind: "session" }> }) {
  if (turn.end !== undefined) {
    return (
      <>
        {turn.said !== undefined && <Said text={turn.said} />}
        {turn.failed ? (
          <p className="mt-1.5 text-xs text-red-300">The model request failed</p>
        ) : (
          <p className="mt-1.5 flex items-center gap-1.5 text-xs text-emerald-300">
            <StateGlyph glyph="done" still />
            Finished in {took(turn.end - turn.start)}
          </p>
        )}
      </>
    );
  }
  if (running) {
    return (
      <p className="mt-1.5 flex items-center gap-1.5 text-xs text-neutral-300">
        <StateGlyph glyph={session.glyph} />
        {session.label}
      </p>
    );
  }
  return newest ? null : <p className="mt-1.5 text-xs text-neutral-500">Ended without finishing its turn</p>;
}

const FRESH_ENOUGH = 1000;

interface SharedClock {
  now: number;
  timer?: ReturnType<typeof setInterval>;
  subscribe: (listener: () => void) => () => void;
  getSnapshot: () => number;
}

const clocks = new Map<number, SharedClock>();

function getClock(every: number): SharedClock {
  const known = clocks.get(every);
  if (known) return known;
  const listeners = createListeners();
  const clock: SharedClock = {
    now: Date.now(),
    subscribe: (listener) => {
      const at = Date.now();
      if (!listeners.any() || Math.abs(at - clock.now) >= FRESH_ENOUGH) clock.now = at;
      if (!listeners.any()) {
        clock.timer = setInterval(() => {
          clock.now = Date.now();
          listeners.tell();
        }, every);
      }
      const leave = listeners.subscribe(listener);
      return () => {
        leave();
        if (listeners.any()) return;
        clearInterval(clock.timer);
        clock.timer = undefined;
      };
    },
    getSnapshot: () => clock.now,
  };
  clocks.set(every, clock);
  return clock;
}

export function useNow(every = 5000): number {
  const clock = getClock(every);
  return useSyncExternalStore(clock.subscribe, clock.getSnapshot);
}

export function StepsIcon({ className = "" }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <circle cx="4" cy="3.5" r="1.25" />
      <circle cx="4" cy="8" r="1.25" />
      <circle cx="4" cy="12.5" r="1.25" />
      <path d="M7.5 3.5h6M7.5 8h6M7.5 12.5h4" strokeLinecap="round" />
    </svg>
  );
}
