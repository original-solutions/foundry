import { DropdownMenu } from "radix-ui";
import { Fragment, type PointerEvent, useRef } from "react";
import { atBuildingStep } from "../factory";
import { Stop } from "../FactoryStop";
import { Modal } from "../Modal";
import { type Act, Icon, useTerminalActions, workspaceActs } from "../TerminalMenu";
import type { FlowCard } from "./place";

const menu =
  "z-50 min-w-56 max-w-[min(20rem,calc(100vw-1rem))] overflow-hidden rounded-lg border border-neutral-700 bg-neutral-900 p-1 text-sm text-neutral-200 shadow-xl shadow-black/40";
const item = "flex cursor-default select-none items-center gap-2.5 rounded-md px-2 py-1.5 outline-none data-highlighted:bg-neutral-800 data-highlighted:text-neutral-50";
const STOP_ICON = "M4 4h8v8H4z";
const deliberate = { onPointerUp: (event: PointerEvent) => event.preventDefault() };

export function useCardActs(card: FlowCard, onStop: () => void): Act[] {
  const at = useTerminalActions();
  const first = card.workspaces[0];
  const onFleet = first?.machine?.workspaces.some((w) => w.id === first.workspace.id) === true;
  const shared = at && first?.machine && onFleet ? workspaceActs(first.workspace, first.machine, at) : [];
  const live = card.kind === "run" && card.run !== undefined && card.run.held === undefined && card.issue !== undefined && atBuildingStep(card.run.item);
  return [...shared, ...(live ? [{ key: "stop", label: "Stop", icon: STOP_ICON, run: onStop, group: "end" as const, danger: true }] : [])];
}

export function CardMenu({ acts, at, onClose, onEscape }: { acts: Act[]; at: { x: number; y: number } | undefined; onClose: () => void; onEscape: () => void }) {
  const escaped = useRef(false);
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
          onEscapeKeyDown={() => {
            escaped.current = true;
          }}
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            if (escaped.current) onEscape();
            escaped.current = false;
          }}
        >
          {acts.map((act, i) => (
            <Fragment key={act.key}>
              {i > 0 && act.group !== acts[i - 1].group && <DropdownMenu.Separator className="my-1 h-px bg-neutral-800" />}
              <DropdownMenu.Item onSelect={act.run} {...(act.group === "end" ? deliberate : {})} className={act.danger ? `${item} text-red-400 data-highlighted:bg-red-400/10 data-highlighted:text-red-300` : item}>
                <Icon d={act.icon} />
                {act.label}
              </DropdownMenu.Item>
            </Fragment>
          ))}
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
