import { useId, useState, type MouseEvent, type PointerEvent } from "react";
import type { When } from "./api";
import type { Day, ListedSchedule } from "./scheduleApi";
import { weekAt, weekOf, type WeekMark } from "./weekOfSchedules";

const hours = [0, 6, 12, 18, 24];

const dayNames: Record<Day, string> = { mon: "Monday", tue: "Tuesday", wed: "Wednesday", thu: "Thursday", fri: "Friday", sat: "Saturday", sun: "Sunday" };

type Slot = ReturnType<typeof weekAt>;

const MORNING = 9 / 24;

const shareOf = (event: MouseEvent | PointerEvent) => {
  const box = event.currentTarget.getBoundingClientRect();
  return box.width > 0 ? (event.clientX - box.left) / box.width : MORNING;
};

const clock = (slot: Slot) => `${String(slot.hour).padStart(2, "0")}:${String(slot.minute).padStart(2, "0")}`;

function Aim({ slot, label }: { slot: Slot; label: string }) {
  const share = (slot.hour * 60 + slot.minute) / (24 * 60);
  const edge = share < 0.12 ? "translate-x-0" : share > 0.88 ? "-translate-x-full" : "-translate-x-1/2";
  return (
    <span aria-hidden data-aim="" style={{ left: `${share * 100}%` }} className="pointer-events-none absolute top-1/2 z-[3]">
      <span className="absolute size-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full border border-dashed border-(--set-accent-text) bg-(--set-accent-wash) motion-safe:animate-state-in" />
      <span
        className={`absolute bottom-2 ${edge} rounded-md border border-(--set-border) bg-(--set-raised) px-1.5 py-0.5 font-flow-mono text-[10px] leading-none whitespace-nowrap text-(--set-text) tabular-nums shadow-sm`}
      >
        + {label} {clock(slot)}
      </span>
    </span>
  );
}

function Mark({ mark, lit, dim, delay, onLight }: { mark: WeekMark; lit: boolean; dim: boolean; delay: number; onLight: (ids: string[]) => void }) {
  const many = mark.ids.length > 1;
  const tone = mark.running > 0 ? "bg-(--set-accent-text) text-(--set-on-accent)" : "border border-(--set-dim) bg-(--set-bg) text-(--set-muted)";
  return (
    <span
      aria-hidden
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

export function ScheduleWeek({
  schedules,
  projects,
  lit,
  onLight,
  onAdd,
}: {
  schedules: ListedSchedule[];
  projects: { id: string }[];
  lit: string[];
  onLight: (ids: string[]) => void;
  onAdd?: (when: When) => void;
}) {
  const id = useId();
  const [aim, setAim] = useState<Slot>();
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
        <div role="group" aria-label="When each schedule runs, Monday to Sunday" className="mt-2.5 grid grid-cols-[2rem_1fr] gap-x-2">
          {week.days.map((d, row) => (
            <div key={d.day} className="contents">
              <span className={`self-center font-flow-mono text-[10px] tracking-wide uppercase ${row >= 5 ? "text-(--set-dim)" : "text-(--set-muted)"}`}>{d.label}</span>
              <div className="relative h-6 pointer-coarse:h-8">
                <span aria-hidden className="absolute inset-x-0 top-1/2 h-px bg-(--set-border)" />
                {hours.slice(1, -1).map((h) => (
                  <span key={h} aria-hidden style={{ left: `${(h / 24) * 100}%` }} className="absolute inset-y-1 w-px bg-(--set-border)/60" />
                ))}
                {onAdd && (
                  <button
                    type="button"
                    aria-label={`Add a schedule on ${dayNames[d.day]}`}
                    onPointerMove={(event) => setAim(weekAt(d.day, shareOf(event)))}
                    onPointerLeave={() => setAim(undefined)}
                    onKeyUp={(event) => {
                      if (event.key === "Tab") setAim(weekAt(d.day, MORNING));
                    }}
                    onBlur={() => setAim(undefined)}
                    onClick={(event) => onAdd(weekAt(d.day, event.detail === 0 ? MORNING : shareOf(event)))}
                    className="absolute inset-0 cursor-pointer rounded-md transition-colors duration-150 outline-none hover:bg-(--set-accent-wash) focus-visible:bg-(--set-accent-wash) focus-visible:ring-1 focus-visible:ring-(--set-accent-text)"
                  />
                )}
                {aim?.day === d.day && <Aim slot={aim} label={d.label} />}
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
          {onAdd && <span className="text-(--set-dim)">Pick a spot on a day to add a schedule there.</span>}
          <span className="text-(--set-dim)">{week.zones.length === 1 ? `Times in ${week.zones[0]}` : `Each at its own zone's time: ${week.zones.join(", ")}`}</span>
        </div>
      </div>
    </section>
  );
}
