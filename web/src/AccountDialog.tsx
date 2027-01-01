import { Dialog, DropdownMenu } from "radix-ui";
import { createContext, useContext, useId, type ComponentProps, type ReactNode } from "react";
import { CheckIcon } from "./accountIcons";
import { MD, useMediaQuery } from "./media";

export const outlined = "outline-1 outline-offset-[-0.5px] outline-(--set-border) outline-solid";
export const shadow = "shadow-[0_16px_48px_var(--set-shadow)]";

export const focusRing = "focus-visible:outline-2 focus-visible:outline-(--set-accent-text)";
const shell = `absolute inset-0 z-50 flex flex-col overflow-hidden bg-(--set-bg) font-flow leading-[normal] md:inset-auto md:top-1/2 md:left-1/2 md:max-h-[calc(100dvh-32px)] md:max-w-[calc(100vw-32px)] md:-translate-x-1/2 md:translate-y-[round(up,-50%,1px)] md:rounded-[14px] md:bg-(--set-card) ${shadow} ${outlined}`;
const button = `flex h-[34px] shrink-0 items-center justify-center rounded-md px-3 text-[13px] font-semibold whitespace-nowrap disabled:opacity-50 max-md:h-[46px] max-md:rounded-[9px] max-md:text-[14px] ${focusRing}`;
const plainLook = `${button} bg-(--set-card) text-(--set-text) ${outlined}`;
export const cancelButton = `${plainLook} min-w-[106px] max-md:flex-[158]`;
export const primaryButton = `${button} min-w-[160px] bg-(--set-accent) text-(--set-on-accent) max-md:flex-[190]`;
export const codeButton = `${plainLook} w-[246px] justify-self-start max-md:mt-4 max-md:w-full md:col-span-2`;
export const body = "min-h-0 px-4 max-md:flex max-md:flex-1 max-md:flex-col max-md:overflow-y-auto max-md:pb-8 md:grid md:grid-cols-2 md:content-start md:gap-x-6 md:overflow-y-auto md:px-[30px]";
export const whole = "min-w-0 md:col-span-2";
export const note = "text-[13px] font-medium text-(--set-muted) max-md:px-0.5 max-md:text-[14px] max-md:leading-[19px] max-md:font-normal";
export const about = `${whole} mt-5 flex flex-col gap-2 text-[13px] leading-[19px] text-(--set-muted)`;

const fieldBox = "mt-6 mb-px flex min-w-0 flex-col gap-2 max-md:mt-4 max-md:mb-0 max-md:gap-[7px]";
const fieldLabel = "text-[13px] font-medium text-(--set-muted) max-md:px-0.5 max-md:font-normal";
const box = `h-[41px] w-full shrink-0 rounded-md bg-(--set-bg) pt-[11px] pb-[13px] pl-3 text-[14px] leading-[17px] font-medium text-(--set-text) max-md:h-[49px] max-md:rounded-[9px] max-md:bg-(--set-card) max-md:pt-[13px] max-md:pb-4 max-md:pl-3.5 max-md:text-[15px] max-md:leading-5 ${outlined} ${focusRing}`;

export const usePhone = () => !useMediaQuery(MD, true);

export const BackTo = createContext("Back");

function Chevron({ d, size, className }: { d: string; size: number; className: string }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" className={`shrink-0 ${className}`}>
      <path d={d} />
    </svg>
  );
}

interface ShellProps extends Omit<ComponentProps<typeof Dialog.Content>, "title"> {
  title: string;
  words?: ReactNode;
  closable?: boolean;
  width?: string;
}

export function Shell({ title, words, closable = true, width = "md:w-[680px]", children, ...content }: ShellProps) {
  const phone = usePhone();
  const back = useContext(BackTo);
  return (
    <Dialog.Content {...(words === undefined ? { "aria-describedby": undefined } : {})} {...content} className={`${shell} ${width}`}>
      {phone && (
        <div className="flex h-[50px] shrink-0 items-end px-[13px] pb-2">
          {closable && (
            <Dialog.Close className={`flex items-center gap-[3px] rounded-md text-[14px] font-semibold text-(--set-accent-text) ${focusRing}`}>
              <Chevron d="m15 18-6-6 6-6" size={20} className="" />
              {back}
            </Dialog.Close>
          )}
        </div>
      )}
      <div className="relative shrink-0 px-[17px] pt-3 md:mx-[30px] md:border-b md:border-(--set-border) md:px-0 md:pt-[26px] md:pb-[22px]">
        <Dialog.Title className="text-[26px] font-normal text-(--set-text) md:pr-12 md:text-[23px]">{title}</Dialog.Title>
        {words !== undefined && <Dialog.Description className="mt-[15px] -mb-[3px] text-[14px] leading-[19px] text-(--set-muted) md:mt-[9px] md:mb-0 md:leading-[17px] md:font-medium">{words}</Dialog.Description>}
        {!phone && closable && (
          <Dialog.Close aria-label="Close" className={`absolute top-6 right-[-2px] flex h-[34px] w-8 items-center justify-center rounded-md bg-(--set-card) text-[13px] font-semibold text-(--set-text) ${outlined} ${focusRing}`}>
            ×
          </Dialog.Close>
        )}
      </div>
      {children}
    </Dialog.Content>
  );
}

