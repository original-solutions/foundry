import { useState } from "react";
import type { Schedule, When } from "./api";
import type { ScheduleChange } from "./generated/rest";
import { ChevronIcon, ChevronUpIcon } from "./accountIcons";
import { EffortPicker } from "./EffortPicker";
import { button, inlineField } from "./Modal";
import { ModelPicker } from "./ModelPicker";
import { LimitFields, limitTyped, RepeatOptions, typedLimit } from "./ScheduleFields";
import { clockOf, days, limitChange, limitInRange, limitOf, whenOf, type Day } from "./scheduleApi";
import { LockedReason } from "./SettingsFactory";

function sameWhen(a: When, b: When): boolean {
  if (a.every !== b.every || a.hour !== b.hour || a.minute !== b.minute) return false;
  return a.every !== "week" || b.every !== "week" || a.day === b.day;
}

const fieldsOf = (s: Schedule) => ({
  prompt: s.prompt,
  repeat: s.when.every,
  day: s.when.every === "week" ? s.when.day : undefined,
  time: clockOf(s.when.hour, s.when.minute),
  model: s.model,
});

type Fields = ReturnType<typeof fieldsOf>;
type Touched = { values: Partial<Fields>; from: Partial<Fields> };

function touch<K extends keyof Fields>({ values, from }: Touched, saved: Fields, name: K, value: Fields[K]): Touched {
  const typedOver = name in values && values[name] !== saved[name];
  const start = typedOver ? from[name] : saved[name];
  if (value !== start && value !== saved[name]) return { values: { ...values, [name]: value }, from: { ...from, [name]: start } };
  const left = { ...values };
  delete left[name];
  if (name === "repeat" && value !== "week") delete left.day;
  return { values: left, from };
}

export function ScheduleEdit({
  schedule: s,
  pending,
  locked = false,
  limitLocked,
  defaultEffort,
  onSave,
  onCancel,
}: {
  schedule: Schedule;
  pending: boolean;
  locked?: boolean;
  limitLocked?: string;
  defaultEffort: string;
  onSave: (change: ScheduleChange) => void;
  onCancel: () => void;
}) {
  const [touched, setTouched] = useState<Touched>({ values: {}, from: {} });
  const change = <K extends keyof Fields>(name: K, value: Fields[K]) => setTouched((was) => touch(was, fieldsOf(s), name, value));
  const { prompt, repeat, day = "mon", time, model } = { ...fieldsOf(s), ...touched.values };
  const [startedAt] = useState(s.effort ?? defaultEffort);
  const [effort, setEffort] = useState(startedAt);
  const [limitAt] = useState(() => limitOf(s));
  const [typed, setTyped] = useState(() => typedLimit(limitAt));
  const limit = limitTyped(typed);
  const limits = limitChange(limitAt, limit);
  const when = whenOf(repeat, time, day);
  const trimmed = model.trim();
  const changed = when !== undefined && (prompt !== s.prompt || trimmed !== s.model || effort !== startedAt || !sameWhen(when, s.when) || Object.keys(limits).length > 0);
  const ready = prompt.trim() !== "" && when !== undefined && trimmed !== "" && limitInRange(limit) && !pending && !locked && changed;
  return (
    <form
      className="space-y-2"
      onSubmit={(event) => {
        event.preventDefault();
        if (ready) onSave({ model: trimmed, prompt, when, ...(effort === startedAt ? {} : { effort }), ...limits });
      }}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || pending || !event.currentTarget.contains(event.target as Node)) return;
        event.stopPropagation();
        onCancel();
      }}
    >
      <textarea
        name="prompt"
        aria-label="Task"
        autoFocus
        rows={3}
        value={prompt}
        disabled={pending}
        onChange={(e) => change("prompt", e.target.value)}
        className={`${inlineField} block w-full resize-y font-sans text-sm`}
      />
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2 text-xs text-neutral-300">
        <select name="repeat" aria-label="Repeat" value={repeat} disabled={pending} onChange={(e) => change("repeat", e.target.value as When["every"])} className={`${inlineField} font-sans`}>
          <RepeatOptions />
        </select>
        {repeat === "week" && (
          <label className="flex items-center gap-1.5">
            on
            <select name="day" aria-label="Day" value={day} disabled={pending} onChange={(e) => change("day", e.target.value as Day)} className={`${inlineField} font-sans`}>
              {days.map((d) => (
                <option key={d.day} value={d.day}>
                  {d.label}
                </option>
              ))}
            </select>
          </label>
        )}
        <label className="flex items-center gap-1.5">
          at
          <input type="time" name="time" aria-label="Time" required value={time} disabled={pending} onChange={(e) => change("time", e.target.value)} className={inlineField} />
          <span>{s.zone}</span>
        </label>
        <span className="flex items-center gap-1.5">
          Model
          <ModelPicker
            model={model}
            onModel={(picked) => change("model", picked)}
            disabled={pending}
            trigger={(open) => (
              <button type="button" aria-label={`Model ${model}`} disabled={pending} className={`${inlineField} flex items-center gap-1`}>
                {model}
                {open ? <ChevronUpIcon className="text-(--set-muted)" /> : <ChevronIcon className="text-(--set-muted)" />}
              </button>
            )}
          />
        </span>
        <span className="flex items-center gap-1.5">
          Effort
          <EffortPicker aria-label="Effort" value={effort} disabled={pending} onChange={setEffort} className={`${inlineField} font-sans`} />
        </span>
        <LimitFields limit={typed} disabled={pending || limitLocked !== undefined} onLimit={setTyped} />
        <span className="ml-auto flex gap-2">
          <button type="button" onClick={onCancel} disabled={pending} className={button}>
            Cancel
          </button>
          <button type="submit" disabled={!ready} className={button}>
            Save
          </button>
        </span>
      </div>
      <LockedReason reason={limitLocked} />
    </form>
  );
}
