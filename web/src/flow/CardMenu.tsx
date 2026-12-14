import { type PointerEvent, type MouseEvent, useRef } from "react";
import { DropdownMenu } from "radix-ui";
import { Stop } from "../FactoryStop";
import { Modal } from "../Modal";
import { type Act, ActItems, claimPress, menu, useReturnFocus, useTerminalActions, workspaceActs } from "../TerminalMenu";
import { type FlowCard, stoppable } from "./place";

const STOP_ICON = "M4 4h8v8H4z";

export function useCardActs(card: FlowCard, onStop: () => void): Act[] {
  const at = useTerminalActions();
  const first = card.workspaces[0];
  const onFleet = first?.machine?.workspaces.some((w) => w.id === first.workspace.id) === true;
  const shared = at && first?.machine && onFleet ? workspaceActs(first.workspace, first.machine, at) : [];
  return [...shared, ...(stoppable(card) ? [{ key: "stop", label: "Stop", icon: STOP_ICON, run: onStop, group: "end" as const, danger: true }] : [])];
}

export function CardMenu({ acts, at, onClose, onEscape }: { acts: Act[]; at: { x: number; y: number } | undefined; onClose: () => void; onEscape: () => void }) {
  const focus = useReturnFocus(onEscape);
  if (!at || acts.length === 0) return null;
  return (
    <DropdownMenu.Root
      modal={false}
      open
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
    >
      <DropdownMenu.Trigger asChild>
        <span aria-hidden="true" style={{ position: "fixed", left: at.x, top: at.y, width: 0, height: 0, pointerEvents: "none" }} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          align="start"
          sideOffset={0}
          collisionPadding={8}
          className={menu}
          {...focus}
        >
          <ActItems acts={acts} />
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

export function CardMenuButton({ acts }: { acts: Act[] }) {
  const focus = useReturnFocus();
  const touched = useRef(false);
  const press = (event: PointerEvent) => {
    touched.current = event.pointerType !== "mouse";
    claimPress(event);
  };
  const hold = (event: MouseEvent) => {
    if (!touched.current) return;
    claimPress(event);
    event.preventDefault();
  };
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger
        aria-label="Card actions"
        title="Card actions"
        onPointerDown={press}
        onContextMenu={hold}
        className="-my-1 shrink-0 rounded p-1 text-(--flow-muted) opacity-0 group-hover/card:opacity-100 hover:bg-(--flow-raised) hover:text-(--flow-text) focus-visible:opacity-100 pointer-coarse:p-2 pointer-coarse:opacity-100 data-[state=open]:bg-(--flow-raised) data-[state=open]:text-(--flow-text) data-[state=open]:opacity-100"
      >
        <svg viewBox="0 0 16 16" className="size-3.5" fill="currentColor" aria-hidden="true">
          <circle cx="3.5" cy="8" r="1.25" />
          <circle cx="8" cy="8" r="1.25" />
          <circle cx="12.5" cy="8" r="1.25" />
        </svg>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="end" sideOffset={4} collisionPadding={8} className={menu} {...focus}>
          <ActItems acts={acts} />
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

export function StopDialog({ card, open, onOpenChange }: { card: FlowCard; open: boolean; onOpenChange: (open: boolean) => void }) {
  if (card.run === undefined || card.issue === undefined) return null;
  return (
    <Modal open={open} onOpenChange={onOpenChange} title="Stop this run" description={card.title || `#${card.issue}`}>
      <div className="mt-3">
        <Stop run={card.run.item.run} issue={card.issue} />
      </div>
    </Modal>
  );
}
