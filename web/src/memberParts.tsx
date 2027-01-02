import { Popover } from "radix-ui";
import { useId, type ReactNode } from "react";
import { outlined } from "./AccountDialog";
import type { SessionProvider } from "./accounts";
import type { CouncilGate } from "./generated/wire";
import { agentChoices, offeredEfforts, offeredModels, withAgent, withModel, type MemberTexts } from "./memberFields";
import { ModelPicker } from "./ModelPicker";
import { SettingEffort, SettingInput, SettingPick, SettingSelect, type MemberLook } from "./SettingSelect";
import { runsOn } from "./runsOn";
import { CHOOSE_MODEL } from "./SettingsFactory";
import type { PageProps } from "./SettingsRow";

export const small = "text-[13px] font-medium text-(--set-muted)";
export const heading = "text-[18px] leading-[normal] font-semibold text-(--set-text)";
export const narrowHeading = "ml-0.5 text-[17px] leading-[21px] text-(--set-text)";
export const card = `bg-(--set-card) ${outlined}`;
export const accentLink = "text-[13px] font-semibold text-(--set-accent-text)";

export const providerBar: Record<MemberTexts["provider"], string> = { claude: "bg-(--set-accent)", codex: "bg-(--set-codex)", antigravity: "bg-(--set-antigravity)", grok: "bg-(--set-grok)" };

const GATES = { off: "is off", advises: "advises", decides: "decides" } as const;
export const gateWords = (gate: CouncilGate) => GATES[gate] ?? "is on";
export const factorys = (value: string | undefined) => (value ? `Factory (${value})` : "Factory");

interface Labelled {
  "aria-label"?: string;
  "aria-labelledby"?: string;
}

export interface Fleet {
  state: PageProps["state"];
  machines: PageProps["machines"];
  factoryModel?: string;
  factoryEffort?: string;
}

interface Part extends Fleet, Labelled {
  texts: MemberTexts;
  onChange: (next: MemberTexts) => void;
  disabled?: boolean;
  member: MemberLook;
}

export function AgentField({ texts, onChange, state, machines, lineLook, ...control }: Omit<Part, "factoryModel" | "factoryEffort"> & { lineLook: string }) {
  const line = useId();
  return (
    <>
      <SettingSelect {...control} aria-describedby={line} value={texts.provider} options={agentChoices(texts)} onChange={(event) => onChange(withAgent(texts, event.target.value as SessionProvider))} />
      <p id={line} data-testid="runs-on" className={`break-words text-(--set-muted) ${lineLook}`}>
        {runsOn(texts.provider, state, machines)}
      </p>
    </>
  );
}

export function ModelField({ texts, state, machines, factoryModel, onChange, ...control }: Omit<Part, "factoryEffort">) {
  const offered = offeredModels(texts, state, machines);
  const pick = (model: string) => onChange(withModel(texts, model, offered));
  if (texts.provider === "claude") {
    return (
      <ModelPicker
        model={texts.model || factoryModel || ""}
        onModel={pick}
        disabled={control.disabled}
        trigger={() => <SettingPick {...control}>{texts.model || factorys(factoryModel)}</SettingPick>}
      >
        {texts.model && (
          <Popover.Close onClick={() => pick("")} className="w-full border-t border-(--set-border) px-4 py-2.5 text-left text-[13px] text-(--set-muted)">
            {factorys(factoryModel)}
          </Popover.Close>
        )}
      </ModelPicker>
    );
  }
  if (offered.length === 0) {
    return (
      <SettingInput
        {...control}
        key={texts.model}
        defaultValue={texts.model}
        placeholder={CHOOSE_MODEL}
        onBlur={(event) => event.target.value.trim() !== texts.model && pick(event.target.value.trim())}
        onKeyDown={(event) => event.key === "Enter" && event.currentTarget.blur()}
      />
    );
  }
  const models = [...new Set(["", ...offered.map((o) => o.model), texts.model])];
  return <SettingSelect {...control} value={texts.model} options={models.map((model) => ({ value: model, label: model || CHOOSE_MODEL }))} onChange={(event) => pick(event.target.value)} />;
}

export function EffortField({ texts, state, machines, factoryEffort, onChange, disabled, ...control }: Omit<Part, "factoryModel">) {
  const none = texts.provider === "antigravity";
  const unset = none ? "None" : texts.provider === "claude" ? factorys(factoryEffort) : "Choose an effort";
  const efforts = none ? [] : offeredEfforts(texts, offeredModels(texts, state, machines));
  return <SettingEffort {...control} value={texts.effort} unset={unset} efforts={efforts} disabled={disabled || none} onChange={(effort) => onChange({ ...texts, effort })} />;
}

export function Alert({ children, className = "" }: { children: ReactNode; className?: string }) {
  return (
    <p role="alert" className={`text-[13px] leading-[18px] break-words text-(--set-err) ${className}`}>
      {children}
    </p>
  );
}
