import { useState } from "react";
import type { Schedule, When } from "./api";
import type { ScheduleChange } from "./generated/rest";
import { button, inlineField } from "./Modal";
import { clockOf, days, whenOf, type Day } from "./scheduleApi";

function sameWhen(a: When, b: When): boolean {
  if (a.every !== b.every || a.hour !== b.hour || a.minute !== b.minute) return false;
  return a.every !== "week" || b.every !== "week" || a.day === b.day;
}

export function ScheduleEdit({
  schedule: s,
  pending,
  locked = false,
  onSave,
  onCancel,
}: {
  schedule: Schedule;
  pending: boolean;
  locked?: boolean;
  onSave: (change: ScheduleChange) => void;
  onCancel: () => void;
}) {
  const [prompt, setPrompt] = useState(s.prompt);
  const [repeat, setRepeat] = useState<When["every"]>(s.when.every);
  const [day, setDay] = useState<Day>(s.when.every === "week" ? s.when.day : "mon");
  const [time, setTime] = useState(clockOf(s.when.hour, s.when.minute));
  const [model, setModel] = useState(s.model);
  const when = whenOf(repeat, time, day);
  const trimmed = model.trim();
  const changed = when !== undefined && (prompt !== s.prompt || trimmed !== s.model || !sameWhen(when, s.when));
  const ready = prompt.trim() !== "" && when !== undefined && trimmed !== "" && !pending && !locked && changed;
  return (
    <form
      className="space-y-2"
      onSubmit={(event) => {
        event.preventDefault();
        if (ready) onSave({ model: trimmed, prompt, when });
      }}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || pending) return;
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
        <label className="flex items-center gap-1.5">
          Model
          <input type="text" name="model" aria-label="Model" value={model} disabled={pending} onChange={(e) => setModel(e.target.value)} className={`${inlineField} w-28`} />
        </label>
        <span className="ml-auto flex gap-2">
          <button type="button" onClick={onCancel} disabled={pending} className={button}>
            Cancel
          </button>
          <button type="submit" disabled={!ready} className={button}>
            Save
          </button>
        </span>
      </div>
    </form>
  );
}