export function Foot({ children }: { children: ReactNode }) {
  return <div className={`${whole} mt-[29px] flex shrink-0 flex-wrap items-center justify-end gap-3 border-(--set-border) bg-(--set-card) pt-[23px] pb-[23px] max-md:mt-8 max-md:gap-2.5 max-md:bg-transparent max-md:p-0 md:sticky md:bottom-0 md:mb-px md:border-t`}>{children}</div>;
}

export function Field({ label, value, onChange, type = "text", readOnly, placeholder, half }: { label: string; value: string; onChange: (value: string) => void; type?: "text" | "url" | "password"; readOnly?: boolean; placeholder?: string; half?: boolean }) {
  return (
    <label className={`${fieldBox} ${half ? "" : "md:col-span-2"}`}>
      <span className={fieldLabel}>{label}</span>
      <input
        type={type}
        value={value}
        readOnly={readOnly}
        placeholder={placeholder}
        autoComplete={type === "password" ? "new-password" : "off"}
        spellCheck={false}
        onChange={(event) => onChange(event.target.value)}
        className={`${box} pr-3 placeholder:text-(--set-dim) read-only:opacity-60`}
      />
    </label>
  );
}

export interface Option<T extends string> {
  value: T;
  label: string;
  status?: { words: string; ok: boolean };
  disabled?: boolean;
}

const menuItem = "flex cursor-default items-center gap-2.5 rounded px-2.5 py-2 text-[13px] text-(--set-text) outline-none select-none data-disabled:opacity-50 data-highlighted:bg-(--set-raised) max-md:min-h-11 max-md:text-[15px]";

function OptionWords<T extends string>({ id, option }: { id: string; option: Option<T> }) {
  return (
    <>
      <span className="flex size-3.5 shrink-0 items-center justify-center">
        <DropdownMenu.ItemIndicator>
          <CheckIcon className="text-(--set-accent-text)" />
        </DropdownMenu.ItemIndicator>
      </span>
      <span id={id} className="min-w-0 flex-1 truncate">
        {option.label}
      </span>
      {option.status && (
        <span id={`${id}-status`} className="flex shrink-0 items-center gap-1.5 text-[12px] text-(--set-muted)">
          <span aria-hidden="true" className={`size-1.5 rounded-[3px] ${option.status.ok ? "bg-(--set-ok)" : "bg-(--set-dim)"}`} />
          {option.status.words}
        </span>
      )}
    </>
  );
}

interface SelectProps<T extends string> {
  label: string;
  shown: string | undefined;
  empty?: string;
  options: Option<T>[];
  picked: T[];
  many?: boolean;
  disabled?: boolean;
  half?: boolean;
  onPick: (value: T, on: boolean) => void;
}

export function Select<T extends string>({ label, shown, empty = "", options, picked, many, disabled, half, onPick }: SelectProps<T>) {
  const id = useId();
  const named = (option: Option<T>) => ({
    disabled: option.disabled,
    "aria-labelledby": `${id}-${option.value}`,
    "aria-describedby": option.status && `${id}-${option.value}-status`,
    className: menuItem,
  });
  return (
    <div className={`${fieldBox} ${half ? "" : "md:col-span-2"}`}>
      <span id={`${id}-label`} className={fieldLabel}>
        {label}
      </span>
      <DropdownMenu.Root modal={false}>
        <DropdownMenu.Trigger disabled={disabled} aria-labelledby={`${id}-label ${id}-value`} className={`${box} relative flex pr-9 text-left disabled:opacity-50`}>
          <span id={`${id}-value`} className={`min-w-0 flex-1 truncate ${shown === undefined ? "text-(--set-dim)" : ""}`}>
            {shown ?? empty}
          </span>
          <span aria-hidden="true" className="absolute top-1.5 left-[calc(100%-26px)] text-[17px] leading-[normal] text-(--set-muted) max-md:hidden">
            ⌄
          </span>
          <Chevron d="m6 9 6 6 6-6" size={18} className="absolute top-4 right-[17px] text-(--set-muted) md:hidden" />
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content
            loop
            align="start"
            sideOffset={4}
            collisionPadding={8}
            aria-labelledby={`${id}-label`}
            style={{ width: "var(--radix-dropdown-menu-trigger-width)" }}
            className={`z-50 flex max-h-(--radix-dropdown-menu-content-available-height) flex-col overflow-y-auto rounded-md bg-(--set-card) p-1 font-flow leading-[normal] ${shadow} ${outlined}`}
          >
            {many ? (
              options.map((option) => (
                <DropdownMenu.CheckboxItem key={option.value} {...named(option)} checked={picked.includes(option.value)} onSelect={(event) => event.preventDefault()} onCheckedChange={(on) => onPick(option.value, on)}>
                  <OptionWords id={`${id}-${option.value}`} option={option} />
                </DropdownMenu.CheckboxItem>
              ))
            ) : (
              <DropdownMenu.RadioGroup value={picked[0] ?? ""} onValueChange={(value) => onPick(value as T, true)}>
                {options.map((option) => (
                  <DropdownMenu.RadioItem key={option.value} value={option.value} {...named(option)}>
                    <OptionWords id={`${id}-${option.value}`} option={option} />
                  </DropdownMenu.RadioItem>
                ))}
              </DropdownMenu.RadioGroup>
            )}
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>
    </div>
  );
}
