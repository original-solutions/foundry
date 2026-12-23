import { useEffect, useState } from "react";
import { listed } from "./labels";
import { buttonShape, primaryButton } from "./Modal";
import { heardAgo } from "./samples";
import { shapes } from "./StateGlyph";
import { useNow } from "./StepsPanel";
import { ThemeButton } from "./ThemeButton";
import type { Link } from "./useFleet";

const BACK_FOR = 4000;
const NONE = { machines: [], projects: [] };

const card = "pointer-events-auto rounded-xl border bg-neutral-900/95 px-3 py-2 text-sm shadow-2xl shadow-black/50 backdrop-blur";

function nextTry(retryAt: number | undefined, now: number, lead: string): string {
  const seconds = retryAt === undefined ? 0 : Math.ceil((retryAt - now) / 1000);
  return seconds > 0 ? `${lead} ${seconds} s` : "Trying…";
}

function lasted(ms: number): string {
  const seconds = Math.max(1, Math.round(ms / 1000));
  return seconds < 60 ? `${seconds} s` : `${Math.round(seconds / 60)} min`;
}

function Beacon({ trying }: { trying: boolean }) {
  return (
    <svg viewBox="0 0 13 13" aria-hidden="true" className="size-16 text-neutral-500">
      {[...shapes.away].map((cell, i) => (
        <circle
          key={i}
          cx={2 + (i % 3) * 4.5}
          cy={2 + Math.floor(i / 3) * 4.5}
          r={1.6}
          fill="currentColor"
          opacity={cell === "#" ? 1 : 0.18}
          className={i === 4 && trying ? "text-amber-400 motion-safe:animate-ripple" : undefined}
        />
      ))}
    </svg>
  );
}

export function Unreachable({ link }: { link: Link }) {
  const now = useNow(1000);
  const over = lasted(now - (link.lostAt ?? now));
  const trying = nextTry(link.retryAt, now, "Next try in");
  return (
    <div className="flex h-dvh flex-col bg-neutral-950 text-neutral-100">
      <div className="flex items-center justify-between px-4 py-3">
        <span className="text-lg font-semibold">Foundry</span>
        <ThemeButton />
      </div>
      <main className="flex flex-1 items-center justify-center px-4 pb-[10vh]">
        <div className="flex w-full max-w-md flex-col items-start gap-5">
          <Beacon trying={trying === "Trying…"} />
          <div className="space-y-3">
            <h1 className="text-2xl font-semibold tracking-tight">Can't reach the daemon</h1>
            <p className="text-sm leading-relaxed text-neutral-400">
              This page gets every workspace, session and shell from <code className="font-mono text-neutral-200">foundryd</code> at{" "}
              <code className="font-mono text-neutral-200">{location.host}</code>, and it has not answered. Nothing is shown until it does, so this is not an
              empty fleet: terminals keep running on their machine whether or not this page can see them.
            </p>
            <p className="text-sm leading-relaxed text-neutral-500">Check that foundryd is running on that machine; if it is, its log says why it is not answering.</p>
          </div>
          <div className="flex w-full flex-wrap items-center gap-x-4 gap-y-2 rounded-lg border border-neutral-800 bg-neutral-900 px-4 py-3 text-sm">
            <span className="text-neutral-400">{link.tries <= 1 ? "Tried once" : `Tried ${link.tries} times over ${over}`}</span>
            <span className="text-amber-400 tabular-nums">{trying}</span>
            <button type="button" onClick={link.retry} className={`${primaryButton} ml-auto`}>
              Try now
            </button>
          </div>
        </div>
      </main>
    </div>
  );
}

