import type { KeyboardEventHandler, MouseEventHandler, ReactNode } from "react";
import { ChevronIcon } from "./accountIcons";
import { EFFORTS } from "./accounts";

export function EffortPicker({
  value,
  unset,
  efforts = EFFORTS,
  onChange,
  onKeyDown,
  onMouseDown,
  id,
  className,
  chevron = "text-(--set-muted)",
  icon: Icon = ChevronIcon,
  disabled,
  "aria-label": label,
  "aria-labelledby": labelledBy,
  "aria-disabled": ariaDisabled,
  "data-land": spot,
}: {
  value?: string;
  unset?: string;
  efforts?: readonly string[];
  onChange: (effort: string) => void;
  onKeyDown?: KeyboardEventHandler<HTMLSelectElement>;
  onMouseDown?: MouseEventHandler<HTMLSelectElement>;
  id?: string;
  className?: string;
  chevron?: string;
  icon?: (props: { className?: string }) => ReactNode;
  disabled?: boolean;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-disabled"?: boolean;
  "data-land"?: string;
}) {
  const unknown = value !== undefined && value !== "" && !efforts.includes(value);
  const dim = disabled || ariaDisabled ? "opacity-50" : "";
  return (
    <div className={`flex items-center ${dim} ${className ?? ""}`}>
      <select
        id={id}
        aria-label={label}
        aria-labelledby={labelledBy}
        aria-disabled={ariaDisabled || undefined}
        data-land={spot}
        disabled={disabled}
        value={value ?? ""}
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={onKeyDown}
        onMouseDown={onMouseDown}
        className="h-full w-full min-w-0 appearance-none bg-transparent pr-8 pl-2.5 disabled:cursor-not-allowed"
      >
        {(value === undefined || unset !== undefined) && <option value="">{unset ?? "auto"}</option>}
        {efforts.map((effort) => (
          <option key={effort} value={effort}>
            {effort}
          </option>
        ))}
        {unknown && <option value={value}>{`${value} (not a known effort)`}</option>}
      </select>
      <Icon className={`pointer-events-none mr-2.5 -ml-6 ${chevron}`} />
    </div>
  );
}
