import { useId, useRef } from "react";
import { outlined } from "./AccountDialog";
import { useWidth } from "./media";
import { projectTone } from "./projectTone";
import type { ListedSchedule } from "./scheduleApi";
import { todayOf, type MarkState, type Today, type TodayMark } from "./todayOfSchedules";

const TRACK = 1000;
const LETTER = 6;
const SPACE = 3;
const BESIDE = 45;
const NOW_GAP = 6;
const hours = ["00:00", "06:00", "12:00", "18:00", "24:00"];

const markText = (mark: TodayMark) => (mark.state === "fired" ? `✓ ${mark.clock}` : mark.clock);

interface Placed {
  left: number;
  end: number;
}

const clear = (from: number, end: number, taken: Placed[]) => taken.every((t) => end + SPACE <= t.left || from >= t.end + SPACE);

export function placeLabels(today: Today, width: number): { now: number; marks: (number | undefined)[] } {
  const nowAt = Math.round(today.share * width);
  const nowWidth = `now ${today.clock}`.length * LETTER;
  const now = nowAt + NOW_GAP + nowWidth <= width ? nowAt + NOW_GAP : nowAt - NOW_GAP - nowWidth;
  const taken: Placed[] = [{ left: now, end: now + nowWidth }];
  const marks: (number | undefined)[] = [];
  for (let i = today.marks.length - 1; i >= 0; i--) {
    const dot = Math.round(today.marks[i].share * width) - 5;
    const size = markText(today.marks[i]).length * LETTER;
    const left = [dot, dot - BESIDE].find((from) => from >= 0 && from + size <= width && clear(from, from + size, taken));
    marks[i] = left;
    if (left !== undefined) taken.push({ left, end: left + size });
  }
  return { now, marks };
}

const ring: Record<MarkState, (tone: string) => { backgroundColor?: string; borderColor?: string }> = {
  fired: (tone) => ({ backgroundColor: tone, borderColor: tone }),
  due: (tone) => ({ borderColor: tone }),
  missed: () => ({ borderColor: "var(--set-dim)" }),
};

const segment: Record<MarkState, string> = { fired: "bg-(--set-ok)", due: "bg-(--set-accent)", missed: "bg-(--set-dim)" };

interface Props {
  schedules: ListedSchedule[];
  projects: { id: string; name: string }[];
  now: number;
  zone: string;
  phone: boolean;
}

export function ScheduleToday({ schedules, projects, now, zone, phone }: Props) {
  const id = useId();
  const today = todayOf(schedules, projects, now, zone);
  return phone ? <PhoneToday id={id} today={today} zone={zone} count={schedules.length} /> : <WideToday id={id} today={today} zone={zone} toneOf={(mark) => projectTone(schedules.find((s) => s.id === mark.runs[0].id)?.project ?? "", projects)} />;
}

function WideToday({ id, today, zone, toneOf }: { id: string; today: Today; zone: string; toneOf: (mark: TodayMark) => string }) {
  const track = useRef<HTMLDivElement>(null);
  const width = useWidth(track) ?? TRACK;
  const nowAt = Math.round(today.share * width);
  const until = today.next?.share === undefined ? width : Math.round(today.next.share * width);
  const labels = placeLabels(today, width);
  return (
    <section aria-labelledby={id} className={`flex flex-col gap-2.5 rounded-[10px] bg-(--set-card) px-[18px] pt-4 pb-3.5 leading-[normal] ${outlined}`}>
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
        <h3 id={id} className="text-[12px] text-(--set-muted)">
          Today · {today.day} · {zone}
        </h3>
        <p className="font-flow-mono text-[11px] text-(--set-accent-text)">{today.next ? today.next.text : "no run due"}</p>
      </div>
      <div ref={track} className="relative h-16 w-full max-w-[1000px] font-flow-mono text-[10px] whitespace-nowrap">
        <span aria-hidden className="absolute inset-x-0 top-[30px] h-0.5 bg-(--set-border)" />
        <span aria-hidden className="absolute top-[30px] left-0 h-0.5 bg-(--set-muted)" style={{ width: nowAt }} />
        <span aria-hidden className="absolute top-[30px] h-0.5" style={{ left: nowAt, width: Math.max(0, until - nowAt), backgroundImage: "repeating-linear-gradient(90deg, var(--set-border) 0 6px, var(--set-accent) 6px 12px)" }} />
        {hours.map((hour, at) => (
          <span key={hour} aria-hidden className="absolute top-[46px] text-(--set-dim)" style={{ left: at === hours.length - 1 ? width - 28 : Math.round((at / 4) * width) }}>
            {hour}
          </span>
        ))}
        {today.marks.map((mark, at) => (
          <span key={mark.at}>
            <span
              role="img"
              data-state={mark.state}
              aria-label={mark.label}
              title={mark.label}
              className="absolute top-[26px] z-10 size-2.5 rounded-full border-2 bg-(--set-card)"
              style={{ left: Math.round(mark.share * width) - 5, ...ring[mark.state](toneOf(mark)) }}
            />
            {labels.marks[at] !== undefined && (
              <span aria-hidden className="absolute top-1.5 text-(--set-muted)" style={{ left: labels.marks[at] }}>
                {markText(mark)}
              </span>
            )}
          </span>
        ))}
        <span aria-hidden className="absolute top-[18px] z-10 h-[26px] w-0.5 bg-(--set-accent)" style={{ left: nowAt }} />
        <span className="absolute top-1.5 text-(--set-accent-text)" style={{ left: labels.now }}>
          now {today.clock}
        </span>
      </div>
    </section>
  );
}

function nextUp(today: Today): string {
  if (!today.next) return "No run due";
  const { project, ids, day, clock } = today.next;
  return `Next up · ${project ?? `${ids.length} schedules`}${day === "today" ? "" : ` ${day}`} at ${clock}`;
}

function PhoneToday({ id, today, zone, count }: { id: string; today: Today; zone: string; count: number }) {
  return (
    <section aria-labelledby={id} className={`relative h-[120px] rounded-[13px] bg-(--set-card) px-4 pt-[15px] leading-[normal] ${outlined}`}>
      <h3 id={id} className="truncate text-[13px] text-(--set-muted)">
        Today · {today.day}, {today.clock} · {zone}
      </h3>
      <div className="mt-2 flex items-baseline justify-between gap-3">
        <p className="text-[22px] text-(--set-text)">{count === 1 ? "1 scheduled task" : `${count} scheduled tasks`}</p>
        {today.next && <p className="text-[13px] whitespace-nowrap text-(--set-muted)">{today.next.until}</p>}
      </div>
      <p className="mt-[7px] truncate text-[13px] leading-[17px] text-(--set-muted)">{nextUp(today)}</p>
      <div className="absolute inset-x-4 top-[103px] flex gap-[3px]">
        {today.marks.length === 0 && <span aria-hidden className="h-1.5 flex-1 rounded-[2px] bg-(--set-border)" />}
        {today.marks.map((mark) => (
          <span key={mark.at} role="img" data-state={mark.state} aria-label={mark.label} title={mark.label} className={`h-1.5 min-w-0 flex-1 rounded-[2px] ${segment[mark.state]}`} />
        ))}
      </div>
    </section>
  );
}
