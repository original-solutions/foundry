import { type ReactNode, useEffect, useRef } from "react";
import type { Project } from "../api";
import { BlockedRow, BlockedView } from "./BlockedView";
import { type Column, type FlowBoard, type FlowCard, upNextGroups } from "./place";
import { StageStrip } from "./StageStrip";

const PHONE_ORDER: Column[] = ["need", "merge", "next", "building", "gate"];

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
  const shows = (id: Column) => drawn(id).length > 0 || notices[id] === true;
  return (
    <>
      {blockedOpen ? (
        <BlockedView blocked={blocked} board={board} projects={projects} names={names} onBack={() => onBlocked(false)} onOpen={onOpen} />
      ) : (
        <>
          {slots}
          {phone && launchpad === undefined && <StageStrip counts={counts} names={names} notices={notices} />}
        </>
      )}
      {filter}
      {launchpad ??
        (blockedOpen ? null : phone ? (
          <div className="grid grid-cols-1 gap-[22px] px-4 pt-4 pb-7">
            {PHONE_ORDER.filter(shows).map((id) => column(id, drawn(id)))}
            {blocked.length > 0 && <BlockedRow ref={row} count={blocked.length} onOpen={() => onBlocked(true)} />}
          </div>
        ) : (
          desktop
        ))}
    </>
  );
}
