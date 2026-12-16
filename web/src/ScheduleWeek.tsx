import { useId } from "react";
import type { ListedSchedule } from "./scheduleApi";
import { weekOf, type WeekMark } from "./weekOfSchedules";

const hours = [0, 6, 12, 18, 24];

function Mark({ mark, lit, dim, delay, onLight }: { mark: WeekMark; lit: boolean; dim: boolean; delay: number; onLight: (ids: string[]) => void }) {
  const many = mark.ids.length > 1;
  const tone = mark.running > 0 ? "bg-(--set-accent-text) text-(--set-on-accent)" : "border border-(--set-dim) bg-(--set-bg) text-(--set-muted)";
  return (
    <span
      data-mark=""
      data-lit={lit || undefined}
      data-next={mark.next || undefined}
      title={mark.title}
      onMouseEnter={() => onLight(mark.ids)}
      onMouseLeave={() => onLight([])}
      style={{ left: `${mark.share * 100}%`, animationDelay: `${delay}ms` }}
      className={`absolute top-1/2 z-[1] flex -translate-x-1/2 -translate-y-1/2 cursor-default items-center justify-center rounded-full font-flow-mono text-[9px] leading-none font-semibold tabular-nums transition-[transform,opacity,box-shadow] duration-200 motion-safe:animate-state-in motion-safe:[animation-fill-mode:backwards] ${many ? "size-4" : "size-2.5"} ${tone} ${lit ? "z-[2] scale-150 shadow-[0_0_0_3px_var(--set-accent-wash)]" : dim ? "opacity-25" : ""}`}
    >
      {mark.next && <span aria-hidden className="absolute -inset-1.5 rounded-full border border-(--set-accent-text) motion-safe:animate-ripple" />}
      {many ? mark.ids.length : null}
    </span>
  );
}

export function ScheduleWeek({ schedules, projects, lit, onLight }: { schedules: ListedSchedule[]; projects: { id: string }[]; lit: string[]; onLight: (ids: string[]) => void }) {
  const id = useId();
  const week = weekOf(schedules, projects);
  if (week.empty) return null;
  const lighting = lit.length > 0;
  return (
    <section aria-labelledby={id} className="mt-4 font-flow sm:sticky sm:top-0 sm:z-10 sm:-mx-2 sm:mt-1 sm:bg-(--set-bg) sm:px-2 sm:pt-3">
      <div className="rounded-xl border border-(--set-border) bg-(--set-card) px-4 pt-3.5 pb-3">
        <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5">
          <h3 id={id} className="text-sm font-semibold text-(--set-text)">
            The week
          </h3>
          <p className="font-flow-mono text-[11px] text-(--set-muted) tabular-nums">
            {week.runs === 1 ? "1 run a week" : `${week.runs} runs a week`}
            {week.paused > 0 && ` · ${week.paused} paused`}
          </p>
        </div>
        <div role="img" aria-label="When each schedule runs, Monday to Sunday" className="mt-2.5 grid grid-cols-[2rem_1fr] gap-x-2">
          {week.days.map((d, row) => (
            <div key={d.day} className="contents">
              <span className={`self-center font-flow-mono text-[10px] tracking-wide uppercase ${row >= 5 ? "text-(--set-dim)" : "text-(--set-muted)"}`}>{d.label}</span>
              <div className="relative h-6">
                <span aria-hidden className="absolute inset-x-0 top-1/2 h-px bg-(--set-border)" />
                {hours.slice(1, -1).map((h) => (
                  <span key={h} aria-hidden style={{ left: `${(h / 24) * 100}%` }} className="absolute inset-y-1 w-px bg-(--set-border)/60" />
                ))}
                {d.marks.map((m) => (
                  <Mark key={`${m.minute} ${m.zone}`} mark={m} lit={m.ids.some((i) => lit.includes(i))} dim={lighting} delay={row * 45} onLight={onLight} />
                ))}
              </div>
            </div>
          ))}
          <span />
          <div aria-hidden className="relative mt-0.5 h-3.5 font-flow-mono text-[9px] text-(--set-dim) tabular-nums">
            {hours.map((h) => (
              <span key={h} style={{ left: `${(h / 24) * 100}%` }} className={`absolute top-0 ${h === 0 ? "" : h === 24 ? "-translate-x-full" : "-translate-x-1/2"}`}>
                {String(h).padStart(2, "0")}
              </span>
            ))}
          </div>
        </div>
        <div className="mt-2 flex flex-wrap gap-x-4 gap-y-1 border-t border-(--set-border)/70 pt-2 text-[11px] text-(--set-muted)">
          {week.next && (
            <span className="flex items-center gap-1.5">
              <span aria-hidden className="size-2 rounded-full border border-(--set-accent-text)" />
              Next run {week.next.text}
            </span>
          )}
          {week.busiest && (
            <span className="text-(--set-text)">
              Busiest {week.busiest.text} · {week.busiest.count} start together
            </span>
          )}
          <span className="text-(--set-dim)">{week.zones.length === 1 ? `Times in ${week.zones[0]}` : `Each at its own zone's time: ${week.zones.join(", ")}`}</span>
        </div>
      </div>
    </section>
  );
}
