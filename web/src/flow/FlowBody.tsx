import { type ReactNode, useEffect, useRef } from "react";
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
  recent,
  launchpad,
  desktop,
  column,
  drawn,
  notices,
  kept,
  opens,
  counts,
  blockedList,
  labs,
}: {
  board: FlowBoard;
  phone: boolean;
  blockedOpen: boolean;
  backs: number;
  onBlocked: (open: boolean) => void;
  slots: ReactNode;
  filter: ReactNode;
  recent: ReactNode;
  launchpad: ReactNode | undefined;
  desktop: ReactNode;
  column: (id: Column, cards: FlowCard[]) => ReactNode;
  drawn: (id: Column) => FlowCard[];
  notices: Partial<Record<Column, boolean>>;
  kept: Partial<Record<Column, boolean>>;
  opens: { whole: boolean; reading: boolean; remembering: boolean; full: boolean; room: boolean };
  counts: Record<Column, number>;
  blockedList: ReactNode;
  labs: ReactNode;
}) {
  const blocked = upNextGroups(board.columns.next).waiting;
  const row = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (backs > 0) row.current?.focus();
  }, [backs]);
  const shown = PHONE_ORDER.filter((id) => drawn(id).length > 0 || notices[id] === true || kept[id] === true || (id === "next" && blocked.length > 0));
  return (
    <>
      {blockedOpen ? (
        <BlockedView count={blocked.length} onBack={() => onBlocked(false)}>
          {blockedList}
        </BlockedView>
      ) : (
        <>
          {slots}
          {phone && launchpad === undefined && <StageStrip counts={counts} shown={shown} notices={notices} />}
        </>
      )}
      {filter}
      {launchpad === undefined && !blockedOpen && recent}
      {launchpad ??
        (blockedOpen ? null : phone ? (
          <PhoneColumns
            {...opens}
            shown={shown}
            page={(id) => (
              <div className="grid grid-cols-1 gap-2">
                {column(id, drawn(id))}
                {id === "next" && blocked.length > 0 && <BlockedRow ref={row} count={blocked.length} onOpen={() => onBlocked(true)} />}
                {id === "next" && labs}
              </div>
            )}
          />
        ) : (
          desktop
        ))}
    </>
  );
}
