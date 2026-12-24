import { useState } from "react";
import type { Schedule, When } from "./api";
import type { ScheduleChange } from "./generated/rest";
import { ChevronIcon, ChevronUpIcon } from "./accountIcons";
import { EffortPicker } from "./EffortPicker";
import { button, inlineField } from "./Modal";
import { ModelPicker } from "./ModelPicker";
import { LimitFields, limitTyped, typedLimit } from "./ScheduleFields";
import { clockOf, days, limitChange, limitInRange, limitOf, whenOf, type Day } from "./scheduleApi";
import { LockedReason } from "./SettingsFactory";

function sameWhen(a: When, b: When): boolean {
  if (a.every !== b.every || a.hour !== b.hour || a.minute !== b.minute) return false;
  return a.every !== "week" || b.every !== "week" || a.day === b.day;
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
  const [prompt, setPrompt] = useState(s.prompt);
  const [repeat, setRepeat] = useState<When["every"]>(s.when.every);
  const [day, setDay] = useState<Day>(s.when.every === "week" ? s.when.day : "mon");
  const [time, setTime] = useState(clockOf(s.when.hour, s.when.minute));
  const [model, setModel] = useState(s.model);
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
        onChange={(e) => setPrompt(e.target.value)}
        className={`${inlineField} block w-full resize-y font-sans text-sm`}
      />
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2 text-xs text-neutral-300">
        <select name="repeat" aria-label="Repeat" value={repeat} disabled={pending} onChange={(e) => setRepeat(e.target.value as When["every"])} className={`${inlineField} font-sans`}>
          <option value="day">Every day</option>
          <option value="weekday">Weekdays</option>
          <option value="week">Every week</option>
        </select>
        {repeat === "week" && (
          <label className="flex items-center gap-1.5">
            on
            <select name="day" aria-label="Day" value={day} disabled={pending} onChange={(e) => setDay(e.target.value as Day)} className={`${inlineField} font-sans`}>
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
          <input type="time" name="time" aria-label="Time" required value={time} disabled={pending} onChange={(e) => setTime(e.target.value)} className={inlineField} />
          <span>{s.zone}</span>
        </label>
        <span className="flex items-center gap-1.5">
          Model
          <ModelPicker
            model={model}
            onModel={setModel}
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
