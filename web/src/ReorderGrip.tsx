import type { DragEvent, KeyboardEvent, ReactNode } from "react";

export interface GripReorder<Id> {
  start: (id: Id) => void;
  end: () => void;
  step: (id: Id, by: -1 | 1) => void;
}

export function ReorderGrip<Id>({ id, name, label, reorder, pending, className, children }: { id: Id; name: string; label: string; reorder: GripReorder<Id>; pending: boolean; className: string; children?: ReactNode }) {
  return (
    <button
      type="button"
      draggable={!pending}
      aria-disabled={pending || undefined}
      aria-label={label}
      onDragStart={(e: DragEvent<HTMLButtonElement>) => {
        reorder.start(id);
        e.dataTransfer?.setData("text/plain", name);
        const row = e.currentTarget.closest("li");
        if (row) e.dataTransfer?.setDragImage(row, 0, 0);
      }}
      onDragEnd={reorder.end}
      onKeyDown={(e: KeyboardEvent) => {
        const by = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : 0;
        if (by === 0) return;
        e.preventDefault();
        if (pending) return;
        reorder.step(id, by);
      }}
      className={className}
    >
      {children}
    </button>
  );
}
