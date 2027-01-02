import { Dialog } from "radix-ui";
import { isValidElement, type ReactNode } from "react";
import { focusRing, outlined } from "./AccountDialog";

export const buttonShape = "rounded border px-2 py-0.5 text-xs disabled:opacity-50";
export const button = `${buttonShape} border-neutral-600 hover:bg-neutral-800`;
const cardButton = "inline-flex items-center justify-between rounded-lg border disabled:opacity-50";
const plainCard = "border-(--set-border) bg-(--set-card) text-(--set-text) enabled:hover:bg-(--set-raised)";
const compactCard = "h-[34px] gap-2 px-3 text-[12.5px] font-medium whitespace-nowrap disabled:cursor-not-allowed";
export const largeButton = `${cardButton} ${plainCard} h-10 gap-2.5 px-4 text-sm`;
export const compactButton = `${cardButton} ${plainCard} ${compactCard}`;
export const compactDangerButton = `${cardButton} ${compactCard} border-(--set-err)/40 text-(--set-err) enabled:hover:bg-(--set-err)/5`;
export const tallButton = `${cardButton} ${plainCard} h-[46px] w-full justify-center! text-sm font-semibold`;
const linkShape = "inline-flex h-[34px] shrink-0 items-center justify-center gap-[7px] rounded-md border px-3.5 text-[13px] leading-[normal] font-semibold whitespace-nowrap";
export const linkButton = `${linkShape} border-(--set-border) bg-(--set-card) hover:bg-(--set-raised)`;
export const filledLinkButton = `${linkShape} border-(--set-accent) bg-(--set-accent) text-(--set-on-accent) hover:brightness-110`;
const rowShape = `h-[26px] shrink-0 rounded-md px-[9px] text-xs leading-[normal] font-semibold disabled:opacity-50 ${focusRing}`;
export const rowButton = `${rowShape} text-(--set-text) ${outlined} enabled:hover:bg-(--set-raised)`;
export const dangerRowButton = `${rowShape} text-(--set-err) outline -outline-offset-[0.5px] outline-(--set-err) enabled:hover:bg-(--set-err)/10`;
const largeLinkShape = "flex h-[46px] items-center justify-center rounded-lg border px-4 text-[14px] leading-[normal] font-semibold whitespace-nowrap disabled:opacity-50 md:h-10";
export const largeLinkButton = `${largeLinkShape} border-(--set-border) bg-(--set-card) text-(--set-text) not-disabled:hover:bg-(--set-raised)`;
export const largeDangerLinkButton = `${largeLinkShape} border-(--set-err)/40 bg-(--set-card) text-(--set-err) not-disabled:hover:bg-(--set-err)/5`;
export const largeFilledLinkButton = `${largeLinkShape} border-(--set-accent) bg-(--set-accent) text-(--set-on-accent) not-disabled:hover:brightness-110`;
export const pressed = "aria-pressed:border-sky-400/50 aria-pressed:bg-sky-400/10 aria-pressed:text-sky-200";
export const viewLook = { on: "bg-neutral-700 text-neutral-50", off: "text-neutral-400 hover:text-neutral-200" };
export const primaryButton =
  "rounded border border-emerald-400 bg-emerald-400 px-2 py-0.5 text-xs font-semibold text-neutral-950 hover:border-emerald-300 hover:bg-emerald-300 disabled:opacity-50";
export const dangerButton =
  "rounded border border-red-400 bg-red-400 px-2 py-0.5 text-xs font-semibold text-neutral-950 hover:border-red-300 hover:bg-red-300 disabled:opacity-50";
export const fieldLook = "border border-neutral-600 bg-neutral-950 text-neutral-100 placeholder:text-neutral-600 focus:border-neutral-400";
const box = `rounded ${fieldLook}`;
export const field = `mt-1 w-full ${box} px-2 py-1 text-sm`;
export const inlineField = `${box} px-1.5 py-0.5 font-mono`;

