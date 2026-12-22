import { type ReactNode, useEffect, useRef } from "react";
import type { Project } from "../api";
import { BlockedRow, BlockedView } from "./BlockedView";
import { PHONE_ORDER } from "./columnInView";
import { PhoneColumns } from "./PhoneColumns";
import { type Column, type FlowBoard, type FlowCard, upNextGroups } from "./place";
import { StageStrip } from "./StageStrip";

export function FlowBody({
  board,
  phone,
  blockedOpen,
  backs,
  onBlocked,
  slots,
  filter,
  launchpad,
  desktop,
  column,
  drawn,
  notices,
  opens,
  counts,
  names,
  projects,
  onOpen,
}: {
  board: FlowBoard;
  phone: boolean;
  blockedOpen: boolean;
  backs: number;
  onBlocked: (open: boolean) => void;
  slots: ReactNode;
  filter: ReactNode;
  launchpad: ReactNode | undefined;
  desktop: ReactNode;
  column: (id: Column, cards: FlowCard[]) => ReactNode;
  drawn: (id: Column) => FlowCard[];
  notices: Partial<Record<Column, boolean>>;
  opens: { whole: boolean; remembering: boolean; full: boolean; room: boolean };
  counts: Record<Column, number>;
  names: Record<Column, string>;
  projects: Project[];
  onOpen: (card: FlowCard) => void;
}) {
  const blocked = upNextGroups(board.columns.next).waiting;
  const row = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (backs > 0) row.current?.focus();
  }, [backs]);
  const shown = PHONE_ORDER.filter((id) => drawn(id).length > 0 || notices[id] === true || (id === "next" && blocked.length > 0));
  return (
    <>
      {blockedOpen ? (
        <BlockedView blocked={blocked} board={board} projects={projects} names={names} onBack={() => onBlocked(false)} onOpen={onOpen} />
      ) : (
        <>
          {slots}
          {phone && launchpad === undefined && <StageStrip counts={counts} shown={shown} notices={notices} />}
        </>
      )}
      {filter}
      {launchpad ??
        (blockedOpen ? null : phone ? (
          <PhoneColumns
            {...opens}
            shown={shown}
            page={(id) => (
              <div className="grid grid-cols-1 gap-2">
                {column(id, drawn(id))}
                {id === "next" && blocked.length > 0 && <BlockedRow ref={row} count={blocked.length} onOpen={() => onBlocked(true)} />}
              </div>
            )}
          />
        ) : (
          desktop
        ))}
    </>
  );
}
