import type { KeyboardEventHandler, MouseEventHandler } from "react";
import { EFFORTS } from "./accounts";

export function EffortPicker({
  value,
  onChange,
  onKeyDown,
  onMouseDown,
  id,
  className,
  disabled,
  "aria-label": label,
  "aria-labelledby": labelledBy,
  "aria-disabled": ariaDisabled,
}: {
  value?: string;
  onChange: (effort: string) => void;
  onKeyDown?: KeyboardEventHandler<HTMLSelectElement>;
  onMouseDown?: MouseEventHandler<HTMLSelectElement>;
  id?: string;
  className?: string;
  disabled?: boolean;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-disabled"?: boolean;
}) {
  const unknown = value !== undefined && value !== "" && !EFFORTS.includes(value);
  return (
    <select
      id={id}
      aria-label={label}
      aria-labelledby={labelledBy}
      aria-disabled={ariaDisabled || undefined}
      disabled={disabled}
      value={value ?? ""}
      onChange={(event) => onChange(event.target.value)}
      onKeyDown={onKeyDown}
      onMouseDown={onMouseDown}
      className={className}
    >
      {value === undefined && <option value="">auto</option>}
      {EFFORTS.map((effort) => (
        <option key={effort} value={effort}>
          {effort}
        </option>
      ))}
      {unknown && <option value={value}>{`${value} (not a known effort)`}</option>}
    </select>
  );
}
