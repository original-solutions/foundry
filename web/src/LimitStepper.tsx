import { useState } from "react";
import { StepBox } from "./FactoryDial";
import { limitShown, limitStepped, limitSteps, type LimitKey } from "./machineLimits";

export function LimitStepper({ id, limit, label, value, disabled = false, onChange }: { id?: string; limit: LimitKey; label: string; value: string; disabled?: boolean; onChange: (value: string) => void }) {
  const [typed, setTyped] = useState<string>();
  const { least, unit } = limitSteps[limit];
  const shown = typed !== undefined && typed === value ? typed : limitShown(limit, value);
  const blank = value.trim() === "";
  return (
    <StepBox
      id={id}
      name={label}
      shown={shown}
      step="any"
      unit={blank ? undefined : unit}
      width={blank ? 4 : Math.max(1, shown.length)}
      placeholder="none"
      compact
      disabled={disabled}
      lowest={!blank && Number(value) <= least}
      onStep={(by) => {
        setTyped(undefined);
        onChange(limitStepped(limit, value, by));
      }}
      onType={(text) => {
        setTyped(text);
        onChange(text);
      }}
      onLeave={() => setTyped(undefined)}
    />
  );
}
