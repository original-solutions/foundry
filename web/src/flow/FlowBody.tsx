import type { ReactNode } from "react";
import type { Project } from "../api";
import { BlockedRow, BlockedView } from "./BlockedView";
import type { Column, FlowBoard, FlowCard } from "./place";
import { StageStrip } from "./StageStrip";

const PHONE_ORDER: Column[] = ["need", "merge", "next", "building", "gate"];

export function FlowBody({
  board,
  phone,
  blockedOpen,
  onBlocked,
  slots,
  composer,
  launchpad,
  desktop,
  column,
  notices,
  counts,
  names,
  projects,
  onOpen,
}: {
  board: FlowBoard;
  phone: boolean;
  blockedOpen: boolean;
  onBlocked: (open: boolean) => void;
  slots: ReactNode;
  composer: ReactNode;
  launchpad: ReactNode | undefined;
  desktop: ReactNode;
  column: (id: Column, cards?: FlowCard[]) => ReactNode;
  notices: Partial<Record<Column, boolean>>;
  counts: Record<Column, number>;
  names: Record<Column, string>;
  projects: Project[];
  onOpen: (card: FlowCard) => void;
}) {
  const blocked = board.columns.next.filter((c) => c.blocked);
  const unblocked = board.columns.next.filter((c) => !c.blocked);
  const shows = (id: Column) => (id === "next" ? unblocked : board.columns[id]).length > 0 || notices[id] === true;
  return (
    <>
      {blockedOpen ? (
        <BlockedView blocked={blocked} board={board} projects={projects} names={names} onBack={() => onBlocked(false)} onOpen={onOpen} />
      ) : (
        <>
          {slots}
          {phone && launchpad === undefined && <StageStrip counts={counts} names={names} />}
        </>
      )}
      {composer}
      {launchpad ??
        (blockedOpen ? null : phone ? (
          <div className="grid grid-cols-1 gap-[22px] px-4 pt-4 pb-7">
            {PHONE_ORDER.filter(shows).map((id) => (id === "next" ? column(id, unblocked) : column(id)))}
            {blocked.length > 0 && <BlockedRow count={blocked.length} onOpen={() => onBlocked(true)} />}
          </div>
        ) : (
          desktop
        ))}
    </>
  );
}