const focused: { el: Element; layer: Element | null }[] = [];
const openers = new WeakMap<Element, HTMLButtonElement>();
let watching = false;
function layerOf(el: Element | null) {
  if (!el || el.closest("[data-radix-focus-guard]")) return null;
  return el.closest("[role=dialog], [role=alertdialog]") ?? document.body;
}

function remember(el: EventTarget | null) {
  if (!(el instanceof Element) || el === document.body) return;
  const menu = el.closest("[role=menu]");
  const opener = menu && document.getElementById(menu.getAttribute("aria-labelledby") ?? "");
  if (opener instanceof HTMLButtonElement) openers.set(el, opener);
  focused.push({ el, layer: layerOf(menu ? opener : el) });
  if (focused.length > 20) {
    const spare = focused.findIndex(({ layer }, at) => !layer?.isConnected || focused.some((later, after) => after > at && later.layer === layer));
    focused.splice(Math.max(spare, 0), 1);
  }
}

function watchFocus() {
  if (watching || typeof document === "undefined") return;
  watching = true;
  remember(document.activeElement);
  document.addEventListener("focusin", (event) => remember(event.target));
}

function backFrom(leaving: Node | null) {
  const newest = [...focused].reverse();
  const around = newest.find(({ layer }) => layer?.isConnected && !leaving?.contains(layer))?.layer;
  const dialog = around === document.body ? undefined : around;
  const back = newest
    .map(({ el }) => (el.isConnected || leaving?.contains(el) ? el : (openers.get(el) ?? el)))
    .find((el) => el.isConnected && el !== document.body && !leaving?.contains(el) && (!dialog || dialog.contains(el)));
  return back ?? dialog;
}

export function lostFocus(): boolean {
  return document.activeElement === null || document.activeElement === document.body;
}

export function useReturnFocus(skip?: () => boolean) {
  watchFocus();
  return {
    onCloseAutoFocus: (event: Event) => {
      if (skip?.()) return;
      const back = backFrom(event.currentTarget instanceof Node ? event.currentTarget : null);
      if (back instanceof HTMLElement) {
        event.preventDefault();
        back.focus();
      }
    },
  };
}

export function useFocusBack() {
  watchFocus();
  return (leaving: Node | null) => {
    const back = backFrom(leaving);
    if (back instanceof HTMLElement) back.focus();
    return back instanceof HTMLElement;
  };
}

export function Modal({
  open,
  onOpenChange,
  trigger,
  title,
  description,
  wide,
  onOpenAutoFocus,
  onEscapeKeyDown,
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  trigger?: ReactNode;
  title: ReactNode;
  description: ReactNode;
  wide?: boolean;
  onOpenAutoFocus?: (event: Event) => void;
  onEscapeKeyDown?: (event: KeyboardEvent) => void;
  children: ReactNode;
}) {
  const focus = useReturnFocus();
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      {isValidElement(trigger) ? (
        <Dialog.Trigger asChild>{trigger}</Dialog.Trigger>
      ) : (
        trigger !== undefined && <Dialog.Trigger className={button}>{trigger}</Dialog.Trigger>
      )}
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-50 bg-black/60" />
        <Dialog.Content
          {...(trigger === undefined ? focus : {})}
          onOpenAutoFocus={onOpenAutoFocus}
          onEscapeKeyDown={onEscapeKeyDown}
          className={`fixed left-1/2 top-1/2 z-50 max-h-[calc(100dvh-1.5rem)] overflow-y-auto ${wide ? "w-[min(32rem,calc(100vw-1.5rem))] rounded-xl border border-neutral-700/70 p-5" : "w-96 rounded p-4"} -translate-x-1/2 -translate-y-1/2 bg-neutral-900 text-sm text-neutral-100 shadow-xl`}>
          <Dialog.Title className="font-semibold">{title}</Dialog.Title>
          <Dialog.Description className="mt-1 text-neutral-400">{description}</Dialog.Description>
          {children}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
