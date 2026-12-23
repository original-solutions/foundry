import { Dialog } from "radix-ui";
import type { KeyboardEvent, ReactNode, RefObject } from "react";
import { useReturnFocus } from "../Modal";
import { LucideX } from "./icons";

export function BoardDialog({ title, dot, head, panel, onKeyDown, onEscape, onClose, children }: { title: string; dot: string; head: ReactNode; panel: RefObject<HTMLDivElement | null>; onKeyDown: (event: KeyboardEvent) => void; onEscape?: (event: globalThis.KeyboardEvent) => void; onClose: () => void; children: ReactNode }) {
  const focus = useReturnFocus();
  return (
    <Dialog.Root open onOpenChange={(open) => !open && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-30 bg-black/60" />
        <Dialog.Content
          ref={panel}
          tabIndex={-1}
          aria-describedby={undefined}
          onKeyDown={onKeyDown}
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            panel.current?.focus();
          }}
          {...focus}
          onEscapeKeyDown={(event) => {
            event.stopPropagation();
            onEscape?.(event);
          }}
          className="motion-safe:animate-dock-in fixed inset-0 z-30 m-auto flex flex-col overflow-hidden bg-(--flow-bg) font-flow leading-[normal] text-(--flow-text) outline-none md:h-[min(820px,calc(100dvh-48px))] md:w-[min(1080px,calc(100vw-48px))] md:rounded-xl md:shadow-[0_16px_60px_var(--flow-shadow)] md:outline-1 md:outline-(--flow-border) md:outline-solid"
        >
          <div className="flex shrink-0 items-center gap-3 border-b border-(--flow-border) px-5 py-3 max-md:px-4">
            <Dialog.Title className="flex items-center gap-1.75 font-flow-mono text-[10px] font-normal tracking-[1.5px] text-(--flow-muted)">
              <span aria-hidden className={`size-1.5 rounded-full ${dot}`} />
              {title}
            </Dialog.Title>
            <div className="flex min-w-0 flex-1 items-center gap-3">{head}</div>
            <Dialog.Close aria-label="Back to the board" title="Back to the board (Esc)" className="-m-1 grid size-6 cursor-pointer place-items-center rounded-sm text-(--flow-muted) hover:text-(--flow-text) max-md:-m-3 [&_path]:fill-current max-md:size-10">
              <LucideX className="size-4" />
            </Dialog.Close>
          </div>
          {children}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
