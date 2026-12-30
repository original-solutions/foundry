import { useMutation } from "@tanstack/react-query";
import { useEffect, useImperativeHandle, useRef, useState, type Ref } from "react";
import type { Project, When } from "./api";
import { scheduleOf } from "./composerPlan";
import { SCHEDULE_LIMIT_MAX, SCHEDULE_LIMIT_MIN } from "./generated/limits";
import { inlineField } from "./Modal";
import { browserZone, clockOf, createSchedule, days, limitInRange, limitOf, limitOutOfRange, minutesOf, runsUnasked, slotText, whenOf, type Day, type Limit, type NewSchedule } from "./scheduleApi";

interface ScheduleState {
  repeating: boolean;
  sending: NewSchedule | undefined;
  limitOff: string | undefined;
  pending: boolean;
  scheduled: boolean;
  settled: boolean;
  outcome: string | undefined;
  refusal: string | undefined;
}

export const idleSchedule: ScheduleState = { repeating: false, sending: undefined, limitOff: undefined, pending: false, scheduled: false, settled: false, outcome: undefined, refusal: undefined };

export interface ScheduleHandle {
  send: () => void;
  reset: () => void;
}

export const typedLimit = (limit: Limit) => ({ minutes: String(limit.minutes ?? ""), then: limit.then });

export type TypedLimit = ReturnType<typeof typedLimit>;

export const limitTyped = (typed: TypedLimit): Limit => ({ minutes: minutesOf(typed.minutes), then: typed.then });

export function LimitFields({ limit, disabled, onLimit }: { limit: TypedLimit; disabled: boolean; onLimit: (limit: TypedLimit) => void }) {
  const outOfRange = !limitInRange(limitTyped(limit));
  return (
    <>
      <label className="flex items-center gap-1.5">
        Stop after
        <input
          type="number"
          name="limit_minutes"
          aria-label="Stop after"
          aria-invalid={outOfRange || undefined}
          min={SCHEDULE_LIMIT_MIN}
          max={SCHEDULE_LIMIT_MAX}
          step={1}
          value={limit.minutes}
          disabled={disabled}
          onChange={(e) => onLimit({ ...limit, minutes: e.target.value })}
          className={`${inlineField} w-16`}
        />
        <span>min</span>
      </label>
      <label className="flex items-center gap-1.5">
        Then
        <select name="on_limit" aria-label="Then" value={limit.then} disabled={disabled} onChange={(e) => onLimit({ ...limit, then: e.target.value as Limit["then"] })} className={`${inlineField} font-sans`}>
          <option value="stop">End it</option>
          <option value="notify">Only tell me</option>
        </select>
      </label>
      {outOfRange && (
        <span role="alert" className="text-red-400">
          {limitOutOfRange}
        </span>
      )}
    </>
  );
}

export function ScheduleFields({
  ref,
  initial,
  project,
  base,
  name,
  model,
  effort,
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
  effort?: string;
  prompt: string | undefined;
  busy: boolean;
  onRepeat: () => void;
  onState: (state: ScheduleState) => void;
}) {
  const [repeat, setRepeat] = useState<"" | When["every"]>(initial?.every ?? "");
  const [time, setTime] = useState(initial ? clockOf(initial.hour, initial.minute) : "09:00");
  const [day, setDay] = useState<Day>(initial?.every === "week" ? initial.day : "mon");
  const [typed, setTyped] = useState(() => typedLimit(limitOf({})));
  const limit = limitTyped(typed);
  const schedule = useMutation({ mutationFn: createSchedule });
  const repeating = repeat !== "";
  const sending = scheduleOf({ project, base, name, model, effort, prompt, when: repeating ? whenOf(repeat, time, day) : undefined, zone: browserZone(), limit });
  const scheduled = repeating && schedule.isSuccess && sending !== undefined && JSON.stringify(schedule.variables) === JSON.stringify(sending);
  const outcome =
    scheduled && schedule.data ? (schedule.data.next === null ? "Scheduled." : `Scheduled. Next run ${slotText(schedule.data.next, schedule.variables?.zone ?? browserZone())}.`) : undefined;
  const state: ScheduleState = {
    repeating,
    sending,
    limitOff: repeating && !limitInRange(limit) ? limitOutOfRange : undefined,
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
          <RepeatOptions />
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
      {repeating && <LimitFields limit={typed} disabled={off} onLimit={setTyped} />}
      {repeating && <span className="basis-full">{runsUnasked}</span>}
    </>
  );
}

export function RepeatOptions() {
  return (
    <>
      <option value="day">Every day</option>
      <option value="weekday">Weekdays</option>
      <option value="week">Every week</option>
    </>
  );
}
