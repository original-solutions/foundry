import { Link } from "@tanstack/react-router";
import type { FactoryOverview } from "./api";
import { glance, readFactory } from "./factoryReadout";
import type { FleetState } from "./fleet";
import { projectSpot, STATUS_SPOT } from "./landing";

const NAMED = 3;

const anywhere = (id: string) => id;

const jump = "underline decoration-(--set-dim) underline-offset-2 hover:text-(--set-text) hover:decoration-(--set-muted)";

export function FactoryGlance({ state, overview }: { state: Pick<FleetState, "factory" | "settings">; overview: FactoryOverview | undefined }) {
  const reading = readFactory(overview, state.factory, state.settings, anywhere);
  if (reading.shown.length === 0) return null;
  const seen = glance(reading);
  const named = [...seen.doing.map((s) => ({ key: s.entry.id, text: s.entry.name, hash: projectSpot(s.entry.id) })), ...(seen.fleet ? [{ key: "fleet", text: "model pool", hash: STATUS_SPOT }] : [])];
  const shown = named.slice(0, NAMED);
  const more = named.length - shown.length;
  const tail = [seen.waiting > 0 && `${seen.waiting} waiting`, seen.running > 0 && `${seen.running} running`, seen.off > 0 && `${seen.off} off`].filter((t): t is string => !!t);
  const doing = seen.todo > 0;
  const dot = doing ? "bg-(--set-warn)" : seen.waiting > 0 || seen.running === 0 ? "bg-(--set-dim)" : "bg-(--set-ok)";
  return (
    <section aria-label="At a glance" className={`mb-6 flex flex-wrap items-baseline gap-x-3 gap-y-1 rounded-lg border border-l-2 border-(--set-border) bg-(--set-card) px-3 py-2 text-[13px] ${doing ? "border-l-(--set-warn)" : "border-l-(--set-border)"}`}>
      <p className="flex min-w-0 flex-wrap items-baseline gap-x-1.5">
        <span aria-hidden className={`size-1.5 shrink-0 -translate-y-px self-center rounded-full ${dot}`} />
        {doing ? (
          <>
            <span className="font-semibold text-(--set-warn)">{`${seen.todo} to do`}</span>
            <span className="text-(--set-muted)">in</span>
            {shown.map((n, i) => (
              <span key={n.key} className="text-(--set-text)">
                <Link to="/settings/$category" params={{ category: "factory" }} hash={n.hash} className={jump}>
                  {n.text}
                </Link>
                {(i < shown.length - 1 || more > 0) && <span aria-hidden>,</span>}
              </span>
            ))}
            {more > 0 && (
              <Link to="/settings/$category" params={{ category: "factory" }} hash={STATUS_SPOT} className={`text-(--set-muted) ${jump}`}>
                {`${more} more`}
              </Link>
            )}
          </>
        ) : (
          <span className="font-medium text-(--set-text)">Nothing to do</span>
        )}
      </p>
      {tail.length > 0 && <p className="text-(--set-dim)">{tail.join(" · ")}</p>}
      <Link to="/settings/$category" params={{ category: "factory" }} hash={STATUS_SPOT} className="ml-auto shrink-0 text-xs text-(--set-muted) hover:text-(--set-text)">
        Status <span aria-hidden>↓</span>
      </Link>
    </section>
  );
}
