import { DropdownMenu, RadioGroup } from "radix-ui";
import { useId, type CSSProperties } from "react";
import { EFFORTS, providerLabel, startEffort } from "./accounts";
import { outlined } from "./AddAccount";
import { ignoreWhile, menu, menuItem, menuKeys, type Accounts } from "./accountParts";
import { ChevronDownIcon, PhoneChevronDownIcon } from "./accountTableIcons";
import { EffortPicker } from "./EffortPicker";
import { ModelPicker } from "./ModelPicker";
import { defaultsCopy, effortHelp } from "./settingSpots";

const label = "text-[12px] font-semibold text-(--set-muted) max-md:text-[13px] max-md:font-normal";
const control = `flex h-10 w-full items-center gap-2 rounded-[7px] bg-(--set-card) px-[13px] text-left text-[14px] font-medium text-(--set-text) aria-disabled:opacity-50 max-md:h-[49px] max-md:rounded-[9px] max-md:px-3.5 max-md:text-[15px] ${outlined}`;

export const providerHelp = "Where new sessions get their model.";

export function ProviderControl({ accounts, phone }: { accounts: Accounts; phone?: boolean }) {
  const id = useId();
  const { defaults, held, reason, choose } = accounts;
  const Chevron = phone ? PhoneChevronDownIcon : ChevronDownIcon;
  return (
    <div className="flex min-w-0 flex-col gap-[9px]" title={reason ?? providerHelp}>
      <span id={`${id}-label`} className={label}>
        Provider
      </span>
      <DropdownMenu.Root>
        <DropdownMenu.Trigger asChild onPointerDown={ignoreWhile(held)} onKeyDown={ignoreWhile(held, menuKeys)}>
          <button type="button" aria-disabled={held || undefined} aria-labelledby={`${id}-label ${id}-value`} className={control}>
            <span id={`${id}-value`} className="mb-px flex-1 truncate">
              {providerLabel(defaults.provider)}
            </span>
            <Chevron className="text-(--set-muted)" />
          </button>
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content align="start" sideOffset={4} className={menu}>
            <DropdownMenu.RadioGroup value={defaults.provider} onValueChange={(provider) => choose({ provider: provider as typeof defaults.provider })}>
              <DropdownMenu.RadioItem value="claude" className={menuItem}>
                {providerLabel("claude")}
              </DropdownMenu.RadioItem>
            </DropdownMenu.RadioGroup>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>
    </div>
  );
}

export function ModelControl({ accounts, phone }: { accounts: Accounts; phone?: boolean }) {
  const id = useId();
  const { defaults, held, reason, choose } = accounts;
  const Chevron = phone ? PhoneChevronDownIcon : ChevronDownIcon;
  return (
    <div data-land="model" className="flex min-w-0 flex-col gap-[9px]" title={reason ?? defaultsCopy.model.help}>
      <span id={`${id}-label`} className={label}>
        {defaultsCopy.model.label}
      </span>
      <ModelPicker
        model={defaults.model}
        onModel={(model) => choose({ model })}
        disabled={held}
        trigger={() => (
          <button type="button" aria-disabled={held || undefined} aria-labelledby={`${id}-label ${id}-value`} className={control}>
            <span id={`${id}-value`} className="mb-px flex-1 truncate">
              {defaults.model}
            </span>
            <Chevron className="text-(--set-muted)" />
          </button>
        )}
      />
    </div>
  );
}

const odd = (effort: string) => startEffort(effort) !== effort;

export function EffortControl({ accounts }: { accounts: Accounts }) {
  const id = useId();
  const { defaults, held, reason, choose } = accounts;
  return (
    <div data-land="effort" className="flex min-w-0 flex-col gap-[9px]" title={reason ?? effortHelp(defaults.effort)}>
      <span id={`${id}-label`} className={label}>
        {defaultsCopy.effort.label}
      </span>
      <EffortPicker
        aria-labelledby={`${id}-label`}
        aria-disabled={held}
        value={defaults.effort}
        onChange={(effort) => !held && choose({ effort })}
        onKeyDown={ignoreWhile(held, menuKeys)}
        onMouseDown={ignoreWhile(held)}
        icon={ChevronDownIcon}
        className={`h-10 w-full rounded-[7px] bg-(--set-card) px-[3px] text-[14px] font-medium text-(--set-text) ${outlined}`}
      />
      {odd(defaults.effort) && <p className="text-[11px] text-(--set-warn)">{effortHelp(defaults.effort)}</p>}
    </div>
  );
}

export function EffortSegments({ accounts }: { accounts: Accounts }) {
  const id = useId();
  const { defaults, held, reason, choose } = accounts;
  return (
    <div data-land="effort" className="flex flex-col" title={reason ?? effortHelp(defaults.effort)}>
      <span id={id} className="text-[15px] leading-[18px] font-semibold text-(--set-text)">
        {defaultsCopy.effort.label}
      </span>
      <RadioGroup.Root
        aria-labelledby={id}
        aria-disabled={held || undefined}
        value={defaults.effort}
        onValueChange={(effort) => !held && choose({ effort })}
        className="mt-[11px] flex h-[49px] w-full gap-0.5 rounded-[10px] bg-(--set-raised) p-1 aria-disabled:opacity-50">
        {EFFORTS.map((effort) => (
          <RadioGroup.Item key={effort} value={effort} aria-label={effort} className="h-[41px] min-w-0 flex-1 rounded-[7px] text-[14px] font-semibold text-(--set-muted) data-[state=checked]:bg-(--set-accent) data-[state=checked]:text-(--set-on-accent)">
            {effort}
          </RadioGroup.Item>
        ))}
      </RadioGroup.Root>
      {odd(defaults.effort) && <p className="pt-1.5 text-[13px] text-(--set-warn)">{`${defaults.effort}: ${effortHelp(defaults.effort)}`}</p>}
    </div>
  );
}

const band: CSSProperties = { backgroundColor: "var(--set-raised)" };

function Route() {
  return (
    <span aria-hidden="true" className="relative mb-3 h-6 w-11 shrink-0 self-end @max-[860px]:hidden">
      <span className="absolute top-[11px] left-0 h-0.5 w-3.5 bg-(--set-route)" />
      <span className="absolute top-2 left-[18px] size-2 rounded-full bg-(--set-accent)" />
      <span className="absolute top-[11px] left-[30px] h-0.5 w-3.5 bg-(--set-route)" />
    </span>
  );
}

export function DefaultsBand({ accounts }: { accounts: Accounts }) {
  return (
    <section aria-labelledby="session-defaults" className="@container w-full">
      <div style={band} className={`flex min-h-28 w-full items-start rounded-[11px] px-[22px] py-[22px] @max-[860px]:flex-col @max-[860px]:items-stretch @max-[860px]:gap-4 ${outlined}`}>
        <div className="flex w-[254px] shrink-0 flex-col gap-2 pt-2.5 @max-[860px]:pt-0">
          <h3 id="session-defaults" className="text-[17px] font-semibold text-(--set-text)">
            Session defaults
          </h3>
          <p className="text-[13px] font-medium text-(--set-muted)">Manual sessions and schedules</p>
        </div>
        <div className="min-w-0 flex-[208_1_0]">
          <ProviderControl accounts={accounts} />
        </div>
        <Route />
        <div className="min-w-0 flex-[306_1_0]">
          <ModelControl accounts={accounts} />
        </div>
        <Route />
        <div className="min-w-0 flex-[200_1_0]">
          <EffortControl accounts={accounts} />
        </div>
      </div>
    </section>
  );
}
