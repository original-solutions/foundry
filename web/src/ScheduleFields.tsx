import { useMutation } from "@tanstack/react-query";
import { useEffect, useImperativeHandle, useRef, useState, type Ref } from "react";
import type { Project, When } from "./api";
import { scheduleOf } from "./composerPlan";
import { inlineField } from "./Modal";
import { browserZone, createSchedule, days, slotText, whenOf, type Day, type NewSchedule } from "./scheduleApi";

interface ScheduleState {
  repeating: boolean;
  sending: NewSchedule | undefined;
  pending: boolean;
  scheduled: boolean;
  settled: boolean;
  outcome: string | undefined;
  refusal: string | undefined;
}

export const idleSchedule: ScheduleState = { repeating: false, sending: undefined, pending: false, scheduled: false, settled: false, outcome: undefined, refusal: undefined };

export interface ScheduleHandle {
  send: () => void;
  reset: () => void;
}

export function ScheduleFields({
  ref,
  initial,
  project,
  base,
  name,
  model,
  prompt,
  busy,
  onRepeat,
  onState,
}: {
  ref?: Ref<ScheduleHandle>;
  initial?: When;
  project: Project | undefined;
  base: string;
  name: string;
  model: string;
  prompt: string | undefined;
  busy: boolean;
  onRepeat: () => void;
  onState: (state: ScheduleState) => void;
}) {
  const [repeat, setRepeat] = useState<"" | When["every"]>(initial?.every ?? "");
  const [time, setTime] = useState(initial ? `${String(initial.hour).padStart(2, "0")}:${String(initial.minute).padStart(2, "0")}` : "09:00");
  const [day, setDay] = useState<Day>(initial?.every === "week" ? initial.day : "mon");
  const schedule = useMutation({ mutationFn: createSchedule });
  const repeating = repeat !== "";
  const sending = scheduleOf({ project, base, name, model, prompt, when: repeating ? whenOf(repeat, time, day) : undefined, zone: browserZone() });
  const scheduled = repeating && schedule.isSuccess && sending !== undefined && JSON.stringify(schedule.variables) === JSON.stringify(sending);
  const outcome =
    scheduled && schedule.data ? (schedule.data.next === null ? "Scheduled." : `Scheduled. Next run ${slotText(schedule.data.next, schedule.variables?.zone ?? browserZone())}.`) : undefined;
  const state: ScheduleState = {
    repeating,
    sending,
    pending: schedule.isPending,
    scheduled,
    settled: schedule.isError || schedule.isSuccess,
    outcome,
    refusal: repeating && schedule.isError ? schedule.error.message : undefined,
  };
  const told = useRef<string | null>(null);
  useEffect(() => {
    const key = JSON.stringify(state);
    if (told.current === key) return;
    told.current = key;
    onState(state);
  });
  useImperativeHandle(ref, () => ({
    send: () => {
      if (sending) schedule.mutate(sending);
    },
    reset: () => schedule.reset(),
  }));
  const off = busy || schedule.isPending;
  return (
    <>
      <label className="flex items-center gap-1.5">
        <select
          name="repeat"
          aria-label="Repeat"
          value={repeat}
          disabled={off}
          onChange={(e) => {
            const next = e.target.value as typeof repeat;
            setRepeat(next);
            schedule.reset();
            if (next !== "") onRepeat();
          }}
          className={`${inlineField} font-sans`}
        >
          <option value="">Don't repeat</option>
          <option value="day">Every day</option>
          <option value="weekday">Weekdays</option>
          <option value="week">Every week</option>
        </select>
      </label>
      {repeating && repeat === "week" && (
        <label className="flex items-center gap-1.5">
          on
          <select name="day" aria-label="Day" value={day} disabled={off} onChange={(e) => setDay(e.target.value as typeof day)} className={`${inlineField} font-sans`}>
            {days.map((d) => (
              <option key={d.day} value={d.day}>
                {d.label}
              </option>
            ))}
          </select>
        </label>
      )}
      {repeating && (
        <label className="flex items-center gap-1.5">
          at
          <input type="time" name="time" aria-label="Time" required value={time} disabled={off} onChange={(e) => setTime(e.target.value)} className={inlineField} />
          <span>{browserZone()}</span>
        </label>
      )}
    </>
  );
}