function Lost({ link, remembered }: { link: Link; remembered?: number }) {
  const now = useNow(1000);
  return (
    <div role="status" className={`${card} flex flex-wrap items-center gap-x-3 gap-y-1 border-amber-400/30 text-amber-200`}>
      {remembered === undefined ? (
        <span className="min-w-0 flex-1">
          <span className="font-medium">Lost the daemon {heardAgo(link.lostAt, now) ?? "just now"}.</span>{" "}
          <span className="hidden text-amber-200/70 sm:inline">The page shows what it last said: states and numbers are frozen until it is back.</span>
        </span>
      ) : (
        <span className="min-w-0 flex-1">
          <span className="font-medium">Can't reach the daemon at {location.host}.</span>{" "}
          <span className="text-amber-200/70">
            Showing what this browser last saw {heardAgo(remembered, now)}<span className="hidden sm:inline">: frozen until it answers</span>.
          </span>
        </span>
      )}
      <span className="text-xs tabular-nums">{nextTry(link.retryAt, now, "Retrying in")}</span>
      <button type="button" onClick={link.retry} className={`${buttonShape} border-amber-400/40 text-amber-100 hover:bg-amber-400/15`}>
        Try now
      </button>
    </div>
  );
}

export const QUIET_FOR = 1000;

function Connecting({ remembered }: { remembered: number }) {
  const now = useNow(1000);
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setSlow(true), QUIET_FOR);
    return () => clearTimeout(timer);
  }, []);
  if (!slow) return null;
  return (
    <div role="status" className={`${card} border-neutral-800 text-neutral-300`}>
      <span className="font-medium">Connecting…</span>{" "}
      <span className="text-neutral-500">
        Showing what this browser last saw {heardAgo(remembered, now)}<span className="hidden sm:inline">, until the daemon answers</span>.
      </span>
    </div>
  );
}

const NAMED = 2;

function named(names: string[]): string {
  const some = names.slice(0, names.length > NAMED + 1 ? NAMED : names.length);
  return listed(names.length > some.length ? [...some, `${names.length - some.length} more`] : some);
}

function CatchingUp({ after, machines, projects }: { after: number; machines: string[]; projects: string[] }) {
  return (
    <div role="status" className={`${card} border-neutral-700 text-neutral-200`}>
      <span className="font-medium">Back after {lasted(after)}.</span>{" "}
      <span className="text-neutral-400">
        Waiting to hear {machines.length > 0 ? `from ${named(machines)} again` : `from the factory of ${named(projects)}`}. Until then the page shows what {machines.length + projects.length === 1 ? "it" : "they"} last said.
      </span>
    </div>
  );
}

function absent({ machines, projects }: { machines: string[]; projects: string[] }): string {
  const gone = machines.length > 0 ? `${named(machines)} did not come back` : "";
  const silent = projects.length > 0 ? `the factory of ${named(projects)} did not report` : "";
  const said = [gone, silent].filter(Boolean).join(", and ");
  return `${gone === "" ? said.replace(/^t/, "T") : said}.`;
}

export function LinkBanner({ link, remembered, awaited = NONE, missed }: { link: Link; remembered?: number; awaited?: { machines: string[]; projects: string[] }; missed?: { at: number; machines: string[]; projects: string[] } }) {
  const [shown, setShown] = useState<number>();
  const back = link.back;
  const at = missed?.at ?? back?.at;
  const waiting = awaited.machines.length + awaited.projects.length > 0;
  useEffect(() => {
    if (at === undefined || waiting) return;
    const timer = setTimeout(() => setShown(at), BACK_FOR);
    return () => clearTimeout(timer);
  }, [at, waiting]);

  if (link.lostAt !== undefined) return <Lost link={link} remembered={remembered} />;
  if (remembered !== undefined) return <Connecting remembered={remembered} />;
  if (back && waiting) return <CatchingUp after={back.after} {...awaited} />;
  if (!back || at === shown) return null;
  if (missed)
    return (
      <div role="status" className={`${card} border-amber-400/30 text-amber-200`}>
        <span className="font-medium">{absent(missed)}</span>{" "}
        <span className="text-amber-200/70">Everything else is live again.</span>
      </div>
    );
  return (
    <div role="status" className={`${card} border-emerald-400/30 text-emerald-200`}>
      <span className="font-medium">Back after {lasted(back.after)}.</span> <span className="hidden text-emerald-200/70 sm:inline">Everything is live again.</span>
    </div>
  );
}
